//! Tells the interface and the language servers what other programs change in the open folder.
//!
//! The system reports changes in different ways on Linux, macOS and Windows, so its reports only say where to look.
//! What we tell comes from looking at the disk: a file has a new stamp, or it is gone.
//!
//! What tools write for themselves is left out, see [`is_ignored`].
//! Links to folders inside the open folder are not followed. A link to a file gets the stamp of the file it leads to, but only when
//! the link itself changes.

use crate::files::{failed, read_start};
use crate::language::Language;
use notify::event::{EventKind, ModifyKind};
use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use protocol::{Event, Response, Stamp, ToUi, ToolState};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

/// Linux watches single folders, up to a limit, so we choose which. The others watch everything below the open folder at once.
const WATCH_EACH_FOLDER: bool = cfg!(target_os = "linux");

/// Programs often write a file in several steps. After this pause we usually see only the result.
const PAUSE: Duration = Duration::from_millis(50);

/// What the system reports: a change somewhere, or an error.
type News = notify::Result<notify::Event>;

/// Keeps the watching going. Dropping it ends the thread, because nobody else holds the sender for longer than one report.
pub type Handle = Arc<Sender<News>>;

/// Starts to watch `folder`, on a thread of its own. It tells the state of the "file watcher", and then it
/// answers request `id`. If the state is `Ready`, changes are reported from that moment on.
pub fn start(id: u64, folder: PathBuf, send: SyncSender<ToUi>, language: Arc<Language>) -> Handle {
    let (sender, news) = mpsc::channel();
    let handle = Arc::new(sender);
    let mut watch = Watch { folder, send, language, news: Arc::downgrade(&handle), watcher: None, problem: None };
    thread::spawn(move || {
        let path = watch.folder.to_string_lossy();
        if let Err(error) = fs::read_dir(&watch.folder) {
            let result = Err(failed(&path, error));
            let _ = watch.send.send(ToUi::Response { id, result });
            return;
        }
        watch.watch_everything();
        let state = watch.problem.take().map_or(ToolState::Ready, |last_error| ToolState::Stopped { last_error });
        watch.tell_state(state);
        let _ = watch.send.send(ToUi::Response { id, result: Ok(Response::Done) });
        watch.run(news);
    });
    handle
}

struct Watch {
    folder: PathBuf,
    send: SyncSender<ToUi>,
    language: Arc<Language>,
    /// Where the watcher puts its news.
    news: Weak<Sender<News>>,
    watcher: Option<RecommendedWatcher>,
    /// Why some changes will not be noticed, until the user is told.
    problem: Option<String>,
}

impl Watch {
    fn run(&mut self, news: Receiver<News>) {
        while let Ok(first) = news.recv() {
            thread::sleep(PAUSE);
            // Each path where something happened, and whether it may have come or gone, instead of only having a new content.
            let mut places = BTreeMap::new();
            let mut changes_were_lost = false;
            for news in std::iter::once(first).chain(news.try_iter()) {
                match news {
                    Ok(event) if !event.need_rescan() => {
                        let came_or_went = matches!(
                            event.kind,
                            EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
                        );
                        for path in event.paths {
                            *places.entry(path).or_insert(false) |= came_or_went;
                        }
                    }
                    _ => changes_were_lost = true,
                }
            }
            if changes_were_lost {
                self.start_again();
            }
            let (folders, files) = self.look_at(places.into_iter().collect());
            self.report(folders, files);
            if !self.folder.exists() {
                self.problem = Some("The open folder is gone. If it comes back, open it again to see changes.".into());
            }
            if let Some(last_error) = self.problem.take() {
                self.tell_state(ToolState::Stopped { last_error });
            }
        }
    }

    /// The system could not keep up. A folder made meanwhile may not be watched, so this begins from the start.
    fn start_again(&mut self) {
        self.watch_everything();
        self.language.changes_were_lost();
        let missed =
            "Too much changed at once, so some changes by other programs were missed. Reopen files to be sure.";
        self.problem.get_or_insert(missed.into());
    }

    fn watch_everything(&mut self) {
        let news = self.news.clone();
        let handler = move |report| {
            if let Some(news) = news.upgrade() {
                let _ = news.send(report);
            }
        };
        // Reports about files that are only read would make every read of ours cause another one.
        let config = Config::default().with_event_kinds(EventKindMask::CORE);
        // The old watcher goes first, so that its watches no longer count towards the limit.
        self.watcher = None;
        match RecommendedWatcher::new(handler, config) {
            Ok(watcher) => self.watcher = Some(watcher),
            Err(error) => return self.note_problem(error),
        }
        if WATCH_EACH_FOLDER {
            self.look_at(vec![(self.folder.clone(), true)]);
        } else {
            self.watch(&self.folder.clone(), RecursiveMode::Recursive);
        }
    }

