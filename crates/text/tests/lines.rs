//! Commands on whole lines: promises that hold for any text and any carets, then examples of the traps.
//!
//! In the examples, `|` is a caret, and `[` and `|` or `|` and `]` are around a selection.

use proptest::prelude::*;
use std::ops::Range;
use text::{Buffer, Change, EditError, Group, MAX_BYTES, Selection};

type Command = fn(&mut Buffer) -> Result<Change, EditError>;

const COMMANDS: &[(&str, Command)] = &[
    ("duplicate", Buffer::duplicate_lines),
    ("delete", Buffer::delete_lines),
    ("move down", |buffer| buffer.move_lines(true)),
    ("move up", |buffer| buffer.move_lines(false)),
    ("indent", |buffer| buffer.indent_lines("  ")),
    ("unindent", |buffer| buffer.unindent_lines("  ")),
    ("comment", |buffer| buffer.toggle_comments(SLASHES, "")),
    ("comment with an end", |buffer| buffer.toggle_comments(&["/*"], "*/")),
    ("break the line", |buffer| buffer.insert_line_break(Group::New)),
    ("start a line below", Buffer::start_line_below),
];

const SLASHES: &[&str] = &["//", "///", "//!"];

fn by_name(name: &str) -> Command {
    COMMANDS.iter().find(|(known, _)| *known == name).unwrap().1
}

fn read(marked: &str) -> Buffer {
    let mut text = String::new();
    let mut selections: Vec<Selection> = Vec::new();
    let mut anchor = None;
    for character in marked.chars() {
        let here = text.len();
        match character {
            '[' => anchor = Some(here),
            ']' => selections.last_mut().unwrap().anchor = here,
            '|' => selections.push(Selection { anchor: anchor.take().unwrap_or(here), head: here }),
            other => text.push(other),
        }
    }
    let mut buffer = Buffer::new(&text).unwrap();
    buffer.set_selections(selections).unwrap();
    buffer
}

fn write(buffer: &Buffer) -> String {
    let mut marked = buffer.text();
    for Selection { anchor, head } in buffer.selections().iter().rev() {
        if anchor > head {
            marked.insert(*anchor, ']');
        }
        marked.insert(*head, '|');
        if anchor < head {
            marked.insert(*anchor, '[');
        }
    }
    marked
}

/// Checks an example with each of the three line endings, and that one undo takes the command back.
#[track_caller]
fn check(name: &str, before: &str, after: &str) {
    // A document with a single line gets LF.
    let endings: &[&str] = if before.contains('\n') { &["\n", "\r\n", "\r"] } else { &["\n"] };
    for ending in endings {
        let (before, after) = (before.replace('\n', ending), after.replace('\n', ending));
        let mut buffer = read(&before);
        by_name(name)(&mut buffer).unwrap();
        assert_eq!(write(&buffer), after, "{name} in {before:?}");
        if buffer.undo().is_some() {
            assert_eq!(write(&buffer), before, "undoing {name}");
        }
    }
}

/// A document with a few carets and selections. Its lines end with `ending`, or with either of LF and CR LF.
fn documents() -> impl Strategy<Value = String> {
    let line =
        prop::sample::select(vec!["", "a", "  b", "\tcé", "    // d", "/// e", "/* f */", " ", "g 😀 h", "  // "]);
    let ending = prop::sample::select(vec![["\n", "\n"], ["\r\n", "\r\n"], ["\r", "\r"], ["\n", "\r\n"]]);
    let lines = prop::collection::vec((line, any::<bool>()), 1..12);
    let places = prop::collection::vec(any::<[prop::sample::Index; 2]>(), 1..5);
    (lines, ending, places, any::<bool>()).prop_map(|(lines, endings, places, only_carets)| {
        let count = lines.len();
        let ended = |(index, (line, which)): (usize, (&str, bool))| {
            [line, if index + 1 < count { endings[usize::from(which)] } else { "" }].concat()
        };
        let text: String = lines.into_iter().enumerate().map(ended).collect();
        let mut buffer = Buffer::new(&text).unwrap();
        let selections = places.into_iter().map(|ends| {
            let [anchor, head] = ends.map(|end| text.floor_char_boundary(end.index(text.len() + 1)));
            Selection { anchor: if only_carets { head } else { anchor }, head }
        });
        buffer.set_selections(selections.collect()).unwrap();
        write(&buffer)
    })
}

