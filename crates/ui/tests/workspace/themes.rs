//! Dark and light: that the window follows the system, and that everything in it can be read.

use crate::fake::{FOLDER, Fake, NOT_TEXT};
use crate::picture::{Picture, Studio, contrast};
use crate::screen::{Screen, empty_folder};
use gpui::{
    AnyWindowHandle, Decorations, InputEvent, Keystroke, Modifiers, MouseMoveEvent, VisualContext, WindowAppearance,
    px, size,
};
use std::path::Path;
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
                "ctrl-a" if cfg!(target_os = "macos") => "cmd-a",
                _ => key,
            };
            self.studio.take_picture(self.handle); // Keys go to what was drawn last.
            let key = Keystroke::parse(key).unwrap();
            self.studio.cx.update_window(self.handle, |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
            self.fake.work_with(|| self.studio.cx.run_until_parked());
        }
    }

    /// Goes from the question to a window with a coloured, unsaved document, a chosen file in the tree, and lines at the bottom.
    fn fill(&mut self) {
        self.press("escape down down enter x alt-1 down enter down");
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
            let (modifiers, pressed_button) = (Modifiers::none(), None);
            let event = MouseMoveEvent { position: glyph.place, pressed_button, modifiers };
            let event = event.to_platform_input();
            self.studio.cx.update_window(self.handle, |_, window, cx| window.dispatch_event(event, cx)).unwrap();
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
        window.is_easy_to_read(&["Choose a file on the left.", "until you trust this folder", "Trust…", "▸", "a.rs"]);
        window.fill();
        window.is_easy_to_read(&["●", "×", "only text can be opened", "Dismiss", "fn area"]);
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
