//! The private backend of one agent. Keep its slot until even the tools of a dead backend have been stopped.

use crate::{connection, finish_cleanup};
use futures::channel::mpsc::TryRecvError;
use protocol::{
    Diagnostic, Event, Failure, Request, Response, Snapshot, Stamp, ToBackend, ToUi, ToolState, language_servers,
};
use same_file::Handle;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};
use ui::{Link, chosen_environments, is_trusted};

pub const RECHECK: Duration = Duration::from_secs(2);
const IDLE: Duration = Duration::from_secs(600);

pub struct Agent<'a> {
    folder: &'a Path,
    state: &'a Path,
    original: Option<Handle>,
    last_call: Instant,
    backend: Option<Backend>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Problems {
    file: String,
    cursor: Option<String>,
}

struct Backend {
    chosen: Vec<(String, String)>,
    next: u64,
    open: Option<(String, Stamp)>,
    version: u64,
    reports: BTreeMap<String, Result<Vec<Diagnostic>, String>>,
    warnings: BTreeMap<String, String>,
    more: Option<Pages>,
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

    fn trusted(&self) -> bool {
        is_trusted(self.state, self.folder)
            && self.original.as_ref().is_some_and(|old| Handle::from_path(self.folder).is_ok_and(|now| &now == old))
    }

    pub fn check_trust(&mut self) -> bool {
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
        if let Some(backend) = &mut self.backend {
            // Sustained file changes must still leave time to check trust and take calls.
            for _ in 0..64 {
                let Ok(message) = backend.link.receive.try_recv() else { break };
                backend.note(message);
            }
            if backend.link.outbox.is_closed() {
                self.backend = None;
            }
        }
    }