proptest! {
    #[test]
    fn one_undo_takes_back_any_command_and_one_redo_repeats_it(document in documents()) {
        let mut buffer = read(&document);
        for (name, command) in COMMANDS {
            let before = write(&buffer);
            let change = command(&mut buffer).unwrap();
            let after = write(&buffer);
            if change.edits.is_empty() {
                prop_assert_eq!(&after, &before, "{} changed nothing", name);
                prop_assert!(buffer.undo().is_none());
                continue;
            }
            buffer.undo().unwrap();
            prop_assert_eq!(&write(&buffer), &before, "undoing {}", name);
            prop_assert!(buffer.undo().is_none(), "{} was more than one step", name);
            buffer.redo().unwrap();
            prop_assert_eq!(&write(&buffer), &after, "redoing {}", name);
            buffer = read(&after);
        }
    }

    #[test]
    fn a_duplicate_can_be_deleted_again(document in documents()) {
        let mut buffer = read(&document);
        let before = buffer.text();
        buffer.duplicate_lines().unwrap();
        prop_assert!(buffer.line_count() > Buffer::new(&before).unwrap().line_count());
        buffer.delete_lines().unwrap();
        prop_assert_eq!(buffer.text(), before);
    }

    #[test]
    fn moved_lines_can_be_moved_back(document in documents(), down: bool) {
        let mut buffer = read(&document);
        let before = (buffer.text(), buffer.selections().to_vec());
        let count = buffer.line_count();
        let change = buffer.move_lines(down).unwrap();
        prop_assert_eq!(buffer.line_count(), count);
        prop_assert_eq!(sorted_lines(&buffer.text()), sorted_lines(&before.0));
        // An empty line that became the last one is now the end of the text, and nothing can move past that.
        let ends_open = |text: &str| !text.ends_with(['\r', '\n']);
        if !change.edits.is_empty() && ends_open(&buffer.text()) == ends_open(&before.0) {
            buffer.move_lines(!down).unwrap();
            prop_assert_eq!(&buffer.text(), &before.0);
            if before.1.iter().all(|one| one.anchor == one.head) {
                prop_assert_eq!(buffer.selections(), before.1);
            }
        }
    }

    #[test]
    fn comments_can_be_taken_away_again(document in documents(), has_end: bool) {
        let mut buffer = read(&document);
        let (signs, end) = if has_end { (["/*"].as_slice(), "*/") } else { (SLASHES, "") };
        let before = buffer.text();
        buffer.toggle_comments(signs, end).unwrap();
        // Otherwise they were comments, and may have been written in another way.
        if buffer.len() > before.len() {
            buffer.toggle_comments(signs, end).unwrap();
            prop_assert_eq!(buffer.text(), before);
        }
    }

    #[test]
    fn indented_lines_can_be_unindented_again(document in documents(), tab: bool) {
        let mut buffer = read(&document);
        let unit = if tab { "\t" } else { "   " };
        let before = buffer.text();
        buffer.indent_lines(unit).unwrap();
        buffer.unindent_lines(unit).unwrap();
        // An empty line stays empty, and nothing else is without an indentation now.
        prop_assert_eq!(buffer.text(), before);
    }
}

fn sorted_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<_> = text.replace("\r\n", "\n").replace('\r', "\n").split('\n').map(String::from).collect();
    lines.sort();
    lines
}

#[test]
fn a_copy_goes_above_and_the_caret_stays_in_the_lower_one() {
    check("duplicate", "a\nb|c\nd", "a\nbc\nb|c\nd");
    check("duplicate", "a\n|b", "a\nb\n|b");
    check("duplicate", "a|", "a\na|");
    check("duplicate", "|", "\n|");
    check("duplicate", "a\n|", "a\n\n|");
    // Two carets in one line do it once, and so do the lines of a selection.
    check("duplicate", "|a|b\nc", "ab\n|a|b\nc");
    check("duplicate", "a[b\nc|d\ne", "ab\ncd\na[b\nc|d\ne");
    check("duplicate", "[a\n|b", "a\n[a\n|b");
    check("duplicate", "|a\nb\n|c", "a\n|a\nb\nc\n|c");
}

#[test]
fn deleting_a_line_takes_one_line_ending_with_it() {
    check("delete", "a\nb|c\nd", "a\n|d");
    check("delete", "a\nb|c", "a|");
    check("delete", "a\n|", "a|");
    check("delete", "ab|c", "|");
    check("delete", "|a\nb\n|c|\nd", "|b\n|d");
    check("delete", "a\n[b\n|c", "a\n|c");
    check("delete", "[a\nb|", "|");
}

