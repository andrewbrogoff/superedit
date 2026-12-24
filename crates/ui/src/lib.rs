//! The superedit window and everything drawn in it.
//!
//! This crate uses GPUI, the interface library made for the Zed editor. GPUI calls [`Render::render`] on a view
//! whenever the window needs drawing, and the view answers with the elements to show.
//!
//! For now the window holds one [`Editor`] with an empty document. Tabs, the file tree and the panels will be added here.

mod drawing;
mod editor;
mod highlight;
mod input;
mod keys;
mod line;
mod mouse;
mod theme;

pub use editor::Editor;
pub use highlight::Language;
pub use keys::bind_keys;

use futures::channel::mpsc::Receiver;
use gpui::{App, Context, Entity, Focusable, QuitMode, Render, Window, WindowOptions, prelude::*};
use protocol::{Outbox, ToUi};
use std::{fmt::Display, io, path::PathBuf, sync::Arc};
use text::Buffer;

/// The connection to one running backend.
pub struct Link {
    /// Takes messages for the backend. Closing it asks the backend to end.
    pub outbox: Arc<Outbox>,
    /// Gives what the backend says. It ends when the backend does.
    pub receive: Receiver<ToUi>,
}

/// How to start the interface.
pub struct Options {
    /// The folder to open, as an absolute path.
    pub folder: Option<PathBuf>,
    /// Where to keep what must survive a crash, above all the journals of unsaved text.
    pub state_dir: PathBuf,
    /// Show some code, print `in colour` when it can be seen, and close the window when the standard input ends.
    ///
    /// Automated tests use this to check that a real window works, and to take a picture of it.
    pub smoke: bool,
}

/// Opens the window and stays here until it is closed.
///
/// `connect` starts a backend. It is called again when that one ends.
///
/// If no window can be opened, it prints the reason and ends the program with a failure.
pub fn run(connect: impl Fn() -> io::Result<Link> + 'static, options: Options) {
    let _ = connect; // The builder of the workspace replaces this.
    gpui_platform::application().run(move |cx: &mut App| {
        // On Linux without a screen, GPUI would go on with an invisible window and seem to hang.
        if cx.compositor_name() == "headless" {
            give_up("there is no display; WAYLAND_DISPLAY and DISPLAY are both unset");
        }
        // By default a Mac program stays open without windows. This one has a single window, so closing it is quitting.
        cx.set_quit_mode(QuitMode::LastWindowClosed);
        bind_keys(cx);
        let window = cx.open_window(WindowOptions::default(), move |window, cx| {
            cx.new(|cx| Shell::new(options.smoke, window, cx))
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
    editor: Entity<Editor>,
}

impl Shell {
    fn new(smoke: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The smoke test shows this very file.
        let (text, language) = if smoke { (include_str!("lib.rs"), Some(Language::Rust)) } else { ("", None) };
        let buffer = Buffer::new(text).expect("this is far below the largest size");
        let editor = cx.new(|cx| Editor::new(buffer, language, cx));
        window.focus(&editor.focus_handle(cx), cx);
        if smoke {
            // The first news from the editor is that it has read the code. The next frame shows the colours, and the system
            // asks for another one only after it has taken that.
            cx.observe_in(&editor, window, |_, _, window, _| {
                window.on_next_frame(|window, _| window.on_next_frame(|_, _| println!("in colour")));
            })
            .detach();
            let input_ended = cx.background_spawn(async { io::copy(&mut io::stdin(), &mut io::sink()) });
            cx.spawn_in(window, async move |_, cx| {
                let _ = input_ended.await;
                cx.update(|window, _| window.remove_window())
            })
            .detach();
        }
        Self { editor }
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.editor.clone()
    }
}
