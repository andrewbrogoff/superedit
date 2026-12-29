//! Finds the outside programs superedit works with, such as language servers.
//!
//! Most are found on `PATH`. The user can name others in `.config/superedit/tools.json` in their home folder, on every system:
//!
//! ```json
//! { "js-debug": ["node", "/opt/js-debug/src/dapDebugServer.js"] }
//! ```
//!
//! That is needed for tools that are not on `PATH`, and on macOS, where apps do not get the `PATH` of the terminal.
//! The opened folder is never searched, because a stranger's project could bring its own program. Only the Python of the
//! project can come from there, see `environment.rs`.

use protocol::{Failure, ToolCommand};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

/// Finds out how to start a tool: the user's own setting for `name`, or else the program `name` on `PATH` with `args`.
///
/// The failure is `Unsupported` if there is no such program, and `Failed` if the user's setting is wrong.
pub fn find_tool(name: &str, args: &[&str]) -> Result<ToolCommand, Failure> {
    if let Some(command) = configured_tool(name)? {
        return Ok(command);
    }
    let args = args.iter().copied().map(String::from).collect();
    command(name, args)
}

/// Only a setting in tools.json should override the shell's own choice on PATH.
pub fn configured_tool(name: &str) -> Result<Option<ToolCommand>, Failure> {
    let Some(command_line) = users_command(name).map_err(Failure::Failed)? else { return Ok(None) };
    let no_program = || Failure::Failed(format!("tools.json gives no program for {name}"));
    let (program, args) = command_line.split_first().ok_or_else(no_program)?;
    command(program, args.to_vec()).map(Some)
}

fn command(program: &str, args: Vec<String>) -> Result<ToolCommand, Failure> {
    let program = if Path::new(program).is_absolute() { program.to_owned() } else { find_on_path(program)? };
    Ok(ToolCommand { program, args })
}

/// Reads the user's setting for one tool: the program and its arguments.
fn users_command(name: &str) -> Result<Option<Vec<String>>, String> {
    let Some(home) = env::home_dir() else { return Ok(None) };
    let file = home.join(".config/superedit/tools.json");
    let read = || -> io::Result<HashMap<String, Vec<String>>> { Ok(serde_json::from_slice(&fs::read(&file)?)?) };
    match read() {
        Ok(mut commands) => Ok(commands.remove(name)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

/// Like [`find_tool`], but adds how to get the tool if there is none.
pub fn find_or_explain(name: &str, args: &[&str], hint: &str) -> Result<ToolCommand, Failure> {
    find_tool(name, args).map_err(|failure| match failure {
        Failure::Unsupported(reason) => Failure::Unsupported(format!("{reason}. {hint}")),
        wrong_setting => wrong_setting,
    })
}

/// Finds a program without asking for the user's setting.
pub fn find_on_path(program: &str) -> Result<String, Failure> {
    let path = env::var_os("PATH").unwrap_or_default();
    // On Windows, tools can also be `.cmd` files, as npm makes them, or `.bat` files. The user's setting may name the ending.
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    env::split_paths(&path)
        // An entry like "." would mean a different folder each time, perhaps the opened one.
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| endings.iter().map(move |ending| folder.join(format!("{program}{ending}"))))
        // Windows cannot start a file without an ending. pyenv has a `python` for other shells beside its `python.bat`.
        .find(|file| file.is_file() && (cfg!(unix) || file.extension().is_some()))
        .and_then(|file| file.into_os_string().into_string().ok())
        .ok_or_else(|| Failure::Unsupported(format!("{program} was not found on PATH")))
}
