//! The view of differences: what it shows of a file, how it follows changes, and that its buttons do only what was seen.

use crate::buttons::hears;
use crate::fake::{Fake, Repo, hunk, path};
use crate::picture::Glyph;
use crate::screen::{Screen, empty_folder};
use crate::themes::Window;
use protocol::ChangeKind::{self, Added, Conflicted, Deleted, Modified, Untracked};
use protocol::{Event, Failure, FileStatus, GitRequest, Hunk, Request, Side, ToBackend};
use ui::Choice;

fn status(unstaged: Option<ChangeKind>) -> FileStatus {
    FileStatus { path: path("a.rs"), staged: None, unstaged }
}

/// A file with two changes, which are far apart.
fn two_hunks() -> Vec<Hunk> {
    vec![hunk(0, 0, " one\n-two\n+TWO\n+more\n three"), hunk(40, 41, " x\n-y\n z")]
}

/// Opens the view for the file `a.rs`, and gives it the keyboard.
fn open_with(text: &str, status: FileStatus, hunks: Vec<Hunk>) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.rs", text), ("b.rs", "b")]);
    let mut repo = Repo::default();
    *repo.hunks(&status.path, Side::Unstaged) = hunks;
    repo.files = vec![status];
    fake.state().repo = Some(repo);
    let mut screen = fake.open(&empty_folder("differences"));
    fake.settle(&mut screen);
    screen.press("alt-0 down down down enter");
    fake.settle(&mut screen);
    (fake, screen)
}

fn open(hunks: Vec<Hunk>) -> (Fake, Screen) {
    open_with("", status(Some(Modified)), hunks)
}

#[track_caller]
fn sees(screen: &mut Screen, names: &[&str]) {
    for name in names {
        assert!(screen.sees(name), "{name}");
    }
}

/// The changes that Git was asked to move.
fn moves(fake: &Fake) -> Vec<(Side, Vec<usize>)> {
    fake.take_messages();
    let state = fake.state();
    let of_move = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::Git(GitRequest::ApplyHunks { side, hunks, .. }), .. } => {
            Some((*side, hunks.clone()))
        }
        _ => None,
    };
    state.received.iter().filter_map(of_move).collect()
}

#[test]
fn it_shows_old_and_new_lines_with_their_numbers() {
    let (_, mut screen) = open(two_hunks());
    sees(
        &mut screen,
        &[
            "front:a.rs (changes)",
            "compared:a.rs",
            "keyboard:Change 1 of 2, line 2",
            "row:line 1: one",
            "row:old line 2: two",
            "row:new line 2: TWO",
            "row:new line 3: more",
            "row:line 4: three",
            "row:Change 2 of 2, line 43",
            "row:line 42: x",
            "row:old line 42: y",
            "row:line 43: z",
        ],
    );
}

#[test]
fn a_button_moves_one_change_and_the_next_one_is_chosen() {
    let (fake, mut screen) = open(two_hunks());
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake), [(Side::Unstaged, vec![0])]);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 43", "row:old line 42: y"]);
    assert!(!screen.sees("row:new line 2: TWO"));

    screen.press("alt-0 up up enter");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs (staged)", "keyboard:Change 1 of 1, line 2"]);
    screen.click("button:Unstage");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake)[1], (Side::Staged, vec![0]));
    sees(&mut screen, &["instead:Nothing of this file is staged."]);
    assert!(!screen.sees("button:Unstage file") && screen.sees("button:Open file"));
    screen.check_keyboard();
}

/// The first press is on its way, so the second one would be about something else than what the user sees.
#[test]
fn a_second_press_waits_for_the_first() {
    let (fake, mut screen) = open(two_hunks());
    fake.state().git_waits = true;
    screen.press("space space").click("button:Stage");
    assert_eq!(moves(&fake).len(), 1);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake).len(), 2);
    sees(&mut screen, &["instead:Everything in this file is staged or committed."]);
    assert!(!screen.sees("button:Dismiss"));
}

/// An agent changes the file, and the user presses the button before the window knows about it.
#[test]
fn what_was_not_seen_is_not_staged() {
    let (fake, mut screen) = open(two_hunks());
    let new = vec![hunk(0, 0, " one\n-two\n+something else")];
    *fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged) = new.clone();
    screen.press("space");
    fake.settle(&mut screen);
    let reason = "it has changed in the meantime. Look at it again first";
    assert!(screen.sees(&format!("notice:Nothing of a.rs was staged: {reason}")));
    sees(&mut screen, &["row:new line 2: something else"]);
    assert_eq!(*fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged), new);
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake).len(), 2, "now it was seen");
}

