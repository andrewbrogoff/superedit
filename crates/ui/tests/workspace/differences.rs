//! The view of differences: what it shows of a file, how it follows changes, and that its buttons do only what was seen.

use crate::branches::{git, git_folder};
use crate::buttons::hears;
use crate::fake::{Fake, Repo, hunk, path};
use crate::picture::{Glyph, Picture};
use crate::real::Story;
use crate::screen::{Screen, empty_folder};
use crate::themes::Window;
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point};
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

/// The old and the new lines that Git was asked to move.
fn moves(fake: &Fake) -> Vec<(Side, Vec<u32>, Vec<u32>)> {
    fake.take_messages();
    let state = fake.state();
    let of_move = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::Git(GitRequest::ApplyLines { side, old, new, .. }), .. } => {
            Some((*side, old.iter().copied().collect(), new.iter().copied().collect()))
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
    assert_eq!(moves(&fake), [(Side::Unstaged, vec![1], vec![1, 2])]);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 43", "row:old line 42: y"]);
    assert!(!screen.sees("row:new line 2: TWO"));

    screen.press("alt-0 up up enter");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs (staged)", "keyboard:Change 1 of 1, line 2"]);
    screen.click("button:Unstage");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake)[1], (Side::Staged, vec![1], vec![1, 2]));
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
    screen.press("alt-> alt-> alt->"); // Its rows are not always as high as usual.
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
    open_picture_of("a.rs", text, hunks)
}

fn open_picture_of(name: &str, text: &str, hunks: Vec<Hunk>) -> Window {
    let mut window = Window::open(Choice::default());
    window.fake.write(name, Some(text));
    let mut repo = Repo::default();
    *repo.hunks(&path(name), Side::Unstaged) = hunks;
    repo.files = vec![FileStatus { path: path(name), ..status(Some(Modified)) }];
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
    let wheel = |window: &mut Window, x| {
        let delta = ScrollDelta::Pixels(point(px(x), px(0.0)));
        window.send(ScrollEvent { position: place, delta, ..Default::default() });
        text(window)
    };
    assert_eq!(wheel(&mut window, -78.0), "5 6 7 8 ", "ten letters");
    wheel(&mut window, 78.0);
    let end = wheel(&mut window, -50_000.0);
    assert!(end.ends_with("98 399 "), "it stops at the end of the longest line, not at {end}");
    assert_eq!(wheel(&mut window, -50.0), end);
    assert_eq!(wheel(&mut window, 50_000.0), start);

    // The largest letters are 19.2 pixels wide, and the text still goes as far as the fingers.
    (0..19).for_each(|_| window.press("alt->"));
    wheel(&mut window, -192.0);
    assert_eq!(text(&mut window), "5 6 7 8 ");
    window.press("alt-?");

    // Another content has only short lines. They are not out of view.
    wheel(&mut window, -50_000.0);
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

/// Far above the changed lines, a tag says that they are code. They look as in a file of that language, and a paragraph has one colour.
#[test]
fn a_script_of_a_page_has_its_colours_in_a_comparison_too() {
    let change = hunk(4, 4, "-let one = 1;\n+let two = 2;");
    let colours = |name: &str, text: &str| {
        let lines = painted(&mut open_picture_of(name, text, vec![change.clone()]));
        lines.iter().map(|(_, code)| code.iter().map(|glyph| glyph.colour).collect()).collect::<Vec<Vec<_>>>()
    };
    let page = |tag: &str| colours("a.html", &format!("<{tag}>\n\n\n\nlet two = 2;\n</{tag}>\n"));
    assert_eq!(page("script"), colours("a.js", "//\n\n\n\nlet two = 2;\n//\n"));
    assert_eq!(page("p"), colours("a.txt", "-\n\n\n\nlet two = 2;\n-\n"));
    assert_ne!(page("script"), page("p"));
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
    for (text, reason) in [(crate::fake::NOT_TEXT, "only text can be opened"), ("large file\nmore", too_large)] {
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
    let text = "This is more than 100000 lines, too much to show. The buttons above still work.";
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

/// Presses the key that copies, and returns what is on the clipboard then. Before, something else is there.
fn copied(screen: &mut Screen) -> String {
    screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string("nothing".into()));
    screen.press("ctrl-c");
    screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap()
}

#[test]
fn shift_and_the_arrows_mark_whole_lines_of_one_version() {
    let (fake, mut screen) = open(two_hunks());
    // From an unchanged line to a new one. The old line between them is not a part of that version.
    screen.press("down shift-down shift-down");
    assert_eq!(copied(&mut screen), "one\nTWO\n");
    // Back to the old line, which is meant now.
    screen.press("shift-up");
    assert_eq!(copied(&mut screen), "one\ntwo\n");
    // Marks that begin in an old line stay with the old version, through the next change.
    screen.press("up down shift-down shift-down shift-down");
    assert_eq!(copied(&mut screen), "two\nthree\n");
    screen.press("shift-down shift-down shift-down");
    assert_eq!(copied(&mut screen), "two\nthree\nx\ny\n");
    // Upwards, the line where they began is still a whole one.
    screen.press("pageup down down down down down shift-up shift-up");
    assert_eq!(copied(&mut screen), "TWO\nmore\nthree\n");
    // A key that goes elsewhere without Shift leaves nothing marked.
    screen.press("down");
    assert_eq!(copied(&mut screen), "more\n");
    screen.press("shift-up f7");
    assert_eq!(copied(&mut screen), "nothing", "a title is no line");

    screen.press("pageup down shift-down space");
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 43"]);
    assert_eq!(copied(&mut screen), "nothing", "the marks went with the content, and a title is no line");
}

/// Two lines that took the place of two, then three in the place of one, then a new one.
fn to_mark() -> Vec<Hunk> {
    vec![
        hunk(0, 0, " same\n-a\n-b\n+A\n+B\n same"),
        hunk(10, 10, " same\n-c\n+C\n+\n+E\n same"),
        hunk(20, 22, " same\n+new\n same"),
    ]
}

/// Presses the keys that mark the rows from one to another. The title of the first change is row 0.
fn mark_rows(screen: &mut Screen, from: usize, to: usize) {
    screen.press("pageup pageup");
    for _ in 0..from {
        screen.press("down");
    }
    // One step more and back, so that a single row can be marked too.
    let (there, back) = if to < from { ("shift-up", "shift-down") } else { ("shift-down", "shift-up") };
    for _ in 0..=from.abs_diff(to) {
        screen.press(there);
    }
    screen.press(back);
}

#[test]
fn marked_lines_are_staged_with_what_belongs_to_them() {
    for (from, to, button, old, new) in [
        // A line and its counterpart.
        (3, 3, "Stage 2 lines", vec![2], vec![2]),
        (5, 6, "Stage 2 lines", vec![2], vec![2]),
        (4, 3, "Stage 4 lines", vec![1, 2], vec![1, 2]),
        // Nobody knows which of the three took the place of the old one.
        (12, 12, "Stage 1 line", vec![], vec![13]),
        (12, 11, "Stage 2 lines", vec![], vec![12, 13]),
        (9, 9, "Stage 1 line", vec![11], vec![]),
        (9, 10, "Stage 2 lines", vec![11], vec![11]),
        // But nobody wants to keep what all three have replaced.
        (10, 12, "Stage 4 lines", vec![11], vec![11, 12, 13]),
        // There is nothing to replace.
        (16, 17, "Stage 1 line", vec![], vec![23]),
        // Of two changes, and of all.
        (16, 12, "Stage 2 lines", vec![], vec![13, 23]),
        (0, 17, "Stage 9 lines", vec![1, 2, 11], vec![1, 2, 11, 12, 13, 23]),
        // Nothing that could be staged is marked, so it is the chosen change.
        (6, 8, "Stage", vec![11], vec![11, 12, 13]),
    ] {
        let (fake, mut screen) = open(to_mark());
        mark_rows(&mut screen, from, to);
        let mut names = hears(&mut screen, "Button");
        names.retain(|aria| {
            aria["label"].as_str().is_some_and(|name| name.ends_with(" line") || name.ends_with(" lines"))
        });
        // One is above everything and the others with their changes, and a screen reader hears what is on them.
        assert!(
            names.iter().all(|aria| aria["label"] == button) && names.is_empty() == (button == "Stage"),
            "{names:?}"
        );
        screen.press("space");
        fake.settle(&mut screen);
        assert_eq!(moves(&fake), [(Side::Unstaged, old, new)], "{from} to {to}");
    }
}

/// The backend does not cut a very large diff into changes.
#[test]
fn all_lines_of_two_edits_in_one_hunk_are_staged() {
    let (fake, mut screen) = open(vec![hunk(0, 0, "-a\n+A\n same\n-b\n+B\n+C")]);
    screen.press("ctrl-a");
    assert!(screen.sees("button:Stage 5 lines"));
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake), [(Side::Unstaged, vec![0, 2], vec![0, 2, 3])]);
}

