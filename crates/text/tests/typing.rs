//! Typing brackets and quotes: promises that hold for any text and any carets, then examples of the traps.

mod marked;

use marked::{documents, read, write};
use proptest::prelude::*;
use text::{Buffer, Companion, Edit, EditError, Group, MAX_BYTES, Motion, Selection};

/// Types as the interface does in code, where every bracket is closed.
fn type_all(buffer: &mut Buffer, text: &str) {
    for sign in text.chars() {
        let companion = match sign {
            '(' => Companion::Closing(")"),
            '{' => Companion::Closing("}"),
            // The interface sees that this one is inside a string.
            '"' if buffer.characters_before(buffer.selections()[0].head).next() == Some('\\') => Companion::Nothing,
            '"' => Companion::Closing("\""),
            _ => Companion::Nothing,
        };
        buffer.type_sign(sign, &vec![companion; buffer.selections().len()], Group::Join).unwrap();
    }
}

fn backspace(buffer: &mut Buffer) {
    buffer.backspace(|_, _| false, Group::Join);
}

fn type_bracket(buffer: &mut Buffer, companion: Companion) -> Result<text::Change, EditError> {
    let companions = vec![companion; buffer.selections().len()];
    buffer.type_sign('}', &companions, Group::Join)
}

/// Code whose brackets and quotes are all closed.
fn balanced() -> impl Strategy<Value = String> {
    let leaf =
        prop::sample::select(vec!["a", "é", " ", "", "\\\\ ", "\"b\"", "\"\"", "\"\\\"\""]).prop_map(String::from);
    leaf.prop_recursive(4, 30, 4, |inner| {
        let inside = prop::collection::vec(inner, 0..4).prop_map(|parts| parts.concat());
        (inside, any::<bool>())
            .prop_map(|(inside, round)| if round { format!("({inside})") } else { format!("{{{inside}}}") })
    })
}

