//! Moving the caret with the keyboard.
//!
//! In these examples `|` is a caret, `[ab>` is a selection made forwards and `<ab]` one made backwards.

use Motion::*;
use proptest::prelude::*;
use text::{Buffer, Group, Motion, Selection};

/// Makes a document from an example.
fn open(example: &str) -> Buffer {
    let mut text = String::new();
    let mut selections = Vec::new();
    let mut start = 0;
    for character in example.chars() {
        let here = text.len();
        match character {
            '|' => selections.push(Selection { anchor: here, head: here }),
            '[' | '<' => start = here,
            '>' => selections.push(Selection { anchor: start, head: here }),
            ']' => selections.push(Selection { anchor: here, head: start }),
            _ => text.push(character),
        }
    }
    let mut buffer = Buffer::new(&text).unwrap();
    buffer.set_selections(selections).unwrap();
    buffer
}

/// Turns a document back into an example.
fn show(buffer: &Buffer) -> String {
    let mut example = buffer.text();
    for selection in buffer.selections().iter().rev() {
        let Selection { anchor, head } = *selection;
        if anchor == head {
            example.insert(head, '|');
        } else {
            example.insert(anchor.max(head), if anchor < head { '>' } else { ']' });
            example.insert(anchor.min(head), if anchor < head { '[' } else { '<' });
        }
    }
    example
}

/// Checks where one motion leads, without Shift.
fn check(examples: &[(&str, Motion, &str)]) {
    for (before, motion, after) in examples {
        let mut buffer = open(before);
        buffer.move_selections(*motion, false);
        assert_eq!(show(&buffer), *after, "{motion:?} from {before:?}");
    }
}

/// Checks a row of motions, one after the other.
fn check_row(start: &str, extend: bool, steps: &[(Motion, &str)]) {
    let mut buffer = open(start);
    for (motion, after) in steps {
        buffer.move_selections(*motion, extend);
        assert_eq!(show(&buffer), *after, "after {motion:?}");
    }
}

#[test]
fn left_and_right_go_over_what_looks_like_one_character() {
    for character in ["a", "é", "e\u{301}", "😀", "👨‍👩‍👧", "🇩🇪", "\r\n", "\n", "\u{feff}"] {
        let (before, after) = (format!("|{character}b"), format!("{character}|b"));
        check(&[(&before, Right, &after), (&after, Left, &before)]);
    }
    check(&[("|ab", Left, "|ab"), ("ab|", Right, "ab|"), ("|", Left, "|"), ("|", Right, "|")]);
}

#[test]
fn a_visible_character_is_not_split_where_the_rope_splits_its_pieces() {
    // The rope keeps about a thousand bytes together, so somewhere in here each of these crosses into the next piece.
    for character in ["👨‍👩‍👧", "🇩🇪", "e\u{301}", "\r\n", "क्षि"] {
        for shift in 0..4 {
            let text = "x".repeat(shift) + &character.repeat(500);
            let mut buffer = Buffer::new(&text).unwrap();
            buffer.move_selections(End, false);
            for count in (0..500).rev() {
                buffer.move_selections(Left, false);
                assert_eq!(buffer.selections()[0].head, shift + count * character.len(), "left over {character:?}");
            }
            for count in 1..=500 {
                buffer.move_selections(Right, false);
                assert_eq!(buffer.selections()[0].head, shift + count * character.len(), "right over {character:?}");
            }
        }
    }
}

#[test]
fn word_motions_stop_at_words_symbols_and_line_edges() {
    let right = [
        "|let  été_1 +=x;  \r\n\r\n  b",
        "let|  été_1 +=x;  \r\n\r\n  b",
        "let  été_1| +=x;  \r\n\r\n  b",
        "let  été_1 +=|x;  \r\n\r\n  b",
        "let  été_1 +=x|;  \r\n\r\n  b",
        "let  été_1 +=x;|  \r\n\r\n  b",
        "let  été_1 +=x;  |\r\n\r\n  b",
        "let  été_1 +=x;  \r\n|\r\n  b",
        "let  été_1 +=x;  \r\n\r\n|  b",
        "let  été_1 +=x;  \r\n\r\n  b|",
        "let  été_1 +=x;  \r\n\r\n  b|",
    ];
    for pair in right.windows(2) {
        check(&[(pair[0], WordRight, pair[1])]);
    }
    let left = [
        "a\n  let  x +=y|",
        "a\n  let  x +=|y",
        "a\n  let  x |+=y",
        "a\n  let  |x +=y",
        "a\n  |let  x +=y",
        "a\n|  let  x +=y",
        "a|\n  let  x +=y",
        "|a\n  let  x +=y",
        "|a\n  let  x +=y",
    ];
    for pair in left.windows(2) {
        check(&[(pair[0], WordLeft, pair[1])]);
    }
    // A combining accent belongs to its letter, so it does not end the word.
    check(&[("|re\u{301}sume\u{301} x", WordRight, "re\u{301}sume\u{301}| x")]);
}

