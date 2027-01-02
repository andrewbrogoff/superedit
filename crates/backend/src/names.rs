//! Names in the file tree. Even in an untrusted project these operations run no tools and ask the system for an unused name.

use crate::files::{exact, failed};
use crate::save;
use crate::trash::move_to_trash;
use protocol::{Failure, Request, Response};
use std::ffi::OsStr;
use std::io;
use std::path::Path;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Place;

pub fn change(root: Option<&Path>, request: Request, moving: impl FnOnce(String)) -> Result<Response, Failure> {
    let root = root.ok_or_else(|| Failure::Failed("Open a folder first".into()))?;
    let place = |path: &str, create| Place::new(root, exact(path)?, create).map_err(|error| failed(path, error));
    match request {
        Request::Create { path, folder } => place(&path, true)?.create(folder).map_err(|error| failed(&path, error))?,
        Request::Move { from, to, open } => {
            let old = place(&from, false)?;
            if from != to && Path::new(&to).starts_with(&from) {
                return Err(Failure::Failed(format!("{from} cannot be moved into itself")));
            }
            let new = place(&to, false)?;
            if Path::new(&from).parent() != Path::new(&to).parent()
                && old.is_relative_link().map_err(|error| failed(&from, error))?
            {
                return Err(Failure::Failed(format!(
                    "{from} is a relative link. Moving it to another folder could make it point to another file."
                )));
            }
            check_open(&from, &open)?;
            let identity = old.identity().map_err(|error| failed(&from, error))?;
            #[cfg(windows)]
            let expected = identity.clone();
            moving(identity);
            #[cfg(unix)]
            old.rename(&new).map_err(|error| failed(&to, error))?;
            #[cfg(windows)]
            old.move_entry(&new, &expected, &open)?;
        }
        Request::Trash { path, identity } => {
            move_to_trash(&place(&path, false)?, Path::new(&path), &identity).map_err(|error| failed(&path, error))?;
        }
        Request::Identity { path } => {
            return match place(&path, false)?.identity() {
                Ok(identity) => Ok(Response::Identity(Some(identity))),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Response::Identity(None)),
                Err(error) => Err(failed(&path, error)),
            };
        }
        Request::CheckMove { from, to } => {
            let old = place(&from, false)?;
            let new = place(&to, false)?;
            // Hard links share an identity. On a disk that ignores case, only the listing tells which spelling remains.
            if old.listed().map_err(|error| failed(&from, error))?
                || !new.listed().map_err(|error| failed(&to, error))?
            {
                return Err(Failure::Stale);
            }
            return new
                .identity()
                .map(|identity| Response::Identity(Some(identity)))
                .map_err(|error| failed(&to, error));
        }
        _ => unreachable!(),
    }
    Ok(Response::Done)
}

/// Tells a folder from another one that takes its place.
pub fn identity(folder: &Path) -> io::Result<String> {
    place_of(folder)?.identity()
}

fn place_of(folder: &Path) -> io::Result<Place> {
    Place::new(folder.parent().unwrap_or(folder), folder, false)
}

/// Gives a folder another name. It replaces nothing or, on a disk that cannot promise that, such as one over SSH, an empty folder at most.
pub fn rename_folder(from: &Path, to: &Path) -> Result<(), Failure> {
    let place = |path: &Path| place_of(path).map_err(|error| failed(&path.to_string_lossy(), error));
    let (old, new) = (place(from)?, place(to)?);
    #[cfg(unix)]
    let renamed = old.rename_exclusive(&new).or_else(|error| match error {
        rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::OPNOTSUPP => {
            fs::renameat(&old.parent, &old.name, &new.parent, &new.name)
        }
        _ => Err(error),
    });
    #[cfg(unix)]
    return renamed.map_err(|error| failed(&to.to_string_lossy(), error.into()));
    #[cfg(windows)]
    old.move_entry(&new, &old.identity().map_err(|error| failed(&from.to_string_lossy(), error))?, &[])
}

/// Who may read and run a file from [`create_whole`].
#[derive(Clone, Copy, PartialEq)]
pub enum Rights {
    /// As for any other new file of the user.
    Usual,
    /// Only the user may read it.
    Private,
    /// Only the user may read and run it.
    PrivateProgram,
}

