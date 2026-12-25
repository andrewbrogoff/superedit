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

/// The indentation of the lines stays as it was copied.
#[test]
fn pasted_lines_get_the_line_endings_of_the_document() {
    for ending in ["\n", "\r\n", "\r"] {
        for copied in ["\n", "\r\n", "\r"] {
            let mut screen = Screen::open(&format!("  a|{ending}b"));
            screen.cx.write_to_clipboard(ClipboardItem::new_string(["{", "\tc", "    d", ""].join(copied)));
            screen.press("ctrl-v").shows(&format!("  a{{{ending}\tc{ending}    d{ending}|{ending}b"));
            // The same for lines that were copied here, above the line of the caret.
            screen
                .press("up ctrl-c ctrl-v")
                .shows(&format!("  a{{{ending}\tc{ending}    d{ending}|    d{ending}{ending}b"));
        }
    }
}

#[test]
fn pasting_replaces_what_is_selected() {
    let mut screen = Screen::open("[a| [b|");
    screen.press("ctrl-c ctrl-v").shows("a| b|").press("ctrl-z").shows("[a| [b|");
    // With the pasted text selected, the next letter would replace it.
    screen.press("ctrl-shift-z").shows("a| b|");
}

#[test]
fn text_from_another_program_is_spread_if_it_has_a_line_for_each_caret() {
    let mut screen = Screen::open("|.\r\n|.");
    screen.cx.write_to_clipboard(ClipboardItem::new_string("one\r\ntwo".into()));
    screen.press("ctrl-v").shows("one|.\r\ntwo|.");
    screen.press("escape ctrl-v").shows("oneone\r\ntwo|.\r\ntwo.");
    screen.cx.write_to_clipboard(ClipboardItem::new_string("three\n".into()));
    screen.press("ctrl-v").shows("oneone\r\ntwothree\r\n|.\r\ntwo.");

    for ending in ["\n", "\r\n", "\r"] {
        for copied in ["\n", "\r\n", "\r"] {
            // The last line may have an ending or not, and an empty line counts too.
            for last in ["", copied] {
                let mut screen = Screen::open(&format!("|.{ending}|.{ending}|."));
                screen.cx.write_to_clipboard(ClipboardItem::new_string(format!("one{copied}{copied}two{last}")));
                screen.press("ctrl-v").shows(&format!("one|.{ending}|.{ending}two|."));
            }
        }
    }

    // Different endings in one text: the second line is empty.
    let mut screen = Screen::open("|.\n|.");
    screen.cx.write_to_clipboard(ClipboardItem::new_string("one\n\r".into()));
    screen.press("ctrl-v").shows("one|.\n|.");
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
    screen.press("ctrl-c ctrl-v").shows("one\ntwo\ntw|o");
    screen.press("shift-end ctrl-v").shows("one\ntwo\ntwtwo\n|");
}

#[test]
fn pasted_lines_leave_the_carets_in_their_columns() {
    let mut screen = Screen::open("a|b|c");
    screen
        .press("ctrl-c ctrl-v")
        .shows("abc\na|b|c")
        .press("ctrl-z")
        .shows("a|b|c")
        .press("ctrl-shift-z")
        .shows("abc\na|b|c");

    // Two lines at two carets: each gets its own. At three, each gets both.
    let mut screen = Screen::open("on|e\ntw|o\nthree");
    screen.press("ctrl-c ctrl-v").shows("one\non|e\ntwo\ntw|o\nthree");
    let mut screen = Screen::open("on|e\ntw|o\nthree");
    screen
        .press("ctrl-c")
        .hold_ctrl()
        .press("ctrl-down ctrl-v")
        .shows("one\ntwo\non|e\none\ntwo\ntw|o\none\ntwo\nth|ree");
}

#[test]
fn pasted_lines_that_are_too_large_leave_everything_as_it_was() {
    let half = "x".repeat(text::MAX_BYTES / 2 - 1);
    for places in ["a|b|c", "a|\nb|\nc|"] {
        let mut screen = Screen::open(&format!("|{half}\n{half}"));
        screen.press("ctrl-c");
        // One line for each place would fit alone, but not together with what is there.
        let mut other = Screen::open(&format!("{places}\n{half}"));
        other.cx.write_to_clipboard(screen.cx.read_from_clipboard().unwrap());
        other.press("ctrl-v");
        assert!(other.cx.has_pending_prompt());
        assert!(other.marked() == format!("{places}\n{half}"));
    }
}

#[test]
fn copied_lines_can_fill_a_document_exactly() {
    let half = "x".repeat(text::MAX_BYTES / 2 - 1);
    let mut screen = Screen::open(&format!("|{half}\n|{half}\n"));
    screen.press("ctrl-c ctrl-a backspace").shows("|").press("ctrl-v");
    assert!(!screen.cx.has_pending_prompt());
    assert!(screen.text() == format!("{half}\n{half}\n"));
}

/// The lines may come from a document with other line endings.
#[test]
fn pasted_text_gets_the_line_endings_of_the_document() {
    let copied = |marked: &str| {
        let mut screen = Screen::open(marked);
        screen.press("ctrl-c").cx.read_from_clipboard().unwrap()
    };
    for (from, to, expected) in [
        ("on|e\ntwo", "a|\r\n", "one\r\na|\r\n"),
        ("on|e\nt|wo", "a|\r\nb|", "one\r\na|\r\ntwo\r\nb|"),
        ("[a\nb| [c|", "|\r\n|", "a\r\nb|\r\nc|"),
    ] {
        let mut screen = Screen::open(to);
        screen.cx.write_to_clipboard(copied(from));
        screen.press("ctrl-v").shows(expected);
    }
}

/// A CR and an LF that meet in the copied text would be read as a single line ending.
#[test]
fn copied_text_keeps_every_line_whatever_the_line_endings() {
    for (from, expected) in
        [("a|\r|", "a\n\n|"), ("a|\nb|\r|", "a\nb\n\n|"), ("[a\r|x[b|", "a\n\nb|"), ("x\n[a\r|x[b|", "a\n\nb|")]
    {
        let copied = Screen::open(from).press("ctrl-c").cx.read_from_clipboard().unwrap();
        let mut screen = Screen::open("|");
        screen.cx.write_to_clipboard(copied);
        screen.press("ctrl-v").shows(expected);
    }
}

#[test]
fn typing_after_a_paste_is_another_undo_step() {
    let mut screen = Screen::open("[a|");
    screen.press("ctrl-c end").type_text("b").press("ctrl-v").type_text("c").shows("abac|");
    screen.press("ctrl-z").shows("aba|").press("ctrl-z").shows("ab|").press("ctrl-z").shows("a|");
}
