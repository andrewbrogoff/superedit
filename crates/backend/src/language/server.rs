//! Takes care of the server for one language: when to start it, when to start it again, and what it must hear.
//!
//! The crate `lsp` talks to a server that runs. Its opening note says what is left to do here.
//! All of that happens on one thread, which takes the [`News`] and deals with it before it looks again.

use super::known_files::KnownFiles;
use super::{Inbox, NEVER_POISONED, News, Tool};
use crate::tools::find_tool;
use lsp::{Client, NOTE_ABOUT_OTHER_PARTS};
use protocol::{Event, Failure, LanguageAsk, Place, Response, Snapshot, ToUi, ToolState};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

/// After this many servers in a row that ended before they answered a question, none is started until a folder is opened again.
const MOST_FAILURES: u32 = 3;

/// How many messages of a server may wait for a slow interface.
const WAITING_MESSAGES: usize = 16;

/// The server for one language, whether it runs or not.
pub struct Server {
    tool: &'static Tool,
    inbox: Arc<Inbox>,
    send: SyncSender<ToUi>,
    /// The open folder, if the user trusts it.
    folder: Option<PathBuf>,
    /// The newest text of each open document, for a server that is started later.
    documents: BTreeMap<String, Snapshot>,
    /// Listed when a server is first started in this folder.
    files: Option<KnownFiles>,
    /// This stays here when the server has ended, because it then answers each question with the reason.
    running: Option<Running>,
    /// How many servers in a row ended before they answered anything.
    failures: u32,
    /// Why no server could be started, once the user was told.
    missing: Option<String>,
    shown_notes: ShownNotes,
}

/// The notes about other parts that the user has seen, each with the folder that was open.
type ShownNotes = Arc<Mutex<HashSet<(PathBuf, String)>>>;

/// A server that was started.
struct Running {
    client: Client,
    health: Arc<Health>,
    /// The thread of [`pass_on`].
    messages: JoinHandle<()>,
}

/// What we have heard about a running server.
#[derive(Default)]
struct Health {
    /// Whether it has answered a question.
    has_answered: AtomicBool,
    /// Whether it ended by itself.
    has_ended: AtomicBool,
}

impl Server {
    pub fn new(tool: &'static Tool, inbox: Arc<Inbox>, send: SyncSender<ToUi>) -> Self {
        Self {
            tool,
            inbox,
            send,
            folder: None,
            documents: BTreeMap::new(),
            files: None,
            running: None,
            failures: 0,
            missing: None,
            shown_notes: ShownNotes::default(),
        }
    }

    /// Deals with all news until the backend ends.
    pub fn run(mut self) {
        while let Some(news) = self.inbox.take() {
            self.handle(news);
        }
        self.stop();
    }

    fn handle(&mut self, news: News) {
        if let Some((folder, trusted)) = news.folder {
            self.stop();
            self.folder = trusted.then_some(folder);
            self.files = None;
            self.failures = 0;
        }
        if news.changes_were_lost {
            self.files = None;
            if self.alive().is_some() {
                self.stop();
            }
        }

        let changed = self.files.as_mut().map(|files| files.update(&news.changed)).unwrap_or_default();
        if let Some(Running { client, .. }) = &self.running {
            news.closed.iter().for_each(|path| client.close(path));
            news.texts.values().for_each(|snapshot| client.sync(snapshot));
            news.saved.iter().for_each(|path| client.saved(path));
            if !changed.is_empty() {
                client.changed_on_disk(&changed);
            }
        }
        let has_new_text = !news.texts.is_empty();
        self.documents.retain(|path, _| !news.closed.contains(path));
        self.documents.extend(news.texts);

        // A server that was stopped above is started again. One that ended by itself waits until it is needed.
        let is_needed = self.running.is_none() || has_new_text || !news.questions.is_empty();
        let mut is_new = is_needed && self.start_if_needed();
        for (id, at, ask) in news.questions {
            // One that was started just now has not lost track of anything.
            let loses_track = self.alive().is_some_and(|running| running.client.must_restart_before_rename());
            if matches!(ask, LanguageAsk::Rename { .. }) && loses_track && !is_new {
                self.stop();
                is_new = self.start_if_needed();
            }
            self.ask(id, at, ask);
        }
    }

