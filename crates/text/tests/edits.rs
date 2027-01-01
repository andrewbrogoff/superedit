//! Editing, undo and saving: random sessions compared with a simple model, then the exact rules users rely on.

mod model;

use proptest::prelude::*;
use text::{Buffer, Change, Edit, EditError, Group, MAX_BYTES, Motion, Selection};

fn caret(offset: usize) -> Selection {
    Selection { anchor: offset, head: offset }
}

fn insertion(offset: usize, insert: &str) -> Edit {
    Edit { range: offset..offset, insert: insert.into() }
}

/// A document with a caret at each of these offsets.
fn with_carets(text: &str, offsets: &[usize]) -> Buffer {
    let mut buffer = Buffer::new(text).unwrap();
    buffer.set_selections(offsets.iter().map(|offset| caret(*offset)).collect()).unwrap();
    buffer
}

proptest! {
    #[test]
    fn a_random_session_matches_a_plain_string(bytes in prop::collection::vec(any::<u8>(), 0..600)) {
        model::run(&bytes);
    }
}

proptest! {
    // One document is enough, and a list this long is not worth making shorter when it fails.
    #![proptest_config(ProptestConfig { cases: 1, max_shrink_iters: 0, ..ProptestConfig::default() })]

    /// The promise of milestone 2, on one document that lives through all 10,000 edits.
    #[test]
    fn ten_thousand_edits_undo_to_the_original_and_redo_to_the_end(
        original in "[a-z😀é\r\n]{0,200}",
        edits in prop::collection::vec((any::<[prop::sample::Index; 4]>(), "[a-zé😀\r\n]{0,8}", any::<bool>()), 10_000),
    ) {
        let mut buffer = Buffer::new(&original).unwrap();
        let mut plain = original.clone();
        for (places, insert, join) in edits {
            let mut places = places.map(|place| plain.floor_char_boundary(place.index(plain.len() + 1)));
            places.sort();
            // Keep the document small by never removing much less than is added.
            let edits = vec![
                Edit { range: places[0]..places[1].min(plain.ceil_char_boundary(places[0] + 9)), insert: insert.clone() },
                insertion(places[2], &insert),
            ];
            for edit in edits.iter().rev() {
                plain.replace_range(edit.range.clone(), &edit.insert);
            }
            buffer.edit(edits, if join { Group::Join } else { Group::New }).unwrap();
        }
        prop_assert_eq!(buffer.text(), plain.clone());
        loop {
            let expected = buffer.state_before();
            if buffer.undo().is_none() {
                break;
            }
            prop_assert_eq!(buffer.state(), expected);
        }
        prop_assert_eq!(buffer.text(), original);
        while buffer.redo().is_some() {}
        prop_assert_eq!(buffer.text(), plain);
    }
}

#[test]
fn typing_at_many_carets_is_one_undo_step() {
    let mut buffer = with_carets("one\ntwo\nthree", &[3, 7, 13]);
    buffer.insert(";", Group::New).unwrap();
    buffer.insert("!", Group::Join).unwrap();
    assert_eq!(buffer.text(), "one;!\ntwo;!\nthree;!");
    let change = buffer.undo().unwrap();
    assert_eq!(buffer.text(), "one\ntwo\nthree");
    assert_eq!(buffer.selections(), [caret(3), caret(7), caret(13)]);
    // The journal and the syntax colours get only what changed, not everything between the first and last caret.
    let edits = [3..5, 9..11, 17..19].map(|range| Edit { range, insert: String::new() }).to_vec();
    assert_eq!(change, Change { before: 2, after: 3, edits, removed: vec![";!".into(); 3] });
}