#[test]
fn marked_lines_go_back_with_the_same_key() {
    let (fake, mut screen) = open(to_mark());
    screen.click("button:Stage file");
    fake.settle(&mut screen);
    screen.press("alt-0 up enter");
    fake.settle(&mut screen);
    fake.change_repo(&mut screen, |repo| *repo.hunks(&path("a.rs"), Side::Staged) = to_mark());
    mark_rows(&mut screen, 12, 12);
    // Past the buttons for the previous and the next change, to the one above everything. It goes away with the marks.
    screen.press("tab tab tab").press_button();
    fake.settle(&mut screen);
    assert_eq!(moves(&fake), [(Side::Staged, vec![], vec![13])]);
    assert!(!screen.sees("button:Unstage 1 line"));
    screen.check_keyboard();
}

/// The marks say which lines were seen, and an agent has written others since.
#[test]
fn marked_lines_that_have_changed_are_not_staged() {
    let (fake, mut screen) = open(to_mark());
    mark_rows(&mut screen, 12, 12);
    let new = vec![hunk(10, 10, " same\n-c\n+C\n+\n+agent\n same")];
    *fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged) = new.clone();
    screen.press("space");
    fake.settle(&mut screen);
    assert!(screen.sees("notice:Nothing of a.rs was staged: it has changed in the meantime. Look at it again first"));
    assert_eq!(*fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged), new);
    assert!(!screen.sees("button:Stage 1 line") && screen.sees("row:new line 14: agent"));

    // If nothing has changed, a failure leaves the marks for another try.
    mark_rows(&mut screen, 5, 5);
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("index.lock exists".into()));
    screen.press("space");
    fake.take_messages();
    fake.do_git_work();
    fake.state().repo.as_mut().unwrap().failure = None;
    fake.settle(&mut screen);
    sees(&mut screen, &["notice:Nothing of a.rs was staged: index.lock exists", "button:Stage 1 line"]);
}

