//! Long lines in several rows: where they break, and that the caret, the mouse, selections and scrolling follow the rows.

use crate::painted::{Painted, paint, paint_wrapped, rows};
use crate::screen::{CARET, COLUMN, LINE, STRIP, Screen};
use gpui::{ClipboardItem, Modifiers, ScrollDelta, ScrollEvent, point, px, size};
use proptest::prelude::*;
use std::collections::{HashMap, HashSet};
use ui::Language;
use unicode_segmentation::UnicodeSegmentation;

/// A window with room for this many columns of text beside a line number of one digit.
fn width(columns: usize) -> f32 {
    (4 + columns) as f32 * COLUMN + CARET + 0.1
}

fn open_with(marked: &str, columns: usize, rows: f32) -> Screen {
    let mut screen = Screen::with(marked, None, size(px(width(columns)), px(rows * LINE)));
    screen.editor.update(&mut screen.cx, |editor, cx| {
        editor.wraps = true;
        cx.notify();
    });
    screen
}

/// Opens a text in rows of ten columns.
fn open(marked: &str) -> Screen {
    open_with(marked, 10, 10.0)
}

fn painted(text: &str) -> Vec<String> {
    let rows = rows(&paint_wrapped("", text, None, width(10)));
    rows.iter().map(|row| row.trim_end().into()).collect()
}

#[test]
fn a_long_line_goes_on_below_and_has_one_number() {
    assert_eq!(painted("one two three eleven\nfive"), [" 1  one two", "    three", "    eleven", " 2  five"]);
    // A word that is too long for a row is cut where the row is full.
    assert_eq!(painted("a abcdefghijklm"), [" 1  a", "    abcdefghij", "    klm"]);
    // Exactly as wide as the window.
    assert_eq!(painted("abcdefghij\n"), [" 1  abcdefghij", " 2"]);
    // The caret must fit behind the last character too.
    let narrower = rows(&paint_wrapped("", "abcdefghij", None, width(10) - 1.0));
    assert_eq!(narrower, [" 1  abcdefghi", "    j"]);
    // A tab counts as wide as it can be. An emoji is two columns wide, and never cut in two.
    assert_eq!(painted("ab\tcdefg"), [" 1  ab  cdef", "    g"]);
    assert_eq!(painted("😀😀😀😀😀😀").len(), 2);
    assert_eq!(painted("abcdefghie\u{301}j"), [" 1  abcdefghi", "    e\u{301}j"]);
}

#[test]
fn without_it_a_line_is_cut_off_at_the_edge() {
    assert_eq!(rows(&paint("one two three eleven\nfive", None, width(10)))[1], " 2  five");
}

#[test]
fn the_colours_stay_with_their_words() {
    let look = |painted: Vec<Painted>| -> Vec<_> {
        let text = painted.into_iter().filter(|painted| painted.column >= 4);
        text.map(|painted| (painted.character, painted.colour)).collect()
    };
    let code = "let a = \"text with words\"; // more of it";
    let wide = look(paint(code, Some(Language::Rust), width(80)));
    assert_eq!(look(paint_wrapped("", code, Some(Language::Rust), width(10))), wide);
}

#[test]
fn the_keys_go_from_row_to_row() {
    let mut screen = open("one two three |eleven\nfive");
    assert_eq!(screen.carets(), [(2, 0)]);
    screen.press("end").shows("one two three eleven|\nfive");
    screen.press("up").shows("one two three| eleven\nfive");
    assert_eq!(screen.carets(), [(1, 5)]);
    screen.press("up home").shows("|one two three eleven\nfive");
    // The place behind the space is the start of the next row, so this is before it.
    screen.press("end").shows("one two| three eleven\nfive");
    assert_eq!(screen.carets(), [(0, 7)]);
    // From there on, both keys are about the whole line.
    screen.press("end").shows("one two three eleven|\nfive");
    screen.press("home").shows("one two three |eleven\nfive");
    screen.press("home end").shows("one two| three eleven\nfive");
    screen.press("right").shows("one two |three eleven\nfive");
    assert_eq!(screen.carets(), [(1, 0)]);
    screen.press("shift-down").shows("one two [three |eleven\nfive");
    screen.press("down").shows("one two three eleven\n|five");
    screen.press("left up").shows("one two three| eleven\nfive");
}

