//! The view of differences: what it shows of a file, how it follows changes, and that its buttons do only what was seen.

use crate::fake::{Fake, Repo, hunk, path};
use crate::picture::Glyph;
use crate::screen::{Screen, empty_folder};
use crate::themes::Window;
use protocol::ChangeKind::{self, Added, Conflicted, Deleted, Modified, Untracked};
use protocol::{Event, Failure, FileStatus, GitRequest, Hunk, HunkLine, LineKind, Request, Side, ToBackend};
use ui::Choice;

/// What Git says below a last line without a line ending.
fn no_newline(kind: LineKind) -> HunkLine {
    HunkLine { kind, text: r"\ No newline at end of file".into() }
}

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
    let reason = "it has changed in the meantime. You see now what it is like";
    assert!(screen.sees(&format!("notice:Nothing of a.rs was staged: {reason}")));
    sees(&mut screen, &["row:new line 2: something else"]);
    assert_eq!(*fake.state().repo.as_mut().unwrap().hunks(&path("a.rs"), Side::Unstaged), new);
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(moves(&fake).len(), 2, "now it was seen");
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

#[test]
fn the_whole_file_is_staged_with_its_button() {
    let (fake, mut screen) = open(two_hunks());
    screen.click("button:Stage file");
    fake.settle(&mut screen);
    let asked = GitRequest::ApplyFile { path: path("a.rs"), side: Side::Unstaged };
    let is_that = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::Git(request), .. } if *request == asked);
    assert!(fake.state().received.iter().any(is_that));
}

#[test]
fn keys_go_from_change_to_change_and_to_the_file() {
    let text: String = (1..60).map(|number| format!("line {number}\n")).collect();
    let (fake, mut screen) = open_with(&text, status(Some(Modified)), two_hunks());
    screen.press("f7");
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
fn painted(window: &mut Window) -> Vec<(char, Vec<Glyph>)> {
    let glyphs = window.picture().glyphs;
    let lines = glyphs.chunk_by(|one, other| one.place.y == other.place.y);
    let code = lines.filter_map(|line| {
        let sign = line.iter().position(|glyph| "+-".contains(glyph.character) && glyph.behind != line[0].behind)?;
        Some((line[sign].character, line[sign + 1..].to_vec()))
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
    ];
    for (lines, expected) in cases {
        let seen: Vec<_> = painted(&mut open_picture("", vec![hunk(0, 0, lines)]))
            .into_iter()
            .map(|(sign, code)| {
                // What is behind a word is stronger than what is behind its line, so there is a second colour only if one is marked.
                let plain = code.last().filter(|last| last.character != '␍').unwrap_or(&code[0]).behind;
                let mut text = String::from(sign);
                let mut was_marked = false;
                for glyph in code.iter().filter(|glyph| glyph.character != ' ') {
                    let is_marked = glyph.behind != plain;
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
    let hunks = || vec![hunk(4, 4, "-let one = 1;\n+let two = 2;")];
    let colours = |text: &str| {
        let count = |(_, code): (char, Vec<Glyph>)| {
            let colours = code.iter().map(|glyph| format!("{:?}", glyph.colour));
            colours.collect::<std::collections::BTreeSet<_>>().len()
        };
        painted(&mut open_picture(text, hunks())).into_iter().map(count).collect::<Vec<_>>()
    };
    assert_eq!(colours("/*\n\n\n\nlet two = 2;\n*/\n"), [1, 1]);
    assert_ne!(colours("//\n\n\n\nlet two = 2;\n//\n"), [1, 1]);
    // The file has changed since. Then the lines are read for themselves.
    assert_ne!(colours("/*\n\n\n\nlet three = 2;\n*/\n"), [1, 1]);
    assert_ne!(colours("/*"), [1, 1]);
    // Too much code to read it all.
    let much = format!("/*\n\n\n\nlet two = 2;\n{}\n*/\n", "x".repeat(1 << 20));
    assert_eq!(colours(&much), [1, 1]);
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
        (Untracked, "This new file is empty."),
    ];
    for (kind, text) in cases {
        let (_, mut screen) = open_with("", status(Some(kind)), vec![]);
        sees(&mut screen, &[&format!("instead:{text}"), "button:Stage file"]);
        assert!(!screen.sees("button:Stage") && !screen.sees("button:Next change"), "{kind:?}");
    }
}

#[test]
fn a_new_file_that_git_does_not_follow_is_staged_as_a_whole() {
    let (fake, mut screen) = open_with("one\ntwo", status(Some(Untracked)), vec![]);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 1", "row:new line 1: one", "row:new line 2: two"]);
    sees(&mut screen, &["row:The file ends here, without a line ending", "button:Stage file"]);
    assert!(!screen.sees("button:Stage"));
    screen.press("space");
    assert!(moves(&fake).is_empty());
    // It has no diff whose stamp could be another one.
    fake.write("a.rs", Some("one\n2\n"));
    fake.settle(&mut screen);
    sees(&mut screen, &["row:new line 2: 2"]);
    assert!(!screen.sees("row:The file ends here, without a line ending"));

    let (_, mut screen) = open_with(crate::fake::NOT_TEXT, status(Some(Untracked)), vec![]);
    sees(&mut screen, &["instead:This file is new, but cannot be shown: only text can be opened"]);
}

#[test]
fn a_missing_line_ending_at_the_end_is_said_and_is_no_line() {
    let mut last = hunk(0, 0, " one\n-two");
    last.lines.push(no_newline(LineKind::Removed));
    last.lines.extend(hunk(0, 0, "+two").lines);
    let (_, mut screen) = open(vec![last]);
    sees(&mut screen, &["row:old line 2: two", "row:The file ends here, without a line ending", "row:new line 2: two"]);
    // A line of the file can look like that too.
    let (_, mut screen) = open(vec![hunk(0, 0, "+one\n+\\ No newline at end of file\n+three")]);
    sees(&mut screen, &["row:new line 2: \\ No newline at end of file", "row:new line 3: three"]);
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
    let text = "This is too much to show: 100001 lines. You can still use the button for the whole file.";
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
        repo.files.push(FileStatus { path: path("b.rs"), staged: Some(Added), unstaged: None });
        *repo.hunks(&path("b.rs"), Side::Staged) = vec![hunk(0, 0, "+b")];
    });
    // The answer for the first file is still on its way, and must not be shown for the second.
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    screen.double_click("change:Staged:b.rs:A");
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    sees(&mut screen, &["front:b.rs (staged)", "keyboard:Change 1 of 1, line 1", "row:new line 1: b"]);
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