#[test]
fn the_mouse_marks_lines_to_stage_and_their_buttons_leave_the_marks_alone() {
    let hunks = || {
        vec![
            hunk(0, 0, " zero;\n-first;\n+second;\n+third;\n+fourth;\n five;"),
            hunk(10, 12, " six;\n-seven;\n+eight;\n nine;"),
        ]
    };
    let none = Modifiers::none();
    let mut window = open_picture("", hunks());
    let words = ["first", "second", "third", "fourth", "five", "eight"];
    let [first, second, third, fourth, five, eight] = words.map(|word| ends_of(&mut window, word));
    let staged = |from, to, click: &dyn Fn(&mut Window)| {
        let mut window = open_picture("", hunks());
        drag(&mut window, &[from, to], none);
        window.picture();
        click(&mut window);
        window.settle();
        moves(&window.fake).pop().map(|(_, old, new)| (old, new))
    };
    let space = |window: &mut Window| window.press("space");
    let change = (vec![1], vec![1, 2, 3]);
    let other = (vec![11], vec![13]);
    // A part of a line is enough, and the start of the next one is none of it.
    assert_eq!(staged(second[1], fourth[0], &space), Some((vec![], vec![1, 2])));
    assert_eq!(staged(third[0], third[1], &space), Some((vec![], vec![2])));
    assert_eq!(staged(third[1], five[1], &space), Some((vec![], vec![2, 3])), "the line ending is marked");
    assert_eq!(staged(third[0], third[0], &space), Some(change.clone()), "a click marks nothing");
    assert_eq!(staged(first[0], second[1], &space), Some((vec![1], vec![1])));
    // The button above everything, which comes first, and the one of the change.
    for index in [0, 1] {
        let click = |window: &mut Window| {
            let place = places_of(window, "Stage 2 lines")[index];
            drag(window, &[place], none);
        };
        assert_eq!(staged(second[0], third[1], &click), Some((vec![], vec![1, 2])), "{index}");
    }
    // The button of a change without a marked line is about that change, as ever.
    let of_other = |window: &mut Window| {
        assert_eq!(places_of(window, "Stage 1 line").len(), 2);
        let title = places_of(window, "Change 2")[0].y;
        let places = places_of(window, "Stage");
        let button = places.iter().find(|place| (place.y - title).abs() < gpui::px(11.0)).unwrap();
        drag(window, &[*button], none);
    };
    assert_eq!(staged(third[0], third[1], &of_other), Some(other.clone()));
    assert_eq!(staged(third[0], eight[1], &space), Some((vec![11], vec![2, 3, 13])));
    // A press on a title or beside the lines takes the marks away.
    for (word, index, seen) in [("Change 2", 0, other), ("a.rs", 1, change)] {
        let click = |window: &mut Window| {
            let place = places_of(window, word)[index]; // The first "a.rs" is the one of the tab.
            drag(window, &[place], none);
            assert!(places_of(window, "Stage 1 line").is_empty(), "{word}");
            window.press("space");
        };
        assert_eq!(staged(third[0], third[1], &click), Some(seen), "{word}");
    }
}

/// Where a text begins that is painted in one row, each time.
fn places_of(window: &mut Window, text: &str) -> Vec<Point<Pixels>> {
    let (glyphs, text) = (in_rows(window), text.replace(' ', ""));
    let glyphs: Vec<_> = glyphs.into_iter().filter(|glyph| glyph.character != ' ').collect();
    let is_here = |glyphs: &&[Glyph]| glyphs.iter().map(|glyph| glyph.character).eq(text.chars());
    glyphs.windows(text.chars().count()).filter(is_here).map(|glyphs| glyphs[0].place).collect()
}

/// A line goes along that is not marked, because the marks are those for a copy.
#[test]
fn a_bar_shows_each_line_that_the_button_would_take() {
    let mut window = open_picture("", to_mark());
    let bars = |window: &mut Window| {
        let first = ends_of(window, "Change 1")[0].y;
        let places = window.picture().places;
        let bars = places.iter().filter(|(place, _)| place.size.width == gpui::px(3.0) && place.origin.y > first);
        bars.map(|(place, _)| ((place.origin.y - first) / gpui::px(22.0)).ceil() as usize).collect::<Vec<_>>()
    };
    assert!(bars(&mut window).is_empty());
    window.press("down down down shift-down shift-up");
    assert_eq!(bars(&mut window), [3, 5]);
    window.press("down");
    assert!(bars(&mut window).is_empty());
}