proptest! {
    /// Whoever types without looking at the screen gets what they typed.
    #[test]
    fn typing_closed_brackets_gives_exactly_those(document in documents(), typed in balanced()) {
        let mut buffer = read(&document);
        // Typed brackets go around a selection.
        let carets = buffer.selections().iter().map(|one| Selection { anchor: one.head, head: one.head }).collect();
        buffer.set_selections(carets).unwrap();
        let before = write(&buffer);
        type_all(&mut buffer, &typed);
        prop_assert_eq!(write(&buffer), before.replace('|', &format!("{typed}|")));
        if !typed.is_empty() {
            buffer.undo().unwrap();
        }
        prop_assert_eq!(write(&buffer), before);
    }

    #[test]
    fn brackets_go_around_what_is_selected(document in documents()) {
        let mut buffer = read(&document);
        let old = buffer.selections().to_vec();
        let mut expected = buffer.text();
        for one in old.iter().rev() {
            expected.insert(one.anchor.max(one.head), ')');
            expected.insert(one.anchor.min(one.head), '(');
        }
        type_all(&mut buffer, "(");
        prop_assert_eq!(buffer.text(), expected);
        // The same text is selected, in the same direction.
        let moved: Vec<_> = old.iter().enumerate().map(|(index, one)| [one.anchor, one.head].map(|end| end + 2 * index + 1)).collect();
        prop_assert_eq!(buffer.selections().iter().map(|one| [one.anchor, one.head]).collect::<Vec<_>>(), moved);
        buffer.undo().unwrap();
        prop_assert_eq!(write(&buffer), document);
    }

    #[test]
    fn backspace_takes_back_what_a_bracket_brought(document in documents(), count in 1..4usize) {
        let mut buffer = read(&document);
        let carets = buffer.selections().iter().map(|one| Selection { anchor: one.head, head: one.head }).collect();
        buffer.set_selections(carets).unwrap();
        let before = write(&buffer);
        type_all(&mut buffer, &"(".repeat(count));
        for _ in 0..count {
            backspace(&mut buffer);
        }
        prop_assert_eq!(write(&buffer), before);
    }

    /// Whatever happened before, only a real pair is taken together, and only a real closing bracket is stepped over.
    #[test]
    fn what_is_remembered_is_true(text in "[a()\\\\]{0,6}", actions in prop::collection::vec(0..10usize, 1..40)) {
        let mut buffer = Buffer::new(&text).unwrap();
        for action in actions {
            let (before, caret) = (buffer.text(), buffer.selections()[0].head);
            match action {
                0..=2 => type_all(&mut buffer, "("),
                3 | 4 => {
                    let change = buffer.type_sign(')', &[Companion::Nothing], Group::Join).unwrap();
                    prop_assert!(change.removed == [""] || change.removed == [")"], "{:?}", change);
                    prop_assert_eq!(&change.edits, &[Edit { range: caret..caret + change.removed[0].len(), insert: ")".into() }]);
                }
                5 => type_all(&mut buffer, "a"),
                6 => {
                    let change = buffer.backspace(|_, _| false, Group::Join);
                    let is_pair = change.removed == ["()"] && change.edits[0].range == (caret.max(1) - 1..caret + 1);
                    prop_assert!(is_pair || change.edits.iter().all(|edit| edit.range == (caret - 1..caret)), "{before} {change:?}");
                }
                7 => drop(buffer.delete(Motion::Right, Group::Join)),
                8 => buffer.move_selections(Motion::Left, false),
                _ => buffer.move_selections(Motion::Right, false),
            }
        }
        while buffer.undo().is_some() {}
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

/// Types some signs, and compares the text and the carets.
#[track_caller]
fn check(before: &str, typed: &str, after: &str) -> Buffer {
    let mut buffer = read(before);
    type_all(&mut buffer, typed);
    assert_eq!(write(&buffer), after, "{typed} in {before}");
    buffer
}

#[test]
fn only_a_bracket_that_came_by_itself_is_stepped_over() {
    check("|", "(a", "(a|)");
    check("|", "(a)", "(a)|");
    check("(a|)", ")", "(a)|)");
    check("|", "(\"a\")b", "(\"a\")b|");
    // Behind a `\` it is part of the string.
    check("|", "\"\\\"", "\"\\\"|\"");
    check("|", "\"\\\\\"", "\"\\\\\"|");
    // One caret steps over its bracket, and the other one types one.
    let mut buffer = check("|", "(a", "(a|)");
    buffer.set_selections(vec![Selection { anchor: 0, head: 0 }, Selection { anchor: 2, head: 2 }]).unwrap();
    type_all(&mut buffer, ")");
    assert_eq!(write(&buffer), ")|(a)|");
}

#[test]
fn a_caret_that_leaves_the_brackets_forgets_them() {
    let mut buffer = check("|", "(ab", "(ab|)");
    buffer.move_selections(Motion::Left, false);
    buffer.move_selections(Motion::Right, false);
    type_all(&mut buffer, ")");
    assert_eq!(write(&buffer), "(ab)|", "it never left them");
    let mut buffer = check("|", "(", "(|)");
    buffer.move_selections(Motion::Right, false);
    buffer.move_selections(Motion::Left, false);
    backspace(&mut buffer);
    assert_eq!(write(&buffer), "|)");
}

#[test]
fn backspace_takes_only_empty_pairs() {
    let mut buffer = check("|", "(a", "(a|)");
    buffer.move_selections(Motion::Left, false);
    backspace(&mut buffer);
    assert_eq!(write(&buffer), "|a)");
    // The interface knows pairs from the tree of the code.
    let mut buffer = read("(|) é| [a|");
    buffer.backspace(|buffer, caret| buffer.characters_before(caret).next() == Some('('), Group::Join);
    assert_eq!(write(&buffer), "| | |");
}

/// As in Python, where a longer text starts with three quotes.
#[test]
fn several_closing_signs_can_come_at_once() {
    let open = || {
        let mut buffer = read("\"\"|");
        buffer.type_sign('"', &[Companion::Closing("\"\"\"")], Group::New).unwrap();
        assert_eq!(write(&buffer), "\"\"\"|\"\"\"");
        buffer
    };
    let mut buffer = open();
    for expected in ["\"\"\"\"|\"\"", "\"\"\"\"\"|\"", "\"\"\"\"\"\"|"] {
        buffer.type_sign('"', &[Companion::Nothing], Group::Join).unwrap();
        assert_eq!(write(&buffer), expected);
    }
    let mut buffer = open();
    backspace(&mut buffer);
    assert_eq!(write(&buffer), "\"\"|");
}
