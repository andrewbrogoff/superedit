//! The way to the trash. Whatever happens, a file is then where it was or in the trash, whole: nothing here copies or deletes one.
//!
//! Windows and macOS have a trash of their own. The `trash` crate asks them for it, and where a disk has none they refuse. Elsewhere the
//! crate would copy a file to another disk and then delete it, with all that has changed in between. So there we do it ourselves, after
//! the rules that all desktops share: <https://specifications.freedesktop.org/trash-spec/1.0/>.

use crate::names::Place;
use std::io;
#[cfg(any(windows, target_os = "macos"))]
use std::path::Path;

/// Between the question and the answer, another program can have put something else there.
fn check(place: &Place, identity: &str) -> io::Result<()> {
    if place.identity()? != identity {
        return Err(io::Error::other("it was replaced after you were asked, so it stays"));
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
pub fn move_to_trash(place: &Place, path: &Path, identity: &str) -> io::Result<()> {
    #[allow(unused_mut, reason = "only a Mac has a choice")]
    let mut trash = trash::TrashContext::new();
    // The other way asks the Finder, which needs a permission of the user.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(&mut trash, trash::macos::DeleteMethod::NsFileManager);
    check(place, identity)?;
    trash.delete(path).map_err(|error| match error {
        trash::Error::Os { description, .. } | trash::Error::Unknown { description } => io::Error::other(description),
        // Its own words for the others are meant for programmers.
        _ => io::Error::other("the system did not say why"),
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub use on_the_same_disk::move_to_trash;

#[cfg(not(any(windows, target_os = "macos")))]
mod on_the_same_disk {
    use super::{Place, check};
    use rustix::fs::{self, AtFlags, Mode, OFlags, StatxFlags};
    use rustix::io::Errno;
    use rustix::process::getuid;
    use std::env;
    use std::ffi::OsStr;
    use std::fs::{DirBuilder, File};
    use std::io::{self, ErrorKind, Write as _};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::{ffi::OsStrExt, fs::DirBuilderExt};
    use std::path::{Path, PathBuf};

    const FOLDER: OFlags = OFlags::DIRECTORY.union(OFlags::CLOEXEC);
    const NO_LINK: OFlags = FOLDER.union(OFlags::NOFOLLOW);

    /// A name has at most 255 bytes, and this leaves room for a number and `.trashinfo`.
    const LONGEST_NAME: usize = 235;

    /// Renames it into the trash of its own disk, or says why that cannot be.
    pub fn move_to_trash(place: &Place, path: &Path, identity: &str) -> io::Result<()> {
        // Without links, all folders above it that are on the same disk really lead there.
        let folder = path.parent().unwrap().canonicalize()?;
        let from = folder.join(&place.name);
        let here = disk(&folder)?;
        if has_mount(&from, here.mount)? {
            let reason = "something else is mounted in it, and whoever empties the trash would delete that too";
            return Err(io::Error::other(reason));
        }
        let (trash, top) = if let Some(trash) = home_trash(here)? {
            (trash, Path::new(""))
        } else {
            let is_mounted_here = |above: &&Path| disk(above).is_ok_and(|above| above.mount == here.mount);
            let top = folder.ancestors().take_while(is_mounted_here).last().unwrap_or(&folder);
            // Such as a subvolume of Btrfs. No desktop looks for a trash in there, and nothing can be renamed out of it.
            if disk(top)? != here {
                return Err(io::Error::other("it is in a part of the disk that has no trash of its own"));
            }
            (disk_trash(top)?, top)
        };
        // Some desktops make these folders 0755. The private trash folder above them already keeps other users out.
        let files = trash_folder(&trash, "files", false)?;
        let notes = trash_folder(&trash, "info", false)?;
        for folder in [&files, &notes] {
            if std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd()))?.starts_with(&from) {
                return Err(io::Error::other("the trash needs it, or is in it"));
            }
        }

        // In the trash of a disk, the path begins at its top, because it can be somewhere else tomorrow.
        let from = encoded(from.strip_prefix(top).unwrap_or(&from));
        let date = jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S");
        let note = format!("[Trash Info]\nPath={from}\nDeletionDate={date}\n");

        let name = place.name.to_string_lossy();
        let name = &name[..name.floor_char_boundary(LONGEST_NAME)];
        let mut target = Place { parent: files, name: name.into() };
        let mut number = 1;
        loop {
            match move_with_note(place, identity, &target, &notes, &note) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
                result => return result,
            }
            target.name = format!("{name}.{number}").into();
        }
    }

    /// The note comes first. It takes the name in both folders, and nothing is ever in the trash without one.
    fn move_with_note(place: &Place, identity: &str, target: &Place, notes: &OwnedFd, note: &str) -> io::Result<()> {
        let mut name = target.name.clone();
        name.push(".trashinfo");
        let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC;
        let no_note = |error: io::Error| {
            io::Error::new(error.kind(), format!("the note about it cannot be written in the trash: {error}"))
        };
        let file =
            fs::openat(notes, &name, flags, Mode::from_raw_mode(0o600)).map_err(|error| no_note(error.into()))?;
        let moved = File::from(file)
            .write_all(note.as_bytes())
            .map_err(no_note)
            .and_then(|()| check(place, identity))
            .and_then(|()| place.rename(target))
            .map_err(|error| match error.kind() {
                // Such as a folder in the lower layer of a container.
                ErrorKind::CrossesDevices => io::Error::other("its file system would have to copy it to the trash"),
                _ => error,
            });
        if moved.is_err() {
            let _ = fs::unlinkat(notes, &name, AtFlags::empty());
        }
        moved
    }

    /// Only between folders where both are the same can a file be renamed.
    #[derive(Clone, Copy, PartialEq)]
    struct Disk {
        device: (u32, u32),
        mount: u64,
    }

    fn disk(folder: &Path) -> io::Result<Disk> {
        let info = fs::statx(fs::CWD, folder, AtFlags::empty(), StatxFlags::MNT_ID)?;
        Ok(Disk { device: (info.stx_dev_major, info.stx_dev_minor), mount: info.stx_mnt_id })
    }

    /// Whether something is mounted at this path, which is on the mount `own`, or below it. A disk can be mounted twice, and something else only
    /// below its other path. So places inside the file systems are compared, and not paths.
    fn has_mount(path: &Path, own: u64) -> io::Result<bool> {
        // The list of the system has some signs as `\040`.
        let mut written = Vec::new();
        for byte in path.as_os_str().as_bytes() {
            if b" \t\n\\".contains(byte) {
                write!(written, "\\{byte:03o}")?;
            } else {
                written.push(*byte);
            }
        }
        let list = std::fs::read("/proc/self/mountinfo")?;
        let lines = list.split(|byte| *byte == b'\n');
        let words = lines.map(|line| line.split(|byte| *byte == b' ').map(OsStr::from_bytes).collect::<Vec<_>>());
        // Each has a number, that of the mount around it, its device, a folder in the file system there, and the path where that is seen.
        let mounts: Vec<_> = words.filter(|words| words.len() > 4).collect();
        let place = |mount: &OsStr, path: &OsStr| {
            let mount = mounts.iter().find(|words| words[0] == mount)?;
            let below = Path::new(path).strip_prefix(mount[4]).ok()?;
            Some((mount[2], Path::new(mount[3]).join(below)))
        };
        let Some((device, folder)) = place(OsStr::new(&own.to_string()), OsStr::from_bytes(&written)) else {
            return Err(io::Error::other("the system does not say what is mounted there"));
        };
        let mut others = mounts.iter().filter_map(|words| place(words[1], words[4]));
        Ok(others.any(|other| other.0 == device && other.1.starts_with(&folder)))
    }

    /// The trash of the user, if it is on this disk.
    fn home_trash(here: Disk) -> io::Result<Option<OwnedFd>> {
        let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|data| data.is_absolute());
        let Some(data) = data.or_else(|| Some(env::home_dir()?.join(".local/share"))) else { return Ok(None) };
        let trash = data.join("Trash");
        if trash.ancestors().find_map(|folder| disk(folder).ok()) != Some(here) {
            return Ok(None);
        }
        DirBuilder::new().recursive(true).mode(0o700).create(&trash)?;
        Ok(Some(checked_folder(fs::open(&trash, FOLDER, Mode::empty())?, "Trash", true)?))
    }

    /// The user's part of the trash that all users of a disk share, or else a trash at its top for this user alone.
    fn disk_trash(top: &Path) -> io::Result<OwnedFd> {
        let user = getuid().as_raw();
        let top = fs::open(top, NO_LINK, Mode::empty())?;
        // Without the sticky bit, every user could take away what others have in there.
        let is_safe =
            |shared: &OwnedFd| fs::fstat(shared).is_ok_and(|info| info.st_mode & Mode::SVTX.as_raw_mode() != 0);
        let shared = fs::openat(&top, ".Trash", NO_LINK, Mode::empty()).ok().filter(is_safe);
        shared
            .and_then(|shared| trash_folder(&shared, &user.to_string(), true).ok())
            .map_or_else(|| trash_folder(&top, &format!(".Trash-{user}"), true), Ok)
    }

    /// Opens a folder of the trash, and makes it if it is not there. Nobody else can have prepared it to get at what goes in.
    fn trash_folder(parent: &OwnedFd, name: &str, private: bool) -> io::Result<OwnedFd> {
        let folder = (|| {
            match fs::mkdirat(parent, name, Mode::RWXU) {
                Ok(()) | Err(Errno::EXIST) => (),
                Err(error) => return Err(error.into()),
            }
            Ok(fs::openat(parent, name, NO_LINK, Mode::empty())?)
        })()
        .map_err(|error: io::Error| {
            io::Error::other(format!("its disk has no trash that you can write to. The folder {name} there: {error}"))
        })?;
        checked_folder(folder, name, private)
    }

    fn checked_folder(folder: OwnedFd, name: &str, private: bool) -> io::Result<OwnedFd> {
        let info = fs::fstat(&folder)?;
        if info.st_uid != getuid().as_raw() {
            return Err(io::Error::other(format!(
                "its disk has no trash that you can write to. The folder {name} there: it belongs to someone else"
            )));
        }
        if private && info.st_mode & 0o077 != 0 {
            return Err(io::Error::other(format!("the trash folder {name} is not private")));
        }
        Ok(folder)
    }

    /// As in an address: what could be misread becomes a `%` and two digits for each byte.
    fn encoded(path: &Path) -> String {
        let mut encoded = String::new();
        for byte in path.as_os_str().as_bytes() {
            if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
                encoded.push(char::from(*byte));
            } else {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
        encoded
    }
}