#[test]
fn line_and_document_motions() {
    check(&[
        ("ab\r\n cd|e\r\nf", LineStart, "ab\r\n |cde\r\nf"),
        ("ab\r\n |cde\r\nf", LineStart, "ab\r\n| cde\r\nf"),
        ("ab\r\n| cde\r\nf", LineStart, "ab\r\n |cde\r\nf"),
        ("\t | a", LineStart, "|\t  a"),
        ("a|b\n", LineStart, "|ab\n"),
        ("|ab\n", LineStart, "|ab\n"),
        ("a\n  |\nb", LineStart, "a\n|  \nb"),
        ("a\n|  \nb", LineStart, "a\n|  \nb"),
        ("a\n  |", LineStart, "a\n|  "),
        ("  a|b\n c|\n|", LineStart, "  |ab\n |c\n|"),
        ("  \u{301}a|", LineStart, " | \u{301}a"), // The accent belongs to the second blank.
        ("ab\r\n c|de\r\nf", LineEnd, "ab\r\n cde|\r\nf"),
        ("a|b\n", LineEnd, "ab|\n"),
        ("|\nx", LineEnd, "|\nx"),
        ("ab\nc|d", LineEnd, "ab\ncd|"),
        ("ab\nc|d", Start, "|ab\ncd"),
        ("a|b\ncd", End, "ab\ncd|"),
    ]);
}

#[test]
fn up_and_down_return_to_their_column_after_a_shorter_line() {
    check_row(
        "abc|d\nx\nefgh",
        false,
        &[
            (Down, "abcd\nx|\nefgh"),
            (Down, "abcd\nx\nefg|h"),
            (Down, "abcd\nx\nefgh|"),
            (Up, "abcd\nx|\nefgh"),
            (Up, "abc|d\nx\nefgh"),
            (Up, "|abcd\nx\nefgh"),
            (Down, "abcd\nx|\nefgh"),
            // Any other motion chooses a new column.
            (Left, "abcd\n|x\nefgh"),
            (Down, "abcd\nx\n|efgh"),
        ],
    );
}

#[test]
fn an_edit_or_a_click_forgets_the_column_even_if_the_caret_ends_where_it_was() {
    type Action = fn(&mut Buffer);
    let edit: Action = |buffer| {
        buffer.insert("y", Group::New).unwrap();
        buffer.delete(Left, Group::Join);
    };
    let click: Action = |buffer| buffer.set_selections(buffer.selections().to_vec()).unwrap();
    for action in [edit, click] {
        let mut buffer = open("abc|d\nx\nefgh");
        buffer.move_selections(Down, false);
        action(&mut buffer);
        buffer.move_selections(Down, false);
        assert_eq!(show(&buffer), "abcd\nx\ne|fgh");
    }
}

#[test]
fn an_empty_list_of_selections_changes_nothing() {
    let mut buffer = open("abc|d\nx\nefgh");
    buffer.move_selections(Down, false);
    buffer.set_selections(Vec::new()).unwrap();
    assert_eq!(show(&buffer), "abcd\nx|\nefgh");
    buffer.move_selections(Down, false);
    assert_eq!(show(&buffer), "abcd\nx\nefg|h");
}

#[test]
fn each_caret_remembers_its_own_column_even_when_two_others_meet() {
    check_row(
        "a|b|c\nabc|d\n\nabcd\nabcd",
        false,
        &[
            (Down, "abc\na|b|cd\n|\nabcd\nabcd"),
            (Down, "abc\nabcd\n|\nabc|d\nabcd"),
            (Down, "abc\nabcd\n\nab|cd\nabc|d"),
        ],
    );
}

#[test]
fn pages_stop_at_the_first_and_last_line() {
    check_row(
        "ab\nab\na|b\nab\nab",
        false,
        &[
            (PageDown(1), "ab\nab\nab\na|b\nab"),
            (PageDown(9), "ab\nab\nab\nab\na|b"),
            (PageDown(9), "ab\nab\nab\nab\nab|"),
            (PageUp(2), "ab\nab\na|b\nab\nab"),
            (PageUp(9), "a|b\nab\nab\nab\nab"),
            (PageUp(9), "|ab\nab\nab\nab\nab"),
        ],
    );
}

