//! Tells the interface and the language servers what other programs change in the open folder.
//!
//! The system reports changes in different ways on Linux, macOS and Windows, so its reports only say where to look.
//! What we tell comes from looking at the disk: a file has a new stamp, or it is gone.
//!
//! For Git it only tells that something changed, see [`GIT_FILES`]. Local history also gets the changed paths when the list is short and complete.
//!
//! What tools write for themselves is left out, see [`is_ignored`].
//! Links to folders inside the open folder are not followed. A link to a file gets the stamp of the file it leads to, but only when
//! the link itself changes.

use crate::files::{failed, read_with_stamp};
use crate::history::{self, Work};
use crate::language::Language;
use ::git::Repo;
use notify::event::{EventKind, ModifyKind};
use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use protocol::{Event, Response, ToUi, ToolState};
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

/// Git writes one of these when the branch, what is staged or the last commit changes. A commit does not always write `index`.
/// The fourth is for the newer way to store branches, "reftable", which writes neither `HEAD` nor its log. The last one comes with a fetch.
///
/// Known limits: with `core.logAllRefUpdates=false`, amending, an empty commit and `reset --soft` write none of them. Commits
/// in a submodule, or in another repository below the open folder, are not looked for, and neither is a repository that is made
/// above the open folder. After a push in a terminal, the old numbers stay until something else changes.
const GIT_FILES: [&str; 5] = ["HEAD", "index", "logs/HEAD", "reftable/tables.list", "FETCH_HEAD"];

/// The folders that [`GIT_FILES`] are in: Git's folder itself, and two in it. Git makes `logs` with the first commit.
const GIT_FOLDERS: [&str; 3] = ["", "logs", "reftable"];

/// What the system reports: a change somewhere, or an error.
type News = notify::Result<notify::Event>;

/// Keeps the watching going. Dropping it ends the thread, because nobody else holds the sender for longer than one report.
pub type Handle = Arc<Sender<News>>;

/// Starts to watch `folder`, on a thread of its own. It tells the state of the "file watcher", and then it
/// answers request `id`. If the state is `Ready`, changes are reported from that moment on. `state` is superedit's own folder.
pub fn start(
    id: u64,
    folder: PathBuf,
    trusted: bool,
    send: SyncSender<ToUi>,
    language: Arc<Language>,
    history: history::Listener,
    state: Option<PathBuf>,
) -> Handle {
    let (sender, news) = mpsc::channel();
    let handle = Arc::new(sender);
    let news_sender = Arc::downgrade(&handle);
    let (git_folder, own_folder, watcher, problem) = (None, None, None, None);
    let mut watch =
        Watch { folder, trusted, git_folder, send, language, history, own_folder, news: news_sender, watcher, problem };
    thread::spawn(move || {
        let path = watch.folder.to_string_lossy();
        if let Err(error) = fs::read_dir(&watch.folder) {
            let result = Err(failed(&path, error));
            let _ = watch.send.send(ToUi::Response { id, result });
            return;
        }
        watch.own_folder = state.and_then(|state| inside(&watch.folder, &state));
        watch.watch_everything();
        let state = watch.problem.take().map_or(ToolState::Ready, |last_error| ToolState::Stopped { last_error });
        watch.tell_state(state);
        // Not earlier, or nobody would record what changes between the recording and the watching.
        history::tell(&watch.history, Work::Record { paths: Vec::new(), immediate: true });
        let _ = watch.send.send(ToUi::Response { id, result: Ok(Response::Done) });
        watch.run(news);
    });
    handle
}

