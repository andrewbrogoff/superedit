//! Answers MCP calls about saved code through an agent's own backend, separate from unsaved tabs in the window.
//! Each call checks trust and the working copy. A slow server can keep loading between calls, until the agent goes idle.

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

/// Notice revoked trust promptly without reading the settings on every server message.
pub const RECHECK: Duration = Duration::from_secs(2);
/// Leave time for a cold project to load and still reply before a host with a one-minute timeout gives up.
const PATIENCE: Duration = Duration::from_secs(30);
/// Keep servers warm across a short break, but return the slot if the host forgets to disconnect.
const IDLE: Duration = Duration::from_secs(600);

/// One connection to the host, bound to the folder it opened even if something replaces it.
pub struct Agent<'a> {
    folder: &'a Path,
    state: &'a Path,
    original: Option<Handle>,
    last_call: Instant,
    /// What the last look at the answers of the user has found.
    was_trusted: bool,
    backend: Option<Backend>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Problems {
    file: String,
    cursor: Option<String>,
}

/// The agent keeps one slot for all its language servers, across calls.
struct Backend {
    chosen: Vec<(String, String)>,
    next: u64,
    /// Keep just the path and stamp of the document that a slow server is still checking.
    open: Option<(String, Stamp)>,
    /// The number of the read that supplied this text. A late report cannot match a later check.
    version: u64,
    /// What each server has reported for this version, including incomplete checks.
    reports: BTreeMap<String, Report>,
    /// Trouble with the watcher or an environment can affect several calls.
    warnings: BTreeMap<String, String>,
    /// Only the last report can be continued. Another check may have different results for the same text.
    more: Option<Pages>,
    link: Link,
    _slot: File,
}

#[derive(Default)]
struct Report {
    items: Vec<Diagnostic>,
    incomplete: Option<String>,
    unchecked_types: Option<protocol::UncheckedTypes>,
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.link.receive.close();
        finish_cleanup();
    }
}

impl<'a> Agent<'a> {
    pub fn new(folder: &'a Path, state: &'a Path) -> Self {
        Self {
            folder,
            state,
            original: Handle::from_path(folder).ok(),
            last_call: Instant::now(),
            was_trusted: false,
            backend: None,
        }
    }

    /// Answers that cannot be read at the moment say nothing, so then it stays as it was.
    fn trusted(&self) -> bool {
        is_trusted(self.state, self.folder).unwrap_or(self.was_trusted)
            && self.original.as_ref().is_some_and(|old| Handle::from_path(self.folder).is_ok_and(|now| &now == old))
    }

    pub fn check_trust(&mut self) -> bool {
        self.last_call = Instant::now();
        self.was_trusted = self.trusted();
        if !self.was_trusted {
            self.backend = None;
        }
        self.was_trusted
    }

