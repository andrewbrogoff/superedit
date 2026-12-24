//! Typing, deleting, undo, and the message for a document that would grow too large.

use crate::screen::Screen;
use std::time::Duration;

const PAUSE: Duration = Duration::from_secs(1);

#[test]
fn typed_text_replaces_every_selection() {
    let mut screen = Screen::open("a|\n[b|c\n|d]");
    screen.type_text("xY").shows("axY|\nxY|c\nxY|");
    screen.press("enter").shows("axY\n|\nxY\n|c\nxY\n|");
    screen.press("tab").shows("axY\n    |\nxY\n    |c\nxY\n    |");
}

#[test]
fn enter_keeps_the_line_endings_of_the_document() {
    Screen::open("a|b\r\nc").press("enter").shows("a\r\n|b\r\nc");
}

#[test]
fn each_way_to_delete_works_at_every_caret() {
    let cases = [
        ("backspace", "one tw|\n|"),
        ("shift-backspace", "one tw|\n|"),
        ("delete", "one two|"),
        ("ctrl-backspace", "one |\n|"),
        ("ctrl-delete", "one two|"),
    ];
    for (key, expected) in cases {
        let mut screen = Screen::open("one two|\nx|");
        screen.press(key);
        // Deleting forward joins the lines, and the second caret is at the end of the text.
        let expected = if key.ends_with("delete") { "one two|x|" } else { expected };
        assert_eq!(screen.marked(), expected, "{key}");
    }
}

#[test]
fn typing_without_a_pause_is_one_undo_step() {
    let mut screen = Screen::open("|");
    screen.type_text("one").press("enter").type_text("tw");
    screen.wait(PAUSE - Duration::from_millis(1)).type_text("o").wait(PAUSE).type_text("three");
    screen.press("ctrl-z").shows("one\ntwo|").press("ctrl-z").shows("|");
    screen.press("ctrl-shift-z").shows("one\ntwo|").press("ctrl-shift-z").shows("one\ntwothree|");
    screen.press("ctrl-shift-z").shows("one\ntwothree|");
}

/// If both were one step, it would take a letter in and out again, and undoing it would seem to do nothing.
#[test]
fn typing_and_deleting_are_separate_undo_steps() {
    let mut screen = Screen::open("|");
    screen.type_text("abc").press("backspace backspace").shows("a|");
    screen.press("ctrl-z").shows("abc|").press("ctrl-z").shows("|");

    // Delete does nothing at the end of the text, but must not count as an edit that Backspace can join.
    let mut screen = Screen::open("|");
    screen.type_text("a").press("delete backspace").shows("|");
    screen.press("ctrl-z").shows("a|").press("ctrl-z").shows("|");
}

#[test]
fn moving_the_caret_starts_a_new_undo_step() {
    let mut screen = Screen::open("|");
    screen.type_text("ab").press("left").type_text("c").shows("ac|b");
    screen.press("ctrl-z").shows("a|b").press("ctrl-z").shows("|");
}

#[test]
fn a_text_that_is_too_large_is_refused_with_a_message() {
    let full = "x".repeat(text::MAX_BYTES - 1);
    let mut screen = Screen::open(&format!("{full}|"));
    screen.type_text("a");
    assert!(!screen.cx.has_pending_prompt(), "exactly 8 MiB is allowed");
    screen.type_text("b");
    assert!(screen.cx.has_pending_prompt());
    assert_eq!(screen.text().len(), text::MAX_BYTES);
    screen.cx.simulate_prompt_answer("OK");
    screen.press("ctrl-z").shows(&format!("{full}|"));
}