/// The whole way with the real Git and without the mouse.
#[test]
fn single_lines_are_staged_by_keyboard_alone() {
    let folder = git_folder("lines-project");
    std::fs::write(folder.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    git(&folder, &["add", "--all"]);
    git(&folder, &["commit", "--quiet", "--message=old"]);
    std::fs::write(folder.join("a.txt"), "ONE\nTWO\nthree\nfour\nfive\n").unwrap();
    let staged = || String::from_utf8(git(&folder, &["show", ":a.txt"])).unwrap();
    let mut story = Story::open(folder.clone(), empty_folder("state"), "Trust");
    story.screen.press("alt-0");
    story.sees("change:Changes:a.txt:M").screen.press("down down down enter");
    story.sees("row:new line 1: ONE").screen.press("down shift-down shift-up space");
    story.until("one line is staged", |_| staged() == "ONE\ntwo\nthree\n");
    story.sees("keyboard:Change 1 of 2, line 2").screen.press("f7 down down shift-up shift-down");
    story.sees("button:Stage 1 line").screen.press("space");
    story.until("another one is staged", |_| staged() == "ONE\ntwo\nthree\nfive\n");
    // And one of them goes back.
    story.screen.press("alt-0 up up enter");
    story.sees("row:old line 1: one").screen.press("pageup down shift-down shift-up");
    story.sees("button:Unstage 2 lines").screen.press("space");
    story.until("the first one is as it was", |_| staged() == "one\ntwo\nthree\nfive\n");
    assert_eq!(story.read("a.txt"), "ONE\nTWO\nthree\nfour\nfive\n");
    story.end();
}

/// On a large change, nobody wants to hold Shift and an arrow for long.
#[test]
fn one_key_marks_all_that_is_shown_of_the_version_of_the_chosen_row() {
    let (_, mut screen) = open(two_hunks());
    screen.press("ctrl-a");
    assert_eq!(copied(&mut screen), "one\nTWO\nmore\nthree\nx\nz\n");
    screen.press("down down ctrl-a");
    sees(&mut screen, &["keyboard:old line 2: two"]);
    assert_eq!(copied(&mut screen), "one\ntwo\nthree\nx\ny\nz\n");
    screen.press("down ctrl-a");
    assert_eq!(copied(&mut screen), "one\nTWO\nmore\nthree\nx\nz\n");
    // Without rows, there is nothing to mark or to copy.
    let (_, mut screen) = open(vec![]);
    screen.press("ctrl-a shift-down");
    assert_eq!(copied(&mut screen), "nothing");
}

/// As a line that is copied from a text without a selection.
#[test]
fn without_marks_the_chosen_line_is_copied_and_pasted_as_a_line_of_its_own() {
    let hunks = vec![hunk(0, 0, " one\n-two\n\\\n+TWO\n+more")];
    let (fake, mut screen) = open_with("one\nTWO\nmore", status(Some(Modified)), hunks);
    screen.press("down down down");
    sees(&mut screen, &["keyboard:The file ends here, without a line ending"]);
    assert_eq!(copied(&mut screen), "nothing");
    // The note belongs to the old line above it. So marks that reach it stay with the old version, and go on to the new one below.
    screen.press("ctrl-a");
    assert_eq!(copied(&mut screen), "one\ntwo");
    screen.press("up up shift-down");
    assert_eq!(copied(&mut screen), "one\ntwo");
    screen.press("shift-down");
    assert_eq!(copied(&mut screen), "one\ntwo");
    screen.press("shift-down");
    assert_eq!(copied(&mut screen), "one\nTWO\n");
    screen.press("up");
    // The old version has no line ending there, so marks do not have it either.
    screen.press("up shift-up");
    assert_eq!(copied(&mut screen), "one\ntwo");
    screen.press("shift-down");
    assert_eq!(copied(&mut screen), "two");
    screen.press("up down");
    assert_eq!(copied(&mut screen), "two\n");
    screen.press("enter");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs", "caret:2:1"]);
    screen.press("right ctrl-v");
    assert_eq!(screen.text(), "one\ntwo\nTWO\nmore");
    assert_eq!(screen.caret(), "one\ntwo\nT".len());
}

/// The view does not show the line endings of Windows, or it shows a sign for them, and it shows only the start of a long line.
#[test]
fn a_copy_has_each_line_as_it_is_in_its_file() {
    let long = "é".repeat(20_000);
    let lines = format!("-same\r\n-a\rb\r\n+same\n+{long}\n windows\r");
    let (_, mut screen) = open(vec![hunk(0, 0, &lines)]);
    sees(&mut screen, &["row:old line 1: same␍", "row:old line 2: a b", "row:line 3: windows"]);
    for line in ["same\r\n", "a\rb\r\n", "same\n", &format!("{long}\n"), "windows\r\n"] {
        screen.press("down");
        assert_eq!(copied(&mut screen), line);
    }
    screen.press("shift-up shift-up");
    assert_eq!(copied(&mut screen), format!("same\n{long}\nwindows\r\n"));
}

/// Two old lines and one new one, so that no words in them are marked as different.
const CODE: &str = " fn first() {\n-\tlet 😀 = old;\n-\taway();\n+\tlet 😀 = new;\n } // last line";

/// What is painted, from left to right in each row. An emoji is painted after all letters.
fn in_rows(window: &mut Window) -> Vec<Glyph> {
    let mut glyphs = window.picture().glyphs;
    glyphs.sort_by(|one, other| (one.place.y, one.place.x).partial_cmp(&(other.place.y, other.place.x)).unwrap());
    glyphs
}

/// Where a word is painted, and where the letter behind it is.
#[track_caller]
fn ends_of(window: &mut Window, word: &str) -> [Point<Pixels>; 2] {
    let glyphs = in_rows(window);
    let count = word.chars().count();
    let is_here = |glyphs: &&[Glyph]| glyphs[..count].iter().map(|glyph| glyph.character).eq(word.chars());
    let found = glyphs.windows(count + 1).find(is_here).unwrap_or_else(|| panic!("{word} is not painted"));
    [found[0].place, found[count].place]
}

/// Presses the mouse button at the first place, moves over the others, and lets go at the last one.
fn drag(window: &mut Window, places: &[Point<Pixels>], modifiers: Modifiers) {
    let (button, click_count) = (MouseButton::Left, 1);
    window.picture(); // The mouse meets what was drawn last.
    window.send(MouseDownEvent { position: places[0], button, modifiers, click_count, first_mouse: false });
    for &position in &places[1..] {
        window.picture();
        window.send(MouseMoveEvent { position, pressed_button: Some(button), modifiers });
    }
    window.send(MouseUpEvent { position: places[places.len() - 1], button, modifiers, click_count });
}

/// The letters that have another colour behind them than any letter of `plain` has, row by row. Without what cannot be seen.
fn marked(window: &mut Window, plain: &Picture) -> Vec<String> {
    let glyphs = in_rows(window);
    let is_marked = |glyph: &&Glyph| plain.glyphs.iter().all(|usual| usual.behind != glyph.behind);
    let rows = glyphs.chunk_by(|one, other| one.place.y == other.place.y);
    let rows = rows.map(|row| row.iter().filter(is_marked).map(|glyph| glyph.character).collect::<String>());
    rows.map(|row| row.replace(' ', "")).filter(|row| !row.is_empty()).collect()
}

/// What a copy holds, in the same way.
fn lines_of(copied: Option<String>) -> Vec<String> {
    let copied = copied.unwrap_or_default().replace([' ', '\t', '\r'], "");
    copied.split('\n').filter(|line| !line.is_empty()).map(String::from).collect()
}

#[test]
fn the_mouse_marks_from_letter_to_letter_and_exactly_that_is_copied() {
    let mut window = open_picture("", vec![hunk(0, 0, CODE)]);
    let plain = window.picture();
    let none = Modifiers::none();
    let [first, old, away, new, last] = ["first", "old", "away", "new", "last"].map(|word| ends_of(&mut window, word));
    let emoji = ends_of(&mut window, "😀");
    // A tab and an emoji are as wide as they are drawn.
    drag(&mut window, &[emoji[0], old[1]], none);
    assert_eq!(window.copy().as_deref(), Some("😀 = old"));
    assert_eq!(marked(&mut window, &plain), ["😀=old"]);
    // Backwards, and over the end of a line.
    drag(&mut window, &[away[1], old[0]], none);
    assert_eq!(window.copy().as_deref(), Some("old;\n\taway"));
    // From unchanged to unchanged, these are the new lines.
    drag(&mut window, &[first[0], away[0], last[0]], none);
    assert_eq!(window.copy().as_deref(), Some("first() {\n\tlet 😀 = new;\n} // "));
    // To an old line, or from one, they are the old ones.
    drag(&mut window, &[first[1], away[1]], none);
    assert_eq!(window.copy().as_deref(), Some("() {\n\tlet 😀 = old;\n\taway"));
    drag(&mut window, &[old[0], new[0], last[1]], none);
    assert_eq!(window.copy().as_deref(), Some("old;\n\taway();\n} // last"));

    // Whatever is marked is what a copy holds.
    let places = [first[0], emoji[0], emoji[1], old[1], away[0], new[0], new[1], last[1]];
    for (from, to) in places.iter().flat_map(|from| places.iter().map(move |to| (*from, *to))) {
        drag(&mut window, &[from, to], none);
        let seen = marked(&mut window, &plain);
        assert_eq!(seen.is_empty(), from == to, "{from:?} {to:?}");
        // A click alone marks nothing. Then the line that it has chosen is copied.
        let copied = window.copy().filter(|_| from != to);
        assert_eq!(lines_of(copied), seen, "{from:?} {to:?}");
    }

    // The mouse finds larger letters too.
    (0..3).for_each(|_| window.press("alt->"));
    assert_ne!(ends_of(&mut window, "away"), away);
    let [away, last] = ["away", "last"].map(|word| ends_of(&mut window, word));
    drag(&mut window, &[away[0], last[1]], none);
    assert_eq!(window.copy().as_deref(), Some("away();\n} // last"));
}

/// The letters move away under a mouse that stays where it is. That is no wish to mark something else.
#[test]
fn the_marks_wait_for_the_mouse_or_the_wheel() {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let (button, none) = (MouseButton::Left, Modifiers::none());
    let marked = |then: &dyn Fn(&mut Window, Point<Pixels>) -> Point<Pixels>| {
        let mut window = open_picture("", vec![hunk(0, 0, &["+away = 1234567890"; 100].join("\n"))]);
        let [start, end] = ends_of(&mut window, "away");
        window.send(MouseDownEvent { position: start, button, modifiers: none, click_count: 1, first_mouse: false });
        window.send(MouseMoveEvent { position: end, pressed_button: Some(button), modifiers: none });
        let (delta, modifiers) = (ScrollDelta::Lines(point(0.0, 15.0)), Modifiers::control());
        window.send(ScrollEvent { position: end, delta, modifiers, ..Default::default() });
        window.picture();
        let position = then(&mut window, end);
        window.picture();
        window.send(MouseUpEvent { position, button, modifiers: none, click_count: 1 });
        window.copy().unwrap()
    };
    assert_eq!(marked(&|_, end| end), "away");
    let third_letter = |window: &mut Window, _| ends_of(window, "away")[1] - point(px(10.8), px(0.0));
    assert_eq!(marked(&third_letter), "awa", "the mouse moves again");
    let scrolled = marked(&|window, position| {
        let delta = ScrollDelta::Pixels(point(px(0.0), px(-300.0)));
        window.send(ScrollEvent { position, delta, ..Default::default() });
        position
    });
    assert!(scrolled.lines().count() > 5, "the lines went by under the mouse");
    let beyond_the_edge = marked(&|window, _| {
        let position = point(px(300.0), px(700.0));
        window.send(MouseMoveEvent { position, pressed_button: Some(button), modifiers: none });
        window.press("alt->");
        window.settle();
        position
    });
    assert!(beyond_the_edge.lines().count() > 40, "it scrolls on, and fewer lines than that are in view");
}

#[test]
fn shift_and_a_click_mark_up_to_there() {
    let mut window = open_picture("", vec![hunk(0, 0, CODE)]);
    let [first, away, last] = ["first", "away", "last"].map(|word| ends_of(&mut window, word));
    drag(&mut window, &[first[0]], Modifiers::none());
    drag(&mut window, &[last[0]], Modifiers::shift());
    assert_eq!(window.copy().as_deref(), Some("first() {\n\tlet 😀 = new;\n} // "));
    drag(&mut window, &[away[1]], Modifiers::shift());
    assert_eq!(window.copy().as_deref(), Some("first() {\n\tlet 😀 = old;\n\taway"));
    // Without marks, they begin at the start of the chosen row. The arrows go on from the click.
    window.press("up");
    drag(&mut window, &[away[1]], Modifiers::shift());
    assert_eq!(window.copy().as_deref(), Some("\tlet 😀 = old;\n\taway"));
    window.press("shift-up shift-up shift-up");
    assert_eq!(window.copy().as_deref(), Some("fn first() {\n\tlet 😀 = old;\n"));
}

/// The lines are wider than the view, and the note at the end of a long one stands for the rest of it.
#[test]
fn the_mouse_marks_the_letter_that_is_drawn_there_in_a_long_line() {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let long: String =
        "x".chars().chain((0..4_000).flat_map(|number| format!("{number} ").chars().collect::<Vec<_>>())).collect();
    let mut window = open_picture("", vec![hunk(0, 0, &format!("+{long}\n qq\rjj; zzz\r"))]);
    let place = painted(&mut window)[0].1[0].place;
    // A CR in a line is shown as a space, and one at the end not at all.
    let [inside, last] = ["jj", "zzz"].map(|word| ends_of(&mut window, word));
    drag(&mut window, &[inside[0], inside[1]], Modifiers::none());
    assert_eq!(window.copy().as_deref(), Some("jj"));
    drag(&mut window, &[last[0], point(px(1_190.0), last[0].y)], Modifiers::none());
    assert_eq!(window.copy().as_deref(), Some("zzz"));
    window.press("right");
    let [four, six] = ["4", "6"].map(|word| ends_of(&mut window, word)[0]);
    drag(&mut window, &[four, six], Modifiers::none());
    assert_eq!(window.copy().as_deref(), Some("4 5 "));
    // A press on the sign or on the numbers means the first letter that can be seen, not one that is hidden behind them.
    let sign = painted(&mut window)[0].0.place;
    drag(&mut window, &[sign, six], Modifiers::none());
    assert_eq!(window.copy().as_deref(), Some(" 4 5 "));

    let delta = ScrollDelta::Pixels(point(px(-500_000.0), px(0.0)));
    window.send(ScrollEvent { position: place, delta, ..Default::default() });
    window.press("left left left left left left");
    let [note, end] = ends_of(&mut window, "…");
    let before = point(note.x - (end.x - note.x) * 4.0, note.y);
    drag(&mut window, &[before, end], Modifiers::none());
    assert_eq!(window.copy().as_deref(), Some(&long[10_000 - 3..]));
    // The line goes on with a space, as the note begins with one. That space is not the note's.
    assert_eq!(&long[10_000..10_001], " ");
    drag(&mut window, &[before, note], Modifiers::none());
    assert_eq!(window.copy().as_deref(), Some(&long[10_000 - 3..]));
    drag(&mut window, &[end, point(end.x * 2.0 - note.x, end.y)], Modifiers::none());
    assert_eq!(window.copy(), None, "the note is not in the file");
}

/// An agent changes the file while the mouse button is down. Then other text can be where the marks were.
#[test]
fn marks_go_away_when_the_content_is_replaced_during_a_drag() {
    let mut window = open_picture("", vec![hunk(0, 0, CODE)]);
    let plain = window.picture();
    let [first, away, last] = ["first", "away", "last"].map(|word| ends_of(&mut window, word));
    let (button, modifiers) = (Some(MouseButton::Left), Modifiers::none());
    window.send(MouseDownEvent {
        position: first[0],
        button: MouseButton::Left,
        modifiers,
        click_count: 1,
        first_mouse: false,
    });
    window.send(MouseMoveEvent { position: away[0], pressed_button: button, modifiers });
    assert_eq!(marked(&mut window, &plain).len(), 2);
    window.fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged)[0] =
        hunk(0, 0, &CODE.replace("old", "agent"));
    window.fake.send(Event::GitChanged);
    window.settle();
    assert!(marked(&mut window, &plain).is_empty());
    window.send(MouseMoveEvent { position: last[1], pressed_button: button, modifiers });
    assert!(marked(&mut window, &plain).is_empty());
    assert_eq!(window.copy().as_deref(), Some("\taway();\n"), "only the chosen line, where the mouse was last");
}

