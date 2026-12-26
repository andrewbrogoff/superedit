//! Reformatting: what stays in its place, that typing wins, and what the user is told. `languages` does it with the real tools.

use crate::breakpoints::click_number;
use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::OperatingSystem;
use proptest::prelude::*;
use protocol::{Diagnostic, Event, Failure, LanguageAsk, Response, Severity, TextEdit, ToolState};
use text::Point;

const OLD: &str = "a=[1,\n2]\n\n\n\n\ndef f():\n  x = 'é'\n  return x\n";
const NEW: &str = "a = [1, 2]\n\n\ndef f():\n    x = \"é\"\n    return x\n";
const NOTHING: &str =
    "note:ruff changes nothing here. That can also mean a syntax error, or settings that leave this file out.";

fn open(text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", text), ("b.py", "b\n"), ("notes.txt", "notes")]);
    let mut screen = fake.open(&empty_folder("format"));
    for name in ["tree:notes.txt", "tree:b.py", "tree:a.py"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    (fake, screen)
}

/// One edit over the whole text, as from Ruff.
fn whole(old: &str, new: &str) -> Result<Response, Failure> {
    let end = Point { line: old.replace("\r\n", "\n").matches('\n').count() as u32, utf16: 9999 };
    Ok(Response::Edits(vec![TextEdit { start: Point { line: 0, utf16: 0 }, end, insert: new.into() }]))
}

/// Puts the caret behind this part of the text, and returns the place.
fn go_behind(screen: &mut Screen, part: &str) -> usize {
    let text = screen.text();
    let place = text.find(part).unwrap() + part.len();
    let steps = text[..place].replace("\r\n", "\n").chars().count();
    screen.press("ctrl-home").press(&vec!["right"; steps].join(" "));
    assert_eq!(screen.caret(), place);
    place
}

#[test]
fn everything_stays_in_its_place_and_one_undo_takes_it_back() {
    for ending in ["\n", "\r\n"] {
        let [old, new] = [OLD, NEW].map(|text| text.replace('\n', ending));
        let (fake, mut screen) = open(&old);
        let start = Point { line: 8, utf16: 9 };
        let problem = Diagnostic {
            start,
            end: Point { utf16: 10, ..start },
            severity: Severity::Error,
            message: "wrong".into(),
            source: "ty".into(),
            code: None,
        };
        let path = path("a.py");
        let news = Event::Diagnostics { tool: "ty".into(), path, version: Some(0), items: vec![problem] };
        fake.say(news, &mut screen);
        click_number(&mut screen, 7);
        click_number(&mut screen, 8);
        let before = go_behind(&mut screen, "  ret");

        screen.press("ctrl-alt-l");
        assert_eq!(fake.questions().remove(0).1, LanguageAsk::Format { tab: 2, spaces: true });
        // Some tools know only one kind of line ending.
        fake.answer(whole(&old, NEW), &mut screen);
        screen.shows(&new);
        assert_eq!(screen.caret(), new.find("    ret").unwrap() + "    ret".len());
        assert_eq!(screen.breakpoints(), [4, 5]);
        assert_eq!(screen.press("f2").caret(), new.rfind('x').unwrap());

        screen.press("ctrl-z").shows(&old);
        assert_eq!((screen.caret(), screen.breakpoints()), (before, vec![7, 8]));
        assert!(!screen.sees("●:a.py"));
        screen.press("ctrl-shift-z").shows(&new);
    }
}

/// Tools make them all the same. But lines that are right already should not show up as changed.
#[test]
fn a_line_keeps_its_own_kind_of_ending() {
    let old = "a=1\r\nb = 2\nc=3\n";
    let (fake, mut screen) = open(old);
    screen.press("ctrl-alt-l");
    fake.answer(whole(old, "a = 1\r\nb = 2\r\nc = 3\r\n"), &mut screen);
    screen.shows("a = 1\r\nb = 2\nc = 3\n");
}

/// If the old empty line were taken for the new one, the code between them would be new, and its caret would go astray.
#[test]
fn code_counts_for_more_than_empty_lines() {
    let old = "\nreturn x\n";
    let (fake, mut screen) = open(old);
    go_behind(&mut screen, "ret");
    screen.press("ctrl-alt-l");
    fake.answer(whole(old, "import a\nreturn x\n\nb\n"), &mut screen);
    assert_eq!(screen.shows("import a\nreturn x\n\nb\n").caret(), "import a\nret".len());
}

#[test]
fn what_is_typed_meanwhile_stays() {
    let (fake, mut screen) = open(OLD);
    screen.press("ctrl-alt-l").type_text("#");
    fake.answer(whole(OLD, NEW), &mut screen);
    screen.shows(&format!("#{OLD}"));
    assert!(screen.sees("notice:a.py was not reformatted: a text was changed in the meantime"));
}

/// The caret may move, and another tab may come to the front.
#[test]
fn a_user_who_only_looks_around_gets_the_new_text() {
    let (fake, mut screen) = open(OLD);
    screen.press("ctrl-alt-l").press("down");
    fake.answer(whole(OLD, NEW), &mut screen);
    screen.shows(NEW).press("ctrl-z").press("ctrl-alt-l").click("tab:b.py");
    fake.answer(whole(OLD, NEW), &mut screen);
    screen.shows("b\n").click("tab:a.py").shows(NEW);
}

/// The answer to the first press would make the second one stale, and there is nothing to complain about.
#[test]
fn a_key_that_is_pressed_twice_reformats_once() {
    let (fake, mut screen) = open(OLD);
    screen.press("ctrl-alt-l ctrl-alt-l");
    fake.answer(whole(OLD, NEW), &mut screen);
    fake.answer(whole(OLD, NEW), &mut screen);
    assert!(!screen.shows(NEW).sees("button:Dismiss"));
    screen.press("ctrl-z").shows(OLD);
}

#[test]
fn the_user_is_told_why_nothing_happens() {
    let (fake, mut screen) = open(NEW);
    // An edit that puts in what is there already is none, and there is nothing to undo.
    for answer in [Ok(Response::Edits(vec![])), whole(NEW, NEW)] {
        screen.press("ctrl-alt-l");
        fake.answer(answer.clone(), &mut screen);
        assert!(screen.sees(NOTHING) && !screen.sees("●:a.py"));
        // Whoever has gone on does not need to know.
        screen.press("escape ctrl-alt-l down down down shift-f6");
        fake.answer(answer, &mut screen);
        assert!(screen.sees("new name") && !screen.sees("button:Dismiss"));
        screen.press("escape ctrl-home");
    }
    let refusal = || Err(Failure::Failed("ruff.toml has a mistake".into()));
    screen.press("ctrl-alt-l");
    fake.answer(refusal(), &mut screen);
    assert!(screen.sees("note:ruff.toml has a mistake"));
    screen.press("escape ctrl-alt-l").click("tab:b.py");
    fake.answer(refusal(), &mut screen);
    assert!(screen.sees("notice:a.py was not reformatted: ruff.toml has a mistake") && !screen.sees("popup"));

    // A place that does not exist means that the tool knew another text.
    screen.click("button:Dismiss").click("tab:a.py").press("ctrl-alt-l");
    let nowhere = Point { line: 99, utf16: 0 };
    let edits = vec![TextEdit { start: nowhere, end: nowhere, insert: "x".into() }];
    fake.answer(Ok(Response::Edits(edits)), &mut screen);
    assert!(screen.shows(NEW).sees("note:a text was changed in the meantime"));
}

/// A line at the bottom says already that Ruff is not there, and how to install it.
#[test]
fn a_missing_tool_is_not_complained_about_twice() {
    let (fake, mut screen) = open(OLD);
    let reason = "ruff was not found. Install it.";
    let state = ToolState::Missing { hint: reason.into() };
    fake.say(Event::Tool { name: "ruff".into(), state }, &mut screen);
    for keys in ["ctrl-alt-l", "ctrl-alt-l down"] {
        screen.press(keys);
        fake.answer(Err(Failure::Unsupported(reason.into())), &mut screen);
        let twice = format!("notice:a.py was not reformatted: {reason}");
        assert!(!screen.sees("popup") && !screen.sees(&twice));
    }
}

/// Only TypeScript's server asks for it.
#[test]
fn the_tool_hears_how_the_lines_around_are_indented() {
    for (text, tab, spaces) in [("if x:\n\ty\n", 4, false), ("\nif x:\n  y\n", 2, true), ("x\n", 4, true)] {
        let (fake, mut screen) = open(text);
        screen.press("ctrl-alt-l");
        let (at, ask) = fake.questions().remove(0);
        assert_eq!((at.path, ask), (path("a.py"), LanguageAsk::Format { tab, spaces }));
    }
}

#[test]
fn each_system_has_its_keys_and_other_files_have_no_tool() {
    for (os, keys) in [
        (OperatingSystem::Linux, &["ctrl-alt-l", "ctrl-alt-shift-l"][..]),
        (OperatingSystem::Windows, &["ctrl-alt-l", "ctrl-alt-shift-l"]),
        (OperatingSystem::Mac, &["cmd-alt-l"]),
    ] {
        for key in keys {
            let fake = Fake::with_files(&[("notes.txt", "notes")]);
            let mut screen = Screen::on(os, fake.connect(), &empty_folder("format"));
            screen.open_folder(FOLDER);
            screen.click("button:Trust");
            fake.work(&mut screen);
            screen.double_click("tree:notes.txt");
            fake.work(&mut screen);
            screen.press_exactly(key);
            assert!(screen.shows("notes").sees("note:Nothing here reformats this kind of file."), "{key} on {os:?}");
            assert!(fake.questions().is_empty());
        }
    }
}

#[test]
fn nothing_is_asked_in_a_folder_without_trust() {
    let fake = Fake::with_files(&[("a.py", OLD)]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("format"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("ctrl-alt-l").shows(OLD);
    assert!(fake.questions().is_empty() && !screen.sees("popup"));
}

/// A line, and what it is after the formatter: `None` if that takes it out. A changed line never looks like another old one. Then two
/// lines would have changed places, and nobody could say which one stayed.
fn line() -> impl Strategy<Value = (String, Option<String>)> {
    let old = || "[a-zé😀'\" ]{0,6}";
    let new = || "[A-Z😀\" ]{0,5}[A-Z]";
    prop_oneof![
        3 => ("[ \t]{0,4}", old()).prop_map(|(blanks, word)| (format!("{blanks}{word}"), Some(word))),
        1 => (old(), new()).prop_map(|(old, new)| (old, Some(new))),
        1 => old().prop_map(|word| (word, None)),
        1 => (old(), new()).prop_map(|(old, new)| (old.clone(), Some(format!("{old}\n{new}")))),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 60, failure_persistence: None, ..ProptestConfig::default() })]

    /// Whatever the tool does, its text comes out, and a line with a caret and a breakpoint that it leaves alone keeps both.
    #[test]
    fn the_new_text_is_that_of_the_tool(
        above in prop::collection::vec(line(), 0..6),
        below in prop::collection::vec(line(), 0..6),
        ending in prop::sample::select(&["\n", "\r\n"][..]),
        has_last_ending in any::<bool>(),
    ) {
        const KEPT: &str = "return KEPT";
        let kept = (KEPT.to_owned(), Some(KEPT.to_owned()));
        let lines: Vec<_> = above.into_iter().chain([kept]).chain(below).collect();
        let join = |lines: Vec<&str>| lines.join("\n").replace('\n', ending);
        let old = join(lines.iter().map(|(old, _)| &**old).collect());
        let new = join(lines.iter().filter_map(|(_, new)| new.as_deref()).collect());
        let new = if has_last_ending { format!("{new}{ending}") } else { new };
        // The ending of the first line is that of the document.
        prop_assume!(old.contains('\n') || ending == "\n");

        let (fake, mut screen) = open(&old);
        let line_of = |text: &str| text[..text.find(KEPT).unwrap()].matches('\n').count() as u32;
        click_number(&mut screen, line_of(&old));
        go_behind(&mut screen, "return K");
        screen.press("ctrl-alt-l");
        fake.answer(whole(&old, &new), &mut screen);
        prop_assert_eq!(screen.text(), new.clone());
        prop_assert_eq!(screen.caret(), new.find(KEPT).unwrap() + "return K".len());
        prop_assert_eq!(screen.breakpoints(), [line_of(&new)]);
        screen.press("ctrl-z");
        prop_assert_eq!(screen.text(), old);
    }
}