#[test]
fn moving_past_the_last_line_neither_loses_nor_adds_a_line_ending() {
    check("move down", "a|b\ncd", "cd\na|b");
    check("move up", "ab\nc|d", "c|d\nab");
    check("move down", "a|b\ncd\n", "cd\na|b\n");
    check("move up", "ab\nc|d\n", "c|d\nab\n");
    check("move down", "a\nb|\n", "a\nb|\n");
    check("move down", "a\nb|", "a\nb|");
    check("move up", "a|\nb", "a|\nb");
    check("move up", "a\n|", "a\n|");
    // The caret after the final line ending is in no line that could move.
    check("move up", "a\nb|\n|", "b|\na\n|");
}

#[test]
fn a_moved_selection_stays_on_its_text() {
    check("move down", "[a\n|b\nc", "b\n[a\n|c");
    check("move up", "a\n[b\n|c", "[b\n|a\nc");
    check("move up", "a\nb\n|c]", "a\n|c]\nb");
    check("move down", "a[b\nc|d\ne\nf", "e\na[b\nc|d\nf");
    // Here there is no line below any more whose start it could reach.
    check("move down", "[a\n|b", "b\n[a|");
}

#[test]
fn several_blocks_move_together_or_not_at_all() {
    check("move down", "|a\nb\n|c\nd\ne", "b\n|a\nd\n|c\ne");
    check("move up", "a\n|b\nc\n|d", "|b\na\n|d\nc");
    check("move down", "|a\nb\n|c", "|a\nb\n|c");
    check("move down", "|a\n|b\nc", "c\n|a\n|b");
}

#[test]
fn only_lines_with_something_in_them_are_indented() {
    check("indent", "[a\n\n  b|\nc", "  [a\n\n    b|\nc");
    check("indent", "[a\n|b", "  [a\n|b");
    check("unindent", "[   a\n b\n\tc\nd|", "[ a\nb\nc\nd|");
    check("unindent", "\t\ta|", "\ta|");
}

#[test]
fn unindenting_in_a_file_with_tabs_takes_up_to_four_spaces() {
    let mut buffer = read("[      a\n\t\tb|");
    buffer.unindent_lines("\t").unwrap();
    assert_eq!(buffer.text(), "  a\n\tb");
}

#[test]
fn lines_are_uncommented_only_if_all_of_them_are_comments() {
    check("comment", "  |a", "  // |a");
    check("comment", "  // |a", "  |a");
    check("comment", "[// a\n\n//b|", "[a\n\nb|");
    check("comment", "[// a\nb|", "// [// a\n// b|");
    check("comment", "[    a\n \n  b|", "[  //   a\n \n  // b|");
    check("comment", "/// a|\n//! b|", "a|\nb|");
    check("comment", "a\n|\nb", "a\n|\nb");
    check("comment", "|a|b\nc", "// |a|b\nc");
}

#[test]
fn a_comment_with_an_end_is_not_put_around_another_one() {
    let name = "comment with an end";
    check(name, "  a|b ", "  /* a|b */ ");
    check(name, "/* a|b */", "a|b");
    check(name, "/*a|b*/", "a|b");
    check(name, "|/**/", "|");
    check(name, "[/* a */\nb|", "[/* a */\nb|");
    check(name, "a| /* b */", "a| /* b */");
    check(name, "/* a| */ b /* c */", "/* a| */ b /* c */");
    check(name, "/* a|", "/* a|");
}

#[test]
fn a_new_line_starts_like_the_one_before() {
    check("break the line", "  a|b", "  a\n  |b");
    check("break the line", "\t a|", "\t a\n\t |");
    check("break the line", "  [a\nb|c", "  \n  |c");
    // Only the blanks before the caret, or the rest of the line would move to the right.
    check("break the line", " |  a", " \n |  a");
    check("break the line", "|  a", "\n|  a");
    check("break the line", "a|\n\tb|", "a\n|\n\tb\n\t|");

    check("start a line below", "  a|b\nc", "  ab\n  |\nc");
    check("start a line below", "  a|b|", "  ab\n  |");
    check("start a line below", "\ta]b\n  c|d".replace(['[', ']'], "").as_str(), "\tab\n  cd\n  |");
}

#[test]
fn enter_belongs_to_the_typing_before_it() {
    let mut buffer = read("  |");
    buffer.insert("a", Group::New).unwrap();
    buffer.insert_line_break(Group::Join).unwrap();
    buffer.insert("b", Group::Join).unwrap();
    assert_eq!(write(&buffer), "  a\n  b|");
    buffer.undo();
    assert_eq!(write(&buffer), "  |");
}