/// Beyond the edge there is no row under the mouse, and a mouse that is held still there sends nothing.
#[test]
fn a_drag_past_the_edge_reaches_the_last_line_in_view_and_scrolls_on() {
    use gpui::{point, px};
    let lines: Vec<String> = (0..200).map(|number| format!("+line{number};")).collect();
    let mut window = open_picture("", vec![hunk(0, 0, &lines.join("\n"))]);
    let plain = window.picture();
    let in_view = painted(&mut window).len();
    let start = ends_of(&mut window, "line0")[0];
    let (button, modifiers) = (MouseButton::Left, Modifiers::none());
    let move_to = |window: &mut Window, y: f32| {
        window.send(MouseMoveEvent { position: point(px(1_190.0), px(y)), pressed_button: Some(button), modifiers });
        window.copy().unwrap()
    };
    window.send(MouseDownEvent { position: start, button, modifiers, click_count: 1, first_mouse: false });
    // At once to below the window, over no row at all.
    let copied = move_to(&mut window, 2_000.0);
    assert_eq!(marked(&mut window, &plain).len(), in_view);
    // Of one more line, only the upper edge may be in view.
    let reached = copied.lines().count();
    assert!((in_view..=in_view + 1).contains(&reached), "{reached} of {in_view}");
    window.settle();
    window.settle();
    assert_eq!(window.copy().unwrap(), lines.join("\n").replace('+', ""));
    // And above it.
    let copied = move_to(&mut window, -2_000.0);
    // At the end, no title of a change takes the room of a line.
    let reached = 200 - copied.lines().count();
    assert!((in_view..=in_view + 1).contains(&reached), "{reached} of {in_view}");
    window.settle();
    window.settle();
    assert_eq!(window.copy().as_deref(), Some("line0;"));

    // Sideways, each step is as many columns as the mouse is beyond the edge. There is one every 30 ms.
    let long: String = (0..400).map(|number| format!("{number} ")).collect();
    let mut window = open_picture("", vec![hunk(0, 0, &format!("+{long}"))]);
    let [zero, one] = ends_of(&mut window, "0 ");
    let column = (one.x - zero.x) / 2.0;
    let scrolled = |window: &mut Window| {
        let text: String = painted(window)[0].1.iter().map(|glyph| glyph.character).take(8).collect();
        long.find(&text).unwrap()
    };
    window.send(MouseDownEvent { position: one, button, modifiers, click_count: 1, first_mouse: false });
    let position = point(px(1_200.0) + column * 2.0, one.y);
    window.send(MouseMoveEvent { position, pressed_button: Some(button), modifiers });
    assert_eq!(scrolled(&mut window), 0);
    window.settle();
    let columns = scrolled(&mut window);
    assert!((2..=21).contains(&columns), "{columns} columns in 300 ms");
    assert!(window.copy().unwrap().len() > columns, "the marks reach to what has come into view");
    // And back, left of the window.
    let position = point(px(-70.0), one.y);
    window.send(MouseMoveEvent { position, pressed_button: Some(button), modifiers });
    window.settle();
    assert_eq!(scrolled(&mut window), 0);
    assert_eq!(window.copy().as_deref(), Some("0 "), "from the first letter to where the button went down");
}

