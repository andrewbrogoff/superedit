//! Takes care of one language server: when to start it, when to start it again, and what it must hear.
//!
//! The crate `lsp` talks to a server that runs. Its opening note says what is left to do here.
//! All of that happens on one thread, which takes the [`News`] and deals with it before it looks again.

use super::known_files::KnownFiles;
use super::{Inbox, NEVER_POISONED, News, Tool};
use crate::environment::{self, Chosen, Environment};
use crate::tools::find_tool;
use lsp::{Client, NOTE_ABOUT_OTHER_PARTS, answer::CHANGED};
use protocol::{Event, Failure, LanguageAsk, Place, Response, Snapshot, ToUi, ToolState, UncheckedTypes};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, Scope};

/// After this many servers in a row that ended before they answered or reported anything, none is started until a folder is opened again.
const MOST_FAILURES: u32 = 3;

/// How many messages of a server may wait for a slow interface.
const WAITING_MESSAGES: usize = 16;
/// So many events wait for a look at the settings. It is far more than anybody has files open, because a full queue holds up answers too.
const WAITING_REPORTS: usize = 1_000;

/// One language server, whether it runs or not.
pub struct Server {
    tool: &'static Tool,
    inbox: Arc<Inbox>,
    send: SyncSender<ToUi>,
    chosen: Chosen,
    /// The open folder, if the user trusts it.
    folder: Option<PathBuf>,
    agent: bool,
    /// The newest text of each open document, for a server that is started later.
    documents: BTreeMap<String, Snapshot>,
    /// Listed when a server is first started in this folder. A rename that is under way keeps the list as it was.
    files: Option<Arc<KnownFiles>>,
    /// This stays here when the server has ended, because it then answers each question with the reason.
    running: Option<Running>,
    /// Questions about uses that need another server, but this one is still busy with a change to the user's text.
    postponed: Vec<(u64, Place, LanguageAsk)>,
    /// How many servers in a row ended before they answered anything.
    failures: u32,
    /// Why no server could be started, once the user was told.
    missing: Option<Failure>,
    /// Whether the user was told that a server starts, although the one before it had not stopped yet.
    is_announced: bool,
    shown_notes: ShownNotes,
    environment_warning: Option<String>,
}

/// The notes about other parts that the user has seen, each with the folder that was open.
type ShownNotes = Arc<Mutex<HashSet<(PathBuf, String)>>>;

/// A server that was started.
struct Running {
    client: Client,
    /// Whether a file that it reads changed or was closed, and is no open document. Some servers lose track of those.
    has_other_files: bool,
    /// What it was started with.
    environment: Environment,
    health: Arc<Health>,
    /// The thread of [`pass_on`].
    messages: JoinHandle<()>,
}

/// What the server's two threads share: what we have heard about it, and what it was asked.
#[derive(Default)]
struct Health {
    /// Whether it has answered a question or reported on a document. Ruff is seldom asked anything.
    has_answered: AtomicBool,
    /// Whether it ended by itself.
    has_ended: AtomicBool,
    /// The questions without an answer about more than what is on the screen, by their numbers.
    open: Mutex<HashMap<u64, Open>>,
}

/// What an answer is compared with, because files can change before it comes.
struct Open {
    /// The files as they were just before the question was asked.
    files: Arc<KnownFiles>,
    /// The documents that were open. Their text does not come from the disk.
    documents: BTreeSet<String>,
    /// Whether the answer changes the user's text. Then no other question may take it away by a restart.
    can_edit: bool,
}

impl Server {
    pub fn new(tool: &'static Tool, inbox: Arc<Inbox>, send: SyncSender<ToUi>) -> Self {
        Self {
            tool,
            inbox,
            send,
            chosen: Chosen::default(),
            folder: None,
            agent: false,
            documents: BTreeMap::new(),
            files: None,
            running: None,
            postponed: Vec::new(),
            failures: 0,
            missing: None,
            is_announced: false,
            shown_notes: ShownNotes::default(),
            environment_warning: None,
        }
    }

    /// Deals with all news until the backend ends.
    pub fn run(mut self) {
        while let Some(news) = self.inbox.take() {
            self.handle(news);
        }
        self.stop();
    }

