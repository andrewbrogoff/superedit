//! A folder for one test. It is deleted afterwards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub struct Folder(PathBuf);

impl Folder {
    /// Makes a folder with these files. It is far away from superedit's own project files, which servers would find.
    pub fn with(files: &[(&str, &str)]) -> Self {
        let folder = Self::inside(&std::env::temp_dir());
        for (name, text) in files {
            folder.write(name, text);
        }
        folder
    }

    /// Makes an empty folder in another one.
    pub fn inside(parent: &Path) -> Self {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let name = format!("superedit-lsp-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let folder = parent.join(name);
        fs::create_dir(&folder).unwrap();
        // macOS reaches its temporary folder through a link. Windows adds a prefix to paths without links.
        let real = folder.canonicalize().unwrap().to_str().unwrap().trim_start_matches(r"\\?\").to_owned();
        Self(real.into())
    }

    pub fn root(&self) -> &Path {
        &self.0
    }

    /// The path of a file in the folder, given as `folder/file`.
    pub fn path(&self, name: &str) -> String {
        name.split('/').fold(self.0.clone(), |path, part| path.join(part)).to_str().unwrap().to_owned()
    }

    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        let path = PathBuf::from(self.path(name));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