/// Git would take the file as it is by then.
#[test]
fn a_whole_file_that_was_not_seen_is_not_staged_either() {
    for (side, buttons) in [(Side::Unstaged, ["Stage file", "staged"]), (Side::Staged, ["Unstage file", "unstaged"])] {
        let (fake, mut screen) = open(two_hunks());
        if side == Side::Staged {
            screen.click("button:Stage file");
            fake.settle(&mut screen);
            screen.press("alt-0 up enter");
            fake.settle(&mut screen);
        }
        let new = vec![hunk(0, 0, "+agent")];
        *fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), side) = new.clone();
        screen.click(&format!("button:{}", buttons[0]));
        fake.settle(&mut screen);
        let reason = "it has changed in the meantime. Look at it again first";
        assert!(screen.sees(&format!("notice:Nothing of a.rs was {}: {reason}", buttons[1])));
        sees(&mut screen, &["row:new line 1: agent"]);
        assert_eq!(*fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), side), new);
        screen.click(&format!("button:{}", buttons[0]));
        fake.settle(&mut screen);
        assert!(fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), side).is_empty(), "now it was seen");
    }
}

/// While the button is down, an agent changes the file. The new content was not there when the user decided.
#[test]
fn a_click_that_began_with_another_content_does_nothing() {
    let (fake, mut screen) = open(two_hunks());
    for name in ["button:Stage", "button:Stage file", "row:line 1: one"] {
        screen.click_during(name, |screen| {
            fake.change_repo(screen, |repo| {
                *repo.hunks(&path("a.rs"), Side::Unstaged) = vec![hunk(0, 0, " one\n+agent"), hunk(40, 41, "+agent")];
            });
            sees(screen, &["row:new line 2: agent"]);
        });
        fake.settle(&mut screen);
        let chosen = if name.starts_with("row") { "keyboard:Change 1 of 2, line 2" } else { "row:new line 2: agent" };
        sees(&mut screen, &[chosen]);
        assert!(moves(&fake).is_empty() && !screen.sees("change:Staged:a.rs:M"), "{name}");
        fake.change_repo(&mut screen, |repo| *repo.hunks(&path("a.rs"), Side::Unstaged) = two_hunks());
        screen.press("pageup pageup");
    }
    // Another file comes in the place of this one.
    fake.change_repo(&mut screen, |repo| {
        repo.files.push(FileStatus { path: path("b.rs"), staged: None, unstaged: Some(Added) });
        *repo.hunks(&path("b.rs"), Side::Unstaged) = vec![hunk(0, 0, "+b")];
    });
    screen.click_during("button:Stage file", |screen| {
        screen.press("alt-0 down enter");
        fake.settle(screen);
        sees(screen, &["front:b.rs (changes)"]);
    });
    fake.settle(&mut screen);
    assert!(!screen.sees("change:Staged:a.rs:M") && !screen.sees("change:Staged:b.rs:A"));
}

#[test]
fn a_failure_is_told_and_the_button_works_again() {
    let (fake, mut screen) = open(two_hunks());
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("index.lock exists".into()));
    screen.press("space");
    fake.take_messages();
    fake.do_git_work();
    fake.state().repo.as_mut().unwrap().failure = None;
    fake.settle(&mut screen);
    assert!(screen.sees("notice:Nothing of a.rs was staged: index.lock exists"));
    screen.press("space");
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 43"]);
}

/// The same keys work on the chosen line, but only if the view itself has the keyboard.
#[test]
fn a_button_with_the_keyboard_does_what_it_says() {
    use gpui::{KeyUpEvent, Keystroke};
    for key in ["space", "enter"] {
        let press = |screen: &mut Screen| {
            screen.press(key);
            screen.cx.simulate_event(KeyUpEvent { keystroke: Keystroke::parse(key).unwrap() });
        };
        let (fake, mut screen) = open(two_hunks());
        for (tabs, seen) in
            [("tab tab", "row:Change 2 of 2, line 43"), ("tab", "row:Change 1 of 2, line 2"), ("tab tab tab", "")]
        {
            screen.press("pageup pageup").press(tabs);
            press(&mut screen);
            fake.settle(&mut screen);
            assert!(moves(&fake).is_empty() && screen.sees("front:a.rs (changes)"), "{key} {tabs}");
            if seen.is_empty() {
                sees(&mut screen, &["instead:Everything in this file is staged or committed."]);
            } else {
                screen.click("tab:a.rs (changes)");
                sees(&mut screen, &[&seen.replace("row:", "keyboard:")]);
            }
        }
        let (fake, mut screen) = open(two_hunks());
        screen.press("tab tab tab tab");
        press(&mut screen);
        fake.settle(&mut screen);
        assert!(moves(&fake).is_empty());
        sees(&mut screen, &["front:a.rs", "change:Changes:a.rs:M"]);
    }
}