#[test]
fn typing_after_the_caret_moved_is_a_new_step_even_if_asked_to_join() {
    type Interruption = fn(&mut Buffer);
    let interruptions: [Interruption; 4] = [
        |buffer| buffer.move_selections(Motion::Left, false),
        |buffer| buffer.set_selections(vec![caret(0)]).unwrap(),
        |buffer| buffer.mark_saved(buffer.state()),
        |buffer| {
            buffer.undo();
            buffer.redo();
        },
    ];
    for interrupt in interruptions {
        let mut buffer = Buffer::new("").unwrap();
        buffer.insert("ab", Group::New).unwrap();
        interrupt(&mut buffer);
        buffer.insert("c", Group::Join).unwrap();
        buffer.undo();
        assert_eq!(buffer.text(), "ab");
    }
}

#[test]
fn an_input_method_composition_is_one_step_though_it_moves_the_caret() {
    let mut buffer = with_carets("x", &[1]);
    let compose = |range, insert: &str| vec![Edit { range, insert: insert.into() }];
    buffer.edit(compose(1..1, "k"), Group::New).unwrap();
    buffer.edit(compose(1..2, "か"), Group::Join).unwrap();
    buffer.set_selections(vec![caret(1)]).unwrap();
    buffer.edit(compose(1..4, "蚊"), Group::Join).unwrap();
    assert_eq!(buffer.text(), "x蚊");
    buffer.undo();
    assert_eq!((buffer.text().as_str(), buffer.selections()), ("x", [caret(1)].as_slice()));
}

#[test]
fn a_new_edit_drops_what_could_be_redone_but_a_key_without_effect_does_not() {
    let mut buffer = Buffer::new("").unwrap();
    buffer.insert("a", Group::New).unwrap();
    buffer.undo();
    buffer.delete(Motion::Left, Group::New);
    buffer.insert("", Group::New).unwrap();
    assert!(buffer.redo().is_some());
    buffer.undo();
    buffer.insert("b", Group::New).unwrap();
    assert!(buffer.redo().is_none());
    assert_eq!(buffer.text(), "b");
}

#[test]
fn a_file_with_a_zero_would_not_open_again_so_none_gets_in() {
    let mut buffer = Buffer::new("").unwrap();
    buffer.insert("a\0\r\nb", Group::New).unwrap();
    assert_eq!(buffer.text(), "a\nb");
}

#[test]
fn forgetting_the_history_changes_nothing_else() {
    let mut buffer = Buffer::new("a").unwrap();
    for text in ["b", "c", "d"] {
        buffer.insert(text, Group::New).unwrap();
    }
    buffer.undo();
    buffer.mark_saved(buffer.state());
    let before = (buffer.text(), buffer.version(), buffer.state(), buffer.selections().to_vec());
    buffer.forget_history();
    assert_eq!((buffer.text(), buffer.version(), buffer.state(), buffer.selections().to_vec()), before);
    assert!(!buffer.is_dirty() && buffer.state_before() == buffer.state());
    assert_eq!((buffer.undo(), buffer.redo()), (None, None));

    // Undo leads back to this text, and it is still the saved one.
    buffer.insert("e", Group::New).unwrap();
    assert!(buffer.is_dirty() && buffer.state_before() == before.2);
    buffer.undo();
    assert!(!buffer.is_dirty() && buffer.text() == before.0);
}

#[test]
fn undoing_and_redoing_to_the_saved_text_is_clean() {
    let mut buffer = Buffer::new("").unwrap();
    buffer.insert("a", Group::New).unwrap();
    buffer.mark_saved(1);
    let mut dirty = vec![buffer.is_dirty()];
    buffer.insert("b", Group::Join).unwrap();
    dirty.push(buffer.is_dirty());
    buffer.undo();
    dirty.push(buffer.is_dirty());
    buffer.undo();
    dirty.push(buffer.is_dirty());
    buffer.redo();
    dirty.push(buffer.is_dirty());
    assert_eq!(dirty, [false, true, false, true, false]);
}

