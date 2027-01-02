//! The scrollbar of a text, without marks. `workspace/scrollbar.rs` has those.

use crate::screen::{LINE, Screen};
use gpui::{Bounds, Modifiers, MouseMoveEvent, OperatingSystem, Pixels, ScrollDelta, ScrollEvent, point, px, size};
use proptest::prelude::*;
use text::Buffer;

/// The window of these tests has ten lines. The scrollbar begins at 800 pixels.
const HEIGHT: f32 = 10.0 * LINE;

fn lines(count: usize) -> String {
    vec!["x"; count].join("\n")
}

/// The part of the scrollbar that stands for what is in view.
fn thumb(screen: &mut Screen) -> Option<Bounds<Pixels>> {
    let (quads, scale) = screen.cx.update(|window, _| (window.painted_quads(), window.scale_factor()));
    let mut quads = quads.into_iter().map(|quad| quad.bounds.map(|side| px(side.as_f32() / scale)));
    quads.rfind(|place| place.size.width == px(6.0) && place.left() > px(800.0))
}

#[test]
fn the_thumb_says_which_part_is_in_view() {
    let mut screen = Screen::open(&lines(40));
    let place = |top| Some(Bounds::new(point(px(807.0), px(top)), size(px(6.0), px(HEIGHT / 4.0))));
    assert_eq!(thumb(&mut screen), place(0.0));
    let (position, delta) = (screen.place(5, 1.0), ScrollDelta::Lines(point(0.0, -20.0)));
    screen.send(ScrollEvent { position, delta, ..Default::default() });
    assert_eq!(thumb(&mut screen), place(HEIGHT / 2.0));
    screen.press("ctrl-end");
    assert_eq!(thumb(&mut screen), place(HEIGHT * 0.75));
}

#[test]
fn a_text_that_is_all_in_view_has_no_scrollbar_and_takes_the_click() {
    let mut screen = Screen::open(&lines(10));
    assert_eq!(thumb(&mut screen), None);
    screen.click(point(px(815.0), px(3.5 * LINE)), Modifiers::none());
    assert_eq!(screen.caret_lines(), [3]);
    screen.press("ctrl-end enter");
    assert!(thumb(&mut screen).is_some());
}

#[test]
fn the_thumb_can_be_dragged_and_moves_no_caret() {
    let mut screen = Screen::open(&format!("[x|\n{}", lines(39)));
    let text = screen.marked();
    let start = thumb(&mut screen).unwrap();
    // Also beside it, at the edge of the screen. The press alone moves nothing.
    let held = point(px(819.0), start.top() + px(50.0));
    screen.mouse_down(held, 1, Modifiers::none()).mouse_up(held);
    assert_eq!(thumb(&mut screen), Some(start));
    screen.mouse_down(held, 1, Modifiers::none()).drag(held + point(px(-300.0), px(33.0)));
    assert_eq!(thumb(&mut screen).unwrap().top(), px(33.0));
    screen.drag(held + point(px(0.0), px(900.0)));
    assert_eq!(thumb(&mut screen).unwrap().bottom(), px(HEIGHT));
    screen.drag(held - point(px(0.0), px(900.0)));
    assert_eq!(thumb(&mut screen), Some(start));
    // The button is up, here or where the window could not see it.
    screen.mouse_up(held).drag(held + point(px(0.0), px(33.0)));
    assert_eq!(thumb(&mut screen), Some(start));
    screen.mouse_down(held, 1, Modifiers::none()).send(MouseMoveEvent { position: held, ..Default::default() });
    screen.drag(held + point(px(0.0), px(33.0)));
    assert_eq!(thumb(&mut screen), Some(start));
    screen.shows(&text);
}

#[test]
fn a_press_beside_the_thumb_goes_there() {
    let mut screen = Screen::open(&lines(400));
    let place = point(px(810.0), px(HEIGHT / 2.0));
    screen.mouse_down(place, 1, Modifiers::none()).mouse_up(place);
    assert_eq!(thumb(&mut screen).unwrap().center().y, place.y);
    let first = screen.place(0, 0.0);
    let text = screen.click(first, Modifiers::none()).marked();
    assert_eq!(text[..text.find('|').unwrap()].lines().count(), 195);
}

