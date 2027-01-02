//! The superedit window and everything drawn in it.
//!
//! This crate uses GPUI, the interface library made for the Zed editor. GPUI calls [`Render::render`] on a view
//! whenever the window needs drawing, and the view answers with the elements to show.
//!
//! The window holds one [`Workspace`]: the open folder with its files, tabs and messages. Each open document has an [`Editor`]. The text
//! itself, and what keeps it from being lost, is in a [`Document`].

mod arguments;
mod backend;
mod bar;
mod branches;
mod breakpoints;
mod button;
mod changed_lines;
mod changes;
mod clone;
mod command_list;
mod commands;
mod commit;
mod compared;
mod completion;
mod debug_panel;
mod debugger;
mod definition;
mod differences;
mod document;
mod documentation;
mod drawing;
mod editor;
mod embedded;
mod environments;
mod evaluate;
mod file_commands;
mod find;
mod first_line;
mod fit;
mod fixes;
mod folders;
mod font;
mod format;
mod git;
mod go_to;
mod highlight;
mod history;
mod home;
mod icon;
mod indentation;
mod input;
mod keys;
mod line;
mod long_line;
mod mouse;
mod new_project;
mod notice;
mod output;
mod panel;
mod paused;
mod picker;
mod place;
mod popup;
mod printout;
mod problems;
mod push;
mod remote;
mod rename;
pub mod running;
mod scrollbar;
mod search;
mod staging;
mod starting;
mod state_file;
mod status;
mod tabs;
pub mod terminal;
mod terminal_panel;
mod test_panel;
mod test_results;
mod test_run;
mod test_signs;
mod text_size;
mod theme;
mod title_bar;
mod tools;
mod tree;
mod trust;
mod two_texts;
mod typing;
mod undo;
mod uses;
mod walk;
mod working_copy;
mod workspace;
mod wrap;
mod yaml_depth;

pub use document::{Document, Store};
pub use editor::Editor;
pub use environments::chosen_environments;
pub use folders::NewWindow;
pub use font::{code_font, load_fonts};
pub use highlight::{Language, Syntax};
pub use keys::bind_keys;
pub use place::{LEAST_SIZE, Monitor, disk_spelling, folder_for_file, was_moved, window_options};
pub use terminal_panel::NoTerminals;
pub use theme::{CellColour, Choice, Mode, ThemeName, cell_colours, choose, set_appearance, terminal_colours};
pub use trust::{answer_about, is_trusted, real_folder, set_answer};
pub use workspace::Workspace;

use futures::channel::mpsc::Receiver;
use gpui::{App, Context, QuitMode, Window, prelude::*};
use protocol::{Outbox, ToUi};
use std::{fmt::Display, io, path::Path, path::PathBuf, sync::Arc};

/// A late terminal reply must not overwrite a newer copy from any part of the window.
#[derive(Default)]
struct PendingCopy(Option<gpui::Task<()>>);

impl gpui::Global for PendingCopy {}

fn write_to_clipboard(cx: &mut App, item: gpui::ClipboardItem) {
    cx.default_global::<PendingCopy>().0 = None;
    cx.write_to_clipboard(item);
}

/// The connection to one running backend.
pub struct Link {
    /// Takes messages for the backend. Closing it asks the backend to end.
    pub outbox: Arc<Outbox>,
    /// Gives what the backend says. It ends when the backend does.
    pub receive: Receiver<ToUi>,
}

/// How to start the interface.
pub struct Options {
    /// The folder to open, as an absolute path. Without one, it is the last one, or Home if the user has closed that.
    pub folder: Option<PathBuf>,
    /// Open this file after bringing back the other tabs.
    pub file: Option<running::OpenFile>,
    /// Where to keep what must survive a crash, above all the journals of unsaved text.
    pub state_dir: PathBuf,
    /// Show some code, print `in colour` when it can be seen, and close the window when the standard input ends.
    ///
    /// Automated tests use this to check that a real window works, and to take a picture of it.
    pub smoke: bool,
    /// Starts another window for a folder.
    pub new_window: fn(&Path) -> io::Result<()>,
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
        // The Windows terminal must meet the two conditions in docs/plan.md before we offer it.
        #[cfg(windows)]
        cx.set_global(NoTerminals);
        load_fonts(fonts, cx);
        cx.set_global(NewWindow(options.new_window));
        let place = window_options(&Monitor::all(cx), &options.state_dir);
        let window = cx.open_window(place, move |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(connect, options.state_dir, window, cx);
                match options.folder {
                    _ if options.smoke => show_code(&mut workspace, window, cx),
                    Some(folder) => workspace.open_at(&folder, options.file, window, cx),
                    None => workspace.open_last_folder(window, cx),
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