#[test]
fn the_mouse_finds_the_row() {
    let mut screen = open("|one two three eleven\nfive");
    let clicks = [
        ((1, 1.1), "one two t|hree eleven\nfive"),
        ((2, 9.0), "one two three eleven|\nfive"),
        ((3, 2.0), "one two three eleven\nfi|ve"),
        // Not behind the space, because that is a place in the next row.
        ((0, 9.5), "one two| three eleven\nfive"),
        ((1, 9.5), "one two three| eleven\nfive"),
    ];
    for ((row, column), expected) in clicks {
        let place = screen.place(row, column);
        // The caret is where the click was.
        assert_eq!(screen.click(place, Modifiers::none()).shows(expected).carets()[0].0, row);
    }
    let place = screen.place(1, 2.0);
    screen.clicks(place, 2).shows("one two [three| eleven\nfive");
    screen.clicks(place, 3).shows("[one two three eleven\n|five");
    let (from, to) = (screen.place(0, 4.0), screen.place(2, 2.0));
    screen.mouse_down(from, 1, Modifiers::none()).drag(to).mouse_up(to).shows("one [two three el|even\nfive");
}

#[test]
fn a_selection_covers_only_what_is_selected_in_each_row() {
    let mut screen = open("one [two three eleven\nfi|ve");
    // Behind `eleven`, the line ending is selected too.
    assert_eq!(screen.selections(), [(0, 4, 4), (1, 0, 6), (2, 0, 7), (3, 0, 2)]);
}

#[test]
fn the_line_of_the_caret_is_marked_in_all_its_rows() {
    let marked = |text: &str| {
        let mut rows: Vec<_> =
            paint_wrapped("", text, None, width(10)).into_iter().map(|one| (one.line, one.behind)).collect();
        rows.dedup();
        rows
    };
    let behind = marked("one two three eleven\nfive");
    assert!(behind[0].1 == behind[1].1 && behind[1].1 == behind[2].1 && behind[2].1 != behind[3].1, "{behind:?}");
}

#[test]
fn the_view_scrolls_by_rows_and_follows_the_caret() {
    let mut screen = open_with("|one two three four five six\nseven eight nine\nten", 10, 3.0);
    // The rows: `one two`, `three`, `four five`, `six`, `seven`, `eight nine`, `ten`.
    screen.press("down down");
    assert_eq!(screen.carets(), [(2, 0)]);
    screen.press("down").shows("one two three four five |six\nseven eight nine\nten");
    assert_eq!(screen.carets(), [(2, 0)]);
    screen.press("ctrl-end");
    assert_eq!(screen.carets(), [(2, 3)]);
    screen.press("pageup").shows("one two three four five six|\nseven eight nine\nten");
    assert_eq!(screen.carets(), [(0, 3)]);
    screen.press("ctrl-home");
    assert_eq!(screen.carets(), [(0, 0)]);
    let position = screen.place(0, 0.0);
    let mut scroll = |rows: f32, caret: &[(i32, i32)]| {
        let delta = ScrollDelta::Pixels(point(px(-300.0), px(-rows * LINE)));
        screen.send(ScrollEvent { position, delta, ..Default::default() });
        assert_eq!(screen.carets(), caret, "after {rows}");
    };
    scroll(1.0, &[]);
    scroll(-1.0, &[(0, 0)]);
    // It stops at both ends, and there is nothing to see beside the rows.
    scroll(100.0, &[]);
    screen.press("ctrl-end");
    assert_eq!(screen.carets(), [(2, 3)]);
}