/// A line of a megabyte is as long on the scrollbar as each of the ten short ones below it.
#[test]
fn a_wrapped_line_has_as_much_room_as_any_other() {
    let mut screen = Screen::open(&format!("{}\n{}", "word ".repeat(200_000), lines(10)));
    screen.cx.update(|_, cx| screen.editor.update(cx, |editor, _| editor.wraps = true));
    screen.press("right");
    let start = thumb(&mut screen).unwrap();
    assert_eq!((start.top(), start.size.height), (px(0.0), px(24.0)));
    let place = point(px(810.0), px(HEIGHT / 22.0) + px(12.0));
    screen.mouse_down(start.center(), 1, Modifiers::none()).drag(place).mouse_up(place);
    let middle = thumb(&mut screen).unwrap();
    assert!((middle.top() - px(HEIGHT / 22.0)).abs() < px(1.0), "{middle:?}");
    // What follows it is in view all at once.
    screen.press("ctrl-end");
    let end = thumb(&mut screen).unwrap();
    assert!(end.bottom() == px(HEIGHT) && end.size.height > px(HEIGHT * 0.9), "{end:?}");
}

/// Fewer of the long ones are in view, so the way is longer than the thumb says.
#[test]
fn no_line_is_skipped_where_wrapped_lines_become_longer() {
    let mut screen = Screen::open(&format!("{}\n{}", lines(10), vec!["word ".repeat(90); 10].join("\n")));
    screen.cx.update(|_, cx| screen.editor.update(cx, |editor, _| editor.wraps = true));
    screen.press("right");
    let start = thumb(&mut screen).unwrap().center();
    let mut firsts = Vec::new();
    for y in 0..=HEIGHT as usize {
        screen.press("ctrl-home").mouse_down(start, 1, Modifiers::none());
        let place = start + point(px(0.0), px(y as f32));
        screen.drag(place).mouse_up(place);
        let first = screen.place(0, 0.0);
        let text = screen.click(first, Modifiers::none()).marked();
        firsts.push(text[..text.find('|').unwrap()].matches('\n').count());
    }
    assert!(firsts.windows(2).all(|pair| (pair[0]..=pair[0] + 1).contains(&pair[1])), "{firsts:?}");
    assert!(firsts[0] == 0 && *firsts.last().unwrap() > 15, "{firsts:?}");
}

/// The thumb is elsewhere in the new text, so what was held is gone.
#[test]
fn a_change_of_the_text_takes_the_thumb_from_the_mouse() {
    let mut screen = Screen::open(&lines(100));
    let start = thumb(&mut screen).unwrap().center();
    screen.mouse_down(start, 1, Modifiers::none()).drag(start + point(px(0.0), px(50.0)));
    screen.press("enter");
    let after = thumb(&mut screen);
    screen.drag(start + point(px(0.0), px(90.0)));
    assert_eq!(thumb(&mut screen), after);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// The thumb stays under the mouse, and what is in view depends only on where that is, not on the way there. That is so with long lines
    /// in several rows too.
    #[test]
    fn the_thumb_follows_the_mouse(
        lengths in prop::collection::vec(prop_oneof![9 => 0..90_usize, 1 => 0..9000_usize], 11..300),
        wraps: bool,
        moves in prop::collection::vec(-50.0..270.0_f32, 1..8),
    ) {
        let text = lengths.iter().map(|length| "ab ".repeat(length / 3)).collect::<Vec<_>>().join("\n");
        let size = size(px(800.0), px(HEIGHT));
        let mut screen = Screen::show(OperatingSystem::Linux, Buffer::new(&text).unwrap(), None, size);
        screen.cx.update(|_, cx| screen.editor.update(cx, |editor, cx| {
            editor.wraps = wraps;
            cx.notify();
        }));
        let start = thumb(&mut screen).unwrap();
        // Returns where the thumb is when the button is up again. That tells what is in view.
        let mut pull = |way: &[f32], is_seen| {
            screen.press("ctrl-home").mouse_down(start.center(), 1, Modifiers::none());
            for y in way {
                let place = screen.drag(point(px(810.0), px(*y)));
                let place = thumb(place).unwrap();
                let wanted = (px(*y) - start.size.height / 2.0).clamp(px(0.0), px(HEIGHT) - start.size.height);
                // GPUI rounds to the pixels of the screen.
                prop_assert!((place.top() - wanted).abs() < px(0.6), "{place:?} at {y}");
                prop_assert!((place.size.height - start.size.height).abs() < px(1.1), "{place:?} at {y}");
            }
            if is_seen {
                screen.mouse_up(start.center());
            } else {
                screen.send(MouseMoveEvent { position: start.center(), ..Default::default() });
            }
            Ok(thumb(&mut screen).unwrap())
        };
        prop_assert_eq!(pull(&moves, true)?, pull(&moves[moves.len() - 1..], false)?);
        prop_assert_eq!(pull(&[200.0, -500.0], true)?.top(), px(0.0));
        // As soon as the thumb is at the end, the text is too.
        prop_assert_eq!(pull(&[HEIGHT - start.size.height.as_f32() / 2.0 + 1.0], true)?.bottom(), px(HEIGHT));
    }
}