#[test]
fn vertical_motions_do_not_stop_inside_a_visible_character() {
    check(&[("ab|c\nae\u{301}x", Down, "abc\na|e\u{301}x"), ("ab|c\na\u{301}\nx", Down, "abc\na\u{301}|\nx")]);
}

#[test]
fn shift_grows_and_shrinks_a_selection() {
    check_row(
        "ab|cd\nef",
        true,
        &[(Right, "ab[c>d\nef"), (Left, "ab|cd\nef"), (Left, "a<b]cd\nef"), (End, "ab[cd\nef>"), (Up, "ab|cd\nef")],
    );
    // With Shift, the caret moves from where it is, not from the far edge of the selection.
    check_row("ab\n<cd\nef]\ngh", true, &[(Down, "ab\ncd\n<ef]\ngh"), (Down, "ab\ncd\nef[\n>gh")]);
}

#[test]
fn without_shift_a_selection_collapses_to_its_edge() {
    check(&[
        ("a[bc>d", Left, "a|bcd"),
        ("a<bc]d", Left, "a|bcd"),
        ("a[bc>d", Right, "abc|d"),
        ("a<bc]d", Right, "abc|d"),
        ("ab\nc[d\ne>f\ngh", Up, "a|b\ncd\nef\ngh"),
        ("ab\nc<d\ne]f\ngh", Down, "ab\ncd\nef\ng|h"),
        ("ab\nc[d\ne>f\ngh", PageUp(1), "a|b\ncd\nef\ngh"),
        ("ab\nc<d\ne]f\ngh", PageDown(1), "ab\ncd\nef\ng|h"),
        ("a b[c d>e", WordRight, "a bc de|"),
    ]);
}

#[test]
fn selections_that_meet_become_one_and_keep_their_direction() {
    let mut buffer = open("a|bc|d|");
    buffer.move_selections(Right, true);
    assert_eq!(show(&buffer), "a[b>c[d>");
    buffer.move_selections(Right, true);
    assert_eq!(show(&buffer), "a[bcd>");

    let mut buffer = open("ab|cd|");
    buffer.move_selections(Start, true);
    assert_eq!(show(&buffer), "<abcd]");
    // Touching counts as meeting, so one place is never in two selections.
    assert_eq!(show(&open("[ab>|cd")), "[ab>cd");
    assert_eq!(show(&open("|<ab]cd")), "<ab]cd");
    assert_eq!(show(&open("<ab]|cd")), "<ab]cd");
    assert_eq!(show(&open("|[ab>cd")), "[ab>cd");
}

#[test]
fn delete_removes_selections_and_one_motion_from_each_caret() {
    for (before, motion, after) in [
        ("a|b\r\n|c[de>f", Left, "|b|c|f"),
        ("a|b[cd>\r\n", Right, "a|\r\n"),
        ("one tw|o thr|ee", WordLeft, "one |o |ee"),
        ("one t|w|o", WordLeft, "one |o"),
        ("|", Left, "|"),
    ] {
        let mut buffer = open(before);
        buffer.delete(motion, Group::New);
        assert_eq!(show(&buffer), after, "{motion:?} from {before:?}");
    }

    // A vertical motion aims for the remembered column, as it does when the caret moves.
    let mut buffer = open("abc|d\nx\nefgh");
    buffer.move_selections(Down, false);
    buffer.delete(Up, Group::New);
    assert_eq!(show(&buffer), "abc|\nefgh");
}

/// Which flags belong together depends on all the flags before them. Counting those again for each flag would take minutes.
#[test]
fn a_word_motion_over_a_very_long_row_of_flags_is_fast() {
    let mut buffer = Buffer::new(&"🇺🇸".repeat(100_000)).unwrap();
    buffer.move_selections(WordRight, false);
    assert_eq!(buffer.selections()[0].head, buffer.len());
    buffer.move_selections(WordLeft, false);
    assert_eq!(buffer.selections()[0].head, 0);
}