#[test]
fn a_row_out_of_view_has_no_place_although_its_line_is_in_view() {
    let mut screen = open_with("|one two three four five six seven", 10, 3.0);
    let position = screen.place(0, 0.0);
    screen.send(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.0), px(-LINE))), ..Default::default() });
    // The first letter of each of the rows `one two`, `three`, `four five`, `six seven`.
    let mut in_view = |letter| screen.system(move |system| system.bounds_for_range(letter..letter + 1)).is_some();
    assert_eq!([0, 8, 14, 24].map(&mut in_view), [false, true, true, true]);
    screen.press("ctrl-home");
    let mut in_view = |letter| screen.system(move |system| system.bounds_for_range(letter..letter + 1)).is_some();
    assert_eq!([0, 8, 14, 24].map(&mut in_view), [true, true, true, false]);
}

#[test]
fn a_very_long_line_is_shown_to_its_end() {
    let line = "x".repeat(30_005);
    let mut screen = open(&format!("{line}|\nb"));
    assert_eq!(screen.press("left right").carets(), [(9, 5)]);
    screen.type_text("ab").shows(&format!("{line}ab|\nb"));
    assert_eq!(screen.carets(), [(9, 7)]);
    // What is behind the caret is the same as before.
    screen.press("left").type_text("c").shows(&format!("{line}ac|b\nb"));
    screen.press("backspace end").shows(&format!("{line}ab|\nb"));
    screen.press("pageup up");
    assert_eq!(screen.marked().find('|'), Some(30_007 - 11 * 10));
    screen.press("down home home");
    assert_eq!(screen.marked().find('|'), Some(0));
}

/// The text with a caret at each of these places, which are never inside a character.
fn with_carets(text: &str, places: &[prop::sample::Index]) -> String {
    let edges: Vec<_> = text.grapheme_indices(true).map(|(start, _)| start).collect();
    let mut places: Vec<_> = places.iter().map(|place| *place.get(&edges)).collect();
    places.sort();
    places.dedup();
    let mut marked = text.to_owned();
    places.into_iter().rev().for_each(|place| marked.insert(place, '|'));
    marked
}

