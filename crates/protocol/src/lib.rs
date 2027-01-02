//! What the two superedit processes say to each other, and how it is put on the pipe.
//!
//! The interface process owns all text. It sends [`ToBackend`] messages to the backend process, which works with files,
//! language servers, Git and debuggers, and sends [`ToUi`] messages back.
//!
//! - [`frame`] writes and reads one message on the pipe between the two processes.
//! - [`content_length`] does the same for language servers and debug adapters, which use a different format.
//! - [`line`](mod@line) reads messages that are one line each, from the program of an AI agent.
//! - [`Outbox`] holds messages waiting to be sent, and drops text that has already been replaced by newer text.
//!
//! Both processes are the same program file, so they always agree on these types and need no version check.
//!
//! Paths are absolute and must be valid Unicode. Lines and columns start at zero; see [`text::Point`].

mod clone;
pub mod content_length;
pub mod frame;
pub mod line;
mod messages;
mod outbox;
mod servers;
mod stamp;

pub use clone::clone_address;
pub use messages::*;
pub use outbox::Outbox;
pub use servers::{Dialect, asked_server, formatter, is_node_test, language_servers};
pub use stamp::{RealPlace, Stamp};

use std::ffi::OsString;
use std::io;

/// The largest message either format accepts, in bytes (64 MiB).
///
/// The largest document is 8 MiB. JSON writes some characters as six bytes, so its text needs at most 48 MiB.
pub const MAX_MESSAGE_BYTES: usize = 64 << 20;

/// How to start an outside tool. Unlike [`std::process::Command`], it can be kept and used again for a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCommand {
    /// The program's name or path.
    pub program: String,
    /// Its arguments.
    pub args: Vec<String>,
}

/// Variables that a program gets instead of those with the same names that superedit was started with.
pub type Variables = Vec<(&'static str, OsString)>;

/// Both processes must recognize a chosen tool even after it is gone. Relative paths start in the open folder, `~/` at home.
pub fn chosen_path(choice: &str, folder: &std::path::Path) -> std::path::PathBuf {
    let in_home = choice.strip_prefix("~/").and_then(|rest| Some(std::env::home_dir()?.join(rest)));
    // On Windows, a typed `/` becomes `\`, as in all other paths. Some tools compare them as text.
    in_home.unwrap_or_else(|| folder.join(choice)).components().collect()
}

/// The error for a message that breaks the format.
fn invalid(reason: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// A temporary name for a save, given the target's file name without the folder.
/// Fifty characters take at most 200 bytes, leaving room for the suffix within the 255-byte limit.
pub fn temporary_save_name(name: &str, number: u32) -> String {
    format!(".{name:.50}.superedit-{number}")
}

/// Whether the final component of a path has the form produced by [`temporary_save_name`].
pub fn is_temporary_save(path: &std::path::Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else { return false };
    let Some((target, number)) = name.strip_prefix('.').and_then(|rest| rest.rsplit_once(".superedit-")) else {
        return false;
    };
    // Rebuild the name to exclude signs, leading zeroes and overlong prefixes.
    !target.is_empty() && number.parse().is_ok_and(|number| temporary_save_name(target, number) == name)
}

/// Whether this is inside a folder of installed packages. TypeScript passes over those, in any letters and on every disk.
pub fn is_in_package(path: &std::path::Path) -> bool {
    let folders = ["node_modules", "bower_components", "jspm_packages"];
    path.iter().any(|name| folders.iter().any(|folder| name.eq_ignore_ascii_case(folder)))
}

/// A name to make in the tree, relative to the open folder. Both processes check this before using it.
/// The backend must also keep links on disk from leading out of the folder.
pub fn tree_path<'a>(root: &std::path::Path, path: &'a std::path::Path) -> io::Result<&'a std::path::Path> {
    use std::path::Component;
    let outside = || io::Error::other("choose a name inside the open folder");
    let relative = path.strip_prefix(root).map_err(|_| outside())?;
    relative.file_name().ok_or_else(outside)?;
    for part in relative.components() {
        let Component::Normal(name) = part else { return Err(outside()) };
        let name = name.to_str().ok_or_else(outside)?;
        if name.contains('\0') || cfg!(windows) && !windows_name(name) {
            return Err(io::Error::other(format!("this system does not allow the name {name:?}")));
        }
    }
    Ok(relative)
}

/// Whether a new project can have this name. It must be one name and not a path, which could lead to some other place.
pub fn project_name(name: &str) -> io::Result<()> {
    let path = std::path::Path::new(name);
    // Unlike the components of the path, this keeps what the user has typed: of `a/` the name is `a`.
    if path.file_name() != Some(name.as_ref()) {
        return Err(io::Error::other("choose a name, not a path"));
    }
    tree_path("".as_ref(), path).map(drop)
}

/// Whether a single name avoids Windows device names and forbidden characters.
pub fn windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    let device = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    !(matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || device.is_some_and(|number| {
            matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        })
        || name.ends_with(['.', ' '])
        || name.contains(|c: char| c < ' ' || r#"<>:"/\|?*"#.contains(c)))
}

/// Reject names that can hide a device, stream, Git metadata or environment file, on every host.
pub fn source_path(relative: &std::path::Path) -> bool {
    relative.file_name().is_some()
        && relative.components().all(|part| {
            let std::path::Component::Normal(name) = part else {
                return part == std::path::Component::CurDir;
            };
            let Some(name) = name.to_str() else { return false };
            let name = name.to_ascii_lowercase();
            windows_name(&name) && name != ".git" && name != ".env" && !name.starts_with(".env.")
        })
}

/// Splits a command-line place such as `:12:5` or `:12:5:` after the longest existing name.
pub fn file_place(argument: &str, exists: impl Fn(&str) -> bool) -> (&str, Option<text::Point>) {
    fn last(name: &str) -> Option<(&str, u32)> {
        let (path, digits) = name.rsplit_once(':')?;
        if path.is_empty() || digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
            return None;
        }
        Some((path, digits.parse().unwrap_or(u32::MAX).saturating_sub(1)))
    }
    if exists(argument) {
        return (argument, None);
    }
    let name = argument.strip_suffix(':').unwrap_or(argument);
    let Some((path, number)) = last(name) else { return (argument, None) };
    match last(path).filter(|_| !exists(path)) {
        Some((path, line)) => (path, Some(text::Point { line, utf16: number })),
        None => (path, Some(text::Point { line: number, utf16: 0 })),
    }
}
