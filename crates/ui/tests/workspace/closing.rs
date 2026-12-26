//! Closing tabs and the window without losing text by accident.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use protocol::Failure;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, thread};

/// Opens a window with two files, each with a letter typed in front.
fn edit_two() -> (Fake, Screen, PathBuf) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let state_dir = empty_folder("closing");
    let mut screen = fake.open(&state_dir);
    for name in ["tree:a", "tree:b"] {
        screen.double_click(name);
        fake.work(&mut screen);
        screen.type_text("1");
    }
    (fake, screen, state_dir)
}

/// Waits until there are so many journals. A thread of its own writes and deletes them.
#[track_caller]
pub fn has_journals(state_dir: &Path, count: usize) -> bool {
    let folders =
        || fs::read_dir(state_dir.join("journals")).unwrap().filter(|entry| entry.as_ref().unwrap().path().is_dir());
    let start = Instant::now();
    while folders().count() != count {
        assert!(start.elapsed() < Duration::from_secs(60), "there are {} journals, not {count}", folders().count());
        thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn a_tab_with_unsaved_text_asks_first() {
    let (fake, mut screen, state_dir) = edit_two();
    assert!(has_journals(&state_dir, 2));
    screen.press("ctrl-f4").click("button:Cancel").press("ctrl-f4 escape");
    assert_eq!(screen.texts(), ["1a", "1b"]);
    screen.press("ctrl-f4").click("button:Discard");
    assert!(screen.texts() == ["1a"] && has_journals(&state_dir, 1));
    screen.press("ctrl-f4").click("button:Save");
    assert_eq!(screen.texts(), ["1a"], "it stays open until it is saved");
    fake.work(&mut screen);
    assert!(screen.texts().is_empty());
    assert_eq!((fake.read("a").unwrap(), fake.read("b").unwrap()), ("1a".into(), "b".into()));
    assert!(has_journals(&state_dir, 0));
}

#[test]
fn a_tab_that_is_being_saved_closes_by_itself() {
    let (fake, mut screen, _) = edit_two();
    // Also if Undo has made its text.
    screen.press("right left").type_text("2").press("ctrl-z ctrl-s ctrl-f4");
    assert!(!screen.sees("button:Discard"));
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1a"]);

    // If the answer does not come, closing once more asks.
    screen.press("ctrl-s ctrl-f4 ctrl-f4").click("button:Discard");
    assert!(screen.texts().is_empty());
}

#[test]
fn a_tab_does_not_close_under_its_question() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-f4 ctrl-f4");
    fake.work(&mut screen);
    assert!(screen.sees("button:Discard") && screen.texts() == ["1a", "1b"]);
}

#[test]
fn a_tab_stays_open_if_something_was_typed_or_the_save_failed() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-f4").type_text("2");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1a", "12b"]);
    // A later save does not close it either.
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1a", "12b"]);

    screen.type_text("3");
    fake.write("b", Some("theirs"));
    screen.press("ctrl-f4").click("button:Save");
    fake.work(&mut screen);
    assert!(screen.shows("123b").sees("changed on disk:b"));
}

/// As on a full disk. Once it works again, the next save must not close the tab either.
#[test]
fn a_tab_stays_open_if_the_file_cannot_be_written() {
    let (fake, mut screen, _) = edit_two();
    fake.state().save_failure = Some(Failure::Failed("no space left".into()));
    screen.press("ctrl-s ctrl-f4");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1a", "1b"]);
    fake.state().save_failure = None;
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!((screen.texts(), fake.read("b").unwrap()), (vec!["1a".into(), "1b".into()], "1b".into()));
}

#[test]
fn saving_once_more_closes_the_tab_after_the_second_save() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s").type_text("2").press("ctrl-f4").click("button:Save");
    fake.work(&mut screen);
    assert_eq!((screen.texts(), fake.read("b").unwrap()), (vec!["1a".into()], "12b".into()));
}

#[test]
fn a_tab_that_waits_for_two_saves_closes_after_the_second() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s").type_text("2").press("ctrl-s ctrl-f4");
    assert!(!screen.sees("button:Discard"));
    fake.take_messages();
    assert!(fake.do_file_work() && fake.tell(true));
    screen.cx.run_until_parked();
    assert_eq!((screen.texts(), fake.read("b").unwrap()), (vec!["1a".into(), "12b".into()], "1b".into()));
    fake.work(&mut screen);
    assert_eq!((screen.texts(), fake.read("b").unwrap()), (vec!["1a".into()], "12b".into()));
}

