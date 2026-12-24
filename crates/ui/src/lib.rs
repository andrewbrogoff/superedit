//! The superedit window and everything drawn in it.
//!
//! This crate uses GPUI, the interface library made for the Zed editor. GPUI calls [`Render::render`] on a view
//! whenever the window needs drawing, and the view answers with the elements to show.
//!
//! For now the window is empty. The editor, the file tree and the panels will be added here.

use gpui::{App, Context, QuitMode, Render, Window, WindowOptions, div, prelude::*, rgb};
use std::fmt::Display;

/// How to start the interface.
pub struct Options {
    /// Draw the window twice, print a line each time, then close it.
    ///
    /// Automated tests use this to check that a real window works. The first drawing alone proves little:
    /// the second one shows that the system took the first and asked for more.
    pub smoke: bool,
}

/// Opens the window and stays here until it is closed.
///
/// If no window can be opened, it prints the reason and ends the program with exit code 1.
pub fn run(options: Options) {
    gpui_platform::application().run(move |cx: &mut App| {
        // On Linux without a screen, GPUI would go on with an invisible window and seem to hang.
        if cx.compositor_name() == "headless" {
            give_up("there is no display; WAYLAND_DISPLAY and DISPLAY are both unset");
        }
        // By default a Mac program stays open without windows. This one has a single window, so closing it is quitting.
        cx.set_quit_mode(QuitMode::LastWindowClosed);
        let window = cx.open_window(WindowOptions::default(), move |_, cx| {
            cx.new(|_| Shell { smoke: options.smoke, times_drawn: 0 })
        });
        cx.spawn(async move |_| {
            if let Err(error) = window.await {
                give_up(format!("{error:#}"));
            }
        })
        .detach();
        cx.activate(true);
    });
}

/// Ends the program because it has no window to show the reason in.
fn give_up(reason: impl Display) -> ! {
    eprintln!("superedit could not open its window: {reason}");
    std::process::exit(1);
}

/// The view that fills the window.
struct Shell {
    /// See [`Options::smoke`].
    smoke: bool,
    /// Only counted for the smoke test.
    times_drawn: u32,
}

impl Shell {
    fn continue_smoke_test(&mut self, window: &Window) {
        self.times_drawn += 1;
        println!("drawing {}", self.times_drawn);
        if self.times_drawn == 1 {
            window.request_animation_frame();
        } else {
            window.on_next_frame(|window, _| window.remove_window());
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.smoke {
            self.continue_smoke_test(window);
        }
        div().size_full().bg(rgb(0x1e1e1e))
    }
}