    pub fn idle(&mut self) {
        let limit = if cfg!(debug_assertions) && std::env::var_os("SUPEREDIT_TEST_SHORT_IDLE").is_some() {
            Duration::from_secs(1)
        } else {
            IDLE
        };
        if self.backend.is_some() && (self.last_call.elapsed() >= limit || !self.trusted()) {
            self.backend = None;
            self.was_trusted = false;
        }
        if let Some(backend) = &mut self.backend {
            // Drain up to four full queues of 16, then check for calls even if file changes keep coming.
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
        let result = backend.problems(folder, path, arguments, &mut keep);
        // A refused file must not cost the next call all the time it took to load the project.
        if backend.version != 0 && wanted() && !backend.link.outbox.is_closed() {
            if result.is_err() {
                backend.close();
            }
            self.backend = Some(backend);
        }
        result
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
        let until = Instant::now() + PATIENCE;
        let (mut text, mut stamp) = self.read(&path, keep)?;
        let cursor = arguments.cursor.as_deref();
        if let Some(pages) = self.more.take()
            && pages.path == path
            && pages.stamp == stamp
            && cursor == Some(pages.cursor().as_str())
        {
            return Ok(self.page(pages));
        }
        for _ in 0..2 {
            if self.open.as_ref().is_none_or(|(old, saved)| old != &path || *saved != stamp) {
                self.close();
                self.open = Some((path.clone(), stamp));
            }
            // Even a retry of the same saved text must check whether an import changed.
            self.reports.clear();
            self.version = self.next;
            let snapshot = Snapshot { path: path.clone(), text, version: self.version };
            keep()?;
            self.link.outbox.push(ToBackend::Sync(snapshot));
            self.wait_for_reports(&path, until, keep)?;
            let (now, saved) = self.read(&path, keep)?;
            if saved == stamp {
                let answer = self.summary(folder, &arguments.file, cursor.is_some());
                if self.ready(&path) {
                    self.close();
                }
                if answer.len() <= PAGE_BYTES {
                    return Ok(answer);
                }
                let report = Stamp::of(answer.as_bytes());
                return Ok(self.page(Pages { path, stamp, report, answer, offset: 0 }));
            }
            (text, stamp) = (now, saved);
        }
        Err("The file changed twice during the check. Ask again after saving.".into())
    }

    fn ready(&self, path: &str) -> bool {
        language_servers(path).iter().all(|tool| self.reports.contains_key(*tool))
    }

    fn wait_for_reports(&mut self, path: &str, until: Instant, keep: Keep) -> Result<(), String> {
        while !self.ready(path) && Instant::now() < until {
            self.receive(keep)?;
        }
        Ok(())
    }

    fn page(&mut self, mut pages: Pages) -> String {
        let end = pages.answer.floor_char_boundary(pages.offset + PAGE_BYTES);
        let mut part = pages.answer[pages.offset..end].to_owned();
        if end < pages.answer.len() {
            pages.offset = end;
            write!(part, "\nMore. Repeat with cursor {}", pages.cursor()).unwrap();
            self.more = Some(pages);
        }
        part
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
        let until = Instant::now() + PATIENCE;
        while Instant::now() < until {
            if let Some(result) = self.receive(keep)? {
                return match result {
                    Ok(Response::File { text, stamp, .. }) => Ok((text, stamp)),
                    Ok(Response::Start { .. }) => Err("Choose a file of at most 8 MiB.".into()),
                    Err(Failure::Unsupported(reason) | Failure::Failed(reason)) => Err(reason),
                    _ => {
                        self.link.outbox.close();
                        Err("The working copy changed. Check the folder and ask again.".into())
                    }
                };
            }
        }
        self.link.outbox.close();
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
            Event::Diagnostics { tool, path, version, items, unchecked_types }
                if here(&path) && version == Some(self.version) =>
            {
                self.reports.insert(tool, Report { items, incomplete: None, unchecked_types });
            }
            // A late push after an interrupted pull has no version. Only a recheck withdraws that partial report.
            Event::Rechecking { tool, path, version } if here(&path) && version == self.version => {
                self.reports.remove(&tool);
                self.more = None;
            }
            Event::Unchecked { tool, path, version, items } if here(&path) && version == self.version => {
                let reason = if tool == "zls" {
                    "ZLS did not identify the text it checked. Check the saved file with Zig."
                } else {
                    "The server did not finish the check. Ask again."
                };
                self.reports.insert(tool, Report { items, incomplete: Some(reason.into()), unchecked_types: None });
            }
            Event::Tool { name, state } => {
                let reason = match &state {
                    ToolState::Missing { hint } => Some(hint.clone()),
                    ToolState::Stopped { last_error } => Some(format!("The server stopped. {last_error}")),
                    _ => None,
                };
                // These concern the environment or the whole folder. They do not answer for a server.
                if matches!(name.as_str(), "Rust" | "Zig" | "file watcher") {
                    self.warnings.remove(&name);
                    if let Some(reason) = reason {
                        self.warnings.insert(name, reason);
                    }
                } else if let Some(reason) = reason {
                    self.reports.entry(name).or_default().incomplete = Some(reason);
                } else if state == ToolState::Starting {
                    self.reports.remove(&name);
                }
            }
            _ => {}
        }
    }

    fn summary(&self, folder: &str, file: &str, restart: bool) -> String {
        let mut answer = String::new();
        if restart {
            answer.push_str("The previous page expired or the file changed. Starting again.\n");
        }
        writeln!(answer, "Saved {file} in {folder}.").unwrap();
        answer.push_str("Excludes unsaved edits and unversioned reports.\n");
        for (name, reason) in &self.warnings {
            if name == "file watcher"
                || language_servers(file).contains(&if name == "Rust" { "rust-analyzer" } else { "zls" })
            {
                writeln!(answer, "{name}: {reason}").unwrap();
            }
        }
        for &tool in language_servers(file) {
            let Some(Report { items, incomplete, unchecked_types }) = self.reports.get(tool) else {
                writeln!(answer, "{tool} unchecked. Still loading, ask again.").unwrap();
                continue;
            };
            if let Some(reason) = incomplete {
                let state = if items.is_empty() { "unchecked" } else { "incomplete" };
                writeln!(answer, "{tool} {state}. {reason}").unwrap();
            } else if let Some(reason) = unchecked_types {
                let note = match reason {
                    protocol::UncheckedTypes::Unknown | protocol::UncheckedTypes::Unresolved { .. } => {
                        "Could not tell whether TypeScript checked JavaScript types."
                    }
                    _ => "JavaScript types were not checked.",
                };
                writeln!(answer, "{tool}: {note}").unwrap();
            } else if items.is_empty() {
                match tool {
                    "rust-analyzer" => write!(answer, "{tool} returned an empty list. ").unwrap(),
                    "clangd" => writeln!(
                        answer,
                        "{tool} reports no problems so far, but more may follow. Ask again to confirm."
                    )
                    .unwrap(),
                    _ => writeln!(answer, "{tool} reports no problems.").unwrap(),
                }
            }
            if !items.is_empty() {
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
        if language_servers(file) == ["rust-analyzer"] {
            answer.push_str("This excludes compiler errors without a version, so run `cargo check`.");
        } else {
            answer.pop();
        }
        answer
    }
}

// Even if JSON uses six bytes per character, there is room for the envelope, id and cursor.
const PAGE_BYTES: usize = 32 << 10;

struct Pages {
    report: Stamp,
    path: String,
    stamp: Stamp,
    answer: String,
    offset: usize,
}

impl Pages {
    fn cursor(&self) -> String {
        format!("{:016x}-{}", self.report, self.offset)
    }
}