/// Makes a file with this content, and the folders on the way to it. Whenever the backend ends, the file is
/// whole or not there. It never takes the place of something, and no link leads to it.
pub fn create_whole(root: &Path, path: &Path, content: impl io::Read, rights: Rights) -> io::Result<()> {
    let place = Place::new(root, path, true)?;
    let (temporary, file) = save::create_temporary(path, rights != Rights::Usual)?;
    let temporary = Place::new(root, &temporary, false)?;
    let moved = (|| {
        if rights == Rights::PrivateProgram {
            #[cfg(unix)]
            file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        }
        // Keep the file open so that even a replacement during a retry cannot inherit its number.
        save::fill(file.try_clone()?, None, content)?;
        temporary.publish(&place, &file)
    })();
    if moved.is_err() {
        temporary.remove_if_same(&file);
    }
    // The systems say in different words that something has the name by now.
    moved.map_err(|error| if path.symlink_metadata().is_ok() { io::ErrorKind::AlreadyExists.into() } else { error })
}

/// Says why [`create_whole`] has not made a file that was there before.
pub fn not_made(path: &Path, error: &io::Error) -> Failure {
    match error.kind() {
        // Windows says of a file where a folder was that nothing is found there.
        io::ErrorKind::AlreadyExists | io::ErrorKind::NotADirectory | io::ErrorKind::NotFound => {
            Failure::Unsupported("something has its name or the name of its folder by now".into())
        }
        _ => Failure::Failed(save::reason(error, path)),
    }
}