/// The nearest line is right while a drag goes on, but a press beside the lines is not a press on one of them.
#[test]
fn a_press_beside_the_lines_marks_and_chooses_nothing() {
    use gpui::{point, px};
    let (fake, mut screen) = open(two_hunks());
    let below = screen.place("row:line 43: z").unwrap() + point(px(0.0), px(66.0));
    screen.cx.simulate_click(below, Modifiers::none());
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake), [(Side::Unstaged, vec![1], vec![1, 2])], "the first change is still the chosen one");

    let (_, mut screen) = open(two_hunks());
    screen.click("row:Change 2 of 2, line 43").press("shift-down");
    sees(&mut screen, &["keyboard:line 42: x"]);
    assert_eq!(copied(&mut screen), "x\n", "nothing of the change above the title");

    // The button of a change is about that change, and leaves the choice alone, also after Git has answered.
    let three = [two_hunks(), vec![hunk(80, 81, " p\n-q\n r")]].concat();
    let (fake, mut screen) = open(three);
    let title = screen.place("row:Change 3 of 3, line 83").unwrap();
    let button = screen.place("button:Stage").unwrap();
    screen.cx.simulate_click(point(button.x, title.y), Modifiers::none());
    sees(&mut screen, &["keyboard:Change 1 of 3, line 2"]);
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:Change 1 of 2, line 2"]);
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake), [(Side::Unstaged, vec![81], vec![]), (Side::Unstaged, vec![1], vec![1, 2])]);
}

