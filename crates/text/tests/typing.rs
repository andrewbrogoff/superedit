//! Typing brackets and quotes: promises that hold for any text and any carets, then examples of the traps.

mod marked;

use marked::{documents, read, write};
use proptest::prelude::*;
use text::{Buffer, Change, Companion, EditError, Group, MAX_BYTES, Selection, Typed};

/// Types a sign that does the same at every selection.
fn type_sign(buffer: &mut Buffer, sign: char, companion: Companion, indentation_of: Option<usize>) -> Change {
    let typed = vec![Typed { companion, indentation_of }; buffer.selections().len()];
    buffer.type_sign(sign, &typed, Group::Join).unwrap()
}

proptest! {
    /// What each selection becomes is written down here a second time, in the short form with marks.
    #[test]
    fn a_sign_does_at_each_selection_what_it_should(document in documents(), companions in prop::collection::vec(0..3usize, 5)) {
        let companions = companions.into_iter().map(|which| {
            [Companion::Nothing, Companion::Closing("/#"), Companion::Itself][which]
        });
        let mut buffer = read(&document);
        let text = buffer.text();
        let typed: Vec<_> = companions
            .take(buffer.selections().len())
            .map(|companion| Typed { companion, indentation_of: None })
            .collect();

        let (mut expected, mut done) = (String::new(), 0);
        for (one, typed) in buffer.selections().iter().zip(&typed) {
            let (start, end) = (one.anchor.min(one.head), one.anchor.max(one.head));
            if start < done {
                continue; // The one before it has gone over the same sign.
            }
            expected += &text[done..start];
            expected += &match typed.companion {
                Companion::Closing(closing) if one.anchor < one.head => format!("/[{}|{closing}", &text[start..end]),
                Companion::Closing(closing) if one.anchor > one.head => format!("/|{}]{closing}", &text[start..end]),
                Companion::Closing(closing) => format!("/|{closing}"),
                _ => "".into(),
            };
            done = end;
            if !matches!(typed.companion, Companion::Closing(_)) {
                let blanks = text[end..].len() - text[end..].trim_start_matches([' ', '\t']).len();
                if typed.companion == Companion::Itself && text[end + blanks..].starts_with('/') {
                    expected += &text[end..end + blanks];
                    done += blanks + 1;
                }
                expected += "/|";
            }
        }
        expected += &text[done..];

        let change = buffer.type_sign('/', &typed, Group::Join).unwrap();
        prop_assert_eq!(write(&buffer), expected);
        if !change.edits.is_empty() {
            buffer.undo().unwrap();
            prop_assert_eq!(write(&buffer), document);
        }
        prop_assert_eq!(buffer.text(), text);
    }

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
        type_sign(&mut plain, '}', Companion::Nothing, None);
        type_sign(&mut buffer, '}', Companion::Nothing, Some(line));
        let without_blanks = |text: String| text.replace([' ', '\t'], "");
        prop_assert_eq!(without_blanks(buffer.text()), without_blanks(plain.text()));
        prop_assert_eq!(buffer.selections().len(), plain.selections().len());
        let first = buffer.selections()[0].head - 1;
        let before: String = buffer.characters_before(first).take_while(|before| !"\r\n".contains(*before)).collect();
        prop_assert_eq!(before.chars().rev().collect::<String>(), wanted);

        buffer.undo().unwrap();
        prop_assert_eq!(write(&buffer), document);
    }

    /// The text can be read from anywhere in pieces, also from inside a character.
    #[test]
    fn the_pieces_of_a_text_are_the_text(count in 0..2000usize, from in 0..9000usize) {
        let text = "é😀b\n".repeat(count);
        let buffer = Buffer::new(&text).unwrap();
        let mut read = text.as_bytes().get(..from).unwrap_or(text.as_bytes()).to_vec();
        while read.len() < text.len() {
            let piece = buffer.piece_at(read.len());
            prop_assert!(!piece.is_empty());
            read.extend(piece);
        }
        prop_assert_eq!(read, text.as_bytes());
        prop_assert!(buffer.piece_at(usize::MAX).is_empty());
    }
}

#[test]
fn a_closing_bracket_goes_to_the_indentation_of_a_line() {
    let mut buffer = read("  a {\n      |\n");
    type_sign(&mut buffer, '}', Companion::Nothing, Some(0));
    assert_eq!(write(&buffer), "  a {\n  }|\n");
    // What is typed next belongs to the same step.
    buffer.insert(";", Group::Join).unwrap();
    buffer.undo().unwrap();
    assert_eq!(write(&buffer), "  a {\n      |\n");

    // So does one that is there already.
    let mut buffer = read("  a {\n      |}\n");
    type_sign(&mut buffer, '}', Companion::Itself, Some(0));
    assert_eq!(write(&buffer), "  a {\n  }|\n");
    // Also from another place in the blanks before it, and with two carets there.
    for before in ["  a {\n|      }\n", "  a {\n |     }\n", "  a {\n |  |   }\n"] {
        let mut buffer = read(before);
        type_sign(&mut buffer, '}', Companion::Itself, Some(0));
        assert_eq!(write(&buffer), "  a {\n  }|\n", "{before:?}");
    }
    let mut buffer = read("(\n |  )\n");
    assert_eq!(type_sign(&mut buffer, ')', Companion::Itself, None).edits, []);
    assert_eq!(write(&buffer), "(\n   )|\n");
    // It is at its place now, so nothing changes any more.
    let mut buffer = read("  a {\n  |}\n");
    assert_eq!(type_sign(&mut buffer, '}', Companion::Itself, Some(0)).edits, []);
    assert_eq!(write(&buffer), "  a {\n  }|\n");
}

