//! Pass a command-line request to the window that already has the folder open. Only that window knows unsaved text.
//! Each window watches a private directory. Taking a request and withdrawing it compete for a lock on the request file.

use crate::{Document, Workspace, workspace::Goal};
use futures::{StreamExt, channel::mpsc};
use gpui::{Context, Task, Window, prelude::*};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, TryLockError};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};
use text::{Buffer, Point};

mod check;
use check::check;

const POLL: Duration = Duration::from_millis(500);
/// Three chances for a busy window to answer. After that a fresh one is quicker.
const PATIENCE: Duration = Duration::from_millis(1500);
/// Room for a Windows path even with JSON escapes.
const LIMIT: u64 = 256 << 10;
/// At most 8 MiB can wait for a question on the screen to be answered.
const BATCH: usize = 32;

/// The only thing another process can ask for besides bringing the window to the front.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenFile {
    /// Absolute in the caller's working directory.
    pub path: String,
    /// Without a place, an existing tab keeps its caret.
    pub point: Option<Point>,
}

fn random_name() -> String {
    format!("{:016x}", RandomState::new().hash_one(()))
}

fn window_name(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// Windows can let two callers mark a file for deletion. Hold the lock through deletion by name.
fn claim(request: &Path, window: Option<&Weak<()>>) -> io::Result<()> {
    // Some network filesystems require write access for an exclusive lock.
    let file = File::options().read(true).write(true).open(request)?;
    file.try_lock()?;
    // The lock is where the window and the sender decide who gets the request.
    if window.is_some_and(|window| window.upgrade().is_none()) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    fs::remove_file(request)
}

fn regular(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|info| info.is_file())
}

