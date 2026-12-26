//! Writes a document to disk so that a crash at any moment leaves the old file or the new one, never a mix.
//!
//! The text goes into a temporary file beside the real one, which then takes the real one's place in a single step.
//!
//! What this cannot do:
//!
//! - If the file has a second name (a hard link), that name keeps the old content.
//! - If another program writes in the instant between our last look at the file and the swap, its change is lost.
//!   Rights and links are looked at earlier: if they change while the text is being written, that is not noticed.
//! - A file in a folder where we may not create files cannot be saved, even if the file itself is writable.
//! - Access lists and extended attributes are not kept. On Windows the new file takes the access list of its folder.
//! - A file that belongs to someone else belongs to the user who saved it afterwards.
//! - A backend that is killed while it saves leaves its temporary file behind, such as `.main.rs.superedit-0`. Only Unix hides it.

use crate::files::{open_regular, read_start};
use protocol::{Failure, Response, Snapshot, Stamp};
use std::fs::{self, File, OpenOptions};
#[cfg(unix)]
use std::fs::{Metadata, Permissions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use text::MAX_BYTES;

/// Saves a document if the file still has the `expected` stamp, or does not exist when that is `None`.
///
/// The interface repeats a save when it does not know whether the last one worked. So a file that already holds the text is a success.
pub fn save(snapshot: &Snapshot, expected: Option<Stamp>) -> Result<Response, Failure> {
    let text = snapshot.text.as_bytes();
    if text.len() > MAX_BYTES {
        return Err(Failure::TooLarge);
    }
    // On Windows a virus scanner or another program can block a file for a moment, so an error counts only after a second.
    let start = Instant::now();
    loop {
        match write(Path::new(&snapshot.path), text, expected) {
            Ok(true) => {
                let stamp = Stamp::of_file(Path::new(&snapshot.path), text);
                return Ok(Response::Saved { version: snapshot.version, stamp });
            }
            Ok(false) => return Err(Failure::Conflict),
            Err(error) if start.elapsed().as_secs() > 0 => {
                return Err(Failure::Failed(reason(&error, Path::new(&snapshot.path))));
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// What the user can do something about, in plain words. The interface puts the name of the file before it.
const REASONS: [(ErrorKind, &str); 5] = [
    (ErrorKind::PermissionDenied, "you may not change it, or may not make files in its folder"),
    (ErrorKind::StorageFull, "the disk is full"),
    (ErrorKind::ReadOnlyFilesystem, "its disk can only be read"),
    (ErrorKind::NotFound, "its folder is gone"),
    (ErrorKind::NotADirectory, "its folder is gone"),
];

fn reason(error: &io::Error, path: &Path) -> String {
    if error.kind() == ErrorKind::NotFound && path.is_symlink() {
        return "it is a link to a file that is gone".into();
    }
    let known = REASONS.iter().find(|(kind, _)| *kind == error.kind());
    known.map_or_else(|| error.to_string(), |(_, words)| (*words).into())
}

/// Makes the file hold `text`. Returns `false` if the file is not the one we expected.
///
/// After an error this starts from nothing, because whoever blocked the file may have changed anything about it.
fn write(path: &Path, text: &[u8], expected: Option<Stamp>) -> io::Result<bool> {
    let target = follow_links(path)?;
    if let Some(answer) = look(path, &target, text, expected)? {
        return Ok(answer);
    }
    // Replacing a file needs no permission to write to it. So ask for that here, or we would overwrite read-only files.
    let old = expected.map(|_| open_regular(&target, OpenOptions::new().write(true))).transpose()?;
    let (temporary, file) = create_temporary(&target, old.is_some())?;
    // Look again, because writing a large text takes time.
    let result = fill(file, old, text).and_then(|()| look(path, &target, text, expected)).and_then(|answer| {
        if answer.is_none() {
            replace(&temporary, &target)?;
        }
        Ok(answer)
    });
    // Once the file is replaced, the temporary name is free again, and another superedit may be using it already.
    if !matches!(result, Ok(None)) {
        let _ = fs::remove_file(&temporary);
    }
    Ok(result?.unwrap_or(true))
}

/// Looks at the file on disk. Returns the answer of [`write()`] if there is one already, or `None` if the file is to be replaced.
fn look(path: &Path, target: &Path, text: &[u8], expected: Option<Stamp>) -> io::Result<Option<bool>> {
    let disk = match read_start(target) {
        // A new document has no file yet.
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        result => Some(result?),
    };
    if disk.as_deref() == Some(text) {
        return Ok(Some(true));
    }
    // Its stamp covers only the start, so a change further back would be lost.
    if disk.as_ref().is_some_and(|disk| disk.len() > MAX_BYTES) {
        return Err(io::Error::other("the file has grown past the size superedit can change"));
    }
    // The stamp says through which links the file was read. Through others, it is not the file that the user has seen.
    Ok((disk.as_deref().map(|disk| Stamp::of_file(path, disk)) != expected).then_some(false))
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

/// Creates an empty file beside `target`, under the first name that nobody uses.
fn create_temporary(target: &Path, replaces_a_file: bool) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if replaces_a_file {
        // Whoever opens it before it has the rights of the old file could read a private text later.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    // Systems allow 255 bytes for a name. Fifty characters take at most 200, which leaves room for the rest.
    let start: String = name.chars().take(50).collect();
    let mut number = 0_u32;
    // The local history knows these names, and leaves them out: see `is_of_a_save` in the crate `git`.
    loop {
        let temporary = target.with_file_name(format!(".{start}.superedit-{number}"));
        match options.open(&temporary) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
            result => return result.map(|file| (temporary, file)),
        }
    }
}

/// Gives the new file the rights of the old one, writes the text and waits until it is really on the disk.
fn fill(mut file: File, old: Option<File>, text: &[u8]) -> io::Result<()> {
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

/// Puts the finished temporary file in the place of the real one.
fn replace(temporary: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temporary, target)?;
    // Makes the new name survive a power cut. The save has already worked, so a file system that cannot do this is no error.
    #[cfg(unix)]
    let _ = File::open(target.parent().unwrap_or(target)).and_then(|folder| folder.sync_all());
    Ok(())
}
