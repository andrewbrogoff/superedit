//! Names in the file tree. Even in an untrusted project these operations run no tools and ask the system for an unused name.

use crate::files::{exact, failed};
use crate::save;
use crate::trash::move_to_trash;
use protocol::{Failure, Request, Response};
use std::ffi::OsStr;
use std::io;
use std::path::Path;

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
            // Even a link that ends inside can leave the folder and come back through its old name.
            for path in open {
                let mut entry = Path::new(&from).to_owned();
                for part in protocol::tree_path(&entry, Path::new(&path)).map_err(|error| failed(&path, error))? {
                    entry.push(part);
                    let info = entry.symlink_metadata().map_err(|error| {
                        Failure::Failed(format!(
                            "{path} cannot be checked: {error}. Close its tab before moving the folder."
                        ))
                    })?;
                    if info.is_symlink() {
                        return Err(Failure::Failed(format!(
                            "{path} is reached through a link. Close its tab before moving the folder."
                        )));
                    }
                }
            }
            moving(old.identity().map_err(|error| failed(&from, error))?);
            old.rename(&new).map_err(|error| failed(&to, error))?;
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
        _ => unreachable!(),
    }
    Ok(Response::Done)
}

/// Makes a file with this content, for the user alone, and the folders on the way to it. Whenever the backend ends, the file is
/// whole or not there. It never takes the place of something, and no link leads to it.
pub fn create_whole(root: &Path, path: &Path, content: &[u8], may_run: bool) -> io::Result<()> {
    let place = Place::new(root, path, true)?;
    let (temporary, file) = save::create_temporary(path, true)?;
    let moved = (|| {
        if may_run {
            #[cfg(unix)]
            file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        }
        save::fill(file, None, content)?;
        Place::new(root, &temporary, false)?.rename(&place)
    })();
    if moved.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    // The systems say in different words that something has the name by now.
    moved.map_err(|error| if path.symlink_metadata().is_ok() { io::ErrorKind::AlreadyExists.into() } else { error })
}

/// Open a source file without following links. A hard link could be another name for an ignored file.
pub fn source(root: &Path, path: &Path) -> io::Result<std::fs::File> {
    let place = Place::new(root, path, false)?;
    #[cfg(unix)]
    {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = fs::openat(&place.parent, &place.name, flags, Mode::empty())?;
        let info = fs::fstat(&file)?;
        if info.st_nlink != 1 || !fs::FileType::from_raw_mode(info.st_mode).is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(file.into())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let flags = co::FILE_FLAG::OPEN_REPARSE_POINT.raw();
        let file = std::fs::File::options().read(true).custom_flags(flags).open(&place.path)?;
        let info = winapi_util::file::information(&file)?;
        if info.number_of_links() != 1 || !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(file)
    }
}

