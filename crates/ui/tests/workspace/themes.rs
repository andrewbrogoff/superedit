//! Dark and light: that the window follows the system, and that everything in it can be read.

use crate::fake::{FOLDER, Fake, NOT_TEXT, path};
use crate::picture::{ICON, Picture, Studio, contrast};
use crate::screen::{Screen, empty_folder};
use gpui::{
    AnyWindowHandle, Decorations, InputEvent, KeyUpEvent, Keystroke, Modifiers, MouseMoveEvent, Pixels, Point,
    VisualContext, WindowAppearance, px, size,
};
use protocol::{Completion, Diagnostic, Event, Response, Severity, TextEdit};
use std::path::Path;
use std::time::Duration;
use ui::Workspace;

struct Window {
    studio: Studio,
    fake: Fake,
    handle: AnyWindowHandle,
}

impl Window {
    /// Opens a folder in which everything there is to see is a few keys away. The question about trust is open.
    fn open(appearance: WindowAppearance) -> Self {
        let fake = Fake::with_files(&[
            ("src/lib.rs", ""),
            ("a.rs", "// note\nfn area(r: Shape) { let s = \"\\n\"; r.x + 1 }\n"),
            ("photo.png", NOT_TEXT),
        ]);
        let mut studio = Studio::new();
        studio.cx.update(ui::bind_keys);
        let (connect, state_dir) = (fake.connect(), empty_folder("themes"));
        let window = studio.cx.open_window(size(px(1200.0), px(600.0)), |window, cx| {
            gpui::AppContext::new(cx, |cx| {
                let mut workspace = Workspace::new(connect, state_dir, window, cx);
                workspace.open_folder(Path::new(FOLDER), window, cx);
                workspace
            })
        });
        let mut window = Self { studio, fake, handle: window.unwrap().into() };
        window.want(appearance);
        window
    }

    fn want(&mut self, appearance: WindowAppearance) {
        self.studio.cx.update(|cx| ui::set_appearance(appearance, cx));
    }

    fn press(&mut self, keys: &'static str) {
        for key in keys.split(' ') {
            let key = match key {
                "alt-1" if cfg!(target_os = "macos") => "cmd-1",
                "alt-6" if cfg!(target_os = "macos") => "cmd-6",
                "ctrl-a" if cfg!(target_os = "macos") => "cmd-a",
                _ => key,
            };
            self.studio.take_picture(self.handle); // Keys go to what was drawn last.
            let key = Keystroke::parse(key).unwrap();
            self.studio.cx.update_window(self.handle, |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
            self.fake.work_with(|| self.studio.cx.run_until_parked());
        }
    }

    /// Shows the panel with one problem of each kind.
    fn find_problems(&mut self) {
        let place = |utf16| text::Point { line: 1, utf16 };
        let severities = [Severity::Error, Severity::Warning, Severity::Info, Severity::Hint];
        let items = severities.map(|severity| {
            let message = "it is wrong".into();
            Diagnostic { start: place(0), end: place(2), severity, message, source: "rustc".into() }
        });
        let found = Event::Diagnostics { tool: "rust-analyzer".into(), path: path("a.rs"), items: items.into() };
        self.fake.send(found);
        self.press("alt-6");
    }

    /// Trusts the folder, opens a file and shows what could be typed there.
    fn find_suggestions(&mut self) {
        self.press("tab enter");
        let keystroke = Keystroke::parse("enter").unwrap();
        self.send(KeyUpEvent { keystroke });
        self.fake.work_with(|| self.studio.cx.run_until_parked());
        self.press("down down enter ctrl-space");
        let start = text::Point { line: 0, utf16: 0 };
        let suggestion = |label: &str| Completion {
            label: label.into(),
            detail: Some("fn(Shape)".into()),
            edits: vec![TextEdit { start, end: start, insert: label.into() }],
        };
        self.fake.send_answer(Ok(Response::Completions(vec![suggestion("measure"), suggestion("scale")])));
        self.studio.cx.run_until_parked();
    }

    /// Goes from the question to a window with a coloured, unsaved document, a chosen file in the tree, and lines at the bottom.
    fn fill(&mut self) {
        self.press("escape down down enter x alt-1 down enter down");
    }

    fn point_at(&mut self, position: Point<Pixels>) {
        self.send(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::none() });
    }

    fn send(&mut self, event: impl InputEvent) {
        let event = event.to_platform_input();
        self.studio.cx.update_window(self.handle, |_, window, cx| window.dispatch_event(event, cx)).unwrap();
    }

    fn picture(&mut self) -> Picture {
        self.studio.take_picture(self.handle)
    }

    /// Fails if anything on the screen is hard to read, wherever the mouse is.
    #[track_caller]
    fn is_easy_to_read(&mut self, words: &[&str]) {
        let picture = self.picture();
        let text: String = picture.glyphs.iter().map(|glyph| glyph.character).collect();
        for word in words {
            assert!(text.contains(word), "{word} is not in: {text}");
        }
        for glyph in &picture.glyphs {
            self.point_at(glyph.place);
            for glyph in self.picture().glyphs {
                let contrast = contrast(glyph.colour.unwrap(), glyph.behind);
                assert!(contrast >= 4.5, "{contrast} for {glyph:?}");
            }
        }
    }
}

