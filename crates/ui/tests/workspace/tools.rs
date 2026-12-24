//! What the user hears about language servers and other outside tools.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use protocol::{Event, Failure, ToolState};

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
    assert!(screen.sees("work:Starting ty…"));
    say(&fake, &mut screen, "clangd", ToolState::Starting);
    screen.press("alt-insert");
    assert!(screen.sees("work:Starting clangd, ty…"));
    say(&fake, &mut screen, "ty", ToolState::Ready);
    assert!(screen.sees("work:Starting clangd…"));
    say(&fake, &mut screen, "clangd", stopped("it crashed"));
    assert!(!screen.sees("work:Starting clangd…"));
}