/// Where the rows of the whole text start.
fn starts(screen: &mut Screen, columns: usize) -> Vec<usize> {
    resize(screen, columns, 10_000.0);
    let text = screen.text();
    let mut starts: Vec<usize> = Vec::new();
    for row in 0.. {
        let place = screen.place(row, 0.1);
        let start = screen.system(move |system| system.character_index_for_point(place)).unwrap();
        if starts.last() == Some(&start) {
            break; // This is below the last row.
        }
        starts.push(start);
    }
    // In bytes. The input method counts in the units of UTF-16.
    let mut passed = 0;
    let offsets = text.char_indices().map(|(at, character)| {
        passed += character.len_utf16();
        (passed - character.len_utf16(), at)
    });
    let offsets: HashMap<_, _> = offsets.collect();
    starts.iter().map(|start| offsets.get(start).copied().unwrap_or(text.len())).collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]

    /// Only the rows near an edit are measured again in a line of this length. In a wider window, it can be too few of them until one begins
    /// where an old one did.
    #[test]
    fn rows_after_edits_are_those_of_a_new_window(
        words in prop::collection::vec(prop::sample::select(
            vec!["a", "some", "words,", "(that)", "are-joined", "漢字", "x = 1;", "\t", "😀", "🇩🇪🇫🇷", "👩‍👩‍👧", "e\u{301}e"],
        ), 4000..5000),
        carets in prop::collection::vec(any::<prop::sample::Index>(), 1..4),
        keys in prop::collection::vec(prop::sample::select(
            vec!["x", "space", "enter", "ctrl-z", "ctrl-backspace", "shift-down x", "ctrl-right", "down"],
        ), 1..6),
        columns in prop::sample::select(vec![10, 23]),
    ) {
        let mut edited = open_with(&with_carets(&words.join(" "), &carets), columns, 10.0);
        for key in keys {
            edited.press(key);
        }
        let mut new = open_with(&format!("|{}", edited.text()), columns, 10.0);
        prop_assert_eq!(starts(&mut edited, columns), starts(&mut new, columns));
    }

    /// Here, all rows to the end would be others after an edit. Those near it are, also behind the last of several carets. And no character
    /// is ever cut, although another half of a flag makes other pairs of all that follow it.
    #[test]
    fn rows_near_edits_are_right_in_a_text_that_repeats_itself(
        pieces in prop::collection::vec(prop::sample::select(vec!["x", "word ", "🇩🇪", "👩‍👩‍👧", "e\u{301}"]), 1..3),
        carets in prop::collection::vec(any::<prop::sample::Index>(), 1..4),
        typed in prop::sample::select(vec!["y", " ", "🇩"]),
        columns in prop::sample::select(vec![10, 23, 60]),
    ) {
        let text: String = pieces.iter().map(|piece| piece.repeat(20_000 / piece.len())).collect();
        let mut edited = open_with(&with_carets(&text, &carets), columns, 10.0);
        edited.type_text(typed);
        let (text, last) = (edited.text(), edited.marked().rfind('|').unwrap() + 1 - edited.marked().matches('|').count());
        let (rows, new) = (starts(&mut edited, columns), starts(&mut open_with(&format!("|{text}"), columns, 10.0), columns));
        let near = new.partition_point(|start| *start <= last) + 100;
        prop_assert_eq!(&rows[..near.min(rows.len())], &new[..near.min(new.len())]);
        prop_assert!((new.len()..=new.len() + 1).contains(&rows.len()), "only one row is shorter");
        let edges: HashSet<_> = text.grapheme_indices(true).map(|(start, _)| start).collect();
        prop_assert_eq!(rows.iter().find(|start| !edges.contains(start)), None);
    }
}

/// Then no old row begins where a flag does, so all of them are measured again.
#[test]
fn half_a_flag_before_many_others_makes_other_rows_to_the_end() {
    let mut edited = open(&format!("|{}", "🇩🇪".repeat(4000)));
    edited.type_text("🇩");
    let mut new = open(&format!("|{}", edited.text()));
    assert_eq!(starts(&mut edited, 10), starts(&mut new, 10));
}

/// They have no letter in common, so no old row may stay. Both are so long that the rows of the old one are remembered.
#[test]
fn another_text_in_place_of_a_long_line_has_its_own_rows() {
    for (old, new) in [("some words, ", "xyz"), ("xyz", "some words, ")] {
        let mut edited = open(&format!("|{}", old.repeat(20_000 / old.len())));
        edited.cx.write_to_clipboard(ClipboardItem::new_string(new.repeat(20_000 / new.len())));
        edited.press("ctrl-a ctrl-v");
        let mut fresh = open(&format!("|{}", edited.text()));
        assert_eq!(starts(&mut edited, 10), starts(&mut fresh, 10));
    }
}

/// The line is so long that only the rows near the edit are measured again.
#[test]
fn a_word_that_gets_shorter_goes_to_the_row_above() {
    let mut screen = open(&format!("{}abcd abcdefgh| {}", "abcd abcdefgh ".repeat(700), "abcd abcdefgh ".repeat(700)));
    assert_eq!(screen.press("backspace backspace backspace").carets()[0].1, 5);
    assert_eq!(screen.press("backspace").carets()[0].1, 9, "both words are in one row now");
}