/// Moves in a text that is shown in rows. In these examples `/` stands where a row starts in the middle of a line.
#[test]
fn a_long_line_is_moved_through_by_rows() {
    let check_rows = |start: &str, extend: bool, steps: &[(Motion, &str)]| {
        let is_mark = |character: &char| "|[]<>".contains(*character);
        let plain: String = start.chars().filter(|character| !is_mark(character)).collect();
        let breaks: Vec<_> = plain.match_indices('/').enumerate().map(|(before, (at, _))| at - before).collect();
        let mut buffer = open(&start.replace('/', ""));
        for (motion, after) in steps {
            // Only those of the line that is asked for, as an editor would.
            buffer.move_selections_in_rows(*motion, extend, |buffer, line| {
                let is_there = |at: &usize| buffer.point(*at).unwrap().line == line;
                breaks.iter().copied().filter(is_there).collect::<Vec<_>>()
            });
            assert_eq!(show(&buffer), after.replace('/', ""), "after {motion:?}");
        }
    };
    check_rows(
        "ab|c /def /g\nhij /kl",
        false,
        &[
            (Down, "abc /de|f /g\nhij /kl"),
            (Down, "abc /def /g|\nhij /kl"),
            (Down, "abc /def /g\nhi|j /kl"),
            (Down, "abc /def /g\nhij /kl|"),
            (Up, "abc /def /g\nhi|j /kl"),
            (PageUp(2), "abc /de|f /g\nhij /kl"),
            (PageUp(9), "ab|c /def /g\nhij /kl"),
            (Up, "|abc /def /g\nhij /kl"),
            (PageDown(9), "abc /def /g\nhij /kl|"),
            (LineStart, "abc /def /g\nhij /|kl"),
            (LineStart, "abc /def /g\n|hij /kl"),
            (LineEnd, "abc /def /g\nhij| /kl"),
            (LineEnd, "abc /def /g\nhij /kl|"),
            (LineEnd, "abc /def /g\nhij /kl|"),
            (LineStart, "abc /def /g\nhij /|kl"),
            (Left, "abc /def /g\nhij| /kl"),
            (LineStart, "abc /def /g\n|hij /kl"),
            // Behind the space would be the next row already.
            (LineEnd, "abc /def /g\nhij| /kl"),
            (Up, "abc /def /g|\nhij /kl"),
            (Up, "abc /def| /g\nhij /kl"),
            (Start, "|abc /def /g\nhij /kl"),
        ],
    );
    check_rows("ab|c /def", true, &[(Down, "ab[c /de>f"), (LineEnd, "ab[c /def>"), (LineStart, "ab[c />def")]);
}

/// A row and a line differ in one thing: the caret does not go to the end of a row, because the next one starts there.
fn rows_are_like_lines(pieces: &[(usize, bool)], from: usize, motions: &[Motion]) {
    const PIECES: [&str; 6] = ["a", " ", "e\u{301}", "👨‍👩‍👧", "\n", "\r\n"];
    let (mut text, mut lines) = (String::new(), String::new());
    let (mut places, mut breaks) = (vec![(0, 0)], Vec::new());
    let mut can_break = false; // Both rows need something in them.
    for &(piece, breaks_before) in pieces {
        let is_ending = piece >= 4;
        if can_break && breaks_before && !is_ending {
            breaks.push(text.len());
            lines.push('\n');
            places.pop(); // The place at a break is the one after it.
            places.push((text.len(), lines.len()));
        }
        text += PIECES[piece];
        lines += PIECES[piece];
        places.push((text.len(), lines.len()));
        can_break = !is_ending;
    }
    let caret = |offset| vec![Selection { anchor: offset, head: offset }];
    let (mut in_rows, mut in_lines) = (Buffer::new(&text).unwrap(), Buffer::new(&lines).unwrap());
    let start = places[from % places.len()];
    in_rows.set_selections(caret(start.0)).unwrap();
    in_lines.set_selections(caret(start.1)).unwrap();
    for &motion in motions {
        in_rows.move_selections_in_rows(motion, false, |buffer, line| {
            breaks.iter().copied().filter(|&at| buffer.point(at).unwrap().line == line).collect::<Vec<_>>()
        });
        in_lines.move_selections(motion, false);
        let reached = in_lines.selections()[0].head;
        let last = places.partition_point(|place| place.1 <= reached) - 1;
        assert_eq!(in_rows.selections()[0].head, places[last].0, "{motion:?} in {lines:?}");
    }
}

proptest! {
    #[test]
    fn moving_by_rows_is_like_moving_by_lines(
        pieces in prop::collection::vec((0..6_usize, prop::bool::weighted(0.3)), 0..40),
        from in any::<usize>(),
        motions in prop::collection::vec(prop_oneof![Just(Up), Just(Down), (1..5_u32).prop_map(PageUp), (1..5_u32).prop_map(PageDown)], 1..12),
    ) {
        rows_are_like_lines(&pieces, from, &motions);
    }
}