    fn handle(&mut self, mut news: News) {
        news.questions.splice(..0, std::mem::take(&mut self.postponed));
        news.is_edit_over = false;
        // Before anything that looks whether there are questions. Otherwise a start could be left to one that is not asked any more.
        let cancelled = std::mem::take(&mut news.cancelled);
        for (id, ..) in news.questions.extract_if(.., |(id, ..)| cancelled.contains(id)) {
            self.tell(ToUi::Response { id, result: Err(Failure::Stale) });
        }
        if let Some(Running { client, .. }) = &self.running {
            cancelled.iter().for_each(|id| client.cancel(*id));
        }
        // All servers hear of every cancelled question, and that is no reason to try one again that could not start.
        if news == News::default() {
            return;
        }
        let was_opened = news.folder.is_some();
        if let Some(chosen) = news.chosen {
            self.chosen = Arc::new(Mutex::new(chosen));
        }
        if let Some((folder, trusted, agent)) = news.folder {
            self.agent = agent;
            self.stop();
            self.show_environment_warning(None);
            self.folder = trusted.then_some(folder);
            self.files = None;
            self.failures = 0;
        }
        if news.restart {
            // One that hangs needs two seconds to stop, and the user must see at once that something happens. But if the last document was
            // closed in the same moment, no other server starts.
            if self.documents.keys().any(|path| !news.closed.contains(path)) {
                self.tell(ToUi::Event(Event::Tool { name: self.tool.name.into(), state: ToolState::Starting }));
                self.is_announced = true;
            }
            self.missing = None; // So whatever keeps the next one from starting is told, also if it is the same again.
            self.stop();
            self.failures = 0;
        }
        if news.changes_were_lost {
            self.files = None;
            if self.alive().is_some() {
                self.stop();
            }
        }
        // An agent often edits an import and asks about its user before the watcher catches up.
        if self.agent
            && !news.texts.is_empty()
            && let (Some(files), Some(folder)) = (&self.files, &self.folder)
        {
            match files.look(folder, true) {
                Ok(changes) => news.changed.extend(changes),
                Err(last_error) => {
                    self.stop();
                    self.files = None;
                    self.documents.clear();
                    let state = ToolState::Stopped { last_error };
                    self.tell(ToUi::Event(Event::Tool { name: self.tool.name.into(), state }));
                    return;
                }
            }
        }
        // A server keeps the environment that it was started with. For another one it takes another server.
        if !news.changed.is_empty()
            && let Some(running) = &self.running
            && let Some(folder) = &self.folder
            && !self.inbox.wants_another_start()
            && running.environment.changed(self.tool.name, folder, &news.changed, &self.chosen)
        {
            self.stop();
        }

        let changed = match &mut self.files {
            Some(files) => Arc::make_mut(files).update(&news.changed),
            None => Vec::new(),
        };
        if let Some(Running { client, has_other_files, .. }) = &mut self.running {
            let is_open = |path: &String| self.documents.contains_key(path) || news.texts.contains_key(path);
            *has_other_files |=
                !news.closed.is_empty() || changed.iter().any(|path| self.tool.reads(path) && !is_open(path));
            news.closed.iter().for_each(|path| client.close(path));
            // An agent needs imports before the question. A window announces its own save before the disk change.
            if self.agent && !changed.is_empty() {
                client.changed_on_disk(&changed);
            }
            news.texts.values().for_each(|snapshot| client.sync(snapshot));
            news.saved.iter().for_each(|path| client.saved(path));
            if !self.agent && !changed.is_empty() {
                client.changed_on_disk(&changed);
            }
        }
        let has_new_text = !news.texts.is_empty();
        self.documents.retain(|path, _| !news.closed.contains(path));
        self.documents.extend(news.texts);

        // A server that was stopped above is started again. One that ended by itself waits until it is needed.
        // While somebody makes or deletes an environment, it is broken for a moment, and each step is news from the disk.
        // Whether it stays broken shows, and is told, once a text or a question needs it.
        let ready = || {
            self.tool.name != "ty"
                || self.folder.as_ref().is_some_and(|folder| {
                    let python = environment::choice(&self.chosen, "Python");
                    environment::python(folder, python.as_deref()).is_ok()
                })
        };
        // What the user just chose is tried at once, so that they hear at once if it cannot be used.
        let may_start =
            || was_opened || news.restart || self.running.is_none() && !self.inbox.wants_another_start() && ready();
        if news.questions.is_empty() && (has_new_text || may_start()) {
            self.start_if_needed();
        }
        let mut failed = false;
        for (id, at, ask) in news.questions {
            if !failed {
                if matches!(ask, LanguageAsk::Rename { .. }) {
                    self.prepare_rename();
                } else {
                    let knows_too_little =
                        |running: &&Running| running.has_other_files && running.client.must_restart_before_rename();
                    if ask == LanguageAsk::Uses
                        && let Some(running) = self.alive().filter(knows_too_little)
                    {
                        if running.health.open.lock().expect(NEVER_POISONED).values().any(|open| open.can_edit) {
                            self.postponed.push((id, at, ask));
                            continue;
                        }
                        self.stop();
                    }
                    self.start_if_needed();
                }
                failed = self.running.is_none();
            }
            self.ask(id, at, ask);
        }
    }

