//! The private backend of one agent. Keep its slot until even the tools of a dead backend have been stopped.

use crate::{connect, finish_cleanup};
use protocol::{Request, ToBackend};
use same_file::Handle;
use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};
use ui::{Link, chosen_environments, is_trusted};

pub const RECHECK: Duration = Duration::from_secs(2);
const IDLE: Duration = Duration::from_secs(600);

pub struct Agent<'a> {
    pub folder: &'a Path,
    state: &'a Path,
    original: Option<Handle>,
    last_call: Instant,
    backend: Option<Backend>,
}

struct Backend {
    link: Link,
    _slot: File,
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.link.receive.close();
        finish_cleanup();
    }
}

impl<'a> Agent<'a> {
    pub fn new(folder: &'a Path, state: &'a Path) -> Self {
        Self { folder, state, original: Handle::from_path(folder).ok(), last_call: Instant::now(), backend: None }
    }

    pub fn trusted(&self) -> bool {
        is_trusted(self.state, self.folder)
            && self.original.as_ref().is_some_and(|old| Handle::from_path(self.folder).is_ok_and(|now| &now == old))
    }

    pub fn begin(&mut self) -> bool {
        self.last_call = Instant::now();
        if self.trusted() {
            return true;
        }
        self.backend = None;
        false
    }

    pub fn idle(&mut self) {
        if self.backend.is_some() && (self.last_call.elapsed() >= IDLE || !self.trusted()) {
            self.backend = None;
        }
    }

    fn start(&mut self) -> Result<&mut Backend, String> {
        if self.backend.is_none() {
            let slot = take_slot(self.state)?;
            let path = self.folder.to_string_lossy().into_owned();
            let chosen = chosen_environments(self.state, &path).unwrap_or_default().into_iter().collect();
            let link = connect().map_err(|error| format!("Cannot start the backend. Try again. {error}"))?;
            let body = Request::OpenFolder { path, trusted: true, chosen, history: None };
            link.outbox.push(ToBackend::Request { id: 0, body });
            self.backend = Some(Backend { link, _slot: slot });
        }
        Ok(self.backend.as_mut().unwrap())
    }
}

fn take_slot(state: &Path) -> Result<File, String> {
    // All hosts share these four, even ones that do not pass XDG_STATE_HOME on.
    let mut folder = state.to_owned();
    if cfg!(target_os = "linux") {
        folder = crate::startup::private_state(std::env::home_dir().map(|home| home.join(".local/state")))?;
    }
    let failed = |error| format!("Cannot reserve a slot. Check {}. {error}", folder.display());
    let mut options = File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    for number in 1..=4 {
        let path = folder.join(format!("agent-{number}.lock"));
        let file = options.create(true).write(true).open(path).map_err(failed)?;
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => continue,
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
    }
    Err("All four slots are busy. Try again.".into())
}