/// The sender and receiver must agree about a request that just fits.
fn too_long(bytes: &[u8]) -> bool {
    bytes.len() as u64 > LIMIT
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    if !regular(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if too_long(&bytes) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

// The window locks "lock". Senders share "folder" so a sweep after a crash cannot look like an accepted request.
struct Inbox {
    directory: PathBuf,
    folder: PathBuf,
    _lock: File,
}

impl Inbox {
    fn register(state: &Path, folder: PathBuf) -> io::Result<Self> {
        if !folder.is_dir() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let windows = state.join("windows");
        let mut create = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut create, 0o700);
        create.recursive(true).create(&windows)?;
        if !windows.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Only a registering window clears unfinished starts. It must not meet one before it locks "lock".
        let starting = File::options().read(true).append(true).create(true).open(state.join("windows.lock"))?;
        starting.lock()?;
        for entry in fs::read_dir(&windows)?.flatten() {
            Self::find(entry, true);
        }
        let directory = windows.join(random_name());
        fs::create_dir(&directory)?;
        let lock = File::create_new(directory.join("lock"))?;
        lock.try_lock()?;
        // Windows can refuse to rename a directory containing an open file. Publish only the closed address.
        let writing = directory.join("folder.new");
        File::create_new(&writing)?.write_all(folder.as_os_str().as_encoded_bytes())?;
        fs::rename(writing, directory.join("folder"))?;
        Ok(Self { directory, folder, _lock: lock })
    }

    fn find(entry: fs::DirEntry, registering: bool) -> Option<Self> {
        if !window_name(entry.file_name().to_str()?) || !entry.file_type().ok()?.is_dir() {
            return None;
        }
        let directory = entry.path();
        let open =
            |path: PathBuf| regular(&path).then(|| File::options().read(true).write(true).open(path).ok()).flatten();
        let address = directory.join("folder");
        let guard = if registering && !address.try_exists().ok()? { None } else { Some(open(address)?) };
        let owner = directory.join("lock");
        if registering && !owner.try_exists().ok()? {
            Self::sweep(directory, None, guard);
            return None;
        }
        let lock = open(owner)?;
        match lock.try_lock_shared() {
            Ok(()) => {
                Self::sweep(directory, Some(lock), guard);
                None
            }
            Err(TryLockError::WouldBlock) => Self::living(directory, guard?),
            Err(_) => None,
        }
    }

    // A free "lock" means the window is gone. A free "folder" means no caller still waits for an answer.
    fn sweep(directory: PathBuf, lock: Option<File>, guard: Option<File>) {
        if guard.as_ref().is_some_and(|guard| guard.try_lock().is_err()) {
            return;
        }
        for file in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let _ = fs::remove_file(file.path());
        }
        drop((guard, lock));
        let _ = fs::remove_dir(directory);
    }

    fn living(directory: PathBuf, guard: File) -> Option<Self> {
        guard.try_lock_shared().ok()?;
        let folder = PathBuf::from(String::from_utf8(read(&directory.join("folder")).ok()?).ok()?);
        folder.is_absolute().then_some(Self { directory, folder, _lock: guard })
    }

    fn post(&self, file: Option<&OpenFile>) -> io::Result<bool> {
        let name = random_name();
        let writing = self.directory.join(format!("{name}.new"));
        let request = writing.with_extension("request");
        let bytes = serde_json::to_vec(&file)?;
        if too_long(&bytes) {
            return Err(io::Error::other("the file name is too long"));
        }
        let written = File::create_new(&writing)?.write_all(&bytes);
        // No reader can have seen an unfinished request, so the caller can still open a window.
        if written.and_then(|()| fs::rename(&writing, &request)).is_err() {
            let _ = fs::remove_file(writing);
            return Ok(false);
        }
        let start = Instant::now();
        // A failed poll does not say who took the request. Only deletion under the lock decides.
        while let Some(left) = PATIENCE.checked_sub(start.elapsed()) {
            if let Ok(false) = request.try_exists() {
                break;
            }
            thread::sleep(left.min(Duration::from_millis(15)));
        }
        // The other side can hold the lock or have a deletion pending. Keep the guard until we know.
        let mut withdrawn = claim(&request, None);
        for delay in [15, 30, 60, 120, 240] {
            if !withdrawn
                .as_ref()
                .is_err_and(|error| matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock))
            {
                break;
            }
            thread::sleep(Duration::from_millis(delay));
            withdrawn = claim(&request, None);
        }
        match withdrawn {
            Ok(()) => Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error),
        }
    }

    fn request(&self, path: &Path) -> io::Result<Option<(OpenFile, bool)>> {
        let file: Option<OpenFile> = serde_json::from_slice(&read(path)?)?;
        file.map(|file| check(&self.folder, Path::new(&file.path)).map(|missing| (file, missing))).transpose()
    }

    fn requests(directory: &Path) -> io::Result<impl Iterator<Item = PathBuf>> {
        if !directory.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(fs::read_dir(directory)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "request")))
    }

    // Only this thread wakes for an idle poll. The window has to answer before anyone can claim a request.
    fn watch(inbox: Option<&Self>) -> mpsc::Receiver<()> {
        let (mut wake, signals) = mpsc::channel(0);
        let Some(inbox) = inbox else { return signals };
        let directory = inbox.directory.clone();
        thread::spawn(move || {
            while !wake.is_closed() {
                thread::sleep(POLL);
                if Self::requests(&directory).is_ok_and(|mut paths| paths.next().is_some()) {
                    let _ = wake.try_send(());
                }
            }
        });
        signals
    }

    fn take(&self, files: &mut Vec<(OpenFile, io::Result<bool>)>, window: &Weak<()>) -> bool {
        let mut activate = false;
        let Ok(requests) = Self::requests(&self.directory) else { return false };
        for path in requests {
            if files.len() >= BATCH {
                break;
            }
            let Ok(file) = self.request(&path) else {
                // A missing request tells a caller we accepted. Clear damaged files only when no caller is waiting.
                if let Ok(guard) = File::options().read(true).write(true).open(self.directory.join("folder"))
                    && guard.try_lock().is_ok()
                {
                    let _ = fs::remove_file(path);
                }
                continue;
            };
            // The caller may have taken it back while we checked.
            if claim(&path, Some(window)).is_ok() {
                files.extend(file.map(|(file, missing)| (file, Ok(missing))));
                activate = true;
            }
        }
        activate
    }
}

