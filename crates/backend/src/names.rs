//! Names in the file tree. Even in an untrusted project these operations run no tools and never replace a file.

use crate::files::failed;
use protocol::{Failure, Request, Response};
use std::io;
use std::path::Path;

pub fn change(root: Option<&Path>, request: Request, moving: impl FnOnce(String)) -> Result<Response, Failure> {
    let root = root.ok_or_else(|| Failure::Failed("Open a folder first".into()))?;
    let place = |path: &str, create| Place::new(root, Path::new(path), create).map_err(|error| failed(path, error));
    match request {
        Request::Create { path, folder } => place(&path, true)?.create(folder).map_err(|error| failed(&path, error))?,
        Request::Move { from, to } => {
            let old = place(&from, false)?;
            if from != to && Path::new(&to).starts_with(&from) {
                return Err(Failure::Failed(format!("{from} cannot be moved into itself")));
            }
            let new = place(&to, false)?;
            moving(old.identity().map_err(|error| failed(&from, error))?);
            old.rename(&new).map_err(|error| failed(&to, error))?;
        }
        Request::Identity { path } => {
            return place(&path, false)?.identity().map(Response::Identity).map_err(|error| failed(&path, error));
        }
        _ => unreachable!(),
    }
    Ok(Response::Done)
}

#[cfg(unix)]
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};

/// Keep the folder open. A link put in its place cannot redirect the final call.
#[cfg(unix)]
struct Place {
    parent: std::os::fd::OwnedFd,
    name: std::ffi::OsString,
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
                result => result?,
            };
        }
        Ok(Self { parent, name: relative.file_name().unwrap().into() })
    }

    fn create(&self, folder: bool) -> io::Result<()> {
        if folder {
            fs::mkdirat(&self.parent, &self.name, Mode::from_raw_mode(0o777))?;
        } else {
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC;
            fs::openat(&self.parent, &self.name, flags, Mode::from_raw_mode(0o666))?;
        }
        Ok(())
    }

    fn stat(&self) -> rustix::io::Result<fs::Stat> {
        fs::statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)
    }

    fn identity(&self) -> io::Result<String> {
        let info = self.stat()?;
        Ok(format!("{}:{}", info.st_dev, info.st_ino))
    }

    fn rename(&self, new: &Self) -> io::Result<()> {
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

    // Some network disks have no exclusive rename. A link creates a second name without replacing anything.
    fn rename_without_exclusive(&self, new: &Self) -> io::Result<()> {
        match new.stat() {
            Ok(_) => return self.change_case(new),
            Err(rustix::io::Errno::NOENT) => (),
            Err(error) => return Err(error.into()),
        }
        let old = self.stat()?;
        if fs::FileType::from_raw_mode(old.st_mode).is_dir() {
            // A concurrent creator could lose an empty folder. A file or a nonempty folder cannot be replaced.
            return Ok(fs::renameat(&self.parent, &self.name, &new.parent, &new.name)?);
        }
        fs::linkat(&self.parent, &self.name, &new.parent, &new.name, AtFlags::empty()).map_err(|_| {
            io::Error::other("This disk cannot rename a file without the risk of replacing another one.")
        })?;
        let now = self.stat()?;
        if (now.st_dev, now.st_ino) != (old.st_dev, old.st_ino) {
            return Err(io::Error::other("the original file changed while it was being renamed"));
        }
        fs::unlinkat(&self.parent, &self.name, AtFlags::empty())?;
        Ok(())
    }
}

#[cfg(windows)]
use winsafe::{HFILE, co, guard::CloseHandleGuard};

#[cfg(windows)]
struct Place {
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
            if create && !folder.try_exists()? {
                std::fs::create_dir(&folder)?;
            }
            parents.push(open_folder(&folder)?);
        }
        Ok(Self { path: path.to_str().unwrap().into(), _parents: parents })
    }

    fn create(&self, folder: bool) -> io::Result<()> {
        if folder { std::fs::create_dir(&self.path) } else { std::fs::File::create_new(&self.path).map(drop) }
    }

    fn identity(&self) -> io::Result<String> {
        let info = Self::open(&self.path)?.GetFileInformationByHandle().map_err(io::Error::other)?;
        Ok(format!("{}:{}", info.dwVolumeSerialNumber, info.nFileIndex()))
    }

    fn rename(&self, new: &Self) -> io::Result<()> {
        winsafe::MoveFileEx(&self.path, Some(&new.path), Default::default()).map_err(io::Error::other)
    }
}