    /// The server stays available. Its own Ready messages must not take away the note about the project's tools.
    fn show_environment_warning(&mut self, warning: Option<String>) {
        if self.environment_warning != warning {
            self.environment_warning = warning.clone();
            let state = warning.map_or(ToolState::Ready, |hint| ToolState::Missing { hint });
            let name = if self.tool.name == "zls" { "Zig" } else { "Rust" };
            self.tell(ToUi::Event(Event::Tool { name: name.into(), state }));
        }
    }

    /// Makes sure that the server knows every file as it is on disk now. The watcher tells of a change only after a moment, and until
    /// then a rename would be answered from the old text. A file that changes after this is noticed by [`pass_on`].
    fn prepare_rename(&mut self) {
        if self.alive().is_some_and(|running| running.client.must_restart_before_rename()) {
            self.stop();
        }
        // Before a new server starts, because clangd and ZLS do not listen to what we would tell them later.
        let changed = match (&mut self.files, &self.folder) {
            (Some(files), Some(folder)) => {
                let paths = files.look(folder, false).expect("only agents have a limit");
                Arc::make_mut(files).update(&paths)
            }
            _ => Vec::new(),
        };
        self.start_if_needed();
        if let Some(Running { client, .. }) = &self.running {
            client.changed_on_disk(&changed);
        }
    }

    fn ask(&self, id: u64, at: Place, ask: LanguageAsk) {
        if let Some(Running { client, health, .. }) = &self.running {
            let can_edit =
                matches!(ask, LanguageAsk::Rename { .. } | LanguageAsk::Format { .. } | LanguageAsk::Fixes { .. });
            if let Some(files) = self.files.as_ref().filter(|_| can_edit || ask == LanguageAsk::Uses) {
                let documents = self.documents.keys().cloned().collect();
                let open = Open { files: Arc::clone(files), documents, can_edit };
                health.open.lock().expect(NEVER_POISONED).insert(id, open);
            }
            return client.request(id, at, ask);
        }
        // If none is missing, there is no document to ask about, or the folder was closed.
        let failure = self.missing.clone().unwrap_or(Failure::Stale);
        self.tell(ToUi::Response { id, result: Err(failure) });
    }

    /// The server, unless we have heard that it ended.
    fn alive(&self) -> Option<&Running> {
        self.running.as_ref().filter(|running| !running.health.has_ended.load(Relaxed))
    }