/// They are left of the code, but not beyond an edge of the view.
#[test]
fn holding_the_button_on_the_numbers_or_on_a_title_scrolls_and_marks_nothing() {
    let long: String = (0..400).map(|number| format!("{number} ")).collect();
    let mut window = open_picture("", vec![hunk(0, 0, &format!("+{long}"))]);
    window.press("right");
    let (button, modifiers) = (MouseButton::Left, Modifiers::none());
    let shown =
        |window: &mut Window| -> String { painted(window)[0].1.iter().map(|glyph| glyph.character).take(8).collect() };
    let places = [painted(&mut window)[0].0.place, ends_of(&mut window, "Change 1 of 1")[0]];
    for (position, copied) in places.into_iter().zip([Some(format!("{long}\n")), None]) {
        window.send(MouseDownEvent { position, button, modifiers, click_count: 1, first_mouse: false });
        window.settle();
        window.send(MouseUpEvent { position, button, modifiers, click_count: 1 });
        assert_eq!(shown(&mut window), "4 5 6 7 ");
        assert_eq!(window.copy(), copied, "only the chosen row, if it is a line");
    }
}

/// The window hears the mouse only for a view that it draws, so the button can be let go without the view knowing. And whatever
/// else marks or takes the lines away must not be undone by the mouse.
#[test]
fn a_drag_ends_when_the_keyboard_moves_or_marks_when_the_content_goes_and_when_another_tab_comes() {
    use gpui::{point, px};
    let (button, modifiers) = (MouseButton::Left, Modifiers::none());
    let press = |window: &mut Window, position| {
        window.send(MouseDownEvent { position, button, modifiers, click_count: 1, first_mouse: false });
    };
    let mut window = open_picture("", vec![hunk(0, 0, CODE)]);
    let [first, away] = ["first", "away"].map(|word| ends_of(&mut window, word)[0]);
    press(&mut window, first);
    window.send(MouseMoveEvent { position: away, pressed_button: Some(button), modifiers });
    window.press("ctrl-a");
    window.send(MouseUpEvent { position: away, button, modifiers, click_count: 1 });
    assert_eq!(window.copy().as_deref(), Some("fn first() {\n\tlet 😀 = old;\n\taway();\n} // last line\n"));
    press(&mut window, first);
    window.send(MouseMoveEvent { position: away, pressed_button: Some(button), modifiers });
    window.press("shift-down");
    window.send(MouseUpEvent { position: away, button, modifiers, click_count: 1 });
    assert_eq!(window.copy().as_deref(), Some("fn first() {\n\tlet 😀 = new;\n"));

    // Below the window, the view scrolls for as long as the drag goes on.
    let below = point(px(1_190.0), px(2_000.0));
    let lines: Vec<String> = (0..200).map(|number| format!("+line{number};")).collect();
    let hunks = vec![hunk(0, 0, &lines.join("\n"))];
    let mut window = open_picture("", hunks.clone());
    let start = ends_of(&mut window, "line0")[0];
    let in_view = painted(&mut window).len();
    let top = |window: &mut Window| painted(window)[0].1.iter().map(|glyph| glyph.character).collect::<String>();
    press(&mut window, start);
    window.send(MouseMoveEvent { position: below, pressed_button: Some(button), modifiers });
    window.press("pageup");
    window.settle();
    assert_eq!(top(&mut window), "line0;", "the key has the last word");
    press(&mut window, start);
    window.send(MouseMoveEvent { position: below, pressed_button: Some(button), modifiers });
    for hunks in [vec![], hunks.clone()] {
        *window.fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged) = hunks;
        window.fake.send(Event::GitChanged);
        window.settle();
    }
    assert_eq!(top(&mut window), "line0;", "the lines that came back are not scrolled");

    // The keyboard is in the list of changes, so the view hears nothing of the key that brings the other tab.
    let mut window = open_picture("", hunks);
    window.press("enter");
    window.settle();
    window.press("ctrl-tab alt-0");
    press(&mut window, start);
    window.send(MouseMoveEvent { position: below, pressed_button: Some(button), modifiers });
    window.press("ctrl-tab");
    window.send(MouseUpEvent { position: below, button, modifiers, click_count: 1 });
    window.settle();
    window.press("ctrl-tab");
    window.settle();
    let reached = window.copy().unwrap().lines().count();
    assert!((in_view..=in_view + 1).contains(&reached), "{reached} lines are marked, and {in_view} were in view");
}