/// Someone who discards the last letters must know that the text of an earlier Ctrl+S is not safe yet either.
#[test]
fn the_question_says_whether_a_save_is_still_under_way() {
    const LOST: &str = "detail:Otherwise they are lost.";
    const SAVE_TOO: &str = "detail:Otherwise they are lost. A save is still under way, and its text may be lost too.";
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s").type_text("2").press("ctrl-f4");
    assert!(screen.sees(SAVE_TOO) && !screen.sees(LOST));
    screen.click("button:Cancel");
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees(SAVE_TOO) && !screen.sees(LOST));
    // The other tab has nothing to do with that save.
    screen.click("button:Cancel").click("tab:a").press("ctrl-f4");
    assert!(screen.sees(LOST) && !screen.sees(SAVE_TOO));
    screen.click("button:Cancel");

    fake.work(&mut screen);
    screen.click("tab:b").press("ctrl-f4");
    assert!(screen.sees(LOST) && !screen.sees(SAVE_TOO));
    screen.click("button:Cancel");
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees(LOST) && !screen.sees(SAVE_TOO));
}

#[test]
fn a_window_without_unsaved_text_just_closes() {
    let fake = Fake::with_files(&[]);
    let mut screen = fake.open(&empty_folder("closing"));
    screen.press("shift-escape alt-insert");
    assert!(screen.cx.simulate_close());
}

#[test]
fn a_window_with_unsaved_text_asks_first() {
    let (fake, mut screen, state_dir) = edit_two();
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees("question:Save the changes in 2 files?"));
    screen.click("button:Cancel");
    fake.work(&mut screen);
    assert!(screen.is_open() && has_journals(&state_dir, 2));

    assert!(!screen.cx.simulate_close());
    screen.click("button:Discard");
    assert!(!screen.is_open());
    assert!(has_journals(&state_dir, 0) && fake.read("a").unwrap() == "a");
}

#[test]
fn saving_everything_closes_the_window() {
    let (fake, mut screen, state_dir) = edit_two();
    screen.press("alt-insert").type_text("c");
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
    assert_eq!(texts, ["1a", "1b", "c"]);
    assert!(has_journals(&state_dir, 0));
}

/// The end of the save of `b` makes the window look for what is still to be saved.
#[test]
fn the_place_of_a_new_document_is_asked_for_once_while_the_window_closes() {
    let fake = Fake::with_files(&[("b", "b")]);
    let mut screen = fake.open(&empty_folder("closing"));
    screen.press("shift-escape alt-insert alt-1 escape").type_text("new").double_click("tree:b");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-s");
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save");
    fake.work(&mut screen);
    assert_eq!(fake.read("b").unwrap(), "1b");
    screen.cx.simulate_new_path_selection(|_| Some(path("c").into()));
    assert!(!screen.cx.did_prompt_for_new_path(), "there is a second dialog");
    fake.work(&mut screen);
    assert!(!screen.is_open() && fake.read("c").unwrap() == "new");
}

#[test]
fn a_window_stays_open_if_something_cannot_be_saved() {
    let (fake, mut screen, _) = edit_two();
    screen.press("alt-insert").type_text("c");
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
fn a_window_does_not_close_under_its_question() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-tab ctrl-s");
    assert!(!screen.cx.simulate_close() && !screen.cx.simulate_close());
    fake.work(&mut screen);
    assert!(screen.is_open() && screen.sees("button:Discard"));
}

#[test]
fn closing_the_window_ends_the_backend() {
    let (fake, screen, _) = edit_two();
    let outbox = fake.outbox();
    screen.kill();
    assert_eq!(outbox.next(), None);
}

#[test]
fn using_their_text_ends_the_closing_of_the_window() {
    let (fake, mut screen, _) = edit_two();
    fake.write("a", Some("theirs"));
    fake.work(&mut screen);
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save").click("button:Use theirs");
    fake.work(&mut screen);
    screen.click("tab:b").press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.is_open() && fake.read("b").unwrap() == "1b");
}

#[test]
fn closing_one_tab_for_good_ends_the_closing_of_the_window() {
    let (fake, mut screen, _) = edit_two();
    fake.write("a", None);
    fake.work(&mut screen);
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save").click("button:Close the tab");
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.is_open() && fake.read("b").unwrap() == "1b");
}

