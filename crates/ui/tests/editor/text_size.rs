//! Another size of the letters in an editor: what stays in its place, and that nothing is left of the old one.

use crate::screen::{CARET, COLUMN, LINE, Screen};
use gpui::{Bounds, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, point, px, size};
use proptest::prelude::*;
use std::time::Duration;

/// How high a line is with letters of this size.
fn line(size: u8) -> f32 {
    (LINE * f32::from(size) / 13.0).round()
}

/// Changes the size by so many steps, with the mouse at this place.
fn turn(screen: &mut Screen, position: Point<Pixels>, steps: i32) {
    let delta = ScrollDelta::Lines(point(0.0, 3.0 * steps as f32)); // The screen is one of Linux, where this is not cut.
    screen.send(ScrollEvent { position, delta, modifiers: Modifiers::control(), ..Default::default() });
}

fn scroll(screen: &mut Screen, by: Point<Pixels>) {
    let position = screen.place(0, 1.0);
    screen.send(ScrollEvent { position, delta: ScrollDelta::Pixels(-by), ..Default::default() });
}

fn place_of(screen: &mut Screen, letter: usize) -> Option<Bounds<Pixels>> {
    screen.system(move |system| system.bounds_for_range(letter..letter + 1))
}

#[test]
fn the_place_under_the_mouse_stays_under_it() {
    let text = "ab\n".repeat(1000);
    proptest!(ProptestConfig { cases: 60, failure_persistence: None, ..ProptestConfig::default() }, |(
        scrolled in 1000.0..9000.0_f32,
        x in 0.0..700.0_f32, // The line numbers are on the left.
        y in 0.0..220.0_f32,
        sizes in prop::collection::vec(8..=32_u8, 1..5),
    )| {
        let mut screen = Screen::open(&format!("|{text}"));
        scroll(&mut screen, point(px(0.0), px(scrolled)));
        let place = point(px(300.0), px(y));
        let mut last = 13;
        for size in sizes {
            turn(&mut screen, point(px(x), px(y)), i32::from(size) - i32::from(last));
            last = size;
        }
        let under_mouse = (scrolled + y) / LINE;
        screen.click(place, Modifiers::none());
        let caret = screen.editor.read_with(&screen.cx, |editor, _| editor.buffer().selections()[0].head);
        let place_in_line = place_of(&mut screen, caret - caret % 3).unwrap().top();
        let now = (caret / 3) as f32 + (px(y) - place_in_line) / px(line(last));
        prop_assert!((now - under_mouse).abs() < 0.01, "{under_mouse} was under the mouse, and {} is", now);
    });
}

/// The letters move away under a mouse that stays where it is. That is no wish to select less.
#[test]
fn a_selection_waits_for_the_mouse_or_the_wheel() {
    let selected = |then: &dyn Fn(&mut Screen, Point<Pixels>)| {
        let mut screen = Screen::open(&format!("|first second{}", "\nx".repeat(100)));
        let (start, end) = (screen.place(0, 0.0), screen.place(0, 5.0));
        screen.mouse_down(start, 1, Modifiers::none()).drag(end);
        turn(&mut screen, end, 5);
        then(&mut screen, end);
        let selection = screen.cx.read(|cx| screen.editor.read(cx).buffer().selections()[0]);
        (selection.anchor, selection.head)
    };
    let let_go = |screen: &mut Screen, place| _ = screen.drag(place).wait(Duration::from_millis(100)).mouse_up(place);
    assert_eq!(selected(&let_go), (0, 5));
    assert_eq!(selected(&|screen, end| let_go(screen, end + point(px(COLUMN), px(0.0)))).1, 3, "it follows the mouse");
    let scroll_and_let_go = |screen: &mut Screen, place| {
        scroll(screen, point(px(0.0), px(line(18) * 10.0)));
        let_go(screen, place);
    };
    assert!(selected(&scroll_and_let_go).1 > 20, "the lines went by under the mouse");

    // The numbers of the lines get wider too. Then the mouse is beyond the edge of the text, where it would scroll.
    let mut screen = Screen::open(&format!("|first second{}", "\nx".repeat(900)));
    let (start, end) = (screen.place(0, 5.0), screen.place(0, 1.0));
    screen.mouse_down(start, 1, Modifiers::none()).drag(end);
    for _ in 0..7 {
        turn(&mut screen, end, 1); // One after the other: the mouse is beyond the edge before the last of them.
    }
    let head = |screen: &Screen| screen.cx.read(|cx| screen.editor.read(cx).buffer().selections()[0].head);
    screen.wait(Duration::from_millis(100));
    assert_eq!(head(&screen), 1);
    screen.drag(point(end.x, px(900.0))).wait(Duration::from_millis(1000));
    let before = head(&screen);
    assert!(before > 100, "it scrolls again as soon as the mouse moves");
    turn(&mut screen, end, -3);
    screen.wait(Duration::from_millis(200));
    assert!(head(&screen) > before, "it scrolls on with another size");
}

/// The widths of letters that are not plain are kept from one drawing to the next, but they are those of one size.
#[test]
fn a_caret_at_the_end_of_a_long_line_stays_in_view() {
    for letter in ["x", "é", "α", "👍🏽"] {
        let mut screen = Screen::open(&format!("{}|", letter.repeat(1000)));
        screen.press("end");
        for (steps, size) in [(13, 26.0), (-18, 8.0), (24, 32.0), (-19, 13.0)] {
            let place = screen.place(0, 1.0);
            turn(&mut screen, place, steps);
            let (quads, scale) = screen.cx.update(|window, _| (window.painted_quads(), window.scale_factor()));
            let lefts = quads.iter().map(|quad| (quad.bounds.size.width, quad.bounds.left()));
            let caret =
                lefts.filter(|(width, _)| width.as_f32() == CARET * scale).map(|(_, left)| left.as_f32() / scale);
            let [caret] = caret.collect::<Vec<_>>()[..] else { panic!("one caret in {letter} at size {size}") };
            // One column stays free beside it.
            assert!((caret - (800.0 - COLUMN * size / 13.0)).abs() < 1.0, "{letter} at size {size}: {caret}");
        }
    }
}

/// Sideways too, the text goes on where it was.
#[test]
fn a_text_that_is_scrolled_sideways_stays_so() {
    let mut screen = Screen::open(&format!("|{}", "x".repeat(1000)));
    scroll(&mut screen, point(px(100.0 * COLUMN), px(0.0)));
    let before = place_of(&mut screen, 110).unwrap().left();
    let place = screen.place(0, 1.0);
    turn(&mut screen, place, 13);
    let after = place_of(&mut screen, 110).unwrap().left();
    // Four columns of the line number are before it, and all of them are twice as wide.
    assert!((after - before * 2.0).abs() < px(0.1), "{before} {after}");
}

/// The list of an input method stands below the letters that are being composed.
#[test]
fn what_is_being_composed_grows_with_the_rest() {
    let mut screen = Screen::with("ab\nc|", None, size(px(800.0), px(440.0)));
    screen.system(|system| system.replace_and_mark_text_in_range(None, "日本", None));
    let place = screen.place(0, 1.0);
    turn(&mut screen, place, 13);
    assert_eq!(screen.system(|system| system.marked_text_range()), Some(4..6));
    let composed = screen.system(|system| system.bounds_for_range(4..6)).unwrap();
    assert_eq!((composed.top(), composed.size.height), (px(2.0 * LINE), px(2.0 * LINE)));
    screen.system(|system| system.replace_text_in_range(None, "日"));
    screen.shows("ab\nc日|");
}
