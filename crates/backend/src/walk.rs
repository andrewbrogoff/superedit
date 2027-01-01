//! Finds all files of a folder for "go to file" and for the search in all of them, and leaves out what Git would. The tree asks what
//! is left out of one folder.
//!
//! The `ignore` crate reads the rules, not Git itself. So this also works without Git, and in a folder that the user does not trust. It
//! can take seconds, so each walk has a thread of its own and never holds up a save.

use crate::files::{failed, read_start};
use crate::watch::is_ignored;
use ignore::{DirEntry, WalkBuilder};
use protocol::{Event, Failure, Response, ToUi};
use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Weak};
use std::thread;
use std::{iter, mem};

/// Nobody finds anything among more, and the interface keeps the whole list in memory.
pub(crate) const MOST_FILES: usize = 100_000;
pub(crate) const MOST_BYTES: usize = 32 << 20;

/// How many bytes of paths go into one message, which has at most 256 KiB. Other answers, such as that of a save, get their turn
/// between two of them.
const PART: usize = 255 << 10;

/// The longest file with rules that is read, 256 KiB. The `ignore` crate needs about a thousand times as much memory for short ones.
pub(crate) const MOST_RULES: u64 = 262_144;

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
        let (mut more, mut left_out) = (false, 0);
        for entry in walker(Path::new(folder), None, |_| true) {
            if self.wanted.strong_count() == 0 {
                return Err(Failure::Stale);
            }
            let Ok(entry) = entry else {
                left_out += 1;
                continue;
            };
            if let Some(path) = file_in(Path::new(folder), &entry)
                && !self.add(path)
            {
                more = true;
                break;
            }
        }
        self.send_part();
        Ok(Response::Paths { more, left_out })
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

/// The names in a folder that the walk from `root` leaves out.
pub fn ignored(root: &str, path: &str) -> Result<Response, Failure> {
    let folder = Path::new(path);
    // They are listed first. Otherwise a file that is made meanwhile would look like one that was left out.
    let names: Vec<_> = fs::read_dir(folder).map_err(|error| failed(path, error))?.flatten().collect();
    // The walk ends at a link, so only the rules behind it count there.
    let above = || folder.ancestors().take_while(|above| *above != Path::new(root));
    let start = above().find(|above| above.is_symlink()).unwrap_or(Path::new(root));
    let depth = above().take_while(|above| *above != start).count() + 1;
    let goal = folder.to_owned();
    let is_on_the_way = move |path: &Path| goal.starts_with(path) || path.starts_with(&goal);
    // A folder that is not read is left out too.
    let kept = walker(start, Some(depth), is_on_the_way).flatten().filter(|entry| entry.depth() == depth);
    let kept: HashSet<_> = kept.map(|entry| entry.file_name().to_owned()).collect();
    let names = names.iter().map(fs::DirEntry::file_name).filter(|name| !kept.contains(name));
    Ok(Response::Ignored(names.map(|name| name.to_string_lossy().into_owned()).collect()))
}

/// Goes through everything `wanted` that is not left out, at most `depth` folders deep, and each folder by its names. So whoever
/// shows what is found need not sort it.
///
/// `Err` names a folder that is not read: one of another user, or one whose rules never end or need too much memory. Those with
/// such rules come at the end.
pub fn walker(
    folder: &Path,
    depth: Option<usize>,
    wanted: impl Fn(&Path) -> bool + Send + Sync + 'static,
) -> impl Iterator<Item = Result<DirEntry, PathBuf>> {
    let mut builder = WalkBuilder::new(folder);
    builder.sort_by_file_name(Ord::cmp).max_depth(depth);
    // Outside a repository, the `.gitignore` files in the folder still say what is not worth finding. But one above it, such as in the
    // home folder, was meant for something else.
    let is_in_repository = folder.ancestors().any(|above| above.join(".git").exists());
    builder.require_git(is_in_repository).parents(is_in_repository);
    if !is_in_repository {
        // A global pattern such as /src/private.py starts at the open folder, wherever the editor was launched.
        builder.current_dir(folder);
    }
    // Names with a dot at the start count, and files named `.ignore` are not Git's.
    builder.hidden(false).ignore(false);
    let has_rules = !folder.ancestors().any(has_too_many_rules);
    builder.git_ignore(has_rules).git_exclude(has_rules);
    let (unread, rest) = mpsc::channel();
    let folder = folder.to_owned();
    builder.filter_entry(move |entry| {
        let is_folder = entry.file_type().is_some_and(|kind| kind.is_dir());
        let is_wanted =
            wanted(entry.path()) && !is_ignored(&folder, entry.path()) && !(is_folder && is_another_copy(entry.path()));
        let is_unread = is_wanted && is_folder && has_too_many_rules(entry.path());
        if is_unread {
            let _ = unread.send(entry.path().to_owned());
        }
        is_wanted && !is_unread
    });
    let rest = iter::from_fn(move || rest.try_recv().ok().map(Err));
    builder.build().map(|entry| entry.map_err(folder_of)).chain(rest)
}

/// The folder that the walk could not read, or no path if the error does not say.
fn folder_of(error: ignore::Error) -> PathBuf {
    match error {
        ignore::Error::WithPath { path, .. } => path,
        _ => PathBuf::new(),
    }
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
pub fn file_in(folder: &Path, entry: &DirEntry) -> Option<String> {
    let kind = entry.file_type()?;
    let is_file = kind.is_file() || kind.is_symlink() && entry.path().is_file();
    let path = entry.path().strip_prefix(folder).ok()?.to_str()?;
    is_file.then(|| path.replace(MAIN_SEPARATOR, "/"))
}