struct Watch {
    folder: PathBuf,
    /// Only then Git may run here.
    trusted: bool,
    /// Where Git keeps [`GIT_FILES`], if the open folder is in a repository. It can be outside the open folder.
    git_folder: Option<PathBuf>,
    send: SyncSender<ToUi>,
    language: Arc<Language>,
    history: history::Listener,
    /// superedit's own folder, if it is in the open one. The local history is in there, so its news must not cause another recording.
    own_folder: Option<PathBuf>,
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
            if self.take_git_news(&mut places) {
                self.tell(Event::GitChanged);
            }
            let (folders, files) = self.look_at(places.into_iter().collect());
            let is_own = |path: &PathBuf| self.own_folder.as_ref().is_some_and(|own| path.starts_with(own));
            if changes_were_lost || !folders.iter().chain(&files).all(is_own) {
                let paths = if changes_were_lost {
                    Vec::new()
                } else {
                    history::history_paths(Vec::new(), files.iter().cloned()).unwrap_or_default()
                };
                history::tell(&self.history, Work::Record { paths, immediate: false });
            }
            self.report(folders, files);
            if !self.folder.exists() {
                self.problem = Some("The open folder is gone. If it comes back, open it again to see changes.".into());
            }
            if let Some(last_error) = self.problem.take() {
                self.tell_state(ToolState::Stopped { last_error });
            }
        }
    }

    /// Returns whether something changed for Git, and takes out everything outside the open folder.
    fn take_git_news(&mut self, places: &mut BTreeMap<PathBuf, bool>) -> bool {
        let own = self.folder.join(".git");
        let old = self.git_folder.clone();
        let inside = old.iter().flat_map(|folder| GIT_FOLDERS.map(|name| folder.join(name)));
        // A linked work tree has a file here that names Git's folder. `git worktree repair` writes another name into it.
        let is_other = own.is_file() && places.contains_key(&own);
        let is_new = is_other || inside.chain([own.clone()]).any(|folder| places.get(&folder) == Some(&true));
        let own_changed = places.keys().any(|path| *path != own && path.starts_with(&own));
        // Git can still be busy with making a repository here. Until it is done, it finds none, or the one around this folder.
        let is_unfinished = match &old {
            Some(old) => own_changed && fs::canonicalize(old).ok() != fs::canonicalize(&own).ok(),
            None => own.exists(),
        };
        let look_again = is_new || is_unfinished;
        if look_again {
            self.watch_git();
        }
        let changed = old
            .iter()
            .chain(&self.git_folder)
            .any(|folder| look_again || GIT_FILES.iter().any(|file| places.contains_key(&folder.join(file))));
        // The user can have put Git's folder anywhere, and it is still watched when it no longer belongs to the open folder.
        places.retain(|path, _| path.starts_with(&self.folder));
        changed
    }

    /// The system could not keep up. A folder made meanwhile may not be watched, so this begins from the start.
    fn start_again(&mut self) {
        self.watch_everything();
        self.language.changes_were_lost();
        // Only now, because whatever changes after the interface has looked must be reported again.
        self.tell(Event::ChangesMissed);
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
        self.watch_git();
    }

    /// Finds the repository, and watches the few folders of Git where [`GIT_FILES`] are. Why there is none, the first request tells.
    fn watch_git(&mut self) {
        self.git_folder = None;
        if !self.trusted {
            return;
        }
        if WATCH_EACH_FOLDER {
            // Before Git looks at it. If it is still being made, its next change makes us look again.
            self.watch(&self.folder.join(".git"), RecursiveMode::NonRecursive);
        }
        self.git_folder = Repo::find(&self.folder).ok().flatten().and_then(|repo| repo.git_folder().ok());
        if let Some(git_folder) = self.git_folder.clone()
            && !self.is_watched_already(&git_folder)
        {
            for name in GIT_FOLDERS {
                self.watch(&git_folder.join(name), RecursiveMode::NonRecursive);
            }
        }
    }

    /// Whether the one watch on the open folder and everything below it covers this folder too.
    fn is_watched_already(&self, folder: &Path) -> bool {
        !WATCH_EACH_FOLDER && folder.starts_with(&self.folder)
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
            let stamp = match read_with_stamp(&file) {
                Ok((_, stamp)) => Some(stamp),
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

/// The path by which a folder is found below the open one, if it is in there. Either can be reached through a link.
fn inside(open_folder: &Path, folder: &Path) -> Option<PathBuf> {
    let (real_open, real) = (fs::canonicalize(open_folder).ok()?, fs::canonicalize(folder).ok()?);
    Some(open_folder.join(real.strip_prefix(real_open).ok()?))
}

/// Whether a path in the open folder belongs to what tools write for themselves: `.git`, `.cache`, `.zig-cache` and Cargo's `target`.
pub fn is_ignored(open_folder: &Path, path: &Path) -> bool {
    path.ancestors().take_while(|part| *part != open_folder).any(|part| {
        match part.file_name().and_then(|name| name.to_str()) {
            Some(".git" | ".cache" | ".zig-cache") => true,
            // Other projects may keep their own files in a folder with this name. Cargo marks the ones it makes.
            // One that was already there, such as an emptied one, gets only the other file.
            Some("target") => ["CACHEDIR.TAG", ".rustc_info.json"].iter().any(|name| part.join(name).exists()),
            _ => false,
        }
    })
}

/// Messages can only name paths that are valid Unicode. Others cannot be opened anyway.
fn to_text(path: PathBuf) -> Option<String> {
    path.into_os_string().into_string().ok()
}
