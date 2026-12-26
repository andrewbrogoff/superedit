//! Clicking, dragging and scrolling.

use crate::screen::{COLUMN, LINE, Now, Screen};
use gpui::{
    EntityInputHandler, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollDelta, ScrollEvent, point, px, size,
};
use proptest::prelude::*;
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
        ((0, -0.9), "|abc\nde😀f\n"),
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
    for keys in [Modifiers::alt(), Modifiers::alt() | Modifiers::shift()] {
        let mut screen = Screen::open("abc|\nabc\nabc|");
        let place = screen.place(1, 1.0);
        screen.click(place, keys).shows("abc|\na|bc\nabc|").press("escape").shows("abc\na|bc\nabc");
    }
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

/// Only a part of such a line is drawn, which begins somewhere in it.
#[test]
fn a_double_click_far_along_a_long_line_selects_the_word_there() {
    let start = "word ".repeat(10_000);
    let mut screen = Screen::open(&format!("{start}other| word"));
    let (_, column) = screen.press("right left").carets()[0];
    let place = screen.place(0, column as f32 - 2.0);
    screen.clicks(place, 2).shows(&format!("{start}[other| word"));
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

/// The text can scroll once more after the last time that the mouse moved.
#[test]
fn a_selection_ends_where_the_button_is_released() {
    let text = lines(100);
    let mut screen = Screen::open(&text);
    let (start, below) = (screen.place(0, 0.0), screen.place(11, 0.0));
    screen.mouse_down(start, 1, Modifiers::none()).drag(below).wait(Duration::from_millis(40)).mouse_up(below);
    // The window has room for ten lines, and it scrolled by one and a half.
    let (selected, rest) = text.split_at(text.find("011").unwrap());
    screen.shows(&format!("[{selected}|{rest}"));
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
        let end = screen.place(0, 98.0);
        screen.click(end, Modifiers::none()).shows(&format!("{text}|"));
    }
}

#[test]
fn a_text_that_fits_does_not_scroll() {
    let mut screen = Screen::with("|a\nb", None, size(px(800.0), px(200.0)));
    wheel(&mut screen, ScrollDelta::Lines(point(-5.0, -5.0)), Modifiers::none());
    assert_eq!(screen.carets(), [(0, 0)]);
}

/// The place where a drag started may be gone, so the rest of the drag selects nothing.
#[test]
fn an_edit_ends_a_drag() {
    for key in ["backspace", "ctrl-z", "ctrl-v"] {
        let mut screen = Screen::open("[abc|");
        screen.press("ctrl-c end").type_text("def");
        let (start, end) = (screen.place(0, 0.0), screen.place(0, 6.0));
        screen.mouse_down(end, 1, Modifiers::none()).drag(start).shows("|abcdef]").press(key);
        let edited = screen.marked();
        assert_ne!(screen.text(), "abcdef", "{key}");
        screen.drag(end).drag(start).drag(end).mouse_up(end).shows(&edited);
    }
}

#[test]
fn moving_the_caret_with_a_key_ends_a_drag() {
    for (key, expected) in [("home", "|abcdef"), ("ctrl-a", "[abcdef|")] {
        let mut screen = Screen::open("|abcdef");
        let (start, end) = (screen.place(0, 1.0), screen.place(0, 4.0));
        screen.mouse_down(start, 1, Modifiers::none()).drag(end).shows("a[bcd|ef").press(key).shows(expected);
        screen.mouse_up(end).shows(expected);
    }
}

/// GPUI draws the window before it passes on a key, but not before a click. So the last drawing can be older than the text.
#[test]
fn a_click_right_after_an_edit_goes_where_the_new_text_is() {
    // Before the edit, the click would be in the middle of a character, or after the end.
    for (text, column, clicks, expected) in
        [("x|жжжж", 2.0, 1, "жж|жж"), ("one |two", 7.0, 1, "onetwo|"), ("a |one two", 1.0, 2, "[aone| two")]
    {
        let mut screen = Screen::open(text);
        let place = screen.place(0, column);
        screen.at_once(|screen, now| {
            now.key(screen, "backspace");
            now.send(screen, mouse_down(place, clicks));
            now.send(screen, MouseUpEvent { position: place, ..Default::default() });
        });
        screen.shows(expected);
        screen.send(MouseMoveEvent { position: point(px(0.0), px(0.0)), ..Default::default() }).shows(expected);
    }
}

/// X11 does this if the user clicks after pressing a dead key.
#[test]
fn a_click_right_after_a_committed_dead_key_goes_where_the_new_text_is() {
    let mut screen = Screen::open("|ab");
    let place = screen.place(0, 2.0);
    screen.at_once(|screen, now| {
        now.editor(screen, |editor, window, cx| editor.replace_text_in_range(None, "´", window, cx));
        now.send(screen, mouse_down(place, 1));
    });
    screen.shows("´a|b");
}

