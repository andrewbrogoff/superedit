//! Files that are too large to be changed, and looking again at everything after changes were missed.

use crate::fake::{Fake, LARGE, path};
use crate::screen::{Screen, empty_folder};
use gpui::EntityInputHandler;
use protocol::{ChangeKind, Event, Request, ToBackend};
use std::collections::BTreeSet;

const TOO_LARGE: &str = "it is larger than 8 MiB, and only the first 8 MiB are shown";
const SMALLER: &str = "it was too large before. Close the tab and open the file again to change it";

/// Opens a file of this name with a caret at its start.
fn open(name: &str, text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[(name, text)]);
    let mut screen = fake.open(&empty_folder("read only"));
    screen.double_click(&format!("tree:{name}"));
    fake.work(&mut screen);
    (fake, screen)
}

fn line(name: &str, reason: &str) -> String {
    format!("notice:{name} cannot be changed here: {reason}.")
}

fn note(reason: &str) -> String {
    format!("note:This cannot be changed: {reason}.")
}

/// The messages about texts that the backend has got since the last time.
fn told(fake: &Fake) -> Vec<ToBackend> {
    fake.take_messages();
    let received = std::mem::take(&mut fake.state().received);
    received.into_iter().filter(|message| !matches!(message, ToBackend::Request { .. })).collect()
}

fn come_back_to_the_window(fake: &Fake, screen: &mut Screen) {
    screen.cx.deactivate_window();
    screen.cx.update(|window, _| window.activate_window());
    fake.settle(screen);
}

#[test]
fn keys_that_change_text_only_say_why_they_do_not() {
    let (fake, mut screen) = open("a.rs", &format!("{LARGE}the rest"));
    assert!(screen.shows(LARGE).sees(&line("a.rs", TOO_LARGE)));
    screen.press("shift-end ctrl-c");
    let keys = "x enter shift-enter tab shift-tab backspace delete ctrl-x ctrl-v ctrl-z ctrl-shift-z ctrl-d ctrl-/ \
        alt-shift-up alt-shift-down shift-f6 ctrl-space";
    let delete_line = if cfg!(target_os = "macos") { "cmd-backspace" } else { "ctrl-y" };
    for key in keys.split_whitespace().chain([delete_line]) {
        screen.press("ctrl-end up");
        assert!(!screen.sees(&note(TOO_LARGE)), "it goes away when the caret moves, before {key}");
        if key == "x" {
            screen.type_text(key)
        } else {
            screen.press(key)
        };
        assert!(screen.shows(LARGE).sees(&note(TOO_LARGE)), "{key}");
    }
    let copied = screen.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("large file"), "nothing was cut");

    // An input method, or a dead key.
    screen.press("ctrl-end up");
    let editor = screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().clone());
    screen.cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.replace_and_mark_text_in_range(None, "´", None, window, cx));
    });
    screen.cx.run_until_parked();
    assert!(screen.shows(LARGE).sees(&note(TOO_LARGE)));

    assert!(fake.questions().is_empty(), "no language server knows this text");
    assert!(told(&fake).iter().all(|message| !matches!(message, ToBackend::Sync(_))));
    screen.press("alt-6");
    assert!(screen.sees("no problems:This file is too large, so nothing checks it."));
    screen.press("escape ctrl-s ctrl-f4");
    assert!(screen.texts().is_empty(), "there is nothing to ask about");
    assert!(fake.saves().is_empty());
}

#[test]
fn a_file_that_grows_too_large_can_only_be_read_from_then_on() {
    let (fake, mut screen) = open("a.rs", "small");
    screen.wait(60);
    assert!(matches!(&told(&fake)[..], [ToBackend::Sync(_)]));
    fake.write("a.rs", Some(&format!("{LARGE}more")));
    fake.settle(&mut screen);
    assert!(screen.shows(LARGE).sees(&line("a.rs", TOO_LARGE)));
    assert_eq!(told(&fake), [ToBackend::Close { path: path("a.rs") }], "the servers forget the old text");

    // Undo must not bring back the start of the file as if it were a text of the user.
    fake.write("a.rs", Some("small again"));
    fake.settle(&mut screen);
    assert!(screen.shows("small again").sees(&line("a.rs", SMALLER)));
    screen.press("ctrl-z");
    assert!(screen.shows("small again").sees(&note(SMALLER)));
    screen.press("ctrl-f4").double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.type_text("1").shows("1small again");
}