#[test]
fn the_whole_file_is_staged_with_its_button() {
    let (fake, mut screen) = open(two_hunks());
    screen.click("button:Stage file");
    fake.settle(&mut screen);
    sees(&mut screen, &["instead:Everything in this file is staged or committed.", "change:Staged:a.rs:M"]);
}

#[test]
fn keys_go_from_change_to_change_and_to_the_file() {
    let text: String = (1..60).map(|number| format!("line {number}\n")).collect();
    let (fake, mut screen) = open_with(&text, status(Some(Modified)), two_hunks());
    screen.press("down down down up");
    sees(&mut screen, &["keyboard:old line 2: two"]);
    screen.press("pageup pagedown");
    sees(&mut screen, &["keyboard:line 43: z"]);
    screen.press("pageup f7");
    sees(&mut screen, &["keyboard:Change 2 of 2, line 43"]);
    screen.press("f7 down down down");
    sees(&mut screen, &["keyboard:line 43: z"]);
    screen.press("shift-f7");
    sees(&mut screen, &["keyboard:Change 2 of 2, line 43"]);
    screen.press("shift-f7 shift-f7 up up");
    sees(&mut screen, &["keyboard:Change 1 of 2, line 2"]);
    screen.click("button:Next change").click("button:Previous change").click("button:Next change");
    sees(&mut screen, &["keyboard:Change 2 of 2, line 43"]);
    screen.press("down enter");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs", "caret:42:1"]);

    screen.click("tab:a.rs (changes)").double_click("row:new line 3: more");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs", "caret:3:1"]);
    screen.click("tab:a.rs (changes)").press("pagedown").click("button:Open file");
    fake.settle(&mut screen);
    sees(&mut screen, &["caret:43:1"]);
    screen.click("tab:a.rs (changes)").press("pageup");
    sees(&mut screen, &["keyboard:Change 1 of 2, line 2"]);
}

/// The numbers in the view are those of what is staged. The file can have more changes above.
#[test]
fn from_what_is_staged_it_goes_to_the_line_in_the_file_as_it_is_now() {
    let text: String = (1..60).map(|number| format!("line {number}\n")).collect();
    let newer = [
        (vec![], 10),
        (vec![hunk(0, 0, "+a\n+b\n x")], 12),
        (vec![hunk(0, 0, "-a\n x\n-b\n+c\n+d\n+e")], 11),
        // It is among the unchanged lines of a change.
        (vec![hunk(8, 8, "+a\n x\n x")], 11),
        (vec![hunk(8, 8, " x\n x\n+a")], 10),
        // It is gone, and others may have taken its place.
        (vec![hunk(8, 8, "-a\n-b\n-c\n x")], 9),
        (vec![hunk(9, 9, "-a\n+b")], 10),
        (vec![hunk(1, 1, "+a\n x"), hunk(20, 21, "+a\n x")], 11),
        (vec![hunk(1, 1, "+a\n x"), hunk(5, 6, "+a\n+b\n x")], 13),
    ];
    for (newer, line) in newer {
        let status = FileStatus { path: path("a.rs"), staged: Some(Modified), unstaged: Some(Modified) };
        let (fake, mut screen) = open_with(&text, status, newer.clone());
        fake.change_repo(&mut screen, |repo| {
            *repo.hunks(&path("a.rs"), Side::Staged) = vec![hunk(9, 9, "-old\n+new")];
        });
        screen.press("up enter");
        fake.settle(&mut screen);
        sees(&mut screen, &["front:a.rs (staged)", "row:new line 10: new"]);
        // Also while Git has no time for a question.
        fake.state().git_waits = true;
        screen.press("down down enter");
        fake.work(&mut screen);
        sees(&mut screen, &["front:a.rs", &format!("caret:{line}:1")]);
        assert!(newer.len() < 3, "{newer:?}");
    }
}

