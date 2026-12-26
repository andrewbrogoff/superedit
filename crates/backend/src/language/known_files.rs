//! Remembers which files are in the open folder and how they were, so that language servers can be told about each one that changes.
//!
//! When a folder is deleted, moved away or replaced, the system names only the folder. Servers do not work out what was in it,
//! and would go on to find names in files that are gone.
//!
//! Before a rename, [`KnownFiles::look`] finds what the watcher has not reported yet.

use crate::files::read_start;
use crate::watch::is_ignored;
use protocol::Stamp;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use text::MAX_BYTES;

/// The files that a server may have read.
///
/// The paths are sorted part by part, so everything in a folder stands together, right behind the folder itself.
#[derive(Clone)]
pub struct KnownFiles(BTreeMap<PathBuf, Known>);

/// How a file was when we last looked.
#[derive(Clone, PartialEq)]
struct Known {
    state: State,
    /// Its content, but only if it has changed since the server was started, because reading every file would take too long.
    /// Files that no document can hold have none either.
    stamp: Option<Stamp>,
}

/// What changes whenever a file is written, as good as always: its size, and the time that the system notes. The design document
/// names the exception, under the known limits of a rename.
type State = (u64, Option<SystemTime>);

/// Follows a link, because a server reads the file that it leads to.
fn state_of(path: &Path) -> Option<State> {
    let file = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    Some((file.len(), file.modified().ok()))
}

impl Known {
    /// Looks at a file that is there. The content is read last. So if it changes meanwhile, the state is the older one, and the next
    /// look finds a difference.
    fn read(path: &Path) -> Option<Self> {
        let state = state_of(path)?;
        let whole = read_start(path).ok().filter(|bytes| bytes.len() <= MAX_BYTES);
        Some(Self { state, stamp: whole.map(|bytes| Stamp::of(&bytes)) })
    }
}

impl KnownFiles {
    /// Lists everything in the open folder, except what the watcher says nothing about either. Links to folders are not followed.
    pub fn list(open_folder: &Path, agent: bool) -> Result<Self, protocol::Failure> {
        let mut bytes = 0;
        let mut files = BTreeMap::new();
        let mut folders = vec![open_folder.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if is_ignored(open_folder, &path) {
                    continue;
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    folders.push(path);
                } else if let Some(state) = state_of(&path) {
                    bytes += path.as_os_str().len();
                    if agent && (files.len() == crate::walk::MOST_FILES || bytes > crate::walk::MOST_BYTES) {
                        return Err(protocol::Failure::Failed("Too many files. Open a smaller folder.".into()));
                    }
                    files.insert(path, Known { state, stamp: None });
                }
            }
        }
        Ok(Self(files))
    }

    /// Looks through the open folder again. Returns each file that is new, changed or gone.
    pub fn look(&mut self, open_folder: &Path) -> Vec<String> {
        let now = Self::list(open_folder, false).expect("only agents have a limit").0;
        let is_other =
            |path: &&PathBuf| self.0.get(*path).map(|known| known.state) != now.get(*path).map(|file| file.state);
        let changed: BTreeSet<_> = self.0.keys().chain(now.keys()).filter(is_other).cloned().collect();
        changed.into_iter().filter(|path| self.was_written(path)).filter_map(to_text).collect()
    }

    /// Takes in what the watcher or a save reported. Returns each file that is new, changed or gone, but no folders. A file that
    /// [`Self::look`] has found before is left out: told again, it would make the answer to a rename out of date.
    pub fn update(&mut self, changed: &BTreeSet<PathBuf>) -> Vec<String> {
        let mut files = BTreeSet::new();
        for path in changed {
            let known = self.0.range::<PathBuf, _>(path..).map(|(file, _)| file);
            files.extend(known.take_while(|file| file.starts_with(path)).cloned());
            files.insert(path.clone());
        }
        files.into_iter().filter(|path| self.was_written(path)).filter_map(to_text).collect()
    }

    /// Looks at one file and remembers how it is now. Returns whether the server must be told.
    ///
    /// This compares the content too, because some disks note the time only in steps of two seconds. The content alone would not do:
    /// if a file changed and changed back, the server may have read the text in between.
    fn was_written(&mut self, path: &Path) -> bool {
        let now = Known::read(path);
        let before = match now.clone() {
            Some(file) => self.0.insert(path.to_owned(), file),
            None => self.0.remove(path),
        };
        // Without a stamp, nobody knows what the content was.
        before != now || now.is_some_and(|file| file.stamp.is_none())
    }

    /// Whether a file is not as it was when we last looked. Nothing can be said about one that is not in the list, such as one in an
    /// ignored folder.
    pub fn has_changed(&self, path: &Path) -> bool {
        self.0.get(path).is_some_and(|known| state_of(path) != Some(known.state))
    }
}

/// Servers use addresses, which can name only paths that are valid Unicode.
fn to_text(path: PathBuf) -> Option<String> {
    path.into_os_string().into_string().ok()
}