/// Open a source file without following links. A hard link could be another name for an ignored file.
pub fn source(root: &Path, path: &Path) -> io::Result<std::fs::File> {
    let place = Place::new(root, path, false)?;
    #[cfg(unix)]
    let (file, links, regular) = {
        let flags = OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
        let file = fs::openat(&place.parent, &place.name, flags, Mode::empty())?;
        let info = fs::fstat(&file)?;
        (file.into(), info.st_nlink, fs::FileType::from_raw_mode(info.st_mode).is_file())
    };
    #[cfg(windows)]
    let (file, links, regular) = {
        use std::os::windows::fs::OpenOptionsExt;
        let flags = winsafe::co::FILE_FLAG::OPEN_REPARSE_POINT.raw();
        let file = std::fs::File::options().read(true).custom_flags(flags).open(&place.path)?;
        let links = winapi_util::file::information(&file)?.number_of_links();
        let regular = file.metadata()?.is_file();
        (file, links, regular)
    };
    if links != 1 || !regular {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

/// The system would only say that something was not found.
fn no_folder(name: &OsStr) -> io::Error {
    io::Error::other(format!("there is no folder {}", name.to_string_lossy()))
}

fn check_open(from: &str, open: &[String]) -> Result<(), Failure> {
    // Even a link that ends inside can leave the folder and come back through its old name.
    for path in open {
        let mut entry = Path::new(from).to_owned();
        for part in protocol::tree_path(&entry, Path::new(path)).map_err(|error| failed(path, error))? {
            entry.push(part);
            let info = entry.symlink_metadata().map_err(|error| {
                Failure::Failed(format!("{path} cannot be checked: {error}. Close its tab before moving the folder."))
            })?;
            if info.is_symlink() {
                return Err(Failure::Failed(format!(
                    "{path} is reached through a link. Close its tab before moving the folder."
                )));
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};

/// Keep the folder open. A link put in its place cannot redirect the final call.
#[cfg(unix)]
pub struct Place {
    pub parent: std::os::fd::OwnedFd,
    pub name: std::ffi::OsString,
}

#[cfg(unix)]
impl Place {
    fn new(root: &Path, path: &Path, create: bool) -> io::Result<Self> {
        let relative = protocol::tree_path(root, path)?;
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut parent = fs::open(root, flags, Mode::empty())?;
        for part in relative.parent().unwrap() {
            let open = || fs::openat(&parent, part, flags, Mode::empty());
            parent = match open() {
                Err(rustix::io::Errno::NOENT) if create => {
                    fs::mkdirat(&parent, part, Mode::from_raw_mode(0o777))?;
                    open()?
                }
                Err(_)
                    if fs::statat(&parent, part, AtFlags::SYMLINK_NOFOLLOW)
                        .is_ok_and(|info| fs::FileType::from_raw_mode(info.st_mode).is_symlink()) =>
                {
                    return Err(io::Error::other(format!("the folder {} is a link", part.to_string_lossy())));
                }
                Err(rustix::io::Errno::NOENT) => return Err(no_folder(part)),
                result => result?,
            };
        }
        Ok(Self { parent, name: relative.file_name().unwrap().into() })
    }

    fn create(&self, folder: bool) -> io::Result<()> {
        let mode = Mode::from_raw_mode(if folder { 0o777 } else { 0o666 });
        if folder {
            return fs::mkdirat(&self.parent, &self.name, mode).map_err(Into::into);
        }
        let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC;
        fs::openat(&self.parent, &self.name, flags, mode).map(drop).map_err(Into::into)
    }

    fn is_relative_link(&self) -> io::Result<bool> {
        Ok(fs::FileType::from_raw_mode(self.stat()?.st_mode).is_symlink()
            && !fs::readlinkat(&self.parent, &self.name, Vec::new())?.as_bytes().starts_with(b"/"))
    }

    fn stat(&self) -> rustix::io::Result<fs::Stat> {
        fs::statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)
    }

    /// Some disks give the number of a deleted file to the next one, so the time it was made counts too.
    pub fn identity(&self) -> io::Result<String> {
        let info = self.stat()?;
        #[cfg(target_os = "macos")]
        let made = (info.st_birthtime, info.st_birthtime_nsec);
        #[cfg(not(target_os = "macos"))]
        let made = fs::statx(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW, fs::StatxFlags::BTIME)
            .map(|info| (info.stx_btime.tv_sec, info.stx_btime.tv_nsec))?;
        Ok(format!("{}:{}:{made:?}", info.st_dev, info.st_ino))
    }

    fn still_names(&self, file: &std::fs::File) -> io::Result<bool> {
        let held = fs::fstat(file)?;
        let now = self.stat()?;
        Ok((held.st_dev, held.st_ino) == (now.st_dev, now.st_ino))
    }

    fn remove_if_same(&self, file: &std::fs::File) {
        if self.still_names(file).unwrap_or(false) {
            let _ = fs::unlinkat(&self.parent, &self.name, AtFlags::empty());
        }
    }

    fn rename_exclusive(&self, new: &Self) -> rustix::io::Result<()> {
        use rustix::io::Errno;
        // macOS has two numbers for an unsupported operation. Linux gives both names the same number.
        fs::renameat_with(&self.parent, &self.name, &new.parent, &new.name, RenameFlags::NOREPLACE)
            .map_err(|error| if error == Errno::NOTSUP { Errno::OPNOTSUPP } else { error })
    }

    fn publish(&self, new: &Self, file: &std::fs::File) -> io::Result<()> {
        use rustix::io::Errno;
        if !self.still_names(file)? {
            return Err(io::Error::other("the temporary file was replaced"));
        }
        match self.rename_exclusive(new) {
            // A reservation would look like a successful restore after a crash. A second name is already the whole file.
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
                fs::linkat(&self.parent, &self.name, &new.parent, &new.name, AtFlags::empty()).map_err(|error| {
                    io::Error::new(
                        io::Error::from(error).kind(),
                        format!("this disk cannot put the whole file back in one step: {error}"),
                    )
                })?;
                self.remove_if_same(file);
            }
            result => result?,
        }
        if !new.still_names(file)? {
            return Err(io::Error::other("the restored file was replaced"));
        }
        Ok(())
    }

    pub fn rename(&self, new: &Self) -> io::Result<()> {
        use rustix::io::Errno;
        const UNSUPPORTED: &str = "This disk cannot rename a file without the risk of replacing another one.";
        match self.rename_exclusive(new) {
            Ok(()) => Ok(()),
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => Err(io::Error::other(UNSUPPORTED)),
            Err(Errno::EXIST) => self.change_case(new),
            Err(error) => Err(error.into()),
        }
    }

    fn listed(&self) -> io::Result<bool> {
        use std::os::unix::ffi::OsStrExt;
        for entry in fs::Dir::read_from(&self.parent)? {
            if entry?.file_name().to_bytes() == self.name.as_bytes() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn change_case(&self, new: &Self) -> io::Result<()> {
        // Two actual entries are hard links. Only another spelling of this very entry can change case.
        let old_parent = fs::fstat(&self.parent)?;
        let new_parent = fs::fstat(&new.parent)?;
        if (old_parent.st_dev, old_parent.st_ino) != (new_parent.st_dev, new_parent.st_ino)
            || self.name.to_string_lossy().to_lowercase() != new.name.to_string_lossy().to_lowercase()
            || self.identity()? != new.identity()?
            || new.listed()?
        {
            return Err(rustix::io::Errno::EXIST.into());
        }
        fs::renameat(&self.parent, &self.name, &new.parent, &new.name)?;
        if !new.listed()? {
            return Err(io::Error::other(
                "this disk does not change the case of a name. Rename it to another name first",
            ));
        }
        Ok(())
    }
}
