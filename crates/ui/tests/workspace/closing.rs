//! Closing tabs and the window without losing text by accident.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use std::fs;
use std::path::PathBuf;

/// Opens a window with two files, each with a letter typed in front.
fn edit_two() -> (Fake, Screen, PathBuf) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let state_dir = empty_folder("closing");
    let mut screen = fake.open(&state_dir);
    for name in ["tree:a", "tree:b"] {
        screen.click(name);
        fake.work(&mut screen);
        screen.type_text("1");
    }
    (fake, screen, state_dir)
}

fn journals(state_dir: &std::path::Path) -> usize {
    let entries = fs::read_dir(state_dir.join("journals")).unwrap();
    entries.filter(|entry| entry.as_ref().unwrap().path().is_dir()).count()
}

#[test]
fn a_tab_with_unsaved_text_asks_first() {
    let (fake, mut screen, state_dir) = edit_two();
    assert_eq!(journals(&state_dir), 2);
    screen.press("ctrl-w").click("button:Cancel").press("ctrl-w escape");
    assert_eq!(screen.texts(), ["1a", "1b"]);
    screen.press("ctrl-w").click("button:Discard");
    assert_eq!((screen.texts(), journals(&state_dir)), (vec!["1a".into()], 1));
    screen.press("ctrl-w").click("button:Save");
    assert_eq!(screen.texts(), ["1a"], "it stays open until it is saved");
    fake.work(&mut screen);
    assert!(screen.texts().is_empty());
    assert_eq!((fake.read("a").unwrap(), fake.read("b").unwrap()), ("1a".into(), "b".into()));
    assert_eq!(journals(&state_dir), 0);
}

#[test]
fn a_tab_that_is_being_saved_closes_by_itself() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-w");
    assert!(!screen.sees("button:Discard"));
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1a"]);

    // If the answer does not come, closing once more asks.
    screen.press("ctrl-s ctrl-w ctrl-w").click("button:Discard");
    assert!(screen.texts().is_empty());
}

#[test]
fn a_tab_stays_open_if_something_was_typed_or_the_save_failed() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-w").type_text("2");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1a", "12b"]);
    // A later save does not close it either.
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1a", "12b"]);

    screen.type_text("3");
    fake.write("b", Some("theirs"));
    screen.press("ctrl-w").click("button:Save");
    fake.work(&mut screen);
    assert!(screen.shows("123b").sees("changed on disk:b"));
}

#[test]
fn saving_once_more_closes_the_tab_after_the_second_save() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s").type_text("2").press("ctrl-w").click("button:Save");
    fake.work(&mut screen);
    assert_eq!((screen.texts(), fake.read("b").unwrap()), (vec!["1a".into()], "12b".into()));
}

#[test]
fn a_window_without_unsaved_text_just_closes() {
    let fake = Fake::with_files(&[]);
    let mut screen = fake.open(&empty_folder("closing"));
    screen.press("ctrl-n");
    assert!(screen.cx.simulate_close());
}

#[test]
fn a_window_with_unsaved_text_asks_first() {
    let (fake, mut screen, state_dir) = edit_two();
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees("question:Save the changes in 2 files?"));
    screen.click("button:Cancel");
    fake.work(&mut screen);
    assert!(screen.is_open() && journals(&state_dir) == 2);

    assert!(!screen.cx.simulate_close());
    screen.click("button:Discard");
    assert!(!screen.is_open());
    assert_eq!((journals(&state_dir), fake.read("a").unwrap()), (0, "a".into()));
}

#[test]
fn saving_everything_closes_the_window() {
    let (fake, mut screen, state_dir) = edit_two();
    screen.press("ctrl-n").type_text("c");
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save");
    fake.work(&mut screen);
    assert!(screen.is_open(), "the new document has no place yet");
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees("question:Save the changes in Untitled?"));
    screen.press("escape");
    screen.cx.simulate_new_path_selection(|_| None);
    fake.work(&mut screen);
    assert!(screen.is_open());
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save");
    screen.cx.simulate_new_path_selection(|_| Some(path("c").into()));
    fake.work(&mut screen);
    assert!(!screen.is_open());
    let texts = ["a", "b", "c"].map(|name| fake.read(name).unwrap());
    assert_eq!((texts, journals(&state_dir)), (["1a".into(), "1b".into(), "c".into()], 0));
}

#[test]
fn a_window_stays_open_if_something_cannot_be_saved() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-n").type_text("c");
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save");
    fake.work(&mut screen);
    screen.cx.simulate_new_path_selection(|_| None);
    fake.work(&mut screen);
    assert!(screen.is_open());
    // The next save must not close the window.
    screen.type_text("d").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("c").into()));
    fake.work(&mut screen);
    assert!(screen.is_open() && fake.read("c").unwrap() == "cd");
}

#[test]
fn a_window_whose_texts_are_being_saved_closes_by_itself() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-tab ctrl-s");
    assert!(!screen.cx.simulate_close());
    assert!(!screen.sees("button:Discard"));
    // If the answer does not come, closing once more asks.
    assert!(!screen.cx.simulate_close());
    screen.click("button:Cancel");
    fake.work(&mut screen);
    assert!(screen.is_open());

    screen.type_text("2").press("ctrl-s");
    assert!(!screen.cx.simulate_close());
    fake.work(&mut screen);
    assert!(!screen.is_open());
}

#[test]
fn closing_the_window_ends_the_backend() {
    let (fake, screen, _) = edit_two();
    let outbox = fake.outbox();
    screen.kill();
    assert_eq!(outbox.next(), None);
}
