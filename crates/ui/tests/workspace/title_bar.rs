//! The row with the title and the buttons, which is there only if the system leaves the title bar to the program.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Bounds, Decorations, Modifiers, MouseButton, Pixels, Tiling, VisualContext, WindowBounds, point, px, size};

const TITLE: &str = "title:project - superedit";
const CLOSE: &str = "window:Close";
const FREE: Decorations =
    Decorations::Client { tiling: Tiling { top: false, left: false, right: false, bottom: false } };

fn decorate(screen: &mut Screen, decorations: Decorations) {
    let window = screen.cx.window_handle();
    screen.cx.simulate_window_decorations_change(window, decorations);
    screen.cx.run_until_parked();
}

/// Where something is, and the size of the window.
fn bounds(screen: &mut Screen, name: &'static str) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let window = screen.cx.update(|window, _| Bounds { origin: point(px(0.0), px(0.0)), size: window.viewport_size() });
    (screen.cx.debug_bounds(name).unwrap(), window)
}

/// Opens a window that has to draw its own title bar, with a file and a letter typed in front of its text.
fn edit_one() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("title-bar"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1");
    decorate(&mut screen, FREE);
    (fake, screen)
}

#[test]
fn the_row_is_there_only_if_the_system_draws_none() {
    let (_, mut screen) = edit_one();
    for name in [TITLE, "window:Minimise", "window:Maximise or restore", CLOSE, "edge:Left"] {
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
    assert_eq!(screen.cx.window_title().as_deref(), Some("superedit"), "the system draws this one");
    decorate(&mut screen, FREE);
    assert!(screen.sees("title:superedit"));
}

/// GPUI does not count the title bar and the borders, which are 39 pixels high together on Windows.
#[test]
fn the_window_starts_inside_the_part_of_the_screen_that_no_taskbar_covers() {
    // 2560x1440 at 150%, 1366x768 with the taskbar at the left, and a second screen that is much larger than the window.
    for (x, y, width, height) in
        [(0.0, 0.0, 1706.7, 920.0), (62.0, 0.0, 1304.0, 768.0), (-3840.0, 25.0, 3840.0, 2135.0)]
    {
        let visible = Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) };
        let options = ui::window_options(Some(visible));
        assert_eq!(options.window_min_size, Some(ui::LEAST_SIZE));
        let Some(WindowBounds::Windowed(place)) = options.window_bounds else { panic!("no place for {visible:?}") };
        let with_borders = place.dilate(px(20.0));
        assert_eq!(visible.intersect(&with_borders), with_borders, "{visible:?}");
        assert_eq!(place.center(), visible.center());
        assert_eq!(
            place.size,
            size(px(1536.0_f32.min(width - 64.0)), px(1095.0_f32.min(height - 64.0))),
            "{visible:?}"
        );
    }
}

/// Without this file, the window has no icon among the open programs on Linux, and its own name is not shown there.
#[test]
fn linux_finds_the_file_that_describes_the_window() {
    let id = ui::window_options(None).app_id.unwrap();
    let file = format!("{}/../../packaging/{id}.desktop", env!("CARGO_MANIFEST_DIR"));
    assert!(std::fs::read_to_string(file).unwrap().lines().any(|line| line == format!("Icon={id}")));
}

#[test]
fn text_is_still_in_view_in_the_smallest_window() {
    let (_, mut screen) = edit_one();
    decorate(&mut screen, Decorations::Server);
    screen.cx.simulate_resize(ui::LEAST_SIZE);
    screen.cx.run_until_parked();
    assert!(screen.sees("panel") && screen.sees("tab:a"));
    assert_eq!(type_after_click(&mut screen, 6.0), "1ax");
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

#[test]
fn a_press_on_the_row_leaves_the_keyboard_to_the_question() {
    let mut screen = Screen::open(Fake::default().connect(), &empty_folder("title-bar"), FOLDER);
    decorate(&mut screen, FREE);
    // Without the files and a document, the whole window takes the keyboard when it is clicked.
    screen.press("escape shift-escape");
    // The title itself would start to move the window, which GPUI's test window cannot do. The line below it belongs to the row too.
    let below_the_title = point(bounds(&mut screen, TITLE).0.center().x, px(31.5));
    for place in [below_the_title, bounds(&mut screen, "edge:Top").0.center()] {
        screen.click("button:Trust…");
        // Without letting go, because that would close the window.
        screen.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
        screen.press("escape");
        assert!(!screen.sees("button:Do not trust"), "Escape answers the question after a press at {place:?}");
    }
}

/// Without a row there is no gap above the question through which a click could reach a tab.
#[test]
fn a_question_covers_everything_if_the_system_draws_the_title_bar() {
    let (_, mut screen) = edit_one();
    decorate(&mut screen, Decorations::Server);
    assert!(!screen.cx.simulate_close());
    screen.click("close:a").click("button:Discard");
    assert!(!screen.is_open(), "it was still the question about the window");
}

#[test]
fn a_question_is_in_the_middle_of_what_is_below_the_row() {
    let (_, mut screen) = edit_one();
    screen.click(CLOSE);
    for (decorations, row) in [(FREE, 32.0), (Decorations::Server, 0.0)] {
        decorate(&mut screen, decorations);
        let (question, window) = bounds(&mut screen, "question:Save the changes in a?");
        let above = question.top() - px(row);
        let below = window.bottom() - question.bottom();
        assert!((above - below).abs() <= px(1.0), "{above} above, {below} below"); // GPUI rounds a little.
    }
}

#[test]
fn a_long_title_leaves_room_for_the_buttons() {
    let folder = path(&"long".repeat(15));
    let mut screen = Screen::open(Fake::default().connect(), &empty_folder("title-bar"), &folder);
    decorate(&mut screen, FREE);
    screen.cx.simulate_resize(size(px(600.0), px(400.0)));
    screen.cx.run_until_parked();
    let (close, window) = bounds(&mut screen, CLOSE);
    assert_eq!((close.left(), close.right()), (px(560.0), window.right()));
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
fn each_edge_is_at_its_side() {
    let (_, mut screen) = edit_one();
    let mut place = |name| bounds(&mut screen, name);
    let (left, window) = place("edge:Left");
    assert_eq!((left.left(), left.size), (window.left(), size(px(4.0), window.size.height)));
    let (right, _) = place("edge:Right");
    assert_eq!((right.right(), right.size), (window.right(), size(px(4.0), window.size.height)));
    let (top, _) = place("edge:Top");
    assert_eq!((top.top(), top.size), (window.top(), size(window.size.width, px(4.0))));
    let (bottom, _) = place("edge:Bottom");
    assert_eq!((bottom.bottom(), bottom.size), (window.bottom(), size(window.size.width, px(4.0))));
    assert_eq!(place("edge:TopLeft").0.origin, window.origin);
    assert_eq!(place("edge:TopRight").0.top_right(), window.top_right());
    assert_eq!(place("edge:BottomLeft").0.bottom_left(), window.bottom_left());
    assert_eq!(place("edge:BottomRight").0.bottom_right(), window.bottom_right());

    let close = place(CLOSE).0.center().x;
    screen.cx.simulate_click(point(close, px(2.0)), Modifiers::none());
    assert!(!screen.sees("button:Discard"), "the edge is above the button");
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