/// Git does one thing after the other, and a hook can take minutes.
#[test]
fn a_difference_that_waits_for_a_commit_says_so() {
    let (fake, mut screen) = open(two_hunks());
    fake.change_repo(&mut screen, |repo| {
        repo.files.push(FileStatus { path: path("b.rs"), staged: Some(Added), unstaged: None });
    });
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    screen.double_click("change:Staged:b.rs:A");
    sees(&mut screen, &["instead:Git is still making the commit. The changes are shown after that."]);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    sees(&mut screen, &["instead:Nothing of this file is staged."]);
    fake.state().git_waits = true;
    screen.double_click("change:Changes:a.rs:M");
    sees(&mut screen, &["instead:Asking Git…"]);
}

#[test]
fn a_screen_reader_hears_which_line_is_chosen() {
    let (_, mut screen) = open(two_hunks());
    screen.press("down");
    let lines = hears(&mut screen, "ListBoxOption");
    let chosen: Vec<_> = lines.iter().filter(|line| line["selected"] == true).map(|line| &line["label"]).collect();
    assert_eq!(chosen, ["a.rs, changed, Changes", "line 1: one"]);
}

/// Many changes, each with a line that can be found again.
fn many(numbers: impl Iterator<Item = u32>) -> Vec<Hunk> {
    numbers
        .map(|number| hunk(number * 10, number * 10, &format!(" before\n-old {number}\n+new {number}\n after")))
        .collect()
}

#[test]
fn it_stays_where_it_is_when_changes_above_come_and_go() {
    let (fake, mut screen) = open(many(0..100));
    screen.press("f7 ".repeat(50).trim_end()).press("down down down");
    sees(&mut screen, &["keyboard:new line 502: new 50"]);
    let place = screen.place("row:line 503: after");
    assert!(place.is_some());
    let mut change = |hunks| {
        fake.change_repo(&mut screen, |repo| *repo.hunks(&path("a.rs"), Side::Unstaged) = hunks);
        sees(&mut screen, &["keyboard:new line 502: new 50"]);
        assert_eq!(screen.place("row:line 503: after"), place);
    };
    change(many(20..100));
    change(many(0..100));
    // Lines above are new, so all numbers in the new version are higher.
    let mut later = many(0..100);
    later.iter_mut().skip(1).for_each(|hunk| hunk.old_start += 5);
    change(later);
    // The chosen change is gone, so the next one is chosen.
    fake.change_repo(&mut screen, |repo| *repo.hunks(&path("a.rs"), Side::Unstaged) = many((0..50).chain(60..100)));
    sees(&mut screen, &["keyboard:Change 51 of 90, line 602"]);
    fake.change_repo(&mut screen, |repo| *repo.hunks(&path("a.rs"), Side::Unstaged) = many(0..3));
    sees(&mut screen, &["keyboard:Change 3 of 3, line 22"]);
}

/// Lines like a closing bracket are in a file many times.
#[test]
fn the_same_line_stays_chosen_among_others_like_it() {
    let (fake, mut screen) = open(vec![hunk(9, 9, " }\n+a\n }"), hunk(19, 20, " }\n+b\n }")]);
    screen.press("f7 down");
    sees(&mut screen, &["keyboard:line 21: }"]);
    // Now a line above has the old number of that one, but not the new one.
    fake.change_repo(&mut screen, |repo| {
        *repo.hunks(&path("a.rs"), Side::Unstaged) = vec![hunk(18, 18, " x\n }\n+a"), hunk(19, 20, " }\n+b\n }")];
    });
    sees(&mut screen, &["keyboard:line 21: }"]);
}

#[test]
fn another_line_in_the_same_place_is_not_the_one_that_was_chosen() {
    let (fake, mut screen) = open(two_hunks());
    screen.press("down down down");
    sees(&mut screen, &["keyboard:new line 2: TWO"]);
    fake.change_repo(&mut screen, |repo| {
        *repo.hunks(&path("a.rs"), Side::Unstaged) = vec![hunk(0, 0, " one\n-two\n+agent\n three")];
    });
    sees(&mut screen, &["row:new line 2: agent", "keyboard:Change 1 of 1, line 2"]);
}

/// Shows changes of `a.rs` in a window whose pictures can be looked at.
fn open_picture(text: &str, hunks: Vec<Hunk>) -> Window {
    let mut window = Window::open(Choice::default());
    window.fake.write("a.rs", Some(text));
    let mut repo = Repo::default();
    *repo.hunks(&path("a.rs"), Side::Unstaged) = hunks;
    repo.files = vec![status(Some(Modified))];
    window.fake.state().repo = Some(repo);
    window.trust();
    window.settle();
    window.press("alt-0 down down down enter");
    window.settle();
    window
}

