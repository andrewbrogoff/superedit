//! The row with the title and the buttons, which is there only if the system leaves the title bar to the program.

use crate::fake::{FOLDER, Fake};
use crate::screen::{Screen, empty_folder};
use gpui::{Decorations, Modifiers, Tiling, VisualContext, point, px};

const TITLE: &str = "title:project - superedit";
const CLOSE: &str = "window:Close";
const FREE: Decorations =
    Decorations::Client { tiling: Tiling { top: false, left: false, right: false, bottom: false } };

fn decorate(screen: &mut Screen, decorations: Decorations) {
    let window = screen.cx.window_handle();
    screen.cx.simulate_window_decorations_change(window, decorations);
    screen.cx.run_until_parked();
}

/// Opens a window that has to draw its own title bar, with a file and a letter typed in front of its text.
fn edit_one() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("title-bar"));
    screen.click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1");
    decorate(&mut screen, FREE);
    (fake, screen)
}

#[test]
fn the_row_is_there_only_if_the_system_draws_none() {
    let (_, mut screen) = edit_one();
    for name in [TITLE, "window:Minimise", "window:Maximise", CLOSE, "edge:Left"] {
        assert!(screen.sees(name), "{name}");
    }
    let tab = screen.place("tab:a").unwrap();
    decorate(&mut screen, Decorations::Server);
    assert!(!screen.sees(TITLE) && !screen.sees(CLOSE) && !screen.sees("edge:Left"));
    assert!(screen.place("tab:a").unwrap().y < tab.y, "the row leaves no gap");

    decorate(&mut screen, FREE);
    assert!(screen.sees(TITLE));
    screen.cx.update(|window, _| window.toggle_fullscreen());
    screen.cx.run_until_parked();
    assert!(!screen.sees(TITLE) && !screen.sees("edge:Left"));
}

#[test]
fn the_row_has_a_title_before_a_folder_is_open() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("title-bar"));
    decorate(&mut screen, FREE);
    assert!(screen.sees("title:superedit"));
}

#[test]
fn the_close_button_asks_about_unsaved_text() {
    let (fake, mut screen) = edit_one();
    screen.click(CLOSE).click("button:Cancel");
    assert!(screen.is_open() && fake.saves().is_empty());

    screen.click(CLOSE).click("button:Save");
    assert!(screen.is_open(), "it stays open until the text is saved");
    fake.work(&mut screen);
    assert!(!screen.is_open());
    assert_eq!(fake.read("a").unwrap(), "1a");
}

#[test]
fn the_close_button_can_discard_unsaved_text() {
    let (fake, mut screen) = edit_one();
    screen.click(CLOSE).click("button:Discard");
    assert!(!screen.is_open());
    assert_eq!(fake.read("a").unwrap(), "a");
}

#[test]
fn the_close_button_just_closes_if_there_is_nothing_to_save() {
    let (fake, mut screen) = edit_one();
    screen.press("ctrl-s");
    fake.work(&mut screen);
    screen.click(CLOSE);
    assert!(!screen.is_open());
}

#[test]
fn a_question_does_not_cover_the_row() {
    let mut screen = Screen::open(Fake::default().connect(), &empty_folder("title-bar"), FOLDER);
    decorate(&mut screen, FREE);
    assert!(screen.sees("button:Do not trust"));
    screen.click(CLOSE);
    assert!(!screen.is_open());
}

/// Clicks at this distance from the right edge of the window, in the first line. Then it types at the caret.
fn type_after_click(screen: &mut Screen, distance: f32) -> String {
    let first_line = screen.place("tab:a").unwrap().y + px(26.0);
    let width = screen.cx.update(|window, _| window.viewport_size().width);
    screen.press("home");
    screen.cx.simulate_click(point(width - px(distance), first_line), Modifiers::none());
    let text = screen.type_text("x").text();
    screen.press("ctrl-z");
    text
}

#[test]
fn an_edge_takes_only_the_clicks_that_are_on_it() {
    let (_, mut screen) = edit_one();
    assert_eq!(type_after_click(&mut screen, 2.0), "x1a", "the caret stays where it was");
    assert_eq!(type_after_click(&mut screen, 6.0), "1ax");
    // Here the window cannot be resized, because it touches something.
    decorate(&mut screen, Decorations::Client { tiling: Tiling { right: true, ..Tiling::default() } });
    assert_eq!(type_after_click(&mut screen, 2.0), "1ax");
    let corners = ["TopLeft", "TopRight", "BottomLeft", "BottomRight"];
    assert_eq!(corners.map(|corner| screen.sees(&format!("edge:{corner}"))), [true, false, true, false]);
    decorate(&mut screen, Decorations::Client { tiling: Tiling { left: true, ..Tiling::default() } });
    assert_eq!(corners.map(|corner| screen.sees(&format!("edge:{corner}"))), [false, true, false, true]);
}
