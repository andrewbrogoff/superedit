//! Clicking, dragging and scrolling.

use crate::screen::{COLUMN, LINE, Screen};
use gpui::{Modifiers, MouseMoveEvent, ScrollDelta, ScrollEvent, point, px, size};
use std::time::Duration;

#[test]
fn a_click_puts_the_caret_between_the_nearest_characters() {
    let mut screen = Screen::open("|abc\nde😀f\n");
    let cases = [
        ((0, 1.4), "a|bc\nde😀f\n"),
        ((0, 1.6), "ab|c\nde😀f\n"),
        ((0, 2.4), "ab|c\nde😀f\n"),
        ((0, 2.6), "abc|\nde😀f\n"),
        ((0, 50.0), "abc|\nde😀f\n"),
        ((0, -2.0), "|abc\nde😀f\n"),
        ((1, 2.9), "abc\nde|😀f\n"),
        ((1, 3.1), "abc\nde😀|f\n"),
        ((2, 3.0), "abc\nde😀f\n|"),
        ((7, 3.0), "abc\nde😀f\n|"),
    ];
    for ((line, column), expected) in cases {
        let place = screen.place(line, column);
        screen.click(place, Modifiers::none()).shows(expected);
    }
    let first_pixel_of_the_second_line = point(screen.place(0, 1.0).x, px(LINE));
    screen.click(first_pixel_of_the_second_line, Modifiers::none()).shows("abc\nd|e😀f\n");
}

#[test]
fn shift_click_extends_the_selection() {
    let mut screen = Screen::open("ab[cd|ef");
    let (left, right) = (screen.place(0, 1.0), screen.place(0, 5.0));
    screen.click(right, Modifiers::shift()).shows("ab[cde|f").click(left, Modifiers::shift()).shows("a|b]cdef");
}

#[test]
fn alt_click_adds_a_caret_and_escape_keeps_that_one() {
    let mut screen = Screen::open("abc|\nabc\nabc|");
    let place = screen.place(1, 1.0);
    screen.click(place, Modifiers::alt()).shows("abc|\na|bc\nabc|");
    screen.press("escape").shows("abc\na|bc\nabc");
}

#[test]
fn shift_click_keeps_the_other_selections() {
    let mut screen = Screen::open("ab|c\nabc");
    let (caret, end) = (screen.place(1, 0.0), screen.place(1, 2.0));
    screen.click(caret, Modifiers::alt()).click(end, Modifiers::shift()).shows("ab|c\n[ab|c");
}

#[test]
fn dragging_selects_in_both_directions() {
    let mut screen = Screen::open("|abcdef\nabcdef");
    let [start, right, below, left] = [(0, 3.0), (0, 5.0), (1, 2.0), (0, 1.0)].map(|(l, c)| screen.place(l, c));
    screen.mouse_down(start, 1, Modifiers::none()).drag(right).shows("abc[de|f\nabcdef");
    screen.drag(below).shows("abc[def\nab|cdef").drag(left).shows("a|bc]def\nabcdef");
    screen.mouse_up(left).send(MouseMoveEvent { position: right, ..Default::default() }).shows("a|bc]def\nabcdef");
}

/// The button can be released where the window does not see it.
#[test]
fn a_drag_ends_when_the_button_is_up() {
    let mut screen = Screen::open("|abcdef");
    let (start, end) = (screen.place(0, 1.0), screen.place(0, 3.0));
    screen.mouse_down(start, 1, Modifiers::none());
    screen.send(MouseMoveEvent { position: end, ..Default::default() }).shows("a|bcdef");
    screen.drag(end).shows("a|bcdef");
}

#[test]
fn a_dragged_selection_swallows_others_only_while_it_covers_them() {
    let mut screen = Screen::open("a|bcdef");
    let (start, over, back) = (screen.place(0, 4.0), screen.place(0, 0.0), screen.place(0, 3.0));
    screen.mouse_down(start, 1, Modifiers::alt()).drag(over).shows("|abcd]ef").drag(back).shows("a|bc|d]ef");
}

#[test]
fn a_double_click_selects_a_word_and_a_triple_click_a_line() {
    let text = "one two+=3\n\nlast";
    let mut screen = Screen::open(text);
    let words = [
        ((0, 0.1), "[one| two+=3\n\nlast"),
        ((0, 5.0), "one [two|+=3\n\nlast"),
        ((0, 6.9), "one [two|+=3\n\nlast"),
        ((0, 7.1), "one two[+=|3\n\nlast"),
        ((0, 40.0), "one two+=[3|\n\nlast"),
        ((1, 0.0), "one two+=3\n|\nlast"),
        ((2, 2.0), "one two+=3\n\n[last|"),
    ];
    for ((line, column), expected) in words {
        let place = screen.place(line, column);
        screen.clicks(place, 2).shows(expected);
    }
    for (line, expected) in [(0, "[one two+=3\n|\nlast"), (1, "one two+=3\n[\n|last"), (2, "one two+=3\n\n[last|")] {
        let place = screen.place(line, 1.0);
        screen.clicks(place, 3).shows(expected);
    }
}