#[test]
fn a_command_that_would_make_the_document_too_large_changes_nothing() {
    let half = " ".repeat(MAX_BYTES / 2);
    for (name, text, carets) in [
        ("duplicate", half.clone() + "a", vec![0]),
        ("break the line", half.clone(), vec![MAX_BYTES / 2]),
        // Each of these carets would get 4 MiB of indentation.
        ("break the line", half + &"a".repeat(MAX_BYTES / 2), (0..100).map(|at| MAX_BYTES / 2 + 2 * at).collect()),
        ("indent", "a\n".repeat(MAX_BYTES / 2), (0..MAX_BYTES).step_by(MAX_BYTES / 2).collect()),
    ] {
        let mut buffer = Buffer::new(&text).unwrap();
        buffer.set_selections(carets.iter().map(|at| Selection { anchor: *at, head: *at }).collect()).unwrap();
        assert_eq!(by_name(name)(&mut buffer), Err(EditError::TooLarge), "{name}");
        assert_eq!((buffer.version(), buffer.len()), (0, text.len()));
    }
}

#[test]
fn the_lines_around_say_what_one_level_of_indentation_is() {
    let unit = |text: &str, line| Buffer::new(text).unwrap().indent_unit(line, "usual");
    assert_eq!(unit("a\n\tb\n", 0), "\t");
    assert_eq!(unit("a\n  b\n    c\nd", 3), "  ");
    assert_eq!(unit("a\r\n    b\r\n\r\n        c", 0), "    ");
    assert_eq!(unit("\t\ta", 0), "\t");
    // Nothing says it: no indentation, only blank lines, a comment, and a line that goes on far to the right.
    for text in ["", "a\nb", "a\n    \nb", "/*\n * a\n */", "f(a,\n             b)"] {
        assert_eq!(unit(text, 0), "usual", "{text:?}");
    }
    // Most votes count, so one line that goes on does not.
    assert_eq!(unit("a(b,\n  c)\na\n    b\na\n    b", 0), "    ");
    assert_eq!(unit("a(b,\n  c)\na\n\tb\na\n\tb", 0), "\t");
    // Lines far away do not count.
    let far = format!("a\n\tb\n{}a\n  b", "a\n".repeat(2000));
    assert_eq!((unit(&far, 0), unit(&far, 2000)), ("\t".into(), "  ".into()));
}

#[test]
fn a_word_is_letters_digits_and_underscores() {
    let buffer = Buffer::new("a_1 e\u{301}x+= b").unwrap();
    let word = |range: Range<usize>| buffer.word(range);
    for range in [0..0, 1..1, 3..3, 0..3, 1..2] {
        assert_eq!(word(range), Some(0..3));
    }
    assert_eq!(word(8..8), Some(4..8));
    assert_eq!((word(9..9), word(0..4), word(9..10)), (None, None, None));
}

/// The places that are found one after the other, each added to the selections.
fn occurrences(marked: &str) -> Vec<usize> {
    let mut buffer = read(marked);
    let mut last = buffer.selections()[0];
    let mut found = Vec::new();
    while let Some(next) = buffer.next_occurrence(last) {
        found.push(next.anchor.min(next.head));
        buffer.set_selections(buffer.selections().iter().copied().chain([next]).collect()).unwrap();
        last = next;
    }
    found
}

#[test]
fn occurrences_are_found_downwards_and_then_from_the_top() {
    assert_eq!(occurrences("a b [a| b a"), [8, 0]);
    assert_eq!(occurrences("[a b| a b"), [4]);
    assert_eq!(occurrences("a|"), []);
}

#[test]
fn a_whole_word_is_only_found_as_a_whole_word() {
    assert_eq!(occurrences("[i| if (i) e_i i"), [6, 13]);
    // This is only a part of a word.
    assert_eq!(occurrences("[i|f (i)"), [4]);
}

/// Selections that touch become one, and then the next text to look for would be longer.
#[test]
fn an_occurrence_never_touches_another_selection() {
    assert_eq!(occurrences("[+|+++-+"), [2, 5]);
    assert_eq!(occurrences("--[--|--"), []);
}

#[test]
fn an_occurrence_is_selected_in_the_same_direction() {
    let buffer = read("|ab] ab");
    assert_eq!(buffer.next_occurrence(buffer.selections()[0]), Some(Selection { anchor: 5, head: 3 }));
}