    fn ask(&self, id: u64, at: Place, ask: LanguageAsk) {
        if let Some(running) = &self.running {
            return running.client.request(id, at, ask);
        }
        // If none is missing, there is no document to ask about, or the folder was closed.
        let failure = self.missing.clone().map_or(Failure::Stale, Failure::Unsupported);
        self.tell(ToUi::Response { id, result: Err(failure) });
    }

    /// The server, unless we have heard that it ended.
    fn alive(&self) -> Option<&Running> {
        self.running.as_ref().filter(|running| !running.health.has_ended.load(Relaxed))
    }

    /// Starts the server if there is something to do for it and it does not run, unless it has ended too often.
    /// Returns whether it was started.
    fn start_if_needed(&mut self) -> bool {
        if let Some(running) = &self.running {
            if self.alive().is_some() {
                return false;
            }
            if self.failures < MOST_FAILURES {
                self.failures = if running.health.has_answered.load(Relaxed) { 0 } else { self.failures + 1 };
            }
            if self.failures == MOST_FAILURES {
                return false;
            }
            self.stop();
        }
        let Some(folder) = self.folder.clone().filter(|_| !self.documents.is_empty()) else { return false };
        match self.start(&folder) {
            Ok(running) => {
                self.documents.values().for_each(|snapshot| running.client.sync(snapshot));
                self.running = Some(running);
                self.missing = None;
                true
            }
            Err(reason) => {
                let hint = format!("{reason}. {}", self.tool.how_to_install);
                // This happens again with each new text, and works as soon as the user has installed it.
                if self.missing.as_ref() != Some(&hint) {
                    let state = ToolState::Missing { hint: hint.clone() };
                    self.tell(ToUi::Event(Event::Tool { name: self.tool.name.into(), state }));
                    self.missing = Some(hint);
                }
                false
            }
        }
    }

    fn start(&mut self, folder: &Path) -> Result<Running, String> {
        let command = find_tool(self.tool.name, self.tool.args)?;
        // Before the server reads them, or a file that goes away in between would never be missed.
        self.files.get_or_insert_with(|| KnownFiles::list(folder));
        let (send, messages) = sync_channel(WAITING_MESSAGES);
        let client = Client::start(&command, folder, send).map_err(|failure| match failure {
            Failure::Failed(reason) | Failure::Unsupported(reason) => reason,
            other => format!("{other:?}"),
        })?;
        let health = Arc::new(Health::default());
        let messages = thread::spawn({
            let (send, health) = (self.send.clone(), Arc::clone(&health));
            let (shown, folder) = (Arc::clone(&self.shown_notes), folder.to_owned());
            move || pass_on(messages, &send, &health, &shown, &folder)
        });
        Ok(Running { client, health, messages })
    }

    /// Stops the server and waits until it is gone and everything it said was passed on. So the next one cannot be overtaken by it.
    fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.client.stop();
            let _ = running.messages.join();
        }
    }

    fn tell(&self, message: ToUi) {
        // This fails only while the backend ends.
        let _ = self.send.send(message);
    }
}

/// Passes on what a server says until it was stopped, and notes how it is doing.
fn pass_on(messages: Receiver<ToUi>, send: &SyncSender<ToUi>, health: &Health, shown: &ShownNotes, folder: &Path) {
    for mut message in messages {
        match &mut message {
            ToUi::Event(Event::Tool { state: ToolState::Stopped { .. }, .. }) => {
                health.has_ended.store(true, Relaxed);
            }
            ToUi::Response { result: Ok(answer), .. } => {
                health.has_answered.store(true, Relaxed);
                if let Response::Rename { warning, .. } = answer {
                    *warning = warning.take().and_then(|warning| without_repeated_note(warning, shown, folder));
                }
            }
            _ => {}
        }
        // Go on even if this fails, because the server waits for us.
        let _ = send.send(message);
    }
}

/// Leaves out the note about other parts of the folder if the user has seen it. All other reasons for a warning count each time.
fn without_repeated_note(mut warning: String, shown: &ShownNotes, folder: &Path) -> Option<String> {
    if let Some(start) = warning.rfind(NOTE_ABOUT_OTHER_PARTS) {
        let note = (folder.to_owned(), warning[start..].to_owned());
        if !shown.lock().expect(NEVER_POISONED).insert(note) {
            warning.truncate(start);
        }
    }
    let warning = warning.trim_end();
    (!warning.is_empty()).then(|| warning.to_owned())
}
