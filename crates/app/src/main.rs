//! The superedit program. It reads the command line and starts the interface, the server for agents,
//! or the backend if the interface asks for that.

#[cfg(unix)]
use backend::terminal::child as run_terminal;
use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use superedit::{
    connect, finish_cleanup, folder_to_open, new_window, run_backend, serve_agent, state_folder, window_to_open,
};
use ui::tell_without_window;

const USAGE: &str = "usage: superedit [--] [folder | file[:line[:column]]]
       superedit mcp [folder]
       superedit --smoke

  With no argument, the last folder opens again, or a list if you closed it. Lines and columns start at 1.
  Use -- before a name that starts with a dash.
  The command ends as soon as a running window takes the file or folder.
  Otherwise it waits until the new window closes.

  mcp      answer an AI agent that works in this folder; the program that runs the agent starts this
  --smoke  show some code until the standard input ends (for automated tests)";

const TERMINAL: &str = if cfg!(windows) { "--terminal-host" } else { "--terminal-child" };

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    let (path, smoke) = match arguments.as_slice() {
        [] => (None, false),
        [only] if only == "--smoke" => (None, true),
        // Only for our own use: this is how the backend starts each terminal.
        [role, rest @ ..] if role == TERMINAL => return run_terminal(rest),
        // Only for our own use: this is how the interface starts its backend.
        [only] if only == "--backend" => {
            run_backend(backend::run);
            return ExitCode::SUCCESS;
        }
        [first, folder @ ..] if first == "mcp" && folder.len() < 2 => return serve(folder.first()),
        [end, path] if end == "--" => (Some(path), false),
        [path] if !path.as_encoded_bytes().starts_with(b"-") => (Some(path), false),
        _ => {
            tell_without_window(USAGE);
            return ExitCode::from(2);
        }
    };
    // Restart before posting anything, or a slow window would get the same request twice.
    #[cfg(target_os = "linux")]
    superedit::restart_with_memory_setting();
    let options = state_folder().and_then(|state_dir| match path {
        Some(path) => window_to_open(Path::new(path), state_dir),
        None => Ok(Some(ui::Options { folder: None, file: None, state_dir, smoke, new_window })),
    });
    match options {
        Ok(None) => {
            println!("opened in the running window");
            ExitCode::SUCCESS
        }
        Ok(Some(options)) => {
            #[cfg(windows)]
            show_first_panic();
            ui::run(connect, options);
            finish_cleanup();
            ExitCode::SUCCESS
        }
        Err(reason) => {
            tell_without_window(format!("superedit: {reason}"));
            ExitCode::FAILURE
        }
    }
}

/// The backend sends what to start later.
#[cfg(windows)]
fn run_terminal(_: &[OsString]) -> ExitCode {
    backend::terminal::host()
}

/// Without a folder it is the one that we were started in.
fn serve(folder: Option<&OsString>) -> ExitCode {
    let folder = folder_to_open(folder.map_or(Path::new("."), Path::new));
    let served = folder.and_then(|folder| {
        serve_agent(&folder, &state_folder()?)
            .map_err(|error| format!("the agent cannot be answered any more: {error}"))
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            // No terminal may open here, as `tell_without_window` does: an agent's program started us, not the user.
            eprintln!("superedit: {reason}");
            ExitCode::FAILURE
        }
    }
}

/// On Windows, GPUI panics if there is no graphics driver. Without a terminal, nobody would see why the program ended.
///
/// Only the first panic counts, because the others are often caused by it.
#[cfg(windows)]
fn show_first_panic() {
    let print = std::panic::take_hook();
    let first = std::sync::Once::new();
    std::panic::set_hook(Box::new(move |panic| {
        print(panic);
        first.call_once(|| ui::show_if_there_is_no_terminal(&panic.to_string()));
    }));
}
