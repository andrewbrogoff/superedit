//! The superedit window and everything drawn in it.
//!
//! This crate uses GPUI, the interface library made for the Zed editor. GPUI calls [`Render::render`] on a view
//! whenever the window needs drawing, and the view answers with the elements to show.
//!
//! The window holds one [`Workspace`]: the open folder with its files, tabs and messages. Each open document has an [`Editor`]. The text
//! itself, and what keeps it from being lost, is in a [`Document`].

mod backend;
mod button;
mod completion;
mod definition;
mod document;
mod drawing;
mod editor;
mod font;
mod highlight;
mod icon;
mod input;
mod keys;
mod line;
mod mouse;
mod notice;
mod panel;
mod popup;
mod problems;
mod rename;
mod status;
mod tabs;
mod theme;
mod title_bar;
mod tools;
mod tree;
mod trust;
mod workspace;

pub use document::{Document, Store};
pub use editor::Editor;
pub use font::load_font;
pub use highlight::{Language, Syntax};
pub use keys::bind_keys;
pub use theme::set_appearance;
pub use workspace::Workspace;

use futures::channel::mpsc::Receiver;
use gpui::{App, Context, QuitMode, Window, WindowOptions, prelude::*};
use protocol::{Outbox, ToUi};
use std::{fmt::Display, io, path::PathBuf, sync::Arc};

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
    gpui_platform::application().run(move |cx: &mut App| {
        // On Linux without a screen, GPUI would go on with an invisible window and seem to hang.
        if cx.compositor_name() == "headless" {
            give_up("there is no display; WAYLAND_DISPLAY and DISPLAY are both unset");
        }
        // By default a Mac program stays open without windows. This one has a single window, so closing it is quitting.
        cx.set_quit_mode(QuitMode::LastWindowClosed);
        bind_keys(cx);
        load_font(cx);
        let window = cx.open_window(WindowOptions::default(), move |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(connect, options.state_dir, window, cx);
                match options.folder {
                    _ if options.smoke => show_code(&mut workspace, window, cx),
                    Some(folder) => workspace.open_folder(&folder, window, cx),
                    None => workspace.choose_folder(window, cx),
                }
                workspace
            })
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

/// Shows this very file, beside the files of the current folder, until the standard input ends.
fn show_code(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let folder = std::env::current_dir().unwrap_or_else(|error| give_up(error));
    workspace.show_folder(&folder, window, cx);
    workspace.add_untitled(include_str!("lib.rs"), Some(Language::Rust), window, cx);
    if let Some(editor) = workspace.editor().cloned() {
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
    }
    let mut is_shown = false;
    window
        .observe(&cx.entity(), cx, move |workspace, window, cx| {
            if !is_shown && workspace.read(cx).is_complete(cx) {
                is_shown = true;
                // The next frame shows it, and the system asks for another one only after it has taken that.
                window.on_next_frame(|window, _| window.on_next_frame(|_, _| println!("in colour")));
            }
        })
        .detach();
    let input_ended = cx.background_spawn(async { io::copy(&mut io::stdin(), &mut io::sink()) });
    cx.spawn_in(window, async move |_, cx| {
        let _ = input_ended.await;
        cx.update(|window, _| window.remove_window())
    })
    .detach();
}
