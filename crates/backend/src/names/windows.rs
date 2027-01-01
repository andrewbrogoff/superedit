//! Names in the file tree on Windows, where a path cannot be taken from an open folder. So each folder above the name is held open instead.

use super::{check_open, failed, no_folder};
use protocol::Failure;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use winsafe::{HFILE, co, guard::CloseHandleGuard};

pub(super) struct Place {
    pub(super) path: String,
    // Without sharing deletion, another program cannot swap in a junction after the check.
    _parents: Vec<CloseHandleGuard<HFILE>>,
}

impl Place {
    fn open(path: &str, access: co::GENERIC) -> io::Result<CloseHandleGuard<HFILE>> {
        let flags = co::FILE_FLAG::BACKUP_SEMANTICS | co::FILE_FLAG::OPEN_REPARSE_POINT;
        let share = co::FILE_SHARE::READ | co::FILE_SHARE::WRITE;
        let (file, _) = HFILE::CreateFile(
            path,
            access,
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

    pub(super) fn new(root: &Path, path: &Path, create: bool) -> io::Result<Self> {
        let relative = protocol::tree_path(root, path)?;
        let mut folder = root.to_owned();
        let open_folder = |path: &Path| {
            let handle = Self::open(path.to_str().unwrap(), co::GENERIC::READ)?;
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

    pub(super) fn create(&self, folder: bool) -> io::Result<()> {
        if folder { std::fs::create_dir(&self.path) } else { std::fs::File::create_new(&self.path).map(drop) }
    }

    pub(super) fn is_relative_link(&self) -> io::Result<bool> {
        let path = Path::new(&self.path);
        Ok(path.symlink_metadata()?.is_symlink() && path.read_link()?.is_relative())
    }

    pub(super) fn identity(&self) -> io::Result<String> {
        let info =
            Self::open(&self.path, Default::default())?.GetFileInformationByHandle().map_err(io::Error::other)?;
        Ok(format!("{}:{}", info.dwVolumeSerialNumber, info.nFileIndex()))
    }

    fn stored_path(&self) -> io::Result<Option<PathBuf>> {
        let mut entry = winsafe::WIN32_FIND_DATA::default();
        let (_, exists) = winsafe::HFINDFILE::FindFirstFile(&self.path, &mut entry).map_err(io::Error::other)?;
        Ok(exists.then(|| Path::new(&self.path).with_file_name(entry.cFileName())))
    }

    pub(super) fn listed(&self) -> io::Result<bool> {
        Ok(self.stored_path()?.as_deref() == Some(Path::new(&self.path)))
    }

    pub(super) fn rename(&self, new: &Self) -> io::Result<()> {
        // MoveFileEx can remove the old name when the destination is another hard link to the same file.
        if let Some(stored) = new.stored_path()? {
            let from = Path::new(&self.path);
            let to = Path::new(&new.path);
            if from == to || self.path.to_lowercase() != new.path.to_lowercase() || from != stored {
                return Err(io::Error::other(co::ERROR::ALREADY_EXISTS));
            }
        }
        winsafe::MoveFileEx(&self.path, Some(&new.path), Default::default()).map_err(io::Error::other)
    }

    pub(super) fn move_entry(&self, new: &Self, expected: &str, open: &[String]) -> Result<(), Failure> {
        // A reader inside the folder can block the move briefly. Either name may change while we wait.
        let start = Instant::now();
        while let Err(error) = self.rename(new) {
            let code = error.get_ref().and_then(|cause| cause.downcast_ref::<co::ERROR>()).copied();
            if !matches!(code, Some(co::ERROR::ACCESS_DENIED | co::ERROR::SHARING_VIOLATION))
                || start.elapsed().as_secs() > 0
            {
                return Err(failed(&new.path, error));
            }
            thread::sleep(Duration::from_millis(50));
            if self.identity().map_err(|error| failed(&self.path, error))? != expected {
                return Err(Failure::Failed(format!("{} changed while waiting to move it", self.path)));
            }
            check_open(&self.path, open)?;
        }
        Ok(())
    }
}