#[test]
fn what_is_under_the_mouse_is_unknown_until_the_new_text_is_drawn() {
    let mut screen = Screen::open("x|abcd");
    let place = screen.place(0, 3.0);
    screen.at_once(|screen, now| {
        now.key(screen, "backspace");
        let index = now.editor(screen, |editor, window, cx| editor.character_index_for_point(place, window, cx));
        assert_eq!(index, None);
    });
}

fn mouse_down(position: Point<Pixels>, click_count: usize) -> MouseDownEvent {
    MouseDownEvent { position, click_count, button: MouseButton::Left, ..Default::default() }
}

/// Something that the system sends.
#[derive(Clone, Debug)]
enum Event {
    Key(&'static str),
    Down(Point<Pixels>, usize, Modifiers),
    Move(Point<Pixels>),
    Up(Point<Pixels>),
    Wheel(f32),
    Write(Option<(usize, usize)>, &'static str),
    Compose(Option<(usize, usize)>, &'static str, Option<(usize, usize)>),
    Unmark,
    Ask(Point<Pixels>, (usize, usize)),
}

fn event() -> impl Strategy<Value = Event> {
    let keys = "left down shift-right ctrl-right pagedown home ctrl-a escape enter tab backspace ctrl-backspace delete ctrl-z \
        ctrl-shift-z ctrl-c ctrl-x ctrl-v ctrl+ctrl-down ctrl+ctrl-up";
    let place = || (0.0..300.0f32, -30.0..100.0f32).prop_map(|(x, y)| point(px(x), px(y)));
    let units = || (0..20usize, 0..20usize);
    let text = || prop::sample::select(vec!["", "a", "é", "😀", "你好", "\n"]);
    let modifiers = prop::sample::select(vec![Modifiers::none(), Modifiers::shift(), Modifiers::alt()]);
    prop_oneof![
        4 => prop::sample::select(keys.split_whitespace().collect::<Vec<_>>()).prop_map(Event::Key),
        3 => (place(), 1..4usize, modifiers).prop_map(|(place, clicks, modifiers)| Event::Down(place, clicks, modifiers)),
        3 => place().prop_map(Event::Move),
        1 => place().prop_map(Event::Up),
        1 => (-50.0..50.0f32).prop_map(Event::Wheel),
        2 => (prop::option::of(units()), text()).prop_map(|(range, text)| Event::Write(range, text)),
        3 => (prop::option::of(units()), text(), prop::option::of(units()))
            .prop_map(|(range, text, selected)| Event::Compose(range, text, selected)),
        1 => Just(Event::Unmark),
        1 => (place(), units()).prop_map(|(place, range)| Event::Ask(place, range)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Between two drawings, anything can come in any order. A crash would lose the text.
    #[test]
    fn no_order_of_events_crashes_the_editor(turns in prop::collection::vec(prop::collection::vec(event(), 1..4), 1..20)) {
        let original = "one жжжж\r\n\t😀 two\n\nthree(four)\nfive";
        let mut screen = Screen::with(&format!("|{original}"), None, size(px(300.0), px(3.0 * LINE)));
        for events in turns {
            screen.at_once(|screen, now| events.into_iter().for_each(|event| now.happen(screen, event)));
        }
        for _ in 0..100 {
            screen.press("ctrl-z");
        }
        prop_assert_eq!(screen.text(), original);
    }
}

impl Now<'_> {
    fn happen(&mut self, screen: &Screen, event: Event) {
        let range = |(start, end)| start..end;
        match event {
            Event::Key(key) => self.key(screen, key),
            Event::Down(place, clicks, modifiers) => {
                self.send(screen, MouseDownEvent { modifiers, ..mouse_down(place, clicks) });
            }
            Event::Move(position) => {
                let pressed_button = Some(MouseButton::Left);
                self.send(screen, MouseMoveEvent { position, pressed_button, ..Default::default() });
            }
            Event::Up(position) => self.send(screen, MouseUpEvent { position, ..Default::default() }),
            Event::Wheel(y) => {
                let delta = ScrollDelta::Pixels(point(px(0.0), px(y)));
                self.send(screen, ScrollEvent { delta, ..Default::default() });
            }
            Event::Write(units, text) => self.editor(screen, |editor, window, cx| {
                editor.replace_text_in_range(units.map(range), text, window, cx);
            }),
            Event::Compose(units, text, selected) => self.editor(screen, |editor, window, cx| {
                editor.replace_and_mark_text_in_range(units.map(range), text, selected.map(range), window, cx);
            }),
            Event::Unmark => self.editor(screen, |editor, window, cx| editor.unmark_text(window, cx)),
            Event::Ask(place, units) => self.editor(screen, |editor, window, cx| {
                editor.character_index_for_point(place, window, cx);
                editor.bounds_for_range(range(units), window.bounds(), window, cx);
                editor.text_for_range(range(units), &mut None, window, cx);
            }),
        }
    }
}