    pub fn problems(&mut self, arguments: &Problems, wanted: impl Fn() -> bool) -> Result<String, String> {
        if !wanted() {
            return Err("The call ended.".into());
        }
        let file = Path::new(&arguments.file);
        if !protocol::source_path(file) {
            return Err("Choose a regular source file using a path relative to this folder.".into());
        }
        if language_servers(&arguments.file).is_empty() {
            return Err("No language server checks this kind of file. Choose a supported source file.".into());
        }
        let folder = self.folder.to_str().unwrap();
        let path = self.folder.join(file).to_string_lossy().into_owned();
        let chosen: Vec<_> = chosen_environments(self.state, folder).unwrap_or_default().into_iter().collect();
        let mut backend = match self.backend.take() {
            Some(backend) if backend.chosen == chosen => backend,
            old => {
                drop(old);
                let slot = take_slot(self.state)?;
                let link = connection::connect_for(true)
                    .map_err(|error| format!("Cannot start the backend. Try again. {error}"))?;
                let body = Request::OpenAgentFolder { path: folder.into(), chosen: chosen.clone() };
                link.outbox.push(ToBackend::Request { id: 0, body });
                Backend {
                    link,
                    _slot: slot,
                    chosen,
                    next: 0,
                    version: 0,
                    open: None,
                    reports: BTreeMap::new(),
                    warnings: BTreeMap::new(),
                    more: None,
                }
            }
        };
        let mut checked = Instant::now();
        let mut keep = || {
            if !wanted() {
                return Err("The call ended.".into());
            }
            if checked.elapsed() >= RECHECK {
                checked = Instant::now();
                if !self.trusted() {
                    return Err(crate::mcp::NOT_TRUSTED.into());
                }
            }
            Ok(())
        };
        let result = backend.problems(folder, path, arguments, &mut keep)?;
        self.backend = Some(backend);
        Ok(result)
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

type Keep<'a> = &'a mut dyn FnMut() -> Result<(), String>;

impl Backend {
    fn problems(&mut self, folder: &str, path: String, arguments: &Problems, keep: Keep) -> Result<String, String> {
        let until = Instant::now() + Duration::from_secs(30);
        let (mut text, mut stamp) = self.read(&path, keep)?;
        let cursor = arguments.cursor.as_deref();
        if let Some(cursor) = cursor
            && let Some(pages) = &mut self.more
            && pages.path == path
            && pages.stamp == stamp
            && pages.cursor() == cursor
        {
            let page = pages.take();
            if pages.offset == pages.answer.len() {
                self.more = None;
            }
            return Ok(page);
        }
        self.more = None;
        for _ in 0..2 {
            if self.open.as_ref().is_none_or(|(old, saved)| old != &path || *saved != stamp) {
                self.close();
                self.version = self.next;
                self.open = Some((path.clone(), stamp));
                let snapshot = Snapshot { path: path.clone(), text, version: self.version };
                keep()?;
                self.link.outbox.push(ToBackend::Sync(snapshot));
            }
            let tools = language_servers(&path);
            let ready = |backend: &Self| tools.iter().all(|tool| backend.reports.contains_key(*tool));
            while !ready(self) && Instant::now() < until {
                self.receive(keep)?;
            }
            let (now, saved) = self.read(&path, keep)?;
            if saved == stamp {
                let answer = self.summary(folder, &arguments.file, stamp, cursor.is_some());
                if ready(self) {
                    self.close();
                }
                let mut pages = Pages { path, stamp, answer, offset: 0 };
                let page = pages.take();
                if pages.offset < pages.answer.len() {
                    self.more = Some(pages);
                }
                return Ok(page);
            }
            (text, stamp) = (now, saved);
        }
        Err("The file changed twice during the check. Ask again after saving.".into())
    }

    fn close(&mut self) {
        if let Some((path, _)) = self.open.take() {
            self.link.outbox.push(ToBackend::Close { path });
        }
        self.reports.clear();
    }

    fn read(&mut self, path: &str, keep: Keep) -> Result<(String, Stamp), String> {
        self.next += 1;
        let body = Request::ReadSource { path: path.into() };
        self.link.outbox.push(ToBackend::Request { id: self.next, body });
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if let Some(result) = self.receive(keep)? {
                return match result {
                    Ok(Response::File { text, stamp }) => Ok((text, stamp)),
                    Ok(Response::Start { .. }) => Err("Choose a file of at most 8 MiB.".into()),
                    Err(Failure::Unsupported(reason) | Failure::Failed(reason)) => Err(reason),
                    _ => Err("The working copy changed. Check the folder and ask again.".into()),
                };
            }
        }
        Err("Checking the saved file took too long. Check the disk and Git, then ask again.".into())
    }

    fn receive(&mut self, keep: Keep) -> Result<Option<Result<Response, Failure>>, String> {
        keep()?;
        match self.link.receive.try_recv() {
            Ok(ToUi::Response { id, result }) if id == self.next => return Ok(Some(result)),
            Ok(message) => self.note(message),
            Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
            Err(TryRecvError::Closed) => return Err("The backend stopped. Ask again.".into()),
        }
        Ok(None)
    }

    fn note(&mut self, message: ToUi) {
        let ToUi::Event(event) = message else { return };
        let here = |path: &str| self.open.as_ref().is_some_and(|(open, _)| open == path);
        match event {
            Event::Diagnostics { tool, path, version, items } if here(&path) && version == Some(self.version) => {
                self.reports.insert(tool, Ok(items));
            }
            Event::Unchecked { tool, path, version } if here(&path) && version == self.version => {
                self.reports.insert(tool, Err("no report for this version. Check the file in superedit.".into()));
            }
            Event::Tool { name, state } => {
                let reason = match &state {
                    ToolState::Missing { hint } => Some(hint.clone()),
                    ToolState::Stopped { last_error } => Some(format!("stopped. Try again. {last_error}")),
                    _ => None,
                };
                if matches!(name.as_str(), "Rust" | "Zig" | "file watcher") {
                    self.warnings.remove(&name);
                    if let Some(reason) = reason {
                        self.warnings.insert(name, reason);
                    }
                } else if let Some(reason) = reason {
                    self.reports.insert(name, Err(reason));
                } else if state == ToolState::Starting {
                    self.reports.remove(&name);
                }
            }
            _ => {}
        }
    }

    fn summary(&self, folder: &str, file: &str, stamp: Stamp, restart: bool) -> String {
        let mut answer = String::new();
        if restart {
            answer.push_str("The previous page expired or the file changed. Starting again.\n");
        }
        writeln!(answer, "Saved {file} in {folder} (FNV-1a 64 {stamp:016x}).").unwrap();
        answer.push_str("0 lines omitted. Excludes unsaved edits, builds and unversioned reports.\n");
        for (name, reason) in &self.warnings {
            if name == "file watcher"
                || language_servers(file).contains(&if name == "Rust" { "rust-analyzer" } else { "zls" })
            {
                writeln!(answer, "{name}: {reason}").unwrap();
            }
        }
        for &tool in language_servers(file) {
            match self.reports.get(tool) {
                None => writeln!(answer, "{tool} unchecked. Still loading, ask again.").unwrap(),
                Some(Err(reason)) => writeln!(answer, "{tool} unchecked. {reason}").unwrap(),
                Some(Ok(items)) if items.is_empty() => writeln!(answer, "{tool} reports no problems.").unwrap(),
                Some(Ok(items)) => {
                    writeln!(answer, "{tool} (line and UTF-16 column from 1, end excluded)").unwrap();
                    for item in items {
                        let (a, b) = (item.start, item.end);
                        writeln!(
                            answer,
                            "{}:{}-{}:{} {:?} {} {}: {}",
                            u64::from(a.line) + 1,
                            u64::from(a.utf16) + 1,
                            u64::from(b.line) + 1,
                            u64::from(b.utf16) + 1,
                            item.severity,
                            item.source,
                            item.code.as_deref().unwrap_or("(no rule)"),
                            item.message
                        )
                        .unwrap();
                    }
                }
            }
        }
        answer.pop();
        answer
    }
}

struct Pages {
    path: String,
    stamp: Stamp,
    answer: String,
    offset: usize,
}

impl Pages {
    fn cursor(&self) -> String {
        format!("{:016x}-{}", self.stamp, self.offset)
    }

    fn take(&mut self) -> String {
        // Even if JSON uses six bytes for each character, there is room for the envelope, id and cursor.
        let end = self.answer.floor_char_boundary(self.offset + (32 << 10));
        let mut part = self.answer[self.offset..end].to_owned();
        self.offset = end;
        if end < self.answer.len() {
            write!(part, "\nMore. Repeat with cursor {}", self.cursor()).unwrap();
        }
        part
    }
}
