//! Names in the file tree on Windows, where a path cannot be taken from an open folder. So each folder above the name is held open instead.

use super::no_folder;
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use winsafe::{HFILE, co, guard::CloseHandleGuard};

pub struct Place {
    pub(super) path: String,
    // Without sharing deletion, another program cannot swap in a junction after the check.
    _parents: Vec<CloseHandleGuard<HFILE>>,
}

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

    pub(super) fn new(root: &Path, path: &Path, create: bool) -> io::Result<Self> {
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

    pub(super) fn create(&self, folder: bool) -> io::Result<()> {
        if folder { std::fs::create_dir(&self.path) } else { std::fs::File::create_new(&self.path).map(drop) }
    }

    pub(super) fn is_relative_link(&self) -> io::Result<bool> {
        let path = Path::new(&self.path);
        Ok(path.symlink_metadata()?.is_symlink() && path.read_link()?.is_relative())
    }

    pub fn identity(&self) -> io::Result<String> {
        Path::new(&self.path).symlink_metadata()?; // Its error says whether there is nothing. The one below does not.
        let info = Self::open(&self.path)?.GetFileInformationByHandle().map_err(io::Error::other)?;
        Ok(format!("{}:{}", info.dwVolumeSerialNumber, info.nFileIndex()))
    }

    pub(super) fn rename(&self, new: &Self) -> io::Result<()> {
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
        // Windows renames no folder while a program reads in it, and that can be a virus scanner or another thread of ours. As with a
        // save, an error counts only after a second.
        let start = Instant::now();
        loop {
            match winsafe::MoveFileEx(&self.path, Some(&new.path), Default::default()) {
                Err(co::ERROR::ACCESS_DENIED | co::ERROR::SHARING_VIOLATION) if start.elapsed().as_secs() == 0 => {
                    thread::sleep(Duration::from_millis(50));
                }
                result => return result.map_err(io::Error::other),
            }
        }
    }
}