#[test]
fn discarding_the_tab_that_is_being_saved_ends_the_closing_of_the_window() {
    let (fake, mut screen, _) = edit_two();
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save").click("tab:a").press("ctrl-f4 ctrl-f4").click("button:Discard");
    fake.work(&mut screen);
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.is_open() && fake.read("b").unwrap() == "1b");
}

#[test]
fn using_their_text_ends_the_closing_of_the_tab() {
    let (fake, mut screen, _) = edit_two();
    fake.write("b", Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-f4").click("button:Save").click("button:Use theirs");
    fake.work(&mut screen);
    fake.write("b", None);
    fake.work(&mut screen);
    screen.press("ctrl-s").click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(screen.shows("theirs").texts().len(), 2);
}

#[test]
fn typing_ends_the_closing_of_the_window() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-tab ctrl-s");
    assert!(!screen.cx.simulate_close());
    screen.type_text("draft ");
    fake.work(&mut screen);
    assert!(screen.is_open() && fake.read("a").unwrap() == "1a", "the draft was not meant to be saved");
}

/// The end of the save of `b` brings up the question about `a` once more.
#[test]
fn a_question_that_replaces_another_does_not_end_the_closing_of_the_window() {
    let (fake, mut screen, _) = edit_two();
    fake.write("a", Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-s"); // This is `b`.
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save");
    assert!(screen.sees("question:Another program changed a"));
    fake.work(&mut screen);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!((fake.read("a").unwrap(), fake.read("b").unwrap()), ("1a".into(), "1b".into()));
    assert!(!screen.is_open());
}

#[test]
fn a_change_by_another_program_does_not_end_the_closing_of_the_window() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s");
    fake.work(&mut screen);
    fake.write("b", Some("theirs"));
    fake.look_for_changes();
    while fake.tell(false) {}
    screen.cx.run_until_parked(); // Now it asks for the new text of `b`.
    screen.click("tab:a").press("ctrl-s");
    assert!(!screen.cx.simulate_close());
    fake.take_messages();
    for _ in ["the folder", "`b`"] {
        fake.do_file_work();
        fake.tell(true);
    }
    screen.cx.run_until_parked();
    assert!(screen.is_open() && screen.texts() == ["1a", "theirs"]);
    fake.work(&mut screen);
    assert!(!screen.is_open());
}

#[test]
fn a_window_stays_open_if_a_save_fails() {
    let (fake, mut screen, _) = edit_two();
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save");
    fake.work(&mut screen);
    fake.state().save_failure = None;
    screen.click("tab:b").press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.is_open() && fake.read("a").unwrap() == "a", "only one was meant to be saved");
}

/// The question was still open when the file got the same text.
#[test]
fn a_tab_with_nothing_left_to_save_closes_at_once() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-f4");
    fake.write("b", Some("1b"));
    fake.work(&mut screen);
    screen.click("button:Save");
    assert_eq!(screen.texts(), ["1a"]);
}

#[test]
fn a_closed_tab_does_not_come_back_with_a_place() {
    let (fake, mut screen, state_dir) = edit_two();
    screen.press("alt-insert").type_text("secret").press("ctrl-s ctrl-f4").click("button:Discard");
    screen.cx.simulate_new_path_selection(|_| Some(path("c").into()));
    fake.work(&mut screen);
    screen.kill(); // Then all journals are written, so none comes later.
    assert!(fake.read("c").is_none() && has_journals(&state_dir, 2));
}

#[test]
fn without_a_backend_closing_asks_at_once() {
    let (fake, mut screen, _) = edit_two();
    screen.press("ctrl-s ctrl-tab ctrl-s");
    for _ in 0..6 {
        fake.end(&mut screen);
    }
    assert!(!screen.cx.simulate_close());
    screen.click("button:Cancel").press("ctrl-f4").click("button:Discard");
    assert_eq!(screen.texts(), ["1b"]);
}

/// The first text takes a while to save, and the user may have begun to do something else.
#[test]
fn a_late_question_overwrites_nothing_by_a_key_meant_for_the_text() {
    let (fake, mut screen, _) = edit_two();
    fake.write("b", Some("theirs"));
    fake.work(&mut screen);
    assert!(!screen.cx.simulate_close());
    screen.click("button:Save");
    fake.work(&mut screen);
    assert!(screen.sees("button:Save mine"));
    screen.press_button();
    fake.work(&mut screen);
    assert_eq!((fake.read("b").unwrap(), screen.texts()), ("theirs".into(), vec!["1a".into(), "1b".into()]));
}