/// In a word without an end, each letter would move all rows to the end of the line. Only so many of them move, and then one is shorter.
#[test]
fn a_letter_in_a_very_long_word_moves_only_the_rows_near_it() {
    let mut screen = open(&format!("|{}", "x".repeat(20_000)));
    screen.type_text("abc");
    let mut starts = vec![0];
    screen.press("ctrl-home");
    for _ in 0..1999 {
        screen.press("down");
        starts.push(screen.marked().find('|').unwrap());
    }
    let lengths: Vec<_> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let short: Vec<_> = lengths.iter().enumerate().filter(|(_, length)| **length != 10).collect();
    assert!(matches!(short[..], [(100.., 3)]), "the other rows are full: {short:?}");
}

fn resize(screen: &mut Screen, columns: usize, rows: f32) {
    screen.cx.simulate_resize(size(px(width(columns) + STRIP), px(rows * LINE)));
}

/// The offset of the letter at the left of a row in view. This puts the caret there.
fn start_of(screen: &mut Screen, row: i32) -> usize {
    let place = screen.place(row, 0.1);
    screen.click(place, Modifiers::none()).marked().find('|').unwrap()
}

fn scroll(screen: &mut Screen, rows: f32) {
    let (position, delta) = (screen.place(0, 0.0), ScrollDelta::Pixels(point(px(0.0), px(-rows * LINE))));
    screen.send(ScrollEvent { position, delta, ..Default::default() });
}

/// Opens 41 lines in a window with four rows of ten columns. All but the last line have two rows there.
fn open_scrolled(rows: f32) -> Screen {
    // One column more, because the line numbers have two digits.
    let mut screen = open_with(&format!("|{}", "abcdefghi abcdefgh\n".repeat(40)), 11, 4.0);
    scroll(&mut screen, rows);
    screen
}

#[test]
fn what_is_at_the_top_stays_there_in_another_width() {
    let mut screen = open_scrolled(21.0);
    let top = |screen: &mut Screen| {
        let place = screen.place(0, 0.1);
        screen.system(move |system| system.character_index_for_point(place)).unwrap()
    };
    assert_eq!(top(&mut screen), 19 * 10 + 10);
    resize(&mut screen, 31, 4.0);
    assert_eq!(top(&mut screen), 19 * 10, "the line of that row");
    resize(&mut screen, 11, 4.0);
    assert_eq!(top(&mut screen), 19 * 10 + 10, "the same row as before");
    // The caret was out of view all the time, and now it is in the last row.
    assert_eq!(start_of(&mut screen, 3), 19 * 12);
    resize(&mut screen, 6, 4.0);
    assert_eq!(screen.carets().len(), 1, "a caret in view stays in view");
}

/// As when somebody drags the edge of the window. Each width puts another letter at the start of the row.
#[test]
fn the_view_does_not_creep_when_the_width_goes_back_and_forth() {
    let mut screen = open_with(&format!("|{}", "word ".repeat(4000)), 60, 10.0);
    scroll(&mut screen, 201.25);
    let top = |screen: &mut Screen| {
        let place = screen.place(0, 0.1) - point(px(0.0), px(LINE / 2.0 - 1.0));
        screen.system(move |system| system.character_index_for_point(place)).unwrap()
    };
    let before = top(&mut screen);
    for columns in (60..100).chain((60..100).rev()) {
        resize(&mut screen, columns, 10.0);
        let start = top(&mut screen);
        assert!((start..start + columns).contains(&before), "{before} is not in the row from {start}, {columns} wide");
    }
    assert_eq!(top(&mut screen), before);
    // After an edit it is the row that is there now.
    resize(&mut screen, 100, 10.0);
    let now = top(&mut screen);
    let place = screen.place(4, 1.0);
    screen.click(place, Modifiers::none()).type_text("x");
    resize(&mut screen, 60, 10.0);
    let start = top(&mut screen);
    assert!(now < before && (start..start + 60).contains(&now), "{now} is not in the row from {start}");
}

