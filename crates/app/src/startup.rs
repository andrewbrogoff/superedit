//! What must be known before the window opens: the folder to work on, and where to keep what must survive a crash.

use std::env;
use std::fs::DirBuilder;
use std::path::{Component, Path, PathBuf, absolute};

/// Turns the folder from the command line into the path that the whole program uses for it, or says why it cannot be opened.
///
/// The path is absolute, because both processes and every tool must mean the same folder by it. Links in it are kept, so that
/// the user sees the name they know.
pub fn folder_to_open(argument: &Path) -> Result<PathBuf, String> {
    let explain = |error| format!("{} cannot be opened: {error}", argument.display());
    let folder = absolute(argument).map_err(explain)?;
    let folder = if folder.components().any(|part| part == Component::ParentDir) {
        // Language servers shorten "project/src/.." to "project", and then we would not know our own files again.
        // Only the disk can say what is above a link.
        folder.canonicalize().map_err(explain)?
    } else {
        // Paths are compared as text. This drops the last slash of "project/".
        folder.components().collect()
    };
    if !folder.metadata().map_err(explain)?.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    if folder.to_str().is_none() {
        return Err(format!("{} cannot be opened, because its path is not valid Unicode", folder.display()));
    }
    Ok(folder)
}

/// Finds the folder for what must survive a crash, above all unsaved text, and creates it if needed. A new one can be read only by this user.
pub fn state_folder() -> Result<PathBuf, String> {
    // A relative path would lead into whatever folder we were started in, perhaps the user's project.
    let place = usual_place().filter(|place| place.is_absolute());
    let folder = place.ok_or("there is no home folder to keep unsaved text in")?.join("superedit");
    let mut builder = DirBuilder::new();
    // On Windows, the user's own folders are private already, and so is everything in them.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let created = builder.recursive(true).create(&folder);
    created.map_err(|error| format!("{} cannot be created: {error}", folder.display()))?;
    Ok(folder)
}

/// Where programs keep such things on this system.
fn usual_place() -> Option<PathBuf> {
    if cfg!(windows) {
        return env::var_os("LOCALAPPDATA").map(PathBuf::from);
    }
    if cfg!(target_os = "macos") {
        return Some(env::home_dir()?.join("Library/Application Support"));
    }
    let chosen = env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|place| place.is_absolute());
    chosen.or_else(|| Some(env::home_dir()?.join(".local/state")))
}