/// The system would only say that something was not found.
fn no_folder(name: &OsStr) -> io::Error {
    io::Error::other(format!("there is no folder {}", name.to_string_lossy()))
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
        self.create_with_mode(folder, mode).map(drop)
    }

    fn create_with_mode(&self, folder: bool, mode: Mode) -> io::Result<Option<std::os::fd::OwnedFd>> {
        if folder {
            fs::mkdirat(&self.parent, &self.name, mode)?;
            return Ok(None);
        }
        let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC;
        Ok(Some(fs::openat(&self.parent, &self.name, flags, mode)?))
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

    pub fn rename(&self, new: &Self) -> io::Result<()> {
        use rustix::io::Errno;
        match fs::renameat_with(&self.parent, &self.name, &new.parent, &new.name, RenameFlags::NOREPLACE) {
            Ok(()) => Ok(()),
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => self.rename_without_exclusive(new),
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
        if self.name.to_string_lossy().to_lowercase() != new.name.to_string_lossy().to_lowercase()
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

    // Some network disks have no exclusive rename. Reserve the name first, then move the source in one operation.
    // A backend that is killed in between leaves the empty file that reserves the name.
    fn rename_without_exclusive(&self, new: &Self) -> io::Result<()> {
        let folder = fs::FileType::from_raw_mode(self.stat()?.st_mode).is_dir();
        // A writer that could open the reservation would silently lose later appends.
        let file = match new.create_with_mode(folder, Mode::empty()) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return self.change_case(new),
            result => result?,
        };
        let reserved = match &file {
            Some(file) => fs::fstat(file)?,
            None => new.stat()?,
        };
        let untouched = || {
            new.stat().is_ok_and(|now| {
                (now.st_dev, now.st_ino) == (reserved.st_dev, reserved.st_ino) && (folder || now.st_size == 0)
            })
        };
        if !untouched() {
            return Err(rustix::io::Errno::EXIST.into());
        }
        // SSHFS can forget the file number on close, but may need a rename even to remove an open file.
        drop(file);
        if let Err(error) = fs::renameat(&self.parent, &self.name, &new.parent, &new.name) {
            use rustix::io::Errno;
            if untouched() {
                let flags = if folder { AtFlags::REMOVEDIR } else { AtFlags::empty() };
                fs::unlinkat(&new.parent, &new.name, flags)?;
            }
            if matches!(error, Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP | Errno::EXIST) {
                return Err(io::Error::other(
                    "This disk cannot rename a file without the risk of replacing another one.",
                ));
            }
            return Err(error.into());
        }
        Ok(())
    }
}

#[cfg(windows)]
use winsafe::{HFILE, co, guard::CloseHandleGuard};

#[cfg(windows)]
pub struct Place {
    path: String,
    // Without sharing deletion, another program cannot swap in a junction after the check.
    _parents: Vec<CloseHandleGuard<HFILE>>,
}

#[cfg(windows)]
impl Place {
    fn open(path: &str) -> io::Result<CloseHandleGuard<HFILE>> {
        let flags = co::FILE_FLAG::BACKUP_SEMANTICS | co::FILE_FLAG::OPEN_REPARSE_POINT;
        let share = co::FILE_SHARE::READ | co::FILE_SHARE::WRITE;
        let (file, _) = HFILE::CreateFile(
            path,
            Default::default(),
            Some(share),
            None,
            co::DISPOSITION::OPEN_EXISTING,
            Default::default(),
            Some(flags),
            None,
            None,
        )
        .map_err(io::Error::other)?;
        Ok(file)
    }

    fn new(root: &Path, path: &Path, create: bool) -> io::Result<Self> {
        let relative = protocol::tree_path(root, path)?;
        let mut folder = root.to_owned();
        let open_folder = |path: &Path| {
            let handle = Self::open(path.to_str().unwrap())?;
            // Name surrogates include junctions. Other reparse points, such as cloud folders, can stay.
            if path.symlink_metadata()?.is_symlink() {
                return Err(io::Error::other(format!("the folder {} is a link", path.display())));
            }
            Ok(handle)
        };
        let mut parents = vec![open_folder(&folder)?];
        for part in relative.parent().unwrap() {
            folder.push(part);
            if !folder.try_exists()? {
                if !create {
                    return Err(no_folder(part));
                }
                std::fs::create_dir(&folder)?;
            }
            parents.push(open_folder(&folder)?);
        }
        Ok(Self { path: path.to_str().unwrap().into(), _parents: parents })
    }

    fn create(&self, folder: bool) -> io::Result<()> {
        if folder { std::fs::create_dir(&self.path) } else { std::fs::File::create_new(&self.path).map(drop) }
    }

    fn is_relative_link(&self) -> io::Result<bool> {
        let path = Path::new(&self.path);
        Ok(path.symlink_metadata()?.is_symlink() && path.read_link()?.is_relative())
    }

    pub fn identity(&self) -> io::Result<String> {
        Path::new(&self.path).symlink_metadata()?; // Its error says whether there is nothing. The one below does not.
        let info = Self::open(&self.path)?.GetFileInformationByHandle().map_err(io::Error::other)?;
        Ok(format!("{}:{}", info.dwVolumeSerialNumber, info.nFileIndex()))
    }

    fn rename(&self, new: &Self) -> io::Result<()> {
        // MoveFileEx can remove the old name when the destination is another hard link to the same file.
        let mut entry = winsafe::WIN32_FIND_DATA::default();
        let (_, exists) = winsafe::HFINDFILE::FindFirstFile(&new.path, &mut entry).map_err(io::Error::other)?;
        if exists {
            let from = Path::new(&self.path);
            let to = Path::new(&new.path);
            if from == to
                || self.path.to_lowercase() != new.path.to_lowercase()
                || from != to.with_file_name(entry.cFileName())
            {
                return Err(io::Error::other(co::ERROR::ALREADY_EXISTS));
            }
        }
        winsafe::MoveFileEx(&self.path, Some(&new.path), Default::default()).map_err(io::Error::other)
    }
}