    /// Starts the server if there is something to do for it and it does not run, unless it has ended too often.
    fn start_if_needed(&mut self) {
        if let Some(running) = &self.running {
            if self.alive().is_some() {
                return;
            }
            if self.failures < MOST_FAILURES && !running.health.has_answered.load(Relaxed) {
                self.failures += 1;
            }
            if self.failures == MOST_FAILURES && !self.agent {
                return;
            }
            self.stop();
        }
        let Some(folder) = self.folder.clone().filter(|_| !self.documents.is_empty()) else {
            // The last document was closed, or the folder left, while the one before was being stopped.
            if std::mem::take(&mut self.is_announced) {
                self.tell(ToUi::Event(Event::Tool { name: self.tool.name.into(), state: ToolState::Ready }));
            }
            return;
        };
        let (failure, state) = match self.start(&folder) {
            Ok(running) => {
                self.is_announced = false; // It says by itself how it is doing.
                self.documents.values().for_each(|snapshot| running.client.sync(snapshot));
                self.running = Some(running);
                self.missing = None;
                return;
            }
            Err(Failure::Unsupported(reason)) => {
                let hint = format!("{reason}. {}", self.tool.how_to_install);
                (Failure::Unsupported(hint.clone()), ToolState::Missing { hint })
            }
            Err(Failure::Failed(reason)) => {
                (Failure::Failed(reason.clone()), ToolState::Stopped { last_error: reason })
            }
            // There is news about that, or the backend is about to end.
            Err(_) => return,
        };
        self.is_announced = false;
        // Questions that arrived during this start get its answer too, unless they belong to another folder or to other tools.
        let waiting = {
            let mut news = self.inbox.news.lock().expect(NEVER_POISONED);
            if news.environment_changed() { Vec::new() } else { std::mem::take(&mut news.questions) }
        };
        if self.agent || self.missing.as_ref() != Some(&failure) {
            self.tell(ToUi::Event(Event::Tool { name: self.tool.name.into(), state }));
            self.missing = Some(failure);
        }
        for (id, at, ask) in waiting {
            self.ask(id, at, ask);
        }
    }

    /// The failure is `Unsupported` if installing the server would help, and `Stale` if the folder may no longer be the open one.
    fn start(&mut self, folder: &Path) -> Result<Running, Failure> {
        let command = find_tool(self.tool.name, self.tool.args)?;
        let cancelled = || self.inbox.wants_another_start();
        if cancelled() {
            return Err(Failure::Stale);
        }
        let tell = |event| self.tell(ToUi::Event(event));
        let result = environment::for_server(self.tool.name, folder, &command, &self.chosen, &cancelled, &tell);
        if cancelled() {
            return Err(Failure::Stale);
        }
        let (mut environment, warning) = result?;
        self.show_environment_warning(warning);
        // Before the server reads them, or a file that goes away in between would never be missed.
        if self.files.is_none() {
            self.files = Some(Arc::new(KnownFiles::list(folder, self.agent).map_err(Failure::Failed)?));
        }
        // Only now, because a large folder takes a while.
        if self.inbox.wants_another_start() {
            return Err(Failure::Stale);
        }
        let (send, messages) = sync_channel(WAITING_MESSAGES);
        let options = environment.options.take();
        let client =
            Client::start(self.tool.name, &command, folder, &environment.variables, options, send, self.agent)?;
        let health = Arc::new(Health::default());
        let messages = thread::spawn({
            let (send, health, inbox) = (self.send.clone(), Arc::clone(&health), Arc::clone(&self.inbox));
            let (shown, folder) = ((!self.agent).then(|| Arc::clone(&self.shown_notes)), folder.to_owned());
            move || thread::scope(|scope| pass_on(scope, messages, &send, &health, &inbox, shown.as_ref(), &folder))
        });
        Ok(Running { client, has_other_files: false, environment, health, messages })
    }

    /// Stops the server and waits until it is gone and everything it said was passed on. So the next one cannot be overtaken by it.
    fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.health.has_ended.store(true, Relaxed);
            running.client.stop();
            let _ = running.messages.join();
            if running.health.has_answered.load(Relaxed) {
                self.failures = 0;
            }
        }
    }

    fn tell(&self, message: ToUi) {
        // This fails only while the backend ends.
        let _ = self.send.send(message);
    }
}

