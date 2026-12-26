//! Long lines in several rows: where they break, and that the caret, the mouse, selections and scrolling follow the rows.

use crate::painted::{Painted, paint, paint_wrapped, rows};
use crate::screen::{CARET, COLUMN, LINE, Screen};
use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, px, size};
use proptest::prelude::*;
use ui::Language;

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
fn what_is_behind_the_cut_of_a_very_long_line_is_in_its_last_row() {
    let line = "x".repeat(10_005);
    let mut screen = open(&format!("{line}|\nb"));
    let caret = screen.type_text("a").carets();
    assert_eq!(caret.len(), 1);
    screen.type_text("b").shows(&format!("{line}ab|\nb"));
    assert_eq!(screen.carets(), caret);
    screen.press("down").shows(&format!("{line}ab\nb|"));
}

#[test]
fn an_input_method_finds_its_text_in_its_row() {
    let mut screen = open("one two thr|ee");
    let bounds = screen.system(|system| system.bounds_for_range(8..11)).unwrap();
    assert_eq!(bounds.origin, screen.place(1, 0.0) - point(px(0.0), px(LINE / 2.0)));
    assert!((f32::from(bounds.size.width) - 3.0 * COLUMN).abs() < 0.01);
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