/// The contrast that the accessibility guidelines ask for.
#[test]
fn everything_in_the_window_is_easy_to_read_in_both_themes() {
    for appearance in [WindowAppearance::Dark, WindowAppearance::Light] {
        let mut window = Window::open(appearance);
        window.is_easy_to_read(&["Do you trust", "If you do not trust it", "Do not trust"]);
        window.press("escape");
        window.is_easy_to_read(&[
            "Choose a file on the left.",
            "until you trust this folder",
            "Trust…",
            &ICON.to_string(),
            "a.rs",
        ]);
        window.fill();
        window.is_easy_to_read(&["●", "×", "only text can be opened", "Dismiss", "fn area"]);
        window.find_problems();
        window.is_easy_to_read(&["Problems", "Error", "Warning", "Hint", "it is wrong", "a.rs:2"]);
        window.press("alt-6");
        let sign = window.picture().glyphs.iter().find(|glyph| glyph.character == '×').unwrap().place;
        window.point_at(sign);
        window.studio.cx.advance_clock(Duration::from_secs(1));
        window.is_easy_to_read(&["Close ("]);

        let mut window = Window::open(appearance);
        window.find_suggestions();
        window.is_easy_to_read(&["measure", "scale", "fn(Shape)"]);
        window.press("escape end shift-f6");
        window.is_easy_to_read(&["New name"]);
    }
}

/// The guidelines ask for 3 for what is not text.
#[test]
fn the_ring_around_the_button_with_the_keyboard_is_easy_to_see_in_both_themes() {
    for appearance in [WindowAppearance::Dark, WindowAppearance::Light] {
        let mut window = Window::open(appearance);
        window.press("escape");
        let before = window.picture().boxes;
        window.press("tab");
        let after = window.picture().boxes;
        let ring = after.iter().find(|colour| !before.contains(colour)).expect("the ring has a colour of its own");
        for other in before {
            assert!(contrast(*ring, other) >= 3.0, "{ring:?} beside {other:?}");
        }
    }
}

/// Every single colour differs between the two themes, so this fails if anything on the screen keeps an old one.
#[test]
fn everything_follows_the_system_from_dark_to_light_and_back() {
    let mut window = Window::open(WindowAppearance::Dark);
    let follows = |window: &mut Window| {
        let dark = window.picture();
        window.want(WindowAppearance::Light);
        let light = window.picture();
        window.want(WindowAppearance::Dark);
        assert_eq!(window.picture(), dark);
        assert_eq!((dark.glyphs.len(), dark.boxes.len()), (light.glyphs.len(), light.boxes.len()));
        for (dark, light) in dark.glyphs.iter().zip(&light.glyphs) {
            assert!(dark.colour != light.colour && dark.behind != light.behind, "{dark:?} became {light:?}");
        }
        for (dark, light) in dark.boxes.iter().zip(&light.boxes) {
            let is_shade = *dark == gpui::rgba(0x00000080).into(); // It covers everything behind a question.
            assert!(is_shade || dark != light, "a box stays {dark:?}");
        }
    };
    follows(&mut window);
    window.press("escape");
    window.fill();
    follows(&mut window);
    window.press("escape ctrl-a");
    follows(&mut window);
    window.find_problems();
    follows(&mut window);
    let mut window = Window::open(WindowAppearance::Dark);
    window.find_suggestions();
    follows(&mut window);
    window.press("escape end shift-f6");
    follows(&mut window);
}

/// GPUI's test window is always light, and nobody can tell it to change. But it can say that something has changed.
#[test]
fn the_window_asks_the_system_again_when_that_has_changed() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("themes"));
    let background = |screen: &mut Screen| screen.cx.update(|window, _| window.painted_quads()[0].background);
    let light = background(&mut screen);
    screen.cx.update(|_, cx| ui::set_appearance(WindowAppearance::Dark, cx));
    assert_ne!(background(&mut screen), light);
    let window = screen.cx.window_handle();
    screen.cx.simulate_window_decorations_change(window, Decorations::Server);
    screen.cx.run_until_parked();
    assert_eq!(background(&mut screen), light);
}

/// An icon must not be painted beside its button. The numbers follow from the sizes of the stripe, the panel and the buttons.
#[test]
fn icons_are_painted_on_their_buttons() {
    let mut window = Window::open(WindowAppearance::Light);
    window.press("escape");
    let glyphs = window.picture().glyphs;
    let corners = glyphs.iter().filter(|glyph| glyph.character == ICON).map(|glyph| glyph.place);
    let mut corners: Vec<_> = corners.map(|place| (f32::from(place.x), f32::from(place.y))).collect();
    corners.sort_by(|one, other| one.0.total_cmp(&other.0));
    let expected = [
        ("the triangle", 14.4, 501.2),
        ("the folder", 16.0, 17.0),
        ("the arrow of src", 62.5, 50.0),
        ("the plus", 194.5, 13.5),
    ];
    assert_eq!(corners.len(), expected.len());
    for ((x, y), (name, expected_x, expected_y)) in corners.into_iter().zip(expected) {
        assert!((x - expected_x).abs() < 1.5 && (y - expected_y).abs() < 1.5, "{name} is at {x}, {y}");
    }
}
