//! Pass a command-line request to the window that already has the folder open. Only that window knows unsaved text.
//! Each window watches a private directory. Taking a request and withdrawing it compete to delete the same file.

use crate::{Document, Workspace, workspace::Goal};
use gpui::{Context, Task, Window, prelude::*};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, TryLockError};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use text::{Buffer, Point};

/// A quarter second is short enough to feel like opening a file, without keeping a laptop busy.
const POLL: Duration = Duration::from_millis(250);
/// Six chances for a busy window to answer. After that a fresh one is quicker.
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

fn regular(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|info| info.is_file())
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    if !regular(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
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
        let directory = windows.join(random_name());
        fs::create_dir(&directory)?;
        let lock = File::create_new(directory.join("lock"))?;
        lock.try_lock()?;
        File::create_new(directory.join("folder"))?.write_all(folder.as_os_str().as_encoded_bytes())?;
        Ok(Self { directory, folder, _lock: lock })
    }

    fn find(entry: fs::DirEntry) -> Option<Self> {
        let directory = entry.path();
        let name = entry.file_name();
        let name = name.to_str()?;
        if name.len() != 16 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) || !entry.file_type().ok()?.is_dir() {
            return None;
        }
        let path = directory.join("lock");
        if !regular(&path) {
            return None;
        }
        let lock = File::options().read(true).write(true).open(path).ok()?;
        let address = directory.join("folder");
        let guard = || File::options().read(true).write(true).open(&address).ok();
        match lock.try_lock_shared() {
            Ok(()) => {
                let other = if regular(&address) { Some(guard()?) } else { None };
                if let Some(other) = &other {
                    other.try_lock().ok()?;
                }
                for file in fs::read_dir(&directory).ok()?.flatten() {
                    let _ = fs::remove_file(file.path());
                }
                drop((other, lock));
                let _ = fs::remove_dir(directory);
                return None;
            }
            Err(TryLockError::WouldBlock) => {}
            Err(_) => return None,
        }
        if !regular(&address) {
            return None;
        }
        let guard = guard()?;
        guard.try_lock_shared().ok()?;
        let folder = PathBuf::from(String::from_utf8(read(&address).ok()?).ok()?);
        folder.is_absolute().then_some(Self { directory, folder, _lock: guard })
    }

    fn post(&self, file: Option<&OpenFile>) -> io::Result<bool> {
        let name = random_name();
        let writing = self.directory.join(format!("{name}.new"));
        let request = writing.with_extension("request");
        let bytes = serde_json::to_vec(&file)?;
        if bytes.len() as u64 > LIMIT {
            return Err(io::Error::other("the file name is too long"));
        }
        let mut output = File::create_new(&writing)?;
        let written = output.write_all(&bytes);
        drop(output);
        // No reader can have seen an unfinished request, so the caller can still open a window.
        if written.and_then(|()| fs::rename(&writing, &request)).is_err() {
            let _ = fs::remove_file(writing);
            return Ok(false);
        }
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            if !request.try_exists()? {
                return Ok(true);
            }
            thread::sleep(Duration::from_millis(15));
        }
        match fs::remove_file(request) {
            Ok(()) => Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error),
        }
    }

    fn request(&self, path: &Path) -> io::Result<Option<(OpenFile, bool)>> {
        let file: Option<OpenFile> = serde_json::from_slice(&read(path)?)?;
        file.map(|file| checked(&self.folder, file)).transpose()
    }

    fn take(&self, files: &mut Vec<(OpenFile, bool)>) -> bool {
        let mut activate = false;
        if !self.directory.symlink_metadata().is_ok_and(|entry| entry.is_dir()) {
            return false;
        }
        for entry in fs::read_dir(&self.directory).into_iter().flatten().flatten() {
            if files.len() >= BATCH {
                break;
            }
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "request") {
                continue;
            }
            let request = self.request(&path);
            // The caller may have taken it back while we checked.
            if fs::remove_file(path).is_ok()
                && let Ok(file) = request
            {
                files.extend(file);
                activate = true;
            }
        }
        activate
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
    if folder.is_none() && file.is_none() {
        return Ok(false);
    }
    let best = fs::read_dir(windows)?
        .flatten()
        .filter_map(Inbox::find)
        .filter(|window| folder.is_none_or(|path| path == window.folder))
        .filter(|window| file.is_none_or(|file| Path::new(&file.path).starts_with(&window.folder)))
        .max_by_key(|window| window.folder.components().count());
    let Some(window) = best else { return Ok(false) };
    if let Some(file) = file {
        check(&window.folder, file)?;
    }
    window.post(file)
}

/// The sender cannot vouch for the path. Check both its spelling and where it leads, including the parent of a new file.
fn check(folder: &Path, file: &OpenFile) -> io::Result<bool> {
    let path = Path::new(&file.path);
    protocol::tree_path(folder, path)?;
    let missing = match path.symlink_metadata() {
        Ok(_) if path.metadata()?.is_file() => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => return Err(error),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let real = if missing { path.parent().unwrap() } else { path };
    if !folder.symlink_metadata()?.is_dir() || !real.canonicalize()?.starts_with(folder.canonicalize()?) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(missing)
}

fn checked(folder: &Path, file: OpenFile) -> io::Result<(OpenFile, bool)> {
    let missing = check(folder, &file)?;
    Ok((file, missing))
}

impl Workspace {
    pub(crate) fn listen(&self, first: Option<OpenFile>, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let folder = PathBuf::from(&self.tree.root);
        let state = self.state_dir.clone();
        let registered = cx.background_spawn(async move { Inbox::register(&state, folder).ok() });
        let root = self.tree.root.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            let mut inbox = registered.await;
            let mut pending: Vec<_> = first.into_iter().collect();
            loop {
                let Ok(acts) = workspace.read_with(cx, |workspace, _| workspace.acts) else { break };
                let folder = root.clone();
                let (returned, activate, files) = cx
                    .background_spawn(async move {
                        let mut files =
                            pending.into_iter().filter_map(|file| checked(Path::new(&folder), file).ok()).collect();
                        let activate = inbox.as_ref().is_some_and(|inbox| inbox.take(&mut files));
                        (inbox, activate, files)
                    })
                    .await;
                inbox = returned;
                pending = Vec::new();
                if activate || !files.is_empty() {
                    let result = workspace.update_in(cx, |workspace, window, cx| {
                        if activate {
                            window.activate_window();
                        }
                        // A prompt owns the keyboard. Recheck the paths after it goes away.
                        if window.has_active_prompt() {
                            pending.extend(files.into_iter().map(|(file, _)| file));
                        } else {
                            for (file, missing) in files {
                                workspace.open_requested(file, missing, acts, window, cx);
                            }
                        }
                    });
                    if result.is_err() {
                        break;
                    }
                }
                if inbox.is_none() && pending.is_empty() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        })
    }

    fn open_requested(
        &mut self,
        file: OpenFile,
        missing: bool,
        acts: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = file.path;
        let waiting = self.acts == acts && !self.quitting;
        if self.position(&path, cx).is_none() && !self.reserved(&path) && !self.is_moving(&path) {
            if missing {
                let store = self.store.clone().expect("the folder is open");
                let mut document = Document::untitled(Buffer::new("").unwrap(), store);
                document.set_path(path.clone());
                self.add_behind(document, None, window, cx);
                self.sync_now(cx);
            } else if !waiting {
                self.read_for_tab(path, cx);
                return;
            }
        }
        if waiting {
            self.open_file(path, file.point.map(Goal::Point), window, cx);
        }
    }
}
