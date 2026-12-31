//! The stripe at the left edge, and the panel beside it with its edge to drag.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton, Pixels, point, px, size};

/// Opens a file in a window of this width. The keyboard is in the document.
fn open(width: f32) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("panel"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.cx.simulate_resize(size(px(width), px(600.0)));
    (fake, screen)
}

/// The panel and the text share the window with the stripe. This is how wide the panel is.
fn width_of_panel(screen: &mut Screen) -> Pixels {
    screen.cx.debug_bounds("panel").unwrap().size.width
}

#[test]
fn the_icon_does_what_its_shortcut_does() {
    let (_, mut screen) = open(1000.0);
    screen.click("button:Files");
    assert!(screen.sees("keyboard:a"), "the panel was open, so it only gets the keyboard");
    screen.click("button:Files");
    assert!(!screen.sees("panel"));
    screen.type_text("1").shows("1a").click("button:Files");
    assert!(screen.sees("keyboard:a"));
}

#[test]
fn the_search_button_looks_pressed_only_while_its_panel_is_open() {
    let (_, mut screen) = open(1000.0);
    screen.click("button:Search");
    assert!(screen.pressed().contains(&"Search".into()));
    screen.press("alt-3");
    assert!(!screen.pressed().contains(&"Search".into()));
}

#[test]
fn without_a_folder_there_is_no_icon() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("panel"));
    assert!(!screen.sees("button:Files"));
}

#[test]
fn the_plus_makes_a_new_file_and_gives_it_the_keyboard() {
    let (fake, mut screen) = open(1000.0);
    screen.click("button:New file").type_text("b").press("enter");
    fake.work(&mut screen);
    assert!(screen.type_text("1").shows("1").sees("front:b") && screen.sees("behind:a"));
    assert_eq!(fake.read("b").unwrap(), "");
}

/// Drags the edge from where it is now to a place, and moves the mouse on after letting it go. Returns how wide the panel is then.
fn drag_edge(screen: &mut Screen, to: f32) -> Pixels {
    let start = screen.place("edge of the panel").unwrap();
    screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    for x in [f32::from(start.x) + 5.0, to] {
        screen.cx.simulate_mouse_move(point(px(x), start.y), MouseButton::Left, Modifiers::none());
    }
    screen.cx.simulate_mouse_up(point(px(to), start.y), MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_move(point(px(250.0), start.y), None, Modifiers::none());
    width_of_panel(screen)
}

/// The stripe is 44 wide, and the text keeps 200.
#[test]
fn the_edge_can_be_dragged_within_limits_and_leaves_the_keyboard_alone() {
    let (_, mut screen) = open(1000.0);
    assert_eq!(width_of_panel(&mut screen), px(176.0));
    for (mouse, expected) in [(344.0, 300.0), (999.0, 756.0), (-50.0, 120.0), (164.0, 120.0), (224.0, 180.0)] {
        assert_eq!(drag_edge(&mut screen, mouse), px(expected), "dragged to {mouse}");
    }
    screen.type_text("1").shows("1a");
}

#[test]
fn the_edge_has_limits_in_a_small_window_too() {
    let (_, mut screen) = open(400.0);
    for (mouse, expected) in [(399.0, 156.0), (0.0, 120.0), (184.0, 140.0), (399.0, 156.0)] {
        assert_eq!(drag_edge(&mut screen, mouse), px(expected), "dragged to {mouse}");
    }
    screen.cx.simulate_resize(size(px(1000.0), px(600.0)));
    assert_eq!(width_of_panel(&mut screen), px(156.0), "what was wanted beyond the limit is forgotten");
}

#[test]
fn a_small_window_takes_from_the_panel_first_and_gives_it_back() {
    let (_, mut screen) = open(1000.0);
    for (window, expected) in [(400.0, 156.0), (300.0, 120.0), (1000.0, 176.0)] {
        screen.cx.simulate_resize(size(px(window), px(200.0)));
        assert_eq!(width_of_panel(&mut screen), px(expected), "in a window of {window}");
    }
}
