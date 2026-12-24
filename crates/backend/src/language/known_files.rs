//! Remembers which files are in the open folder, because language servers must be told about each file that goes away.
//!
//! When a folder is deleted, moved away or replaced, the system names only the folder. Servers do not work out what was in it,
//! and would go on to find names in files that are gone.

use crate::watch::is_ignored;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The files that a server may have read.
///
/// The paths are sorted part by part, so everything in a folder stands together, right behind the folder itself.
pub struct KnownFiles(BTreeSet<PathBuf>);

impl KnownFiles {
    /// Lists everything in the open folder, except what the watcher says nothing about either. Links to folders are not followed.
    pub fn list(open_folder: &Path) -> Self {
        let mut files = BTreeSet::new();
        let mut folders = vec![open_folder.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if is_ignored(open_folder, &path) {
                    continue;
                }
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => folders.push(path),
                    _ => _ = files.insert(path),
                }
            }
        }
        Self(files)
    }

    /// Takes in what changed on disk. Returns each file that may be new, changed or gone, but no folders.
    pub fn update(&mut self, changed: &BTreeSet<PathBuf>) -> Vec<String> {
        let mut files = BTreeSet::new();
        for path in changed {
            let known = self.0.range::<PathBuf, _>(path..).take_while(|file| file.starts_with(path));
            let known: Vec<_> = known.cloned().collect();
            for file in known {
                self.0.remove(&file);
                files.insert(file);
            }
            if path.is_file() {
                self.0.insert(path.clone());
                files.insert(path.clone());
            }
        }
        // Servers use addresses, which can name only paths that are valid Unicode.
        files.into_iter().filter_map(|file| file.into_os_string().into_string().ok()).collect()
    }
}