/// As in a text, where the column behind a line stands for its ending.
#[test]
fn a_marked_line_ending_can_be_seen() {
    let mut window = open_picture("", vec![hunk(0, 0, " one\n \n three")]);
    window.press("down down");
    let plain = window.picture().boxes;
    let news = |window: &mut Window| window.picture().boxes.iter().filter(|colour| !plain.contains(colour)).count();
    assert_eq!(news(&mut window), 0);
    window.press("shift-down shift-up");
    assert_eq!(window.copy().as_deref(), Some("\n"));
    assert_eq!(news(&mut window), 1, "the line is empty, so this is its ending");
}

/// The wheel can bring other text under the mouse, and then no news of the mouse comes before its button is let go.
#[test]
fn letting_go_of_the_button_marks_up_to_there_and_ends_the_drag() {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let mut window = open_picture("", vec![hunk(0, 0, CODE)]);
    let [first, old, away, last] = ["first", "old", "away", "last"].map(|word| ends_of(&mut window, word));
    let (button, modifiers) = (MouseButton::Left, Modifiers::none());
    let press = |window: &mut Window, position| {
        window.send(MouseDownEvent { position, button, modifiers, click_count: 1, first_mouse: false });
    };
    press(&mut window, first[0]);
    window.send(MouseMoveEvent { position: old[0], pressed_button: Some(button), modifiers });
    window.send(MouseUpEvent { position: away[1], button, modifiers, click_count: 1 });
    let copied = "first() {\n\tlet 😀 = old;\n\taway";
    assert_eq!(window.copy().as_deref(), Some(copied));
    // The button of another press, in another panel, is down now.
    window.send(MouseMoveEvent { position: last[1], pressed_button: Some(button), modifiers });
    window.send(MouseUpEvent { position: last[0], button, modifiers, click_count: 1 });
    assert_eq!(window.copy().as_deref(), Some(copied));

    let lines: Vec<String> = (0..60).map(|number| format!(" line{number};")).collect();
    let mut window = open_picture("", vec![hunk(0, 0, &lines.join("\n"))]);
    let position = ends_of(&mut window, "line3")[0];
    press(&mut window, position);
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-44.0)));
    window.send(ScrollEvent { position, delta, ..Default::default() });
    window.picture();
    window.send(MouseUpEvent { position, button, modifiers, click_count: 1 });
    assert_eq!(window.copy().as_deref(), Some("line3;\nline4;\n"));
}

/// The mouse button went down in another panel, or was let go outside of the window. And only the left button marks.
#[test]
fn only_a_press_in_the_view_makes_the_marks_follow_the_mouse() {
    let mut window = open_picture("", vec![hunk(0, 0, CODE)]);
    let plain = window.picture();
    let [first, away, last] = ["first", "away", "last"].map(|word| ends_of(&mut window, word));
    let (button, modifiers) = (MouseButton::Left, Modifiers::none());
    window.send(MouseDownEvent { position: first[0], button, modifiers, click_count: 1, first_mouse: false });
    window.send(MouseMoveEvent { position: away[0], pressed_button: Some(button), modifiers });
    let seen = marked(&mut window, &plain);
    assert_eq!(seen.len(), 2);
    for pressed_button in [None, Some(button)] {
        window.send(MouseMoveEvent { position: last[1], pressed_button, modifiers });
        assert_eq!(marked(&mut window, &plain), seen);
    }
    for modifiers in [modifiers, Modifiers::shift()] {
        let (position, button) = (last[1], MouseButton::Right);
        window.send(MouseDownEvent { position, button, modifiers, click_count: 1, first_mouse: false });
        window.send(MouseUpEvent { position, button, modifiers, click_count: 1 });
        assert_eq!(marked(&mut window, &plain), seen);
    }
    // The keyboard is in the list of changes. A press in the view brings it there.
    window.press("alt-0");
    drag(&mut window, &[first[0], away[0]], modifiers);
    assert_eq!(window.copy().as_deref(), Some("first() {\n\tlet 😀 = old;\n\t"));
}