/// Returns each new and old line as it is painted: its sign, and its code with the colours.
fn painted(window: &mut Window) -> Vec<(Glyph, Vec<Glyph>)> {
    let glyphs = window.picture().glyphs;
    let lines = glyphs.chunk_by(|one, other| one.place.y == other.place.y);
    let code = lines.filter_map(|line| {
        let sign = line.iter().position(|glyph| "+-".contains(glyph.character) && glyph.behind != line[0].behind)?;
        Some((line[sign].clone(), line[sign + 1..].to_vec()))
    });
    code.collect()
}

#[test]
fn the_wheel_and_the_arrow_keys_scroll_sideways() {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let long: String = (0..400).map(|number| format!("{number} ")).collect();
    let mut window = open_picture("", vec![hunk(0, 0, &format!("+{long}"))]);
    let place = painted(&mut window)[0].1[0].place;
    let text =
        |window: &mut Window| -> String { painted(window)[0].1.iter().map(|glyph| glyph.character).take(8).collect() };
    let start = text(&mut window);
    assert_eq!(start, "0 1 2 3 ");
    window.press("right");
    assert_eq!(text(&mut window), "4 5 6 7 ");
    window.press("right left");
    assert_eq!(text(&mut window), "4 5 6 7 ");
    window.press("left left");
    assert_eq!(text(&mut window), start);
    let mut wheel = |x| {
        let delta = ScrollDelta::Pixels(point(px(x), px(0.0)));
        window.send(ScrollEvent { position: place, delta, ..Default::default() });
        text(&mut window)
    };
    let end = wheel(-50_000.0);
    assert!(end.ends_with("98 399 "), "it stops at the end of the longest line, not at {end}");
    assert_eq!(wheel(-50.0), end);
    assert_eq!(wheel(50_000.0), start);

    // Another content has only short lines. They are not out of view.
    wheel(-50_000.0);
    window.fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged)[0] = hunk(0, 0, "+short");
    window.fake.send(Event::GitChanged);
    window.settle();
    assert_eq!(text(&mut window), "short");

    // With text before it, a tab is not as wide as four letters.
    let last = |window: &mut Window| painted(window)[0].1.last().map(|glyph| glyph.character);
    window.fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged)[0] =
        hunk(0, 0, &format!("+{}end", "abc\t".repeat(100)));
    window.fake.send(Event::GitChanged);
    window.settle();
    let delta = ScrollDelta::Pixels(point(px(-50_000.0), px(0.0)));
    window.send(ScrollEvent { position: place, delta, ..Default::default() });
    assert_eq!(last(&mut window), Some('d'), "the end is still in view");
}

#[test]
fn the_words_that_differ_are_marked() {
    // Brackets stand around what is marked.
    let cases = [
        ("-let area = 1;\n+let size = 1;", "-let[area]=1; +let[size]=1;"),
        ("-let area_one = 1;\n+let area_two = 1;", "-let[area_one]=1; +let[area_two]=1;"),
        ("-f(a);\n+f(a, b);", "-f([a]); +f([a,b]);"),
        ("-one\n-f(a)\n+two\n+f(b)", "-one -f([a]) +two +f([b])"),
        ("-f(a)\n+f(b)\n+g(b)", "-f(a) +f(b) +g(b)"),
        ("-all new\n+something", "-allnew +something"),
        ("-same\r\n+same", "-same[␍] +same"),
        ("-same\n+same\r", "-same +same[␍]"),
        ("-f(a)\r\n+f(b)\r", "-f([a]) +f([b])"),
        ("-let a\n+let b", "-let[a] +let[b]"),
        ("-f(a)\n+f(b)\n same\n-f(c)", "-f([a]) +f([b]) -f(c)"),
        ("-f(a)\n\\\n+f(b)", "-f([a]) +f([b])"),
    ];
    for (lines, expected) in cases {
        let seen: Vec<_> = painted(&mut open_picture("", vec![hunk(0, 0, lines)]))
            .into_iter()
            .map(|(sign, code)| {
                let mut text = String::from(sign.character);
                let mut was_marked = false;
                for glyph in code.iter().filter(|glyph| glyph.character != ' ') {
                    let is_marked = glyph.behind != sign.behind;
                    if is_marked != was_marked {
                        text.push(if is_marked { '[' } else { ']' });
                    }
                    was_marked = is_marked;
                    text.push(glyph.character);
                }
                if was_marked { text + "]" } else { text }
            })
            .collect();
        assert_eq!(seen.join(" "), expected, "{lines:?}");
    }
}