/// A save would cut the file, and the start of the file would replace what the user typed.
#[test]
fn unsaved_text_and_a_file_that_has_grown_are_both_kept() {
    let (fake, mut screen) = open("a.txt", "small");
    let large = format!("{LARGE}more");
    screen.type_text("1");
    fake.write("a.txt", Some(&large));
    fake.settle(&mut screen);
    let reason = "the file is larger than 8 MiB, which is the most superedit can change";
    assert!(screen.shows("1small").sees(&format!("notice:The file of a.txt cannot be read: {reason}")));
    screen.click("button:Choose").click("button:Save mine");
    fake.settle(&mut screen);
    screen.type_text("2").shows("12small");
    assert_eq!(fake.read("a.txt").unwrap(), large);
}

#[test]
fn a_large_file_that_is_gone_leaves_nothing_to_decide() {
    let large = format!("{LARGE}more");
    let state_dir = empty_folder("read only");
    let fake = Fake::with_files(&[("a.txt", &large)]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    fake.write("a.txt", None);
    fake.settle(&mut screen);
    let gone = format!("its file cannot be read any more: {}: no such file", path("a.txt"));
    assert!(screen.shows(LARGE).sees(&line("a.txt", &gone)) && !screen.sees("button:Choose"));

    // The very same file comes back.
    fake.write("a.txt", Some(&large));
    fake.settle(&mut screen);
    assert!(screen.shows(LARGE).sees(&line("a.txt", TOO_LARGE)));

    fake.write("a.txt", None);
    fake.settle(&mut screen);
    screen.press("ctrl-s");
    screen.kill();
    assert!(fake.saves().is_empty());
    assert!(fake.open(&state_dir).texts().is_empty(), "it is no unsaved text that could be brought back");
}

#[test]
fn a_large_file_in_conflict_is_staged_only_after_a_question() {
    let fake = Fake::with_files(&[("a", LARGE)]);
    let conflict = crate::changed_files::file("a", None, Some(ChangeKind::Conflicted));
    fake.state().repo.get_or_insert_default().files = vec![conflict];
    let mut screen = fake.open(&empty_folder("read only"));
    screen.press("alt-0");
    fake.settle(&mut screen);
    screen.click("button:Stage a");
    fake.settle(&mut screen);
    let detail = "superedit cannot read all of it, so nobody has looked for lines that start with <<<<<<<.";
    assert!(screen.sees(&format!("detail:{detail} Staging it tells Git that you are done.")));
}

/// Nobody tells of these changes, as on a disk in the network.
#[test]
fn files_and_folders_are_looked_at_again_when_the_window_gets_the_keyboard_or_changes_were_missed() {
    type Trigger = fn(&Fake, &mut Screen);
    let triggers: [Trigger; 2] = [come_back_to_the_window, |fake, screen| {
        fake.say(Event::ChangesMissed, screen);
        fake.settle(screen);
    }];
    for look_again in triggers {
        let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
        let mut screen = fake.open(&empty_folder("read only"));
        for name in ["tree:a", "tree:b"] {
            screen.double_click(name);
            fake.work(&mut screen);
        }
        screen.type_text("1").click("tab:a");
        fake.settle(&mut screen);
        for (name, text) in [("a", "new"), ("b", "theirs"), ("c", "")] {
            fake.state().disk.insert(path(name), text.into());
        }
        fake.settle(&mut screen);
        assert!(screen.shows("a").sees("●:b") && !screen.sees("tree:c"));

        look_again(&fake, &mut screen);
        assert_eq!(screen.texts(), ["new", "1b"], "the user has changed the second one");
        assert!(screen.sees("changed on disk:b") && screen.sees("tree:c"));
    }
}

/// The window can get the keyboard before there is a folder.
#[test]
fn without_a_folder_there_is_nothing_to_look_at() {
    let fake = Fake::default();
    let mut screen = Screen::empty(fake.connect(), &empty_folder("read only"));
    come_back_to_the_window(&fake, &mut screen);
    screen.open_folder(crate::fake::FOLDER);
    fake.take_messages();
    let listed = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::ReadDir { path }, .. } => Some(path.clone()),
        _ => None,
    };
    let listed: BTreeSet<_> = fake.state().received.iter().filter_map(listed).collect();
    assert_eq!(listed, BTreeSet::from([crate::fake::FOLDER.into()]));
}
