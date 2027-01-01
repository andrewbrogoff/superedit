//! Validate a file handoff against the open folder before a window uses the sender's path.

use std::io;
use std::path::Path;

/// The sender cannot vouch for the path. Check both its spelling and where it leads, including the parent of a new file.
pub(super) fn check(folder: &Path, path: &Path) -> io::Result<bool> {
    protocol::tree_path(folder, path)?;
    // A trailing slash or "/." asks for a directory, even when the name is missing.
    if path.as_os_str() != path.components().as_path().as_os_str() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let missing = match path.symlink_metadata() {
        Ok(_) if path.metadata()?.is_file() => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => return Err(error),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let real = if missing { path.parent().unwrap() } else { path };
    if !folder.is_dir() {
        return Err(io::Error::other("the open folder is gone"));
    }
    if !real.canonicalize()?.starts_with(folder.canonicalize()?) {
        return Err(io::Error::other("it leads out of the open folder"));
    }
    // Windows can report a missing child even when its parent is a regular file.
    if missing && !real.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(missing)
}