fn real(path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    // Keep ordinary drive and network names in the same form as the tree and the list of recent folders.
    #[cfg(windows)]
    let path = match path.to_str().and_then(|name| name.strip_prefix(r"\\?\")) {
        Some(name) if name.starts_with(r"UNC\") => PathBuf::from(format!(r"\\{}", &name[4..])),
        Some(name) if Path::new(name).is_absolute() => PathBuf::from(name),
        _ => path,
    };
    Ok(crate::disk_spelling(&path))
}

impl OpenFile {
    fn target(&self) -> io::Result<PathBuf> {
        let path = Path::new(&self.path);
        if path.is_symlink() {
            return real(path);
        }
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(real(parent)?.join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?))
    }

    // The target chooses the window. The name in its tree identifies the tab, even on the very first command.
    fn in_window(&self, folder: &Path, root: &Path, target: &Path) -> io::Result<Self> {
        let relative = target.strip_prefix(root).map_err(|_| io::Error::other("it leads out of the open folder"))?;
        let requested = Path::new(&self.path);
        let path = if let Ok(name) = protocol::tree_path(folder, requested) {
            folder.join(name)
        } else if requested.is_symlink()
            && let Ok(parent) = real(requested.parent().ok_or(io::ErrorKind::InvalidInput)?)?.strip_prefix(root)
        {
            // The caller came through another name for the project. Keep the link's own last name.
            folder.join(parent).join(requested.file_name().ok_or(io::ErrorKind::InvalidInput)?)
        } else {
            folder.join(relative)
        };
        let path = path.into_os_string().into_string().map_err(|_| io::Error::other("the name is not Unicode"))?;
        Ok(Self { path, point: self.point })
    }

    /// Choose a new window's folder and use the same tab name as a later request to that window.
    pub fn for_new_window(&mut self, state: &Path) -> io::Result<PathBuf> {
        let target = self.target()?;
        // On Windows a junction or mapped drive has its own name in trust, recent folders and journals.
        let path = Path::new(&self.path);
        let named = if cfg!(windows) && !path.is_symlink() { crate::real_folder(path) } else { target.clone() };
        let mut folder = crate::folder_for_file(state, &named);
        let mut root = real(&folder)?;
        if !target.starts_with(&root) {
            folder = crate::folder_for_file(state, &target);
            root = folder.clone();
        }
        *self = self.in_window(&folder, &root, &target)?;
        Ok(folder)
    }
}

/// Ask an open window to show a file or its folder. With a folder, only that exact window may take it.
/// Without one, choose the deepest open folder containing the file. `false` means nobody took the request.
/// This waits for the other process, so never call it on the window thread.
pub fn send(state: &Path, folder: Option<&Path>, file: Option<&OpenFile>) -> io::Result<bool> {
    let windows = state.join("windows");
    if !windows.symlink_metadata().is_ok_and(|info| info.is_dir()) {
        return Ok(false);
    }
    let exact = folder.map(real).transpose()?;
    let target = match file {
        Some(file) if Path::new(&file.path).is_absolute() => Some((file, file.target()?)),
        Some(_) => return Ok(false),
        None => None,
    };
    // Compare real folders, then use the spelling of the window's tree, including a Windows junction.
    let best = fs::read_dir(windows)?
        .flatten()
        .filter_map(|entry| Inbox::find(entry, false))
        .filter_map(|window| {
            let root = real(&window.folder).ok()?;
            let fits = match &exact {
                Some(wanted) => wanted == &root,
                None => target.is_some(),
            };
            if !fits || target.as_ref().is_some_and(|(_, path)| !path.starts_with(&root)) {
                return None;
            }
            Some((root, window))
        })
        .max_by_key(|(root, _)| root.components().count());
    let Some((root, window)) = best else { return Ok(false) };
    let Some((file, path)) = target else { return window.post(None) };
    let file = file.in_window(&window.folder, &root, &path)?;
    check(&window.folder, Path::new(&file.path))?;
    if window.post(Some(&file))? {
        return Ok(true);
    }
    check(&window.folder, Path::new(&file.path))?;
    Ok(false)
}

/// Whether a window has this folder open. Nothing is asked of that window, and nobody looks at its folder, which can be on a computer
/// that does not answer. Its name has come from [`crate::real_folder`], which follows links, except on Windows.
pub(crate) fn has_window(state: &Path, folder: &Path) -> bool {
    let folder = crate::real_folder(folder);
    let windows = fs::read_dir(state.join("windows")).into_iter().flatten().flatten();
    windows.filter_map(|entry| Inbox::find(entry, false)).any(|window| window.folder == folder)
}

impl Workspace {
    pub(crate) fn listen(&self, first: Option<OpenFile>, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let folder = PathBuf::from(&self.tree.root);
        let state = self.state_dir.clone();
        let registered = cx.background_spawn(async move { Inbox::register(&state, folder).ok() });
        let root = self.tree.root.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            let mut inbox = registered.await;
            let mut signals = Inbox::watch(inbox.as_ref());
            let mut pending: Vec<_> = first.into_iter().collect();
            while !pending.is_empty() || signals.next().await.is_some() {
                let Ok((acts, take)) = workspace.read_with(cx, |workspace, _| {
                    let take = workspace.may_take_requests().then(|| Arc::downgrade(&workspace.accepting));
                    (workspace.acts, take)
                }) else {
                    break;
                };
                let folder = root.clone();
                let (returned, activate, files) = cx
                    .background_spawn(async move {
                        let mut files = pending
                            .into_iter()
                            .map(|file| {
                                let result = check(Path::new(&folder), Path::new(&file.path));
                                (file, result)
                            })
                            .collect();
                        let activate =
                            inbox.as_ref().zip(take).is_some_and(|(inbox, window)| inbox.take(&mut files, &window));
                        (inbox, activate, files)
                    })
                    .await;
                inbox = returned;
                pending = Vec::new();
                let result = workspace.update_in(cx, |workspace, window, cx| {
                    // A prompt owns the keyboard, also one that is about to come. Recheck the paths after it goes away.
                    if window.has_active_prompt() || workspace.asking_trust.is_some() {
                        pending.extend(files.into_iter().map(|(file, _)| file));
                    } else {
                        for (file, missing) in files {
                            match missing {
                                Ok(missing) => workspace.open_requested(file, missing, acts, window, cx),
                                Err(error) => workspace.tell(format!("{} cannot be opened: {error}", file.path), cx),
                            }
                        }
                    }
                    // A command from another window ends the typing pause. Check that before bringing this one forward.
                    if activate {
                        window.activate_window();
                    }
                });
                if result.is_err() {
                    break;
                }
                if !pending.is_empty() {
                    cx.background_executor().timer(POLL).await;
                }
            }
        })
    }

    fn open_requested(
        &mut self,
        mut file: OpenFile,
        missing: bool,
        acts: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = file.path;
        let position = self.position(&path, cx);
        // A debugger stop can give a panel its focus back. Opening a file from outside takes it away.
        let typing = window.is_window_active()
            && (self.is_typing(window, cx)
                || self.commit.message.read(cx).focus.is_focused(window)
                || self.find.focus.contains_focused(window, cx)
                || self.search_panel.is_in_field(window, cx));
        let waiting = self.acts == acts && !self.quitting && !typing;
        if typing {
            if position == Some(self.active) {
                self.keep_open(self.active);
                return self.tell("You were typing, so the caret stayed in place.".into(), cx);
            }
            self.tell(format!("You were typing. Opening {path} in the background."), cx);
        }
        if position.is_none() && !self.reserved(&path) && !self.is_moving(&path) {
            if missing {
                let store = self.store.clone().expect("the folder is open");
                let mut document = Document::untitled(Buffer::new("").unwrap(), store);
                document.set_path(path.clone());
                self.add_behind(document, None, window, cx);
                self.sync_now(cx);
            } else {
                // Typing can still cancel the switch to this tab while the backend reads it.
                if let Some(point) = file.point.take() {
                    self.backend.requested_carets.insert(path.clone(), point);
                }
                if !waiting {
                    self.place.stop_waiting_for(&path);
                    return self.read_for_tab(path, cx);
                }
            }
        }
        if waiting {
            self.open_file(path, file.point.map(Goal::Point), window, cx);
        } else if let Some(index) = position {
            self.keep_open(index);
            if let Some(point) = file.point
                && index != self.active
            {
                self.editors[index].update(cx, |editor, cx| editor.go_to_place(Goal::Point(point), cx));
            }
        }
    }
}