#[test]
fn a_save_that_finishes_after_more_typing_leaves_the_document_dirty() {
    let mut buffer = Buffer::new("").unwrap();
    for letter in ["a", "b", "c"] {
        buffer.insert(letter, Group::New).unwrap();
    }
    buffer.mark_saved(2);
    assert!(buffer.is_dirty());
    buffer.undo();
    assert!(!buffer.is_dirty());
    assert_eq!(buffer.saved_state(), buffer.state());
}

#[test]
fn edits_leave_selections_on_the_text_they_were_on() {
    let selected = |anchor, head| Selection { anchor, head };
    for (before, edit, after) in [
        // Text added in front, such as an import, pushes a selection along. Its direction stays.
        (selected(9, 6), insertion(0, "abc"), selected(12, 9)),
        // A completion replaces the word before the caret.
        (caret(5), Edit { range: 0..5, insert: "help".into() }, caret(4)),
        // Renaming the word the caret is in: the caret stays as far into it as it was, or goes to the end of a shorter one.
        (caret(8), Edit { range: 6..11, insert: "planet".into() }, caret(8)),
        (caret(10), Edit { range: 6..11, insert: "sea".into() }, caret(9)),
        (caret(6), Edit { range: 6..11, insert: "sea".into() }, caret(6)),
        // Never inside a character of the new text.
        (caret(8), Edit { range: 6..11, insert: "a😀".into() }, caret(7)),
        // Text added behind changes nothing.
        (selected(1, 4), insertion(5, "!"), selected(1, 4)),
        // Also right behind it, or the next letter would replace it. A caret has nothing before it that could be kept apart.
        (selected(1, 4), insertion(4, "!"), selected(1, 4)),
        (selected(4, 1), insertion(4, "!"), selected(4, 1)),
        (selected(4, 1), insertion(1, "!"), selected(5, 2)),
        (caret(4), insertion(4, "!"), caret(5)),
        // What replaces the end of it stays selected.
        (selected(1, 4), Edit { range: 3..4, insert: "123".into() }, selected(1, 6)),
    ] {
        let mut buffer = Buffer::new("hello world").unwrap();
        buffer.set_selections(vec![before]).unwrap();
        buffer.edit(vec![edit.clone()], Group::New).unwrap();
        assert_eq!(buffer.selections(), [after], "{before:?} after {edit:?}");
        buffer.undo().unwrap();
        assert_eq!(buffer.selections(), [before], "undo of {edit:?}");
        buffer.redo().unwrap();
        assert_eq!(buffer.selections(), [after], "redo of {edit:?}");
    }
}

#[test]
fn enter_and_paste_use_the_line_ending_of_the_document() {
    for ending in ["\n", "\r\n", "\r"] {
        let mut buffer = with_carets(&format!("a{ending}b"), &[0]);
        buffer.insert("1\n2\r\n3\r4", Group::New).unwrap();
        assert_eq!(buffer.text(), format!("1{ending}2{ending}3{ending}4a{ending}b"));
    }
    let mut buffer = Buffer::new("").unwrap();
    buffer.insert("\r\n", Group::New).unwrap();
    assert_eq!(buffer.text(), "\n");
}

#[test]
fn an_edit_never_leaves_a_caret_between_cr_and_lf() {
    let mut buffer = with_carets("a\rx\nb", &[3]);
    buffer.delete(Motion::Left, Group::New);
    assert_eq!((buffer.text().as_str(), buffer.selections()), ("a\r\nb", [caret(1)].as_slice()));
    buffer.set_selections(vec![Selection { anchor: 0, head: 2 }]).unwrap();
    assert_eq!(buffer.selections(), [Selection { anchor: 0, head: 1 }]);
}

