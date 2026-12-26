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

    fn identity(&self) -> io::Result<String> {
        let info = fs::statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)?;
        if fs::FileType::from_raw_mode(info.st_mode).is_symlink() {
            return Err(io::Error::other("choose a path without links"));
        }
        Ok(format!("{}:{}", info.st_dev, info.st_ino))
    }

    fn rename(&self, new: &Self) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let rename = |from: &Self, to: &Self| {
            fs::renameat_with(&from.parent, &from.name, &to.parent, &to.name, RenameFlags::NOREPLACE)
        };
        let Err(error) = rename(self, new) else { return Ok(()) };
        if error != rustix::io::Errno::EXIST
            || self.name.to_string_lossy().to_lowercase() != new.name.to_string_lossy().to_lowercase()
            || self.identity()? != new.identity()?
        {
            return Err(error.into());
        }
        // Two actual entries are hard links. Only another spelling of this very entry can change case.
        for entry in fs::Dir::read_from(&new.parent)? {
            if entry?.file_name().to_bytes() == new.name.as_bytes() {
                return Err(error.into());
            }
        }
        // Even here a plain rename could overwrite a file put there between the check and the call.
        let temporary = Self { parent: self.parent.try_clone()?, name: ".superedit-change-case".into() };
        rename(self, &temporary)?;
        if let Err(error) = rename(&temporary, new) {
            rename(&temporary, self).map_err(|_| io::Error::other("look for the file at .superedit-change-case"))?;
            return Err(error.into());
        }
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
        if file
            .GetFileInformationByHandle()
            .map_err(io::Error::other)?
            .dwFileAttributes
            .has(co::FILE_ATTRIBUTE::REPARSE_POINT)
        {
            return Err(io::Error::other("choose a path without links"));
        }
        Ok(file)
    }

    fn new(root: &Path, path: &Path, create: bool) -> io::Result<Self> {
        let relative = protocol::tree_path(root, path)?;
        let mut folder = root.to_owned();
        let mut parents = vec![Self::open(folder.to_str().unwrap())?];
        for part in relative.parent().unwrap() {
            folder.push(part);
            if create && !folder.try_exists()? {
                std::fs::create_dir(&folder)?;
            }
            parents.push(Self::open(folder.to_str().unwrap())?);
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
