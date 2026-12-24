//! Copy, cut and paste, above all with several carets.

use crate::screen::Screen;
use gpui::ClipboardItem;

fn clipboard(screen: &Screen) -> String {
    screen.cx.read_from_clipboard().unwrap().text().unwrap()
}

#[test]
fn several_selections_are_pasted_one_per_caret() {
    let mut screen = Screen::open("[one|\n[two\nthree|\n|four]");
    screen.press("ctrl-c");
    assert_eq!(clipboard(&screen), "one\ntwo\nthree\nfour");
    screen.press("end").type_text("-").press("ctrl-v").shows("one-one|\ntwo\nthree-two\nthree|\nfour-four|");
    screen.press("ctrl-z").shows("one-|\ntwo\nthree-|\nfour-|");
}

#[test]
fn at_another_number_of_carets_each_gets_everything() {
    let mut screen = Screen::open("[a| [b|");
    screen.press("ctrl-x").shows("| |").press("escape ctrl-v").shows("a\nb| ");
    let mut screen = Screen::open("[a| [b| |");
    screen.press("ctrl-c end ctrl-v").shows("a b a\nb\n|");
}

#[test]
fn pasting_replaces_what_is_selected() {
    let mut screen = Screen::open("[a| [b|");
    screen.press("ctrl-c ctrl-v").shows("a| b|").press("ctrl-z").shows("[a| [b|");
}

#[test]
fn text_from_another_program_is_spread_if_it_has_a_line_for_each_caret() {
    let mut screen = Screen::open("|.\r\n|.");
    screen.cx.write_to_clipboard(ClipboardItem::new_string("one\r\ntwo".into()));
    screen.press("ctrl-v").shows("one|.\r\ntwo|.");
    screen.press("escape ctrl-v").shows("oneone\r\ntwo|.\r\ntwo.");
    screen.cx.write_to_clipboard(ClipboardItem::new_string("three\n".into()));
    screen.press("ctrl-v").shows("oneone\r\ntwothree\r\n|.\r\ntwo.");
}

#[test]
fn a_paste_that_is_too_large_keeps_the_selections() {
    let full = format!("[a| [b|{}", "x".repeat(text::MAX_BYTES - 3));
    let mut screen = Screen::open(&full);
    screen.cx.write_to_clipboard(ClipboardItem::new_string("one\ntwo".into()));
    screen.press("ctrl-v");
    assert!(screen.cx.has_pending_prompt());
    assert!(screen.marked() == full, "the text or its selections were changed");
}

#[test]
fn an_empty_clipboard_pastes_nothing() {
    Screen::open("[a|").press("ctrl-v").shows("[a|");
}

#[test]
fn without_a_selection_whole_lines_are_copied_and_pasted_above() {
    let mut screen = Screen::open("o|n|e\ntwo\nth|ree");
    screen.press("ctrl-c");
    assert_eq!(clipboard(&screen), "one\nthree\n");
    screen.press("ctrl-x").shows("|two\n|");

    let mut screen = Screen::open("one\ntw|o");
    screen.press("ctrl-c ctrl-v").shows("one\ntwo\n|two");
    screen.press("shift-end ctrl-v").shows("one\ntwo\ntwo\n|");
}

#[test]
fn typing_after_a_paste_is_another_undo_step() {
    let mut screen = Screen::open("[a|");
    screen.press("ctrl-c end").type_text("b").press("ctrl-v").type_text("c").shows("abac|");
    screen.press("ctrl-z").shows("aba|").press("ctrl-z").shows("ab|").press("ctrl-z").shows("a|");
}