/// Passes on what a server says until it was stopped, and notes how it is doing.
fn pass_on<'scope>(
    scope: &'scope Scope<'scope, '_>,
    messages: Receiver<ToUi>,
    send: &'scope SyncSender<ToUi>,
    health: &'scope Health,
    inbox: &Inbox,
    shown: Option<&ShownNotes>,
    folder: &'scope Path,
) {
    // Once one event has to wait for a look at the settings, all later ones go the same way, so that they stay in order.
    let mut settling: Option<SyncSender<Event>> = None;
    for mut message in messages {
        if let ToUi::Response { result: Ok(_), .. } | ToUi::Event(Event::Diagnostics { version: Some(_), .. }) =
            &message
        {
            // Also if the answer has come too late for the interface.
            health.has_answered.store(true, Relaxed);
        }
        if let ToUi::Response { id, result } = &mut message
            && let Some(open) = health.open.lock().expect(NEVER_POISONED).remove(id)
        {
            // Nobody can say whether the server read such a file before or after it changed.
            let has_changed = |path: &String| !open.documents.contains(path) && open.files.has_changed(Path::new(path));
            match result {
                Ok(Response::Rename { files, .. }) if files.iter().any(|edits| has_changed(&edits.path)) => {
                    *result = Err(Failure::Stale);
                }
                Ok(Response::Fixes(fixes)) => {
                    fixes.retain(|fix| !fix.files.iter().any(|edits| has_changed(&edits.path)));
                }
                Ok(Response::Uses { files, left_out, .. }) => {
                    let changed = files.extract_if(.., |file| has_changed(&file.path)).map(|_| 1);
                    let known = left_out.extract_if(.., |(reason, _)| reason == CHANGED).map(|(_, count)| count);
                    let count = changed.chain(known).sum();
                    if count > 0 {
                        left_out.push((CHANGED.into(), count));
                    }
                }
                _ => {}
            }
            if open.can_edit {
                inbox.put(|news| news.is_edit_over = true);
            }
        }
        match &mut message {
            ToUi::Event(Event::Diagnostics { path, unchecked_types, .. }) => {
                if matches!(unchecked_types, Some(UncheckedTypes::NoProject(_)))
                    && let Some(project) = super::javascript_project(folder, path)
                {
                    *unchecked_types = Some(project);
                }
                if settling.is_none() && matches!(unchecked_types, Some(UncheckedTypes::Unresolved { .. })) {
                    let (sender, events) = sync_channel(WAITING_REPORTS);
                    scope.spawn(move || settle_types(events, send, health, folder));
                    settling = Some(sender);
                }
            }
            ToUi::Event(Event::Tool { state: ToolState::Stopped { .. }, .. }) => {
                health.has_ended.store(true, Relaxed);
            }
            ToUi::Response { result: Ok(Response::Rename { warning, .. }), .. } => {
                if let Some(shown) = shown {
                    *warning = warning.take().and_then(|warning| without_repeated_note(warning, shown, folder));
                }
            }
            _ => {}
        }
        // Go on even if this fails, because the server waits for us.
        let _ = match (message, &settling) {
            (ToUi::Event(event), Some(events)) => events.send(event).map_err(drop),
            (message, _) => send.send(message).map_err(drop),
        };
    }
}

/// Asks TypeScript what inherited project files say, before it passes on the events that depend on that. This can take seconds,
/// and answers to the user must not wait for it.
fn settle_types(events: Receiver<Event>, send: &SyncSender<ToUi>, health: &Health, folder: &Path) {
    let tell = |event| drop(send.send(ToUi::Event(event)));
    let mut settings = HashMap::new();
    let mut last_revision = 0;
    let mut waiting = VecDeque::new();
    while let Some(mut event) = waiting.pop_front().or_else(|| events.recv().ok()) {
        waiting.extend(events.try_iter().take(WAITING_REPORTS - waiting.len()));
        // A newer report on the same file takes the place of this one.
        if let Event::Diagnostics { path, .. } = &event
            && waiting.iter().any(|later| matches!(later, Event::Diagnostics { path: same, .. } if same == path))
        {
            continue;
        }
        if let Event::Diagnostics { unchecked_types, .. } = &mut event
            && let Some(UncheckedTypes::Unresolved { path, check, revision }) = unchecked_types
        {
            // A file that this one inherits from may have changed, and nothing says which project files that touches.
            if *revision != last_revision {
                settings.clear();
                last_revision = *revision;
            }
            let options = settings.entry(path.clone()).or_insert_with(|| {
                environment::javascript_options(folder, path, &|| health.has_ended.load(Relaxed), &tell)
            });
            if let Some((enabled, disabled)) = options {
                let is_checked = (*enabled || *check) && !*disabled;
                *unchecked_types = (!is_checked).then(|| UncheckedTypes::Configure(path.clone()));
            }
        }
        tell(event);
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
