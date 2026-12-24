//! Writes a document to disk so that a crash at any moment leaves the old file or the new one, never a mix.
//!
//! The text goes into a temporary file beside the real one, which then takes the real one's place in a single step.
//!
//! What this cannot do:
//!
//! - If the file has a second name (a hard link), that name keeps the old content.
//! - If another program writes in the instant between our last look at the file and the swap, its change is lost.
//! - A file in a folder where we may not create files cannot be saved, even if the file itself is writable.
//! - Access lists and extended attributes are not kept.
//! - A backend that is killed while it saves leaves its temporary file behind, hidden, such as `.main.rs.superedit-0`.

use crate::files::{failed, open_regular, read_start};
use protocol::{Failure, Response, Snapshot, Stamp};
use std::fs::{self, File, OpenOptions};
#[cfg(unix)]
use std::fs::{Metadata, Permissions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use text::MAX_BYTES;

/// Saves a document if the file still has the `expected` stamp, or does not exist when that is `None`.
///
/// The interface repeats a save when it does not know whether the last one worked. So a file that already holds the text is a success.
pub fn save(snapshot: &Snapshot, expected: Option<Stamp>) -> Result<Response, Failure> {
    let text = snapshot.text.as_bytes();
    if text.len() > MAX_BYTES {
        return Err(Failure::TooLarge);
    }
    match write(Path::new(&snapshot.path), text, expected) {
        Ok(true) => Ok(Response::Saved { version: snapshot.version, stamp: Stamp::of(text) }),
        Ok(false) => Err(Failure::Conflict),
        Err(error) => Err(failed(&snapshot.path, error)),
    }
}

/// Makes the file hold `text`. Returns `false` if the file is not the one we expected.
fn write(path: &Path, text: &[u8], expected: Option<Stamp>) -> io::Result<bool> {
    let target = follow_links(path)?;
    if if_exists(read_start(&target))?.as_deref() == Some(text) {
        return Ok(true);
    }
    // Replacing a file needs no permission to write to it. So ask for that here, or we would overwrite read-only files.
    let old = if_exists(open_regular(&target, OpenOptions::new().write(true)))?;
    let (temporary, file) = create_temporary(&target)?;
    let result = fill(file, old, text).and_then(|()| replace_patiently(&temporary, &target, expected));
    // After a success its name is free again, and another superedit may be using it already.
    if !matches!(result, Ok(true)) {
        let _ = fs::remove_file(&temporary);
    }
    result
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

/// Turns "not found" into `None`. A new document has no file yet.
fn if_exists<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

/// Creates an empty file beside `target`, under the first name that nobody uses.
fn create_temporary(target: &Path) -> io::Result<(PathBuf, File)> {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    // Systems allow 255 bytes for a name. Fifty characters take at most 200, which leaves room for the rest.
    let start: String = name.chars().take(50).collect();
    let mut number = 0_u32;
    loop {
        let temporary = target.with_file_name(format!(".{start}.superedit-{number}"));
        match File::create_new(&temporary) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
            result => return result.map(|file| (temporary, file)),
        }
    }
}

/// Writes the text to the new file and waits until it is really on the disk.
fn fill(mut file: File, old: Option<File>, text: &[u8]) -> io::Result<()> {
    // Do this first, so that a private text is never readable for others.
    if let Some(old) = old {
        let old = old.metadata()?;
        let permissions = old.permissions();
        #[cfg(unix)]
        let permissions = keep_group(&old, &file, permissions);
        file.set_permissions(permissions)?;
    }
    file.write_all(text)?;
    file.sync_all()
}

/// Gives the new file the group of the old one. Returns the permissions that fit the group it then has.
#[cfg(unix)]
fn keep_group(old: &Metadata, new: &File, mut permissions: Permissions) -> Permissions {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
    if fchown(new, None, Some(old.gid())).is_err() {
        // The user is not in that group, so the file gets the user's own group. Members of both groups and everyone else
        // now have only the rights that the old group and everyone had: a save must never open a file to more people.
        let shared = (old.mode() >> 3) & old.mode() & 0o007;
        permissions.set_mode((old.mode() & 0o700) + shared * 0o011);
    }
    permissions
}

/// Tries for about a second. On Windows a virus scanner or another program can block a file for a moment.
fn replace_patiently(temporary: &Path, target: &Path, expected: Option<Stamp>) -> io::Result<bool> {
    for _ in 0..20 {
        if let Ok(replaced) = replace(temporary, target, expected) {
            return Ok(replaced);
        }
        thread::sleep(Duration::from_millis(50));
    }
    replace(temporary, target, expected)
}

/// Puts the finished temporary file in the place of the real one. Returns `false` if that is not the file we expected.
fn replace(temporary: &Path, target: &Path, expected: Option<Stamp>) -> io::Result<bool> {
    // Look again on every try: whoever blocked the last one may have been writing to the file.
    let disk = if_exists(read_start(target))?;
    if disk.as_deref().map(Stamp::of) != expected {
        return Ok(false);
    }
    fs::rename(temporary, target)?;
    // Makes the new name survive a power cut. The save has already worked, so a file system that cannot do this is no error.
    #[cfg(unix)]
    let _ = File::open(target.parent().unwrap_or(target)).and_then(|folder| folder.sync_all());
    Ok(true)
}
