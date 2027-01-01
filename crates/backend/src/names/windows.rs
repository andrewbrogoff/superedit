//! Names in the file tree on Windows, where a path cannot be taken from an open folder. So each folder above the name is held open instead.

use super::{check_open, failed, no_folder};
use protocol::Failure;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use winsafe::{HFILE, co, guard::CloseHandleGuard};

pub struct Place {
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

    pub fn identity(&self) -> io::Result<String> {
        Path::new(&self.path).symlink_metadata()?; // Its error says whether there is nothing. The one below does not.
        let info =
            Self::open(&self.path, Default::default())?.GetFileInformationByHandle().map_err(io::Error::other)?;
        Ok(format!("{}:{}", info.dwVolumeSerialNumber, info.nFileIndex()))
    }

    fn stored_path(&self) -> Result<Option<PathBuf>, co::ERROR> {
        let mut entry = winsafe::WIN32_FIND_DATA::default();
        let (_, exists) = winsafe::HFINDFILE::FindFirstFile(&self.path, &mut entry)?;
        Ok(exists.then(|| Path::new(&self.path).with_file_name(entry.cFileName())))
    }

    pub(super) fn listed(&self) -> io::Result<bool> {
        Ok(self.stored_path().map_err(io::Error::other)?.as_deref() == Some(Path::new(&self.path)))
    }

    fn checked_identity(&self, file: &std::fs::File) -> io::Result<String> {
        let info = winapi_util::file::information(file)?;
        let expected = format!("{}:{}", info.volume_serial_number(), info.file_index());
        if self.identity()? != expected {
            return Err(io::Error::other("the temporary file was replaced"));
        }
        Ok(expected)
    }

    pub(super) fn remove_if_same(&self, file: &std::fs::File) {
        if self.checked_identity(file).is_ok() {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub(super) fn publish(&self, new: &Self, file: &std::fs::File) -> io::Result<()> {
        // Restoring a deleted file moves a temporary file with no tabs or other open paths.
        self.move_entry(new, &self.checked_identity(file)?, &[]).map_err(|failure| match failure {
            Failure::Failed(reason) | Failure::Unsupported(reason) => io::Error::other(reason),
            _ => io::Error::other("could not move the restored file"),
        })
    }

    fn try_rename(&self, new: &Self) -> Result<(), co::ERROR> {
        // MoveFileEx can remove the old name when the destination is another hard link to the same file.
        if let Some(stored) = new.stored_path()? {
            let from = Path::new(&self.path);
            let to = Path::new(&new.path);
            if from == to || self.path.to_lowercase() != new.path.to_lowercase() || from != stored {
                return Err(co::ERROR::ALREADY_EXISTS);
            }
        }
        winsafe::MoveFileEx(&self.path, Some(&new.path), Default::default())
    }

    pub(super) fn move_entry(&self, new: &Self, expected: &str, open: &[String]) -> Result<(), Failure> {
        // A reader inside the folder can block the move briefly. Either name may change while we wait.
        let start = Instant::now();
        loop {
            match self.try_rename(new) {
                Err(co::ERROR::ACCESS_DENIED | co::ERROR::SHARING_VIOLATION) if start.elapsed().as_secs() == 0 => {
                    thread::sleep(Duration::from_millis(50));
                    if self.identity().map_err(|error| failed(&self.path, error))? != expected {
                        return Err(Failure::Failed(format!("{} changed while waiting to move it", self.path)));
                    }
                    check_open(&self.path, open)?;
                }
                result => return result.map_err(|error| failed(&new.path, io::Error::other(error))),
            }
        }
    }
}