#[test]
fn the_line_at_the_top_stays_there_when_wrapping_begins_or_ends() {
    let mut screen = open_scrolled(20.0);
    for (wraps, second) in [(false, 19), (true, 10)] {
        screen.editor.update(&mut screen.cx, |editor, cx| {
            editor.wraps = wraps;
            cx.notify();
        });
        screen.cx.run_until_parked();
        assert_eq!(start_of(&mut screen, 1) - start_of(&mut screen, 0), second);
        assert_eq!(start_of(&mut screen, 0), 19 * 10);
    }
}

/// The first rows of the line are above the view. When it gets another row, they stay there.
#[test]
fn typing_in_a_line_that_begins_above_the_view_moves_nothing() {
    let mut screen = open_with(&format!("|{}\nend{}", "abcdefghij".repeat(60), "\nx".repeat(7)), 10, 4.0);
    scroll(&mut screen, 57.0);
    let end = screen.place(2, 10.0);
    screen.click(end, Modifiers::none());
    assert_eq!(screen.carets(), [(2, 10)]);
    for (key, caret) in [("x", (3, 1)), ("y", (3, 2)), ("backspace", (3, 1)), ("backspace", (2, 10))] {
        screen.press(key);
        assert_eq!(screen.carets(), [caret], "after {key}");
    }
}

/// Three quarters of a row are above the view.
#[test]
fn typing_keeps_a_row_that_is_only_partly_in_view_where_it_is() {
    let mut screen = open_with(&format!("|{}", "ab\n".repeat(9)), 10, 4.0);
    scroll(&mut screen, 2.75);
    let place = screen.place(2, 1.0);
    screen.click(place, Modifiers::none());
    let caret = |screen: &mut Screen| {
        let at = screen.marked().find('|').unwrap();
        screen.system(move |system| system.bounds_for_range(at..at)).unwrap().top()
    };
    let before = caret(&mut screen);
    for key in ["x", "y", "backspace"] {
        assert_eq!(caret(screen.press(key)), before, "after {key}");
    }
}

/// Only the last row of the line is in view, and then the rows above it go.
#[test]
fn the_last_row_stays_at_the_top_when_the_line_gets_fewer() {
    // All rows but one, and then only one.
    for (gone, others, carets) in [(6, 0, &[(0, 1), (3, 2)][..]), (1, 5, &[(3, 2)])] {
        let [gone, others] = [gone, others].map(|rows| "abcdefghij".repeat(rows));
        let mut screen = open_with(&format!("[{gone}|{others}tail\nend{}", "\nx".repeat(7)), 10, 4.0);
        scroll(&mut screen, 10.0);
        scroll(&mut screen, -4.0);
        // The view follows the caret that was added last.
        let place = screen.place(3, 1.0);
        screen.click(place, Modifiers::alt() | Modifiers::shift());
        assert_eq!(screen.carets().last(), Some(&(3, 1)));
        screen.type_text("a");
        assert_eq!(screen.carets(), carets);
    }
}

#[test]
fn several_carets_each_go_by_rows() {
    let mut screen = open("one two| three\n|four five six\n|");
    screen.press("down").shows("one two three|\nfour five |six\n|");
    screen.press("home").shows("one two |three\n|four five six\n|");
    screen.press("home").shows("|one two three\n|four five six\n|");
    screen.press("end end").type_text(".").shows("one two three.|\nfour five six.|\n.|");
}

/// The edge is beside the letters that are read first, and the text begins there or at the other side, as without rows.
#[test]
fn hebrew_is_shown_and_clicked_in_rows_as_in_lines() {
    let mut wrapped = open("|אבגד הוזח טיכל\n");
    let mut lines = Screen::with("|אבגד הוזח \nטיכל\n", None, size(px(width(10)), px(10.0 * LINE)));
    for (row, column) in [(0, 0.2), (0, 3.4), (0, 8.8), (1, 0.3), (1, 2.6)] {
        let places = [&mut wrapped, &mut lines].map(|screen| {
            let place = screen.place(row, column);
            let caret = screen.click(place, Modifiers::none()).carets();
            (caret, screen.marked().replace('\n', "").find('|'))
        });
        assert_eq!(places[0], places[1], "row {row}, column {column}");
    }
}