/// Only the whole file tells that the changed lines are inside of a comment.
#[test]
fn the_code_has_the_colours_of_the_whole_file() {
    let change = "-let one = 1;\n+let two = 2;";
    let colours_of = |text: &str, lines: &str| {
        let count = |(_, code): (Glyph, Vec<Glyph>)| {
            let colours = code.iter().map(|glyph| format!("{:?}", glyph.colour));
            colours.collect::<std::collections::BTreeSet<_>>().len()
        };
        painted(&mut open_picture(text, vec![hunk(4, 4, lines)])).into_iter().map(count).collect::<Vec<_>>()
    };
    let colours = |text: &str| colours_of(text, change);
    assert_eq!(colours("/*\n\n\n\nlet two = 2;\n*/\n"), [1, 1]);
    assert_eq!(colours_of("/*\n\n\n\nlet two = 2;\nlet three = 3;\n*/\n", "+let two = 2;\n+let three = 3;"), [1, 1]);
    assert_ne!(colours("//\n\n\n\nlet two = 2;\n//\n"), [1, 1]);
    // The file has changed since. Then the lines are read for themselves.
    assert_ne!(colours("/*\n\n\n\nlet three = 2;\n*/\n"), [1, 1]);
    assert_ne!(colours("/*"), [1, 1]);
    assert_eq!(colours_of("", &format!(" /*\n{change}\n */")), [1, 1]);
    // Too much code to read it all.
    let much = format!("/*\n\n\n\nlet two = 2;\n{}\n*/\n", "x".repeat(1 << 20));
    assert_eq!(colours(&much), [1, 1]);
    assert_ne!(colours(&format!("//\n\n\n\nlet two = 2;\n{}", "\n".repeat(100_000))), [1, 1]);
}

/// The largest number needs three digits, so all of them have room for that.
#[test]
fn the_numbers_the_signs_and_the_code_are_below_each_other() {
    let mut window = open_picture("", vec![hunk(98, 98, "-x\n+w\n y")]);
    let glyphs = window.picture().glyphs;
    let lines = glyphs
        .chunk_by(|one, other| one.place.y == other.place.y)
        .filter(|line| "xwy".contains(line[line.len() - 1].character));
    let lines: Vec<Vec<_>> =
        lines.map(|line| line.iter().map(|glyph| (glyph.character, glyph.place.x)).collect()).collect();
    let [old, new, same] = &lines[..] else { panic!("{lines:?}") };
    // The same number is in both columns, which are four characters apart.
    let column = (same[3].1 - same[0].1) / 4.0;
    let columns = |line: &[(char, gpui::Pixels)]| -> Vec<(char, f32)> {
        // To a quarter, because a digit is not exactly as wide as a column.
        let before_code = |x| ((same[6].1 - x) / column * 4.0).round() / 4.0;
        line.iter().map(|(character, x)| (*character, before_code(*x))).collect()
    };
    assert_eq!(columns(old), [('9', 9.0), ('9', 8.0), ('-', 1.5), ('x', 0.0)]);
    assert_eq!(columns(new), [('9', 5.0), ('9', 4.0), ('+', 1.5), ('w', 0.0)]);
    assert_eq!(columns(same), [('1', 10.0), ('0', 9.0), ('0', 8.0), ('1', 6.0), ('0', 5.0), ('0', 4.0), ('y', 0.0)]);
}

#[test]
fn a_file_without_lines_to_compare_says_why() {
    let cases = [
        (Added, "This new file is empty, or it is not a text."),
        (Deleted, "This file is gone. It was empty, or not a text."),
        (
            Modified,
            "This file is not a text, or only what kind of file it is has changed. So there are no lines to compare.",
        ),
        (Conflicted, "A merge left this file in conflict. Open it, choose what to keep, and then stage it."),
        (Untracked, "This new file is empty, or it is not a text."),
    ];
    for (kind, text) in cases {
        let (_, mut screen) = open_with("", status(Some(kind)), vec![]);
        sees(&mut screen, &[&format!("instead:{text}"), "button:Stage file"]);
        assert!(!screen.sees("button:Stage") && !screen.sees("button:Next change"), "{kind:?}");
    }
}

