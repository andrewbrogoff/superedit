//! What the user hears about language servers and other outside tools.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use protocol::{Event, Failure, ToBackend, ToolState};

fn say(fake: &Fake, screen: &mut Screen, name: &str, state: ToolState) {
    fake.say(Event::Tool { name: name.into(), state }, screen);
}

fn stopped(reason: &str) -> ToolState {
    ToolState::Stopped { last_error: reason.into() }
}

fn missing(hint: &str) -> ToolState {
    ToolState::Missing { hint: hint.into() }
}

fn open() -> (Fake, Screen) {
    let fake = Fake::default();
    let screen = fake.open(&empty_folder("tools"));
    (fake, screen)
}

#[test]
fn problems_of_tools_stay_until_they_are_over() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "file watcher", stopped("changes may be missed"));
    say(&fake, &mut screen, "ty", missing("install it"));
    let (watcher, ty) = ("notice:file watcher: changes may be missed", "notice:ty: install it");
    assert!(screen.wait(100_000).sees(watcher) && screen.sees(ty));
    say(&fake, &mut screen, "ty", ToolState::Ready);
    assert!(screen.sees(watcher) && !screen.sees(ty));
    say(&fake, &mut screen, "file watcher", ToolState::Starting);
    assert!(!screen.sees(watcher));
}

#[test]
fn a_dismissed_problem_does_not_come_back() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "ty", missing("install it"));
    screen.click("button:Dismiss");
    assert!(!screen.sees("notice:ty: install it"));
    // It is found missing once more, also by the next backend.
    say(&fake, &mut screen, "ty", ToolState::Starting);
    say(&fake, &mut screen, "ty", missing("install it"));
    assert!(!screen.sees("notice:ty: install it"));
    fake.end(&mut screen);
    say(&fake, &mut screen, "ty", missing("install it"));
    assert!(!screen.sees("notice:ty: install it"));
    // Another tool and another problem are news.
    say(&fake, &mut screen, "clangd", missing("install it"));
    say(&fake, &mut screen, "ty", stopped("it crashed"));
    assert!(screen.sees("notice:clangd: install it") && screen.sees("notice:ty: it crashed"));
}

#[test]
fn a_missing_tool_is_not_told_again_by_each_question() {
    let fake = Fake::with_files(&[("a.py", "one")]);
    let mut screen = fake.open(&empty_folder("tools-questions"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    let unsupported = || Err(Failure::Unsupported("install it".into()));
    say(&fake, &mut screen, "ty", missing("install it"));
    for key in ["ctrl-b", "ctrl-space"] {
        screen.press(key);
        fake.answer(unsupported(), &mut screen);
        assert!(screen.sees("notice:ty: install it") && !screen.sees("popup"));
    }
    screen.press("shift-f6").type_text("two").press("enter");
    fake.answer(unsupported(), &mut screen);
    assert!(screen.sees("notice:one was not renamed, and nothing was changed."));
    // Without the line, a key that does nothing would be a riddle.
    screen.click("button:Dismiss").click("button:Dismiss");
    assert!(!screen.sees("notice:ty: install it"));
    screen.press("ctrl-b");
    fake.answer(unsupported(), &mut screen);
    assert!(screen.sees("note:install it"));
}

#[test]
fn a_new_backend_starts_its_tools_anew() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "ty", stopped("it crashed"));
    fake.end(&mut screen);
    assert!(!screen.sees("notice:ty: it crashed"));
}

#[test]
fn the_status_bar_says_which_tools_are_starting() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "ty", ToolState::Starting);
    assert!(screen.sees("work:Loading ty…"));
    say(&fake, &mut screen, "clangd", ToolState::Starting);
    screen.press("alt-insert");
    assert!(screen.sees("work:Loading clangd, ty…"));
    say(&fake, &mut screen, "ty", ToolState::Ready);
    assert!(screen.sees("work:Loading clangd…"));
    say(&fake, &mut screen, "clangd", stopped("it crashed"));
    assert!(!screen.sees("work:Loading clangd…"));
}

/// A tool has looked at a file, and has found nothing.
fn looked(fake: &Fake, screen: &mut Screen, tool: &str, file: &str, version: Option<u64>) {
    fake.say(Event::Diagnostics { tool: tool.into(), path: path(file), version, items: vec![] }, screen);
}

/// The version of the newest text that the backend knows of a file. The window counts the versions.
fn newest(fake: &Fake, file: &str) -> Option<u64> {
    fake.take_messages();
    let state = fake.state();
    let version_of = |message: &ToBackend| match message {
        ToBackend::Sync(snapshot) if snapshot.path == path(file) => Some(snapshot.version),
        _ => None,
    };
    state.received.iter().rev().find_map(version_of)
}

