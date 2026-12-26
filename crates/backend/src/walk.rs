//! Finds all files of a folder for "go to file", and leaves out what Git would. The tree asks what that is in one folder.
//!
//! The `ignore` crate reads the rules, not Git itself. So this also works without Git, and in a folder that the user does not trust. It
//! can take seconds, so each walk has a thread of its own and never holds up a save.

use crate::files::{failed, read_start};
use crate::watch::is_ignored;
use ignore::{DirEntry, WalkBuilder};
use protocol::{Event, Failure, Response, ToUi};
use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::mem;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Weak};
use std::thread;

/// Nobody finds anything among more, and the interface keeps the whole list in memory.
const MOST_FILES: usize = 100_000;
const MOST_BYTES: usize = 32 << 20;

/// How many bytes of paths go into one message, which has at most 256 KiB. Other answers, such as that of a save, get their turn
/// between two of them.
const PART: usize = 255 << 10;

/// The longest file with rules that is read, 256 KiB. The `ignore` crate needs about a thousand times as much memory for short ones.
const MOST_RULES: u64 = 262_144;

/// Keeps the walk going. Dropping it ends the walk, which then answers `Stale`.
pub type Handle = Arc<()>;

/// Sends the paths of all files in `folder` in some [`Event::Paths`], and then answers request `id`.
pub fn start(id: u64, folder: String, send: SyncSender<ToUi>) -> Handle {
    let handle = Handle::default();
    let mut walk =
        Walk { id, wanted: Arc::downgrade(&handle), send, part: Vec::new(), part_bytes: 0, files: 0, bytes: 0 };
    thread::spawn(move || {
        let result = walk.run(&folder);
        let _ = walk.send.send(ToUi::Response { id, result });
    });
    handle
}

struct Walk {
    id: u64,
    /// Whether somebody still holds the [`Handle`].
    wanted: Weak<()>,
    send: SyncSender<ToUi>,
    /// The paths for the next message, and their size in it.
    part: Vec<String>,
    part_bytes: usize,
    /// What was sent before that.
    files: usize,
    bytes: usize,
}

impl Walk {
    fn run(&mut self, folder: &str) -> Result<Response, Failure> {
        fs::read_dir(folder).map_err(|error| failed(folder, error))?;
        let mut more = false;
        // What cannot be read, such as a folder of another user, is left out.
        for entry in walker(folder.into()).flatten() {
            if self.wanted.strong_count() == 0 {
                return Err(Failure::Stale);
            }
            if let Some(path) = file_in(Path::new(folder), &entry)
                && !self.add(path)
            {
                more = true;
                break;
            }
        }
        self.send_part();
        Ok(Response::Paths { more })
    }

    /// Returns whether there was room for it.
    fn add(&mut self, path: String) -> bool {
        // As JSON, with the comma. A single character can need six bytes there.
        let size = serde_json::to_string(&path).map_or(0, |json| json.len() + 1);
        if self.files + self.part.len() == MOST_FILES || self.bytes + self.part_bytes + size > MOST_BYTES {
            return false;
        }
        if self.part_bytes + size > PART {
            self.send_part();
        }
        self.part.push(path);
        self.part_bytes += size;
        true
    }

    fn send_part(&mut self) {
        self.files += self.part.len();
        self.bytes += mem::take(&mut self.part_bytes);
        let paths = mem::take(&mut self.part);
        let _ = self.send.send(ToUi::Event(Event::Paths { id: self.id, paths }));
    }
}

/// The names in a folder that Git ignores.
pub fn ignored(folder: &str) -> Result<Response, Failure> {
    // They are listed first. Otherwise a file that is made meanwhile would look like one that was left out.
    let names: Vec<_> = fs::read_dir(folder).map_err(|error| failed(folder, error))?.flatten().collect();
    let walk = with_rules(Path::new(folder)).max_depth(Some(1)).build();
    let kept: HashSet<_> = walk.flatten().map(|entry| entry.file_name().to_owned()).collect();
    let names = names.iter().map(fs::DirEntry::file_name).filter(|name| name == ".git" || !kept.contains(name));
    Ok(Response::Ignored(names.map(|name| name.to_string_lossy().into_owned()).collect()))
}

/// Goes through everything that is not left out.
fn walker(folder: PathBuf) -> ignore::Walk {
    let mut builder = with_rules(&folder);
    builder.filter_entry(move |entry| {
        let is_folder = entry.file_type().is_some_and(|kind| kind.is_dir());
        !is_ignored(&folder, entry.path())
            && !(is_folder && (is_another_copy(entry.path()) || has_too_many_rules(entry.path())))
    });
    builder.build()
}

/// Leaves out what the rules of Git say.
fn with_rules(folder: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(folder);
    // Outside a repository, the `.gitignore` files in the folder still say what is not worth finding. But one above it, such as in the
    // home folder, was meant for something else.
    let is_in_repository = folder.ancestors().any(|above| above.join(".git").exists());
    builder.require_git(is_in_repository).parents(is_in_repository);
    // Names with a dot at the start count, and files named `.ignore` are not Git's.
    builder.hidden(false).ignore(false);
    let has_rules = !folder.ancestors().any(has_too_many_rules);
    builder.git_ignore(has_rules).git_exclude(has_rules);
    builder
}

/// Whether the rules of this folder could use up the memory, or reading them might never end. The `ignore` crate reads whatever is there,
/// and a cloned repository can bring a `.gitignore` that is millions of lines long, or a link to `/dev/zero`.
fn has_too_many_rules(folder: &Path) -> bool {
    [".gitignore", ".git", ".git/info/exclude"].iter().any(|name| {
        let ends = |info: &Metadata| info.is_file() && (0..=MOST_RULES).contains(&info.len());
        fs::metadata(folder.join(name)).is_ok_and(|info| !info.is_dir() && !ends(&info))
    })
}

/// Whether this folder is one more working copy of a repository, as `git worktree add` makes it. All of its files would be found twice.
///
/// Its `.git` is a file that names a folder such as `/project/.git/worktrees/copy`, in which `commondir` says where the rest is. That of a
/// submodule is a file too, but there is no `commondir`.
fn is_another_copy(folder: &Path) -> bool {
    let git = read_start(&folder.join(".git")).unwrap_or_default();
    let git = String::from_utf8_lossy(&git);
    git.strip_prefix("gitdir:").is_some_and(|path| folder.join(path.trim()).join("commondir").exists())
}

/// The path of a file from the open folder on, with `/` on every system. A link counts if it leads to a file.
fn file_in(folder: &Path, entry: &DirEntry) -> Option<String> {
    let kind = entry.file_type()?;
    let is_file = kind.is_file() || kind.is_symlink() && entry.path().is_file();
    let path = entry.path().strip_prefix(folder).ok()?.to_str()?;
    is_file.then(|| path.replace(MAIN_SEPARATOR, "/"))
}