/// An agent can solve the conflict between the two questions to Git. Then the view shows changes, and only they are staged.
#[test]
fn a_conflict_that_is_solved_before_the_view_opens_is_staged_as_it_is_shown() {
    let (fake, mut screen) = open_with("<<<<<<< a", status(Some(Conflicted)), vec![hunk(0, 0, "+one")]);
    screen.click("button:Stage file");
    fake.settle(&mut screen);
    sees(&mut screen, &["instead:Everything in this file is staged or committed."]);
}

#[test]
fn a_new_file_is_shown_and_staged_like_any_change() {
    let (fake, mut screen) = open_with("one\ntwo", status(Some(Untracked)), vec![hunk(0, 0, "+one\n+two\n\\")]);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 1", "row:new line 1: one", "row:new line 2: two"]);
    sees(&mut screen, &["row:The file ends here, without a line ending", "button:Stage file"]);
    screen.press("space");
    fake.settle(&mut screen);
    sees(&mut screen, &["instead:Everything in this file is staged or committed."]);

    let too_large = "the file is larger than 8 MiB, which is the most superedit can change";
    for (text, reason) in [(crate::fake::NOT_TEXT, "only text can be opened"), (crate::fake::LARGE, too_large)] {
        let (_, mut screen) = open_with(text, status(Some(Untracked)), vec![]);
        sees(&mut screen, &[&format!("instead:This file is new, but cannot be shown: {reason}")]);
    }
}

#[test]
fn a_missing_line_ending_at_the_end_is_said_and_is_no_line() {
    let (_, mut screen) = open(vec![hunk(0, 0, " one\n-two\n\\\n+two")]);
    sees(&mut screen, &["row:old line 2: two", "row:The file ends here, without a line ending", "row:new line 2: two"]);
    // A line of the file can look like that too.
    let (_, mut screen) = open(vec![hunk(0, 0, "+one\n+\\ No newline at end of file\n+three")]);
    sees(&mut screen, &["row:new line 2: \\ No newline at end of file", "row:new line 3: three"]);
    let (_, mut screen) = open(vec![hunk(0, 0, "-\\ No newline at end of file\n+a")]);
    sees(&mut screen, &["row:old line 1: \\ No newline at end of file", "row:new line 1: a"]);
}

/// As in the editor. A line of a packed file can have millions.
#[test]
fn only_the_first_thousands_of_characters_of_a_line_are_shown() {
    let line = |last: &str| "é".repeat(9_999) + last;
    let (_, mut screen) = open(vec![hunk(0, 0, &format!("-{}\n+{}", line("ab"), line("c")))]);
    let cut = format!("{} … this line is too long to show in full", line("a"));
    sees(&mut screen, &[&format!("row:old line 1: {cut}"), &format!("row:new line 1: {}", line("c"))]);
}

#[test]
fn a_very_large_difference_is_not_shown() {
    let lines = |count| vec![hunk(0, 0, "+x\n".repeat(count).trim_end())];
    let (_, mut screen) = open(lines(100_000));
    sees(&mut screen, &["row:new line 1: x"]);
    let (_, mut screen) = open(lines(100_001));
    let text = "This is more than 100000 lines, too much to show. You can still use the button for the whole file.";
    sees(&mut screen, &[&format!("instead:{text}"), "button:Stage file"]);
}

#[test]
fn a_failure_of_git_is_shown_until_it_is_over() {
    let (fake, mut screen) = open(two_hunks());
    fake.change_repo(&mut screen, |repo| repo.failure = Some(Failure::Unsupported("it is behind a link".into())));
    sees(&mut screen, &["instead:it is behind a link"]);
    assert!(!screen.sees("button:Stage file"));
    fake.change_repo(&mut screen, |repo| repo.failure = None);
    sees(&mut screen, &["row:new line 2: TWO"]);
    // An empty answer is no failure either.
    fake.change_repo(&mut screen, |repo| repo.failure = Some(Failure::Unsupported("it is behind a link".into())));
    fake.change_repo(&mut screen, |repo| {
        repo.failure = None;
        repo.files[0].unstaged = None;
        repo.hunks(&path("a.rs"), Side::Unstaged).clear();
    });
    sees(&mut screen, &["instead:Everything in this file is staged or committed."]);
    fake.change_repo(&mut screen, |repo| {
        repo.files[0].unstaged = Some(Modified);
        *repo.hunks(&path("a.rs"), Side::Unstaged) = two_hunks();
    });
    // It is asked again anyway, so this failure is only for a moment.
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    fake.say(Event::GitChanged, &mut screen);
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("index.lock exists".into()));
    fake.state().git_waits = false;
    fake.work(&mut screen);
    sees(&mut screen, &["row:new line 2: TWO"]);
}