/// Opens the panel with the problems, and a file in front that has none.
fn open_file(file: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[(file, "one"), ("other.py", "two")]);
    let mut screen = fake.open(&empty_folder("tools-looked"));
    screen.double_click(&format!("tree:{file}"));
    fake.work(&mut screen);
    screen.press("alt-6 escape");
    (fake, screen)
}

#[track_caller]
fn says(screen: &mut Screen, sentence: &str) {
    assert!(screen.sees(&format!("no problems:{sentence}")), "{sentence}");
}

#[test]
fn an_empty_list_says_who_has_looked_at_the_newest_text() {
    let (fake, mut screen) = open_file("a.py");
    let nobody = "ty and ruff have not reported on this text yet.";
    let both = "No problems. ty and ruff have looked.";
    says(&mut screen, nobody);
    let version = newest(&fake, "a.py");
    looked(&fake, &mut screen, "ruff", "a.py", version);
    says(&mut screen, "ruff has looked. ty has not reported on this text yet.");
    looked(&fake, &mut screen, "ty", "a.py", version);
    says(&mut screen, both);

    // Nobody has looked at the next text, also if a late report on the last one comes in.
    screen.type_text("x");
    says(&mut screen, nobody);
    looked(&fake, &mut screen, "ty", "a.py", version);
    says(&mut screen, nobody);
    let version = newest(&fake, "a.py");
    for tool in ["ty", "ruff"] {
        looked(&fake, &mut screen, tool, "a.py", version);
    }
    says(&mut screen, both);
    // It ended, or the project is loaded anew.
    looked(&fake, &mut screen, "ruff", "a.py", None);
    says(&mut screen, "ty has looked. ruff has not reported on this text yet.");

    // Another file is in front.
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    says(&mut screen, nobody);
    looked(&fake, &mut screen, "ruff", "a.py", version);
    screen.press("ctrl-f4");
    says(&mut screen, both);
    // A tab that is opened again has a new text.
    screen.press("ctrl-z ctrl-f4");
    says(&mut screen, "No file is open.");
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    says(&mut screen, nobody);
}

#[test]
fn an_empty_list_says_why_a_tool_has_not_looked() {
    let starting = ToolState::Starting;
    for (file, states, expected) in [
        ("a.rs", &[("rust-analyzer", starting.clone())][..], "rust-analyzer is still starting."),
        ("a.c", &[("clangd", missing("x"))], "clangd is missing, so nothing has checked this."),
        ("a.zig", &[("zls", stopped("x"))], "zls has stopped, so nothing has checked this."),
        ("a.js", &[("tsc", ToolState::Ready)], "tsc has not reported on this text yet."),
        ("a.py", &[("ty", starting.clone()), ("ruff", starting.clone())], "ty and ruff are still starting."),
        (
            "a.py",
            &[("ty", missing("x")), ("ruff", missing("x"))],
            "ty and ruff are missing, so nothing has checked this.",
        ),
        (
            "a.py",
            &[("ty", stopped("x")), ("ruff", stopped("x"))],
            "ty and ruff have stopped, so nothing has checked this.",
        ),
        ("a.py", &[("ty", stopped("x")), ("ruff", missing("x"))], "ty has stopped. ruff is missing."),
        // The tools of other languages do not matter.
        ("a.py", &[("clangd", missing("x"))], "ty and ruff have not reported on this text yet."),
        ("a.txt", &[("ty", starting)], "Nothing checks this kind of file."),
        ("Makefile", &[], "Nothing checks this kind of file."),
    ] {
        let (fake, mut screen) = open_file(file);
        for (name, state) in states {
            say(&fake, &mut screen, name, state.clone());
        }
        says(&mut screen, expected);
    }
}

#[test]
fn a_tool_that_has_looked_says_so_beside_one_that_cannot() {
    let (fake, mut screen) = open_file("a.py");
    let version = newest(&fake, "a.py");
    for tool in ["ty", "ruff"] {
        looked(&fake, &mut screen, tool, "a.py", version);
    }
    for (state, expected) in [
        (missing("x"), "ty has looked. ruff is missing."),
        (ToolState::Starting, "ty has looked. ruff is still starting."),
        (ToolState::Ready, "No problems. ty and ruff have looked."),
        (stopped("x"), "ty has looked. ruff has stopped."),
    ] {
        say(&fake, &mut screen, "ruff", state);
        says(&mut screen, expected);
    }
    // The next backend starts its tools anew, and nobody knows yet what they find.
    fake.end(&mut screen);
    says(&mut screen, "ty and ruff have not reported on this text yet.");
}

#[test]
fn an_empty_list_does_not_blame_the_tools_for_a_text_that_they_never_get() {
    let fake = Fake::with_files(&[("a.py", "one")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("tools-untrusted"), crate::fake::FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.press("alt-6");
    says(&mut screen, "No file is open.");
    screen.press("escape alt-insert");
    says(&mut screen, "This text is not in a file yet, so nothing has checked it.");
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    says(&mut screen, "This folder is not trusted, so nothing has checked this.");
}