    fn watch(&mut self, folder: &Path, mode: RecursiveMode) {
        if let Some(watcher) = &mut self.watcher
            && let Err(error) = watcher.watch(folder, mode)
            // A folder can be deleted before we get to it. Then there is nothing to miss.
            && folder.exists()
        {
            self.note_problem(error);
        }
    }

    fn note_problem(&mut self, error: notify::Error) {
        self.problem = Some(format!("Changes by other programs may be missed: {error}"));
    }

    /// Finds out which folders have different entries now, and which files may have a different content.
    /// On Linux it also starts to watch every new folder it finds.
    ///
    /// Each path comes with whether it may be new or gone. Everything inside a new folder is new too: it may have been put there
    /// before we could watch the folder.
    fn look_at(&mut self, mut places: Vec<(PathBuf, bool)>) -> (BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
        let mut folders = BTreeSet::new();
        let mut files = BTreeSet::new();
        while let Some((path, came_or_went)) = places.pop() {
            // Late news from a deleted folder, when a link has taken its place. It would lead us out of the open folder.
            if self.folders_above(&path).any(Path::is_symlink) {
                continue;
            }
            if came_or_went
                && path != self.folder
                && let Some(parent) = path.parent()
                && !is_ignored(&self.folder, parent)
            {
                folders.insert(parent.to_path_buf());
            }
            if is_ignored(&self.folder, &path) {
                continue;
            }
            let is_folder = path.is_dir();
            // Where a new folder is now, there may have been a file before, or another folder with other files.
            if came_or_went || !is_folder {
                files.insert(path.clone());
            }
            // The opened folder may be a link itself. A link inside it is never entered.
            if came_or_went && is_folder && (path == self.folder || !path.is_symlink()) {
                if WATCH_EACH_FOLDER {
                    self.watch(&path, RecursiveMode::NonRecursive);
                }
                // Only after the watch began, so nothing can appear unseen in between.
                let entries = fs::read_dir(&path).into_iter().flatten().flatten();
                places.extend(entries.map(|entry| (entry.path(), true)));
            }
        }
        // If the open folder was just made, macOS calls it new with every change in it.
        if cfg!(target_os = "macos") && self.folder.is_dir() {
            files.remove(&self.folder);
        }
        (folders, files)
    }

    /// The folders between a path and the open folder.
    fn folders_above<'a>(&self, path: &'a Path) -> impl Iterator<Item = &'a Path> {
        path.ancestors().take_while(|folder| *folder != self.folder).skip(1)
    }

    fn report(&self, folders: BTreeSet<PathBuf>, files: BTreeSet<PathBuf>) {
        for path in folders.into_iter().filter_map(to_text) {
            self.tell(Event::DirChanged { path });
        }
        let mut changed = Vec::new();
        // A folder is told before the files in it, because the set is sorted.
        for file in files {
            let stamp = match read_start(&file) {
                Ok(bytes) => Some(Stamp::of(&bytes)),
                Err(_) if !file.exists() || file.is_dir() => None,
                // Something that is not a file, or that we may not read. There is no content to report.
                Err(_) => continue,
            };
            let Some(path) = to_text(file) else { continue };
            changed.push(path.clone());
            self.tell(Event::FileChanged { path, stamp });
        }
        self.language.changed_on_disk(&changed);
    }

    fn tell_state(&self, state: ToolState) {
        self.tell(Event::Tool { name: "file watcher".into(), state });
    }

    fn tell(&self, event: Event) {
        // Without its handle this folder is no longer the open one, though a long report may still be under way.
        if self.news.strong_count() > 0 {
            let _ = self.send.send(ToUi::Event(event));
        }
    }
}

/// Whether a path in the open folder belongs to what tools write for themselves: `.git`, `.cache`, `.zig-cache` and Cargo's `target`.
pub fn is_ignored(open_folder: &Path, path: &Path) -> bool {
    path.ancestors().take_while(|part| *part != open_folder).any(|part| {
        match part.file_name().and_then(|name| name.to_str()) {
            Some(".git" | ".cache" | ".zig-cache") => true,
            // Other projects may keep their own files in a folder with this name. Cargo marks the ones it makes.
            Some("target") => part.join("CACHEDIR.TAG").exists(),
            _ => false,
        }
    })
}

/// Messages can only name paths that are valid Unicode. Others cannot be opened anyway.
fn to_text(path: PathBuf) -> Option<String> {
    path.into_os_string().into_string().ok()
}
