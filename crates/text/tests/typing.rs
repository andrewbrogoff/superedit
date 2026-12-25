//! Typing brackets: promises that hold for any text and any carets, then examples of the traps.

mod marked;

use marked::{documents, read, write};
use proptest::prelude::*;
use text::{Buffer, Companion, EditError, Group, MAX_BYTES, Selection};

fn type_bracket(buffer: &mut Buffer, companion: Companion) -> Result<text::Change, EditError> {
    let companions = vec![companion; buffer.selections().len()];
    buffer.type_sign('}', &companions, Group::Join)
}

proptest! {
    #[test]
    fn a_bracket_that_takes_an_indentation_changes_nothing_but_blanks(document in documents(), line in 0..12usize) {
        let mut buffer = read(&document);
        // The interface asks for it only where there is nothing else before the caret.
        let first_in_line = |one: &Selection| {
            let start = one.anchor.min(one.head);
            buffer.characters_before(start).find(|before| *before != ' ' && *before != '\t').is_none_or(|before| before < ' ')
        };
        prop_assume!(buffer.selections().iter().all(first_in_line));
        let line = line % buffer.line_count();
        let wanted = buffer.line(line).unwrap();
        let wanted = &wanted[..wanted.len() - wanted.trim_start_matches([' ', '\t']).len()];

        let mut plain = read(&document);
        type_bracket(&mut plain, Companion::Nothing).unwrap();
        type_bracket(&mut buffer, Companion::IndentationOf(line)).unwrap();
        let without_blanks = |text: String| text.replace([' ', '\t'], "");
        prop_assert_eq!(without_blanks(buffer.text()), without_blanks(plain.text()));
        prop_assert_eq!(buffer.selections().len(), plain.selections().len());
        let first = buffer.selections()[0].head - 1;
        let before: String = buffer.characters_before(first).take_while(|before| !"\r\n".contains(*before)).collect();
        prop_assert_eq!(before.chars().rev().collect::<String>(), wanted);

        buffer.undo().unwrap();
        prop_assert_eq!(write(&buffer), document);
    }
}

#[test]
fn a_closing_bracket_goes_to_the_indentation_of_a_line() {
    let mut buffer = read("  a {\n      |\n");
    type_bracket(&mut buffer, Companion::IndentationOf(0)).unwrap();
    assert_eq!(write(&buffer), "  a {\n  }|\n");
    // What is typed next belongs to the same step.
    buffer.insert(";", Group::Join).unwrap();
    buffer.undo().unwrap();
    assert_eq!(write(&buffer), "  a {\n      |\n");
}

#[test]
fn a_bracket_that_would_make_the_document_too_large_changes_nothing() {
    let mut text = " ".repeat(MAX_BYTES / 2);
    text += "{\n\n";
    let mut buffer = Buffer::new(&text).unwrap();
    let carets = [text.len() - 1, text.len()].map(|place| Selection { anchor: place, head: place });
    buffer.set_selections(carets.to_vec()).unwrap();
    assert_eq!(type_bracket(&mut buffer, Companion::IndentationOf(0)), Err(EditError::TooLarge));
    assert_eq!(buffer.text(), text);
}