#[test]
fn it_stays_while_the_backend_starts_again() {
    let (fake, mut screen) = open(two_hunks());
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    fake.end(&mut screen);
    sees(&mut screen, &["row:new line 2: TWO"]);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    screen.press("space");
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 43"]);
}

#[test]
fn its_tab_is_behind_all_documents_and_works_like_theirs() {
    let (fake, mut screen) = open(two_hunks());
    screen.press("alt-1").double_click("tree:b.rs");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:b.rs", "behind:a.rs (changes)"]);
    screen.press("ctrl-tab");
    sees(&mut screen, &["front:a.rs (changes)"]);
    screen.type_text("x"); // There is no text to change.
    screen.press("ctrl-tab").shows("b");
    screen.press("ctrl-shift-tab alt-1").double_click("tree:a.rs");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs", "behind:a.rs (changes)"]);
    let left = |screen: &mut Screen, name| screen.place(name).unwrap().x;
    assert!(left(&mut screen, "front:a.rs") < left(&mut screen, "behind:a.rs (changes)"));

    // A document that closes behind it leaves it in front.
    screen.press("ctrl-tab").click("close:b.rs");
    sees(&mut screen, &["front:a.rs (changes)", "keyboard:Change 1 of 2, line 2"]);
    screen.press("ctrl-f4");
    sees(&mut screen, &["front:a.rs"]);
    screen.check_keyboard();
    screen.type_text("1").shows("1");
}

#[test]
fn it_can_be_the_only_tab_and_be_closed_with_the_mouse() {
    let (_, mut screen) = open(two_hunks());
    screen.press("alt-0 shift-escape");
    sees(&mut screen, &["keyboard:Change 1 of 2, line 2"]);
    screen.press("ctrl-tab ctrl-shift-tab").middle_click("tab:a.rs (changes)");
    assert!(!screen.sees("differences") && !screen.sees("tab:a.rs (changes)"));
    screen.check_keyboard();
    screen.press("alt-0 enter").click("close:a.rs (changes)");
    assert!(!screen.sees("differences"));
}

/// A new document comes while the view is in front, such as after a click on a file.
#[test]
fn a_file_that_opens_behind_it_leaves_it_in_front() {
    let (fake, mut screen) = open(two_hunks());
    screen.press("alt-1").double_click("tree:b.rs");
    screen.click("tab:a.rs (changes)");
    fake.settle(&mut screen);
    sees(&mut screen, &["behind:b.rs", "front:a.rs (changes)", "keyboard:Change 1 of 2, line 2"]);
}

#[test]
fn another_file_takes_the_place_of_the_first() {
    let (fake, mut screen) = open(two_hunks());
    fake.change_repo(&mut screen, |repo| {
        repo.files.push(FileStatus { path: path("b.rs"), staged: None, unstaged: Some(Added) });
        *repo.hunks(&path("b.rs"), Side::Unstaged) = vec![hunk(0, 0, "+b")];
    });
    // The answer for the first file is still on its way, and must not be shown for the second.
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    screen.double_click("change:Changes:b.rs:A");
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    sees(&mut screen, &["front:b.rs (changes)", "keyboard:Change 1 of 1, line 1", "row:new line 1: b"]);
    assert!(!screen.sees("tab:a.rs (changes)"));
}

#[test]
fn it_is_asked_about_only_while_it_is_in_front() {
    let (fake, mut screen) = open(two_hunks());
    let asked = |fake: &Fake| {
        let is_diff = |message: &&ToBackend| {
            matches!(message, ToBackend::Request { body: Request::Git(GitRequest::Diff { .. }), .. })
        };
        fake.state().received.iter().filter(is_diff).count()
    };
    screen.press("alt-insert");
    fake.settle(&mut screen);
    let before = asked(&fake);
    fake.change_repo(&mut screen, |repo| *repo.hunks(&path("a.rs"), Side::Unstaged) = vec![hunk(0, 0, "+newer")]);
    assert_eq!(asked(&fake), before);
    screen.press("ctrl-tab");
    fake.settle(&mut screen);
    sees(&mut screen, &["row:new line 1: newer"]);
}