#[test]
fn an_input_method_finds_its_text_in_its_row() {
    let mut screen = open("one two thr|ee");
    let bounds = screen.system(|system| system.bounds_for_range(8..11)).unwrap();
    assert_eq!(bounds.origin, screen.place(1, 0.0) - point(px(0.0), px(LINE / 2.0)));
    assert!((f32::from(bounds.size.width) - 3.0 * COLUMN).abs() < 0.01);
    // The space is the last character of its row, and the other range goes on in the next one.
    for (range, columns) in [(7..8, 1.0), (4..10, 4.0)] {
        let bounds = screen.system(|system| system.bounds_for_range(range)).unwrap();
        assert!((f32::from(bounds.size.width) - columns * COLUMN).abs() < 0.01, "{bounds:?}");
    }
    let place = screen.place(1, 2.1);
    assert_eq!(screen.system(|system| system.character_index_for_point(place)), Some(10));
    // A composition that is too long for the row goes on below, and all of it is underlined.
    screen.compose("ab cd ef gh", None).shows("one two thrab cd ef gh|ee");
    assert_eq!(screen.underlined(), 2);
}

/// Scrolls by some quarters of a row, in a text of this many rows for each line. Returns how much is above the view after each step, and
/// how much should be, in rows.
fn scrolled(lines: &[usize], steps: &[i32]) -> Vec<(f32, f32)> {
    let text: Vec<_> = lines.iter().map(|rows| "abcdefghij".repeat(*rows)).collect();
    let all: i32 = lines.iter().map(|rows| *rows as i32).sum();
    let mut screen = open_with(&format!("|{}", text.join("\n")), 10, 3.0);
    let mut expected = 0;
    let mut result = Vec::new();
    for step in steps {
        let position = screen.place(0, 0.0);
        let delta = ScrollDelta::Pixels(point(px(0.0), px(-step as f32 * LINE / 4.0)));
        screen.send(ScrollEvent { position, delta, ..Default::default() });
        expected = (expected + step).min((all - 3) * 4).max(0);
        // Where a click in the first row in view leads, says which row it is.
        let editor = screen.editor.clone();
        let edge = screen.place(0, 0.1) - point(px(0.0), px(LINE / 2.0));
        let offset = screen.system(|system| system.character_index_for_point(edge + point(px(0.0), px(1.0)))).unwrap();
        let top = screen.system(|system| system.bounds_for_range(offset..offset + 1)).unwrap().top();
        let before = screen.cx.read(|cx| editor.read(cx).buffer().text())[..offset].to_owned();
        let row = before.split('\n').rev().skip(1).map(|line| line.len() / 10).sum::<usize>()
            + before.rsplit('\n').next().unwrap().len() / 10;
        result.push((row as f32 + f32::from(edge.y - top) / LINE, expected as f32 / 4.0));
    }
    result
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 60, ..ProptestConfig::default() })]
    #[test]
    fn scrolling_goes_by_as_many_rows_as_asked(
        lines in prop::collection::vec(1..5_usize, 1..9),
        steps in prop::collection::vec(-28..32_i32, 1..12),
    ) {
        for (above, expected) in scrolled(&lines, &steps) {
            prop_assert!((above - expected).abs() < 0.01, "{above} rows and not {expected}");
        }
    }
}

/// The opening bracket is the last character of its row.
#[test]
fn a_bracket_at_the_end_of_a_row_has_its_box_there() {
    let mut screen = Screen::with("abcdefghi|(j)", Some(Language::Rust), size(px(width(10)), px(5.0 * LINE)));
    screen.editor.update(&mut screen.cx, |editor, cx| {
        editor.wraps = true;
        cx.notify();
    });
    screen.cx.run_until_parked();
    assert_eq!(screen.bracket_boxes(), [(0, 9), (1, 1)]);
}