#[test]
fn dragging_after_a_double_click_selects_whole_words() {
    let mut screen = Screen::open("|one two three");
    let [two, three, one] = [5.0, 9.0, 1.0].map(|column| screen.place(0, column));
    screen.clicks(two, 1).mouse_down(two, 2, Modifiers::none()).drag(three).shows("one [two three|");
    screen.drag(one).shows("|one two] three").drag(two).shows("one [two| three");
}

#[test]
fn a_double_click_with_alt_adds_a_word_to_the_selection() {
    let mut screen = Screen::open("[one| two");
    let place = screen.place(0, 5.0);
    screen.mouse_down(place, 1, Modifiers::alt()).mouse_up(place).mouse_down(place, 2, Modifiers::alt());
    screen.shows("[one| [two|");
}

fn lines(count: usize) -> String {
    (0..count).map(|number| format!("{number:03}\n")).collect()
}

#[test]
fn holding_the_mouse_below_the_window_scrolls_and_selects() {
    let mut screen = Screen::open(&lines(100));
    let (start, below) = (screen.place(0, 0.0), screen.place(11, 0.0));
    screen.mouse_down(start, 1, Modifiers::none()).drag(below);
    let before = screen.selections().len();
    // No more mouse events come while it is held still.
    screen.wait(Duration::from_secs(10));
    let marked = screen.marked();
    assert!(marked.starts_with('[') && marked.ends_with('|'), "{before}: {marked}");

    let above = screen.place(-1, 0.0);
    screen.drag(above).wait(Duration::from_secs(10)).shows(&format!("|{}", lines(100)));
    // After the button is released, nothing moves any more.
    screen.mouse_up(above).press("ctrl-end").wait(Duration::from_secs(1)).shows(&format!("{}|", lines(100)));
}

#[test]
fn holding_the_mouse_beside_the_window_scrolls_sideways() {
    let text = "x".repeat(500);
    let mut screen = Screen::open(&text);
    let (start, right, left) = (screen.place(0, 0.0), screen.place(0, 100.0), screen.place(0, -8.0));
    screen.mouse_down(start, 1, Modifiers::none()).drag(right).wait(Duration::from_secs(20));
    screen.shows(&format!("[{text}|")).drag(left).wait(Duration::from_secs(20)).shows(&format!("|{text}"));
}

/// Turns the wheel, and returns what the first caret is then.
fn wheel(screen: &mut Screen, delta: ScrollDelta, modifiers: Modifiers) {
    let position = screen.place(1, 1.0);
    screen.send(ScrollEvent { position, delta, modifiers, ..Default::default() });
}

#[test]
fn the_wheel_scrolls_no_further_than_the_text() {
    let mut screen = Screen::open(&format!("|{}", lines(100)));
    wheel(&mut screen, ScrollDelta::Lines(point(0.0, -3.0)), Modifiers::none());
    let place = screen.place(0, 0.0);
    screen.click(place, Modifiers::none());
    assert!(screen.marked().contains("\n|003\n"));
    wheel(&mut screen, ScrollDelta::Pixels(point(px(0.0), px(LINE))), Modifiers::none());
    screen.click(place, Modifiers::none());
    assert!(screen.marked().contains("\n|002\n"));

    wheel(&mut screen, ScrollDelta::Lines(point(0.0, -1000.0)), Modifiers::none());
    let last = screen.place(9, 0.0);
    screen.click(last, Modifiers::none()).shows(&format!("{}|", lines(100)));
    wheel(&mut screen, ScrollDelta::Lines(point(0.0, 1000.0)), Modifiers::none());
    screen.click(place, Modifiers::none()).shows(&format!("|{}", lines(100)));
}

#[test]
fn the_wheel_scrolls_sideways_too() {
    let text = "0123456789".repeat(50);
    for (delta, modifiers) in [(point(-3.0, 0.0), Modifiers::none()), (point(0.0, -3.0), Modifiers::shift())] {
        let mut screen = Screen::open(&text);
        wheel(&mut screen, ScrollDelta::Lines(delta), modifiers);
        let place = screen.place(0, 0.0);
        screen.click(place, Modifiers::none());
        let expected = (3.0 * LINE / COLUMN).round() as usize;
        assert_eq!(screen.marked().find('|'), Some(expected));
        wheel(&mut screen, ScrollDelta::Lines(delta * 1000.0), modifiers);
        let end = screen.place(0, 90.0);
        screen.click(end, Modifiers::none()).shows(&format!("{text}|"));
    }
}

#[test]
fn a_text_that_fits_does_not_scroll() {
    let mut screen = Screen::with("|a\nb", None, size(px(800.0), px(200.0)));
    wheel(&mut screen, ScrollDelta::Lines(point(-5.0, -5.0)), Modifiers::none());
    assert_eq!(screen.carets(), [(0, 0)]);
}