#[test]
fn refused_edits_say_why_and_change_nothing() {
    let mut buffer = Buffer::new("a😀").unwrap();
    let edit = |range| Edit { range, insert: "x".into() };
    #[expect(clippy::reversed_empty_ranges, reason = "a broken language server could send one")]
    let refused = [
        (vec![edit(5..6)], EditError::OutOfBounds),
        (vec![edit(1..0)], EditError::OutOfBounds),
        (vec![edit(0..2)], EditError::NotCharBoundary),
        (vec![edit(3..5)], EditError::NotCharBoundary),
        (vec![edit(1..5), edit(0..5)], EditError::Overlap),
    ];
    for (edits, error) in refused {
        assert_eq!(buffer.edit(edits, Group::New), Err(error));
    }
    assert_eq!(buffer.set_selections(vec![caret(6)]), Err(EditError::OutOfBounds));
    assert_eq!(buffer.set_selections(vec![caret(2)]), Err(EditError::NotCharBoundary));
    assert_eq!((buffer.text().as_str(), buffer.version(), buffer.selections()), ("a😀", 0, [caret(0)].as_slice()));
}

#[test]
fn a_document_can_be_exactly_the_largest_size_and_not_one_byte_more() {
    let largest = "x".repeat(MAX_BYTES);
    assert_eq!(Buffer::new(&(largest.clone() + "x")).err(), Some(EditError::TooLarge));
    let mut buffer = Buffer::new(&largest).unwrap();
    assert_eq!(buffer.insert("x", Group::New), Err(EditError::TooLarge));
    assert_eq!(buffer.edit(vec![insertion(0, "x")], Group::New), Err(EditError::TooLarge));

    // Replacing counts what goes away: six selected bytes make room for two at each of three carets.
    let pairs = [0, 10, 20].map(|start| Selection { anchor: start, head: start + 2 });
    buffer.set_selections(pairs.to_vec()).unwrap();
    assert_eq!(buffer.insert("abc", Group::New), Err(EditError::TooLarge));
    buffer.insert("ab", Group::New).unwrap();
    let swap = |insert: &str| vec![Edit { range: 0..2, insert: insert.into() }];
    assert_eq!(buffer.edit(swap("abc"), Group::New), Err(EditError::TooLarge));
    buffer.edit(swap("cd"), Group::New).unwrap();
    assert_eq!(buffer.len(), MAX_BYTES);

    // A paste counts as it will be in the document, where these line ends take half the space.
    let mut buffer = Buffer::new("").unwrap();
    buffer.insert(&"\r\n".repeat(MAX_BYTES), Group::New).unwrap();
    assert_eq!(buffer.len(), MAX_BYTES);
}

#[test]
fn a_line_follows_its_first_and_last_letters_between_states() {
    let mut buffer = Buffer::new("first\r\n  second\nthird").unwrap();
    let old = buffer.state();
    buffer.edit(vec![insertion(0, "前\n"), insertion(9, "😀\r\n")], Group::New).unwrap();
    let new = buffer.state();
    assert_eq!(buffer.line_between(1, old, new), Some(3));
    assert_eq!(buffer.line_between(3, new, old), Some(1));
    assert_eq!(buffer.line_between(2, new, old), None);
    assert_eq!(buffer.line_between(20, old, new), None);
    buffer.undo().unwrap();
    assert_eq!(buffer.line_between(1, old, new), Some(3));
    assert_eq!(buffer.line_between(3, new, old), Some(1));
    buffer.edit(vec![Edit { range: 7..16, insert: String::new() }], Group::New).unwrap();
    assert_eq!(buffer.line_between(1, old, buffer.state()), None);
    assert_eq!(buffer.line_between(3, new, buffer.state()), None);
    assert_eq!(buffer.line_between(1, buffer.state(), new), None);
}

#[test]
fn a_split_or_partly_replaced_line_is_not_a_whole_line() {
    let mut buffer = Buffer::new("first last").unwrap();
    buffer.edit(vec![insertion(5, "\n")], Group::New).unwrap();
    assert_eq!(buffer.line_between(0, 0, buffer.state()), None);
    buffer.undo().unwrap();
    buffer.edit(vec![Edit { range: 9..10, insert: "!".into() }], Group::New).unwrap();
    assert_eq!(buffer.line_between(0, 0, buffer.state()), None);
}
