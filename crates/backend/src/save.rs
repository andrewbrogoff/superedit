//! Writes a document to disk so that a crash at any moment leaves the old file or the new one, never a mix.
//!
//! The text goes into a temporary file beside the real one, which then takes the real one's place in a single step.
//!
//! Two limits remain. If the file has a second name (a hard link), that name keeps the old content. And if another program writes
//! in the instant between our last look at the file and the swap, its change is lost.

use crate::files::{failed, open_regular, read_start};
use protocol::{Failure, Response, Snapshot, Stamp};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{process, thread};
use text::MAX_BYTES;

/// Saves a document if the file still has the `expected` stamp, or does not exist when that is `None`.
///
/// The interface repeats a save when it does not know whether the last one worked. So a file that already holds the text is a success.
pub fn save(snapshot: &Snapshot, expected: Option<Stamp>) -> Result<Response, Failure> {
    let text = snapshot.text.as_bytes();
    if text.len() > MAX_BYTES {
        return Err(Failure::TooLarge);
    }
    let target = follow_links(Path::new(&snapshot.path)).map_err(|error| failed(&snapshot.path, error))?;
    let prefix = temporary_prefix(&target);
    remove_leftovers(&target, &prefix);

    let temporary = target.with_file_name(format!("{prefix}{}", process::id()));
    let result = write_temporary(&temporary, &target, text).and_then(|()| replace(&temporary, &target, text, expected));
    // If it took the place of the real file, it is gone from here already.
    let _ = fs::remove_file(&temporary);
    match result {
        Ok(true) => Ok(Response::Saved { version: snapshot.version, stamp: Stamp::of(text) }),
        Ok(false) => Err(Failure::Conflict),
        Err(error) => Err(failed(&snapshot.path, error)),
    }
}

/// Finds the real file, so that saving through a link changes the file and keeps the link.
fn follow_links(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        // A new file cannot be looked up, but its folder can. A link to a missing file stays an error.
        Err(error) if error.kind() == ErrorKind::NotFound && !path.is_symlink() => {
            let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Err(error) };
            Ok(folder.canonicalize()?.join(name))
        }
        found => found,
    }
}

/// How the temporary files for `target` are named, up to the process number at the end: `.main.rs.superedit-`.
fn temporary_prefix(target: &Path) -> String {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    // Systems allow 255 bytes for a name. Fifty characters take at most 200, which leaves room for the rest.
    let start: String = name.chars().take(50).collect();
    format!(".{start}.superedit-")
}

/// Deletes the temporary files of backends that were killed while they saved this file.
fn remove_leftovers(target: &Path, prefix: &str) {
    let folder = target.parent().unwrap_or(target);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let number = name.to_str().and_then(|name| name.strip_prefix(prefix));
        if number.is_some_and(|number| number.parse::<u32>().is_ok()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Writes the text to a new file with the permissions of the file it will replace, and waits until it is really on the disk.
fn write_temporary(temporary: &Path, target: &Path, text: &[u8]) -> io::Result<()> {
    // Replacing a file needs no permission to write to it. So ask for that here, or we would overwrite read-only files.
    let old = if_exists(open_regular(target, OpenOptions::new().write(true)))?;
    let mut file = File::create_new(temporary)?;
    // Set this first, so that a private file is never readable for others.
    if let Some(old) = old {
        file.set_permissions(old.metadata()?.permissions())?;
    }
    file.write_all(text)?;
    file.sync_all()
}

/// Turns "not found" into `None`. A new document has no file yet.
fn if_exists<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

/// Puts the finished temporary file in the place of the real one. Returns `false` if that is not the file we expected.
fn replace(temporary: &Path, target: &Path, text: &[u8], expected: Option<Stamp>) -> io::Result<bool> {
    let disk = if_exists(read_start(target))?;
    if disk.as_deref() == Some(text) {
        return Ok(true);
    }
    if disk.as_deref().map(Stamp::of) != expected {
        return Ok(false);
    }
    rename_patiently(temporary, target)?;
    // Makes the new name survive a power cut. The save has already worked, so a file system that cannot do this is no error.
    #[cfg(unix)]
    let _ = File::open(target.parent().unwrap_or(target)).and_then(|folder| folder.sync_all());
    Ok(true)
}

/// Tries for about a second. On Windows a virus scanner or another program can block a file for a moment.
fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..20 {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    fs::rename(from, to)
}