#[test]
fn a_bracket_that_would_make_the_document_too_large_changes_nothing() {
    let mut text = " ".repeat(MAX_BYTES / 2);
    text += "{\n\n";
    let mut buffer = Buffer::new(&text).unwrap();
    let carets = [text.len() - 1, text.len()].map(|place| Selection { anchor: place, head: place });
    buffer.set_selections(carets.to_vec()).unwrap();
    let typed = [Typed { companion: Companion::Nothing, indentation_of: Some(0) }; 2];
    assert_eq!(buffer.type_sign('}', &typed, Group::Join), Err(EditError::TooLarge));
    assert_eq!(buffer.text(), text);
}

/// Whoever types `(a);` pressed no key that moves the caret, so Undo takes all of it back.
#[test]
fn stepping_over_a_sign_is_part_of_typing() {
    let mut buffer = read("|");
    type_sign(&mut buffer, '(', Companion::Closing(")"), None);
    buffer.insert("a", Group::Join).unwrap();
    let change = type_sign(&mut buffer, ')', Companion::Itself, None);
    assert_eq!((change.edits, change.before), (vec![], change.after));
    assert_eq!(write(&buffer), "(a)|");
    buffer.insert(";", Group::Join).unwrap();
    buffer.undo().unwrap();
    assert_eq!(write(&buffer), "|");

    // Redo steps over it again.
    let mut buffer = read("|)");
    buffer.insert("a", Group::Join).unwrap();
    type_sign(&mut buffer, ')', Companion::Itself, None);
    buffer.undo().unwrap();
    buffer.redo().unwrap();
    assert_eq!(write(&buffer), "a)|");
}

#[test]
fn a_new_step_that_begins_with_stepping_over_a_sign_takes_nothing_older_back() {
    let itself = [Typed { companion: Companion::Itself, indentation_of: None }];
    for is_click in [true, false] {
        let mut buffer = read("|)");
        buffer.insert("a", Group::Join).unwrap();
        if is_click {
            buffer.set_selections(buffer.selections().to_vec()).unwrap();
        }
        // After a pause, the interface asks for a new step.
        buffer.type_sign(')', &itself, if is_click { Group::Join } else { Group::New }).unwrap();
        buffer.insert(";", Group::Join).unwrap();
        buffer.insert("b", Group::Join).unwrap();
        buffer.undo().unwrap();
        assert_eq!(write(&buffer), "a)|");
        buffer.undo().unwrap();
        assert_eq!(write(&buffer), "|)");
        buffer.redo().unwrap();
        assert_eq!(write(&buffer), "a|)");
    }
}

#[test]
fn backspace_takes_what_closes_the_deleted_sign_too() {
    let mut buffer = read("(|) é| [a|");
    let closing_behind = |buffer: &Buffer, caret| usize::from(buffer.characters_before(caret).next() == Some('('));
    buffer.backspace("  ", closing_behind, Group::Join);
    assert_eq!(write(&buffer), "| | |");
}

#[test]
fn backspace_goes_back_a_level_where_only_blanks_are_before_the_caret() {
    for (unit, before, after) in [
        ("    ", "        |a", "    |a"),
        ("    ", "    |", "|"),
        ("    ", "      |", "    |"),
        ("  ", "     |", "    |"),
        ("    ", "  |    a", "|    a"),
        ("    ", "a    |", "a   |"),
        ("    ", "\t\t|a", "\t|a"),
        ("    ", "\t      |a", "\t    |a"),
        ("\t", "\t\t|", "\t|"),
        ("\t", "  |", " |"),
        ("    ", "a\r\n|", "a|"),
        ("    ", "    |\n[    |a\n      |b", "|\n|a\n    |b"),
    ] {
        let mut buffer = read(before);
        buffer.backspace(unit, |_, _| 0, Group::Join);
        assert_eq!(write(&buffer), after, "{before:?} by {unit:?}");
    }
}

/// A random session found this. What the second caret takes away must not hold the first one.
#[test]
fn a_caret_that_has_gone_over_a_sign_stays_where_the_text_is() {
    let mut buffer = read("|)a|)");
    let typed = [None, Some(0)].map(|indentation_of| Typed { companion: Companion::Itself, indentation_of });
    buffer.type_sign(')', &typed, Group::New).unwrap();
    assert_eq!(write(&buffer), ")|)|");
}
