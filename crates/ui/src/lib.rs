//! The superedit window and everything drawn in it.
//!
//! This crate uses GPUI, the interface library made for the Zed editor. GPUI calls [`Render::render`] on a view
//! whenever the window needs drawing, and the view answers with the elements to show.
//!
//! The window holds one [`Workspace`]: the open folder with its files, tabs and messages. Each open document has an [`Editor`]. The text
//! itself, and what keeps it from being lost, is in a [`Document`].

mod backend;
mod bar;
mod breakpoints;
mod button;
mod changed_lines;
mod changes;
mod commands;
mod commit;
mod compared;
mod completion;
mod debug_panel;
mod debugger;
mod definition;
mod differences;
mod document;
mod drawing;
mod editor;
mod file_commands;
mod find;
mod fit;
mod font;
mod format;
mod git;
mod go_to;
mod highlight;
mod icon;
mod input;
mod keys;
mod line;
mod mouse;
mod notice;
mod output;
mod panel;
mod paused;
mod picker;
mod popup;
mod printout;
mod problems;
mod rename;
mod staging;
mod starting;
mod state_file;
mod status;
mod tabs;
pub mod terminal;
mod test_run;
mod theme;
mod title_bar;
mod tools;
mod tree;
mod trust;
mod two_texts;
mod typing;
mod walk;
mod workspace;
mod wrap;

pub use document::{Document, Store};
pub use editor::Editor;
pub use font::{code_font, load_fonts};
pub use highlight::{Language, Syntax};
pub use keys::bind_keys;
pub use theme::{CellColour, Choice, Mode, ThemeName, cell_colours, choose, set_appearance, terminal_colours};
pub use trust::{is_trusted, real_folder};
pub use workspace::Workspace;

use futures::channel::mpsc::Receiver;
use gpui::{
    App, Bounds, Context, DEFAULT_WINDOW_SIZE, Pixels, QuitMode, Size, Window, WindowBounds, WindowOptions, prelude::*,
    px, size,
};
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

/// How small the user can make the window. The files, and beside them a few lines of text, still fit.
pub const LEAST_SIZE: Size<Pixels> = size(px(420.0), px(240.0));

/// What the title bar and the borders of the system may add at each side of the window. GPUI does not count them.
const BORDER: Pixels = px(32.0);

/// Where the window starts: in the middle of `visible`, which is the part of the screen that no taskbar covers.
///
/// GPUI's own choice can be as large as the whole screen. The title bar is then above its upper edge.
fn first_place(visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let room = visible.inset(BORDER).size;
    Bounds::centered_at(visible.center(), DEFAULT_WINDOW_SIZE.min(&room))
}

/// What the system must know before it opens the window. Wayland names no screen, and places windows by itself.
pub fn window_options(visible: Option<Bounds<Pixels>>) -> WindowOptions {
    let window_bounds = visible.map(|visible| WindowBounds::Windowed(first_place(visible)));
    // Linux finds the name and the icon of the window's program by this, in the file `packaging/ID.desktop`.
    let app_id = Some("io.github.andrewbrogoff.superedit".into());
    WindowOptions { window_bounds, window_min_size: Some(LEAST_SIZE), app_id, ..Default::default() }
}

/// Opens the window and stays here until it is closed.
///
/// `connect` starts a backend. It is called again when that one ends.
///
/// If no window can be opened, it prints the reason and ends the program with a failure.
pub fn run(connect: impl Fn() -> io::Result<Link> + 'static, options: Options) {
    let platform = gpui_platform::current_platform(false);
    let fonts = platform.text_system();
    gpui::Application::with_platform(platform).run(move |cx: &mut App| {
        // On Linux without a screen, GPUI would go on with an invisible window and seem to hang.
        if cx.compositor_name() == "headless" {
            give_up("there is no display; WAYLAND_DISPLAY and DISPLAY are both unset");
        }
        // By default a Mac program stays open without windows. This one has a single window, so closing it is quitting.
        cx.set_quit_mode(QuitMode::LastWindowClosed);
        bind_keys(cx);
        load_fonts(fonts, cx);
        let visible = cx.primary_display().map(|display| display.visible_bounds());
        let window = cx.open_window(window_options(visible), move |window, cx| {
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
    tell_without_window(format!("superedit could not open its window: {reason}"));
    std::process::exit(1);
}

/// Prints something that the user must know although there is no window.
pub fn tell_without_window(message: impl Display) {
    eprintln!("{message}");
    #[cfg(windows)]
    show_if_there_is_no_terminal(&message.to_string());
}

/// If superedit was started from Explorer, it has nowhere to print. Then this opens a terminal that waits for a key.
#[cfg(windows)]
pub fn show_if_there_is_no_terminal(message: &str) {
    if std::os::windows::io::AsRawHandle::as_raw_handle(&io::stderr()).is_null() {
        // Like this, `cmd` takes no sign in the message for a command. With `/d` it runs nothing that others have set up for it.
        let mut terminal = std::process::Command::new("cmd");
        let _ = terminal.args(["/d", "/v:on", "/c", "echo !MESSAGE!& pause"]).env("MESSAGE", message).spawn();
    }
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
