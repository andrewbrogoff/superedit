//! One language server's life, from start to stop. A single thread runs it and owns everything it knows.
//!
//! The thread takes one [`Input`] at a time: a call from the backend, or something the server did. So nothing here is
//! shared or needs a lock.
//!
//! Each question from the interface is always in exactly one place: in `waiting` until it can be asked, then in `calls`
//! until the server answers. Whatever takes it out of there answers it. That is why each gets exactly one answer.

use crate::address::{self, HERE};
use crate::answer::{self, Refusal, Source, unreadable};
use crate::change;
use crate::fixes;
use crate::message::{DiagnosticReport, Message, PublishedDiagnostics, ServerError, position};
use crate::process::Process;
use crate::server::{Loading, Server};
use protocol::{Base, Diagnostic, Dialect, Event, Failure, FileEdits, LanguageAsk, Place};
use protocol::{RealPlace, Response, Snapshot, Stamp, ToUi, ToolState, UncheckedTypes};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// How long a server may take to stop by itself.
const PATIENCE_AT_END: Duration = Duration::from_secs(2);

/// How long a question may wait for the project to load, and then how long any answer may take. So a rename can take twice this.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long the uses of a name wait for the project, and fixes for the problems of the newest text. After that, a list that may lack some
/// is better than none.
const PATIENCE_FOR_A_LIST: Duration = Duration::from_secs(10);

/// How long to wait before a definition is asked for again that was not found while the project loads. rust-analyzer can find many long
/// before it says that it has finished.
const PAUSE: Duration = Duration::from_secs(1);

/// The protocol's code for "I do not know this request".
const METHOD_NOT_FOUND: i64 = -32601;

/// rust-analyzer's own request for the text of a file as it knows it.
const VIEW_FILE: &str = "rust-analyzer/viewFileText";

/// Something for the session to deal with.
pub(crate) enum Input {
    // From the backend.
    Sync(Snapshot),
    Saved(String),
    ChangedOnDisk(Vec<String>),
    Close(String),
    Request {
        id: u64,
        at: Place,
        ask: LanguageAsk,
    },
    Cancel(u64),
    Stop,
    // From the server.
    Message(Message),
    /// The server took the last message we wrote.
    Written,
    /// Nothing more will come from the server. The text says why.
    Ended(String),
}

/// Everything the session knows. Files are named by their address, in our own spelling.
pub(crate) struct Session {
    server: Server,
    agent: bool,
    /// The open folder, with links resolved.
    root: PathBuf,
    send: SyncSender<ToUi>,
    inputs: Receiver<Input>,
    /// The running server, or why there is none.
    process: Result<Process, String>,
    /// Whether the server has answered our first message. Until then it must be sent nothing else.
    initialized: bool,
    /// Whether the server wants to be asked for problems.
    reports_when_asked: bool,
    /// Whether a change in one file can cause problems in another. For Ruff it cannot.
    files_depend: bool,
    /// The native TypeScript diagnostic provider also answers custom/projectInfo.
    typescript: bool,
    settings_revision: u64,
    loading: Loading,

    documents: HashMap<String, Document>,
    problems: HashMap<String, Problems>,
    /// Counts every change to any file.
    clock: u64,
    /// When each file last changed, by that clock. See [`both_names`].
    changed: HashMap<PathBuf, u64>,
    /// When the text of any open document last changed, by that clock.
    edited: u64,
    /// How many texts the backend has sent.
    texts: i64,
    /// Changes that the server has not been told, because it is still starting. It may have read those files already.
    changes_on_disk: Vec<Value>,

    /// Questions that the server cannot be asked yet.
    waiting: Vec<Question>,
    /// What we asked the server, by the number we gave it.
    calls: HashMap<u64, Call>,
    last_call: u64,
    /// Calls we gave up on. Their answers may still come.
    abandoned: HashSet<u64>,
}

/// An open document, as the backend last sent it.
struct Document {
    path: String,
    version: u64,
    /// What the server knows this text by. `version` starts anew when a tab is opened again, but no number is ever used twice.
    number: i64,
    text: String,
    /// The newest version of which the server has reported the problems, or that there are none.
    reported: Option<u64>,
    /// The last report as the server wrote it, because it wants to read some of it again when it is asked for fixes.
    report: Value,
    /// Which texts the server was sent, by their numbers, back to the one in `last_report`. Only for a server that is not asked.
    sent: BTreeMap<i64, Stamp>,
    /// What such a server said last, and about which text. See [`Session::show_last_report`].
    last_report: Option<(Stamp, Vec<Diagnostic>)>,
    /// Whether the server has reported on any version.
    checked: bool,
    /// Whether we have asked for its problems and wait for the answer.
    asked: bool,
    /// Whether something changed since we asked, so that we must ask again.
    ask_again: bool,
}

/// The problems of one file. Some servers send them, some must be asked, and rust-analyzer does both.
#[derive(Default)]
struct Problems {
    sent: Vec<Diagnostic>,
    /// The saved text at the time when `sent` came, if that is what those are about.
    saved_text: Option<String>,
    /// Whether rustc has seen `saved_text`, and the server knew the newest text when it sent them. Otherwise rustc saw an older one.
    is_in_time: bool,
    asked: Vec<Diagnostic>,
    unchecked_types: Option<UncheckedTypes>,
    /// What the interface was told last, and which version of the document the server had reported on then.
    told: (Vec<Diagnostic>, Option<u64>, Option<UncheckedTypes>),
}

/// A question from the interface.
struct Question {
    id: u64,
    at: Place,
    address: String,
    ask: LanguageAsk,
    /// When it was asked.
    since: Instant,
    /// The same, by the count of changes.
    clock: u64,
    /// When it is asked even if the project is not loaded yet: uses for the first time, and whatever was not found once more.
    ask_again_at: Option<Instant>,
    /// Whether it was asked before the server had loaded the project.
    is_early: bool,
    /// How often the server had loaded the project when this was asked. See [`Loading::times`].
    loaded_times: u64,
    /// Whether the server must first be asked something else. See [`Session::prepare`].
    needs_preparation: bool,
    /// See [`Server::project`].
    project: Option<PathBuf>,
}

/// Something we asked the server.
struct Call {
    purpose: Purpose,
    /// When we give up, unless nobody waits for the answer.
    deadline: Option<Instant>,
}

enum Purpose {
    Initialize,
    Shutdown,
    /// The answer that this question needs first. See [`Session::prepare`].
    Prepare(Question),
    Answer(Question),
    /// The problems of the document with this address.
    Problems(String),
    /// Keep the report until we know whether it includes JavaScript type errors.
    Project(String, Value),
}

impl Session {
    pub fn new(
        server: Server,
        root: PathBuf,
        process: Process,
        send: SyncSender<ToUi>,
        inputs: Receiver<Input>,
        agent: bool,
    ) -> Self {
        Self {
            server,
            agent,
            root,
            send,
            inputs,
            process: Ok(process),
            initialized: false,
            typescript: false,
            settings_revision: 0,
            reports_when_asked: false,
            files_depend: true,
            loading: Loading::default(),
            documents: HashMap::new(),
            problems: HashMap::new(),
            clock: 0,
            changed: HashMap::new(),
            edited: 0,
            texts: 0,
            changes_on_disk: vec![],
            waiting: vec![],
            calls: HashMap::new(),
            last_call: 0,
            abandoned: HashSet::new(),
        }
    }

    /// Runs until [`Input::Stop`]. If the server fails, every later question is answered with the reason.
    pub fn run(mut self, folder_address: &str, options: Option<Value>) {
        self.show_state(ToolState::Starting);
        let mut message = hello(self.server, folder_address);
        if let Some(options) = options.or(self.server.options()) {
            message["initializationOptions"] = options;
        }
        self.call("initialize", message, Purpose::Initialize);
        loop {
            let outcome = match self.next_input() {
                Some(Input::Stop) => return self.stop(),
                Some(input) => self.handle(input),
                None => self.give_up_late_calls(),
            };
            match outcome {
                Ok(()) => self.ask_waiting(),
                Err(reason) => self.give_up_server(reason),
            }
        }
    }

    /// Waits for the next input. Returns `None` once a deadline has passed.
    fn next_input(&self) -> Option<Input> {
        let calls = self.calls.values().filter_map(|call| call.deadline);
        let questions = self.waiting.iter().map(Question::deadline);
        // Before the server has started nothing can be asked, and a time that has passed would keep us from hearing that it has.
        let pauses = self.waiting.iter().filter(|_| self.initialized).filter_map(|question| question.ask_again_at);
        let received = match calls.chain(questions).chain(pauses).min() {
            Some(deadline) => self.inputs.recv_timeout(deadline.checked_duration_since(Instant::now())?),
            None => self.inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Input::Stop),
        }
    }

    /// Deals with one input. An error means that the server cannot be used any more, and says why.
    fn handle(&mut self, input: Input) -> Result<(), String> {
        let Ok(process) = &mut self.process else {
            // Whatever a dead server still had to say no longer matters.
            if let Input::Request { id, .. } = input {
                self.refuse(id);
            }
            return Ok(());
        };
        match input {
            Input::Sync(snapshot) => self.sync(snapshot),
            Input::Saved(path) => self.saved(&path),
            Input::ChangedOnDisk(paths) => self.changed_on_disk(&paths),
            Input::Close(path) => self.close(&path),
            Input::Request { id, at, ask } => self.request(id, at, ask),
            Input::Cancel(id) => self.cancel(id),
            Input::Written => process.written(),
            Input::Message(message) => self.receive(message)?,
            Input::Ended(reason) => return Err(reason),
            Input::Stop => {}
        }
        match &self.process {
            Ok(process) if process.is_stuck() => Err("it stopped reading what we send".into()),
            _ => Ok(()),
        }
    }
}

/// Calls from the backend.
impl Session {
    fn sync(&mut self, snapshot: Snapshot) {
        // An agent retries while a server loads. Reuse the pending check only if no files changed since.
        if self.agent
            && let Some(address) = address::from_path(&snapshot.path, HERE)
            && let Some(document) = self.documents.get_mut(&address)
        {
            if self.edited == self.clock && document.text == snapshot.text {
                document.version = snapshot.version;
                if document.reported.is_some() {
                    document.reported = Some(snapshot.version);
                    self.change_problems(&address, |_| {});
                } else if document.checked {
                    // A push without a version may have arrived between calls. The server need not send it again.
                    self.unchecked(&address);
                } else if self.reports_when_asked && !document.asked {
                    self.ask_for_problems(address);
                }
                return;
            }
            self.close(&snapshot.path);
        }
        let Some(address) = self.note_change(&snapshot.path) else { return };
        self.edited = self.clock; // Also for a new document: its first text can have changes that were not saved.
        self.texts += 1;
        let number = self.texts;
        let Snapshot { path, version, text } = snapshot;
        if let Some(document) = self.documents.get_mut(&address) {
            (document.version, document.number, document.text) = (version, number, text);
            let params = json!({
                "textDocument": { "uri": address, "version": number },
                "contentChanges": [{ "text": document.text }],
            });
            self.notify("textDocument/didChange", params);
        } else {
            self.open(&address, number, &text);
            let document = Document {
                path,
                version,
                number,
                text,
                reported: None,
                report: Value::Null,
                sent: BTreeMap::new(),
                last_report: None,
                checked: false,
                asked: false,
                ask_again: false,
            };
            self.documents.insert(address.clone(), document);
        }
        if !self.reports_when_asked
            && let Some(document) = self.documents.get_mut(&address)
        {
            document.sent.insert(number, Stamp::of(document.text.as_bytes()));
            self.show_last_report(&address);
        }
        if self.files_depend {
            self.ask_for_all_problems();
        } else {
            self.ask_for_problems(address);
        }
    }

    fn open(&mut self, address: &str, number: i64, text: &str) {
        let params = json!({
            "textDocument": {
                "uri": address,
                "languageId": self.server.language(address),
                "version": number,
                "text": text,
            },
        });
        self.notify("textDocument/didOpen", params);
    }

    fn saved(&mut self, path: &str) {
        let Some(address) = address::from_path(path, HERE) else { return };
        if self.documents.contains_key(&address) {
            self.notify("textDocument/didSave", json!({ "textDocument": { "uri": address } }));
        }
    }

    fn changed_on_disk(&mut self, paths: &[String]) {
        const CREATED: u8 = 1;
        const DELETED: u8 = 3;
        // A new package.json can change where we offer to add a configuration, without changing the diagnostics.
        // Settings can also come from a base.jsonc that they extend.
        if self.typescript && paths.iter().any(|path| path.contains(".json")) {
            self.settings_revision += 1;
        }
        for path in paths {
            if let Some(address) = self.note_change(path) {
                // Some servers ignore "changed" for files they have not seen, so every file that exists counts as created.
                let kind = if Path::new(path).exists() { CREATED } else { DELETED };
                // Some servers never say that a file without a document has no problems any more.
                if kind == DELETED && !self.documents.contains_key(&address) {
                    self.forget_problems(&address);
                }
                self.changes_on_disk.push(json!({ "uri": address, "type": kind }));
            }
        }
        // An import can change after this server answered, while the agent still waits for another server.
        if self.agent {
            self.forget_reports();
        }
        self.tell_changes_on_disk();
        self.ask_for_all_problems();
    }

    /// Does nothing until the server has started.
    fn tell_changes_on_disk(&mut self) {
        if self.initialized && !self.changes_on_disk.is_empty() {
            let changes = std::mem::take(&mut self.changes_on_disk);
            self.notify("workspace/didChangeWatchedFiles", json!({ "changes": changes }));
        }
    }

    fn close(&mut self, path: &str) {
        let Some(address) = self.note_change(path) else { return };
        // Taken out first, because now the problems are where they are in the saved text.
        if self.documents.remove(&address).is_some() {
            // A late answer is about this document, and not about one that is opened there later.
            self.calls.retain(|number, call| {
                let is_over =
                    matches!(&call.purpose, Purpose::Problems(about) | Purpose::Project(about, _) if *about == address);
                if is_over {
                    self.abandoned.insert(*number);
                }
                !is_over
            });
            if self.agent {
                // A later check of this path gets its own pushes, even when the file has not changed.
                self.problems.remove(&address);
            } else if Path::new(path).exists() {
                self.change_problems(&address, |problems| problems.asked.clear());
            } else {
                self.forget_problems(&address);
            }
            self.edited = self.clock; // From here on, the server knows only the text on disk.
            self.notify("textDocument/didClose", json!({ "textDocument": { "uri": address } }));
            self.ask_for_all_problems();
        }
    }

    /// Remembers that a file changed now, and returns its address. A path that has none cannot be one of ours.
    fn note_change(&mut self, path: &str) -> Option<String> {
        let address = address::from_path(path, HERE)?;
        self.clock += 1;
        self.changed.extend(both_names(path).map(|name| (name, self.clock)));
        Some(address)
    }

    fn request(&mut self, id: u64, at: Place, ask: LanguageAsk) {
        let address = address::from_path(&at.path, HERE).unwrap_or_default();
        if self.documents.get(&address).is_none_or(|document| document.version != at.version) {
            return self.answer(id, Err(Failure::Stale));
        }
        let mut question = Question {
            id,
            at,
            address,
            ask,
            since: Instant::now(),
            clock: self.clock,
            ask_again_at: None,
            is_early: false,
            loaded_times: 0,
            needs_preparation: false,
            project: None,
        };
        if matches!(question.ask, LanguageAsk::Uses | LanguageAsk::Fixes { .. }) {
            question.ask_again_at = Some(question.since + PATIENCE_FOR_A_LIST);
        }
        if question.is_about_project() {
            question.project = self.server.project(Path::new(&question.at.path), &self.root);
            question.needs_preparation = match self.server {
                Server::TypeScript | Server::RustAnalyzer => true,
                Server::Zls => question.project.is_some(),
                _ => false,
            };
        }
        self.waiting.push(question);
    }

    /// Gives up a question that is still open. Some servers go on and answer it all the same, which is then ignored.
    fn cancel(&mut self, id: u64) {
        let is_meant = |call: &Call| matches!(&call.purpose, Purpose::Prepare(question) | Purpose::Answer(question) if question.id == id);
        let number = self.calls.iter().find(|(_, call)| is_meant(call)).map(|(number, _)| *number);
        if let Some(number) = number {
            self.calls.remove(&number);
            self.abandoned.insert(number);
            self.notify("$/cancelRequest", json!({ "id": number }));
        }
        if number.is_some() || self.waiting.extract_if(.., |question| question.id == id).next().is_some() {
            self.answer(id, Err(Failure::Stale));
        }
    }

    /// Ends the server in an orderly way: "shutdown", then "exit", then by force.
    fn stop(mut self) {
        let deadline = Instant::now() + PATIENCE_AT_END;
        for question in self.take_questions() {
            self.answer(question.id, Err(Failure::Failed(format!("{} was stopped.", self.server.name()))));
        }
        if self.process.is_ok() && self.initialized {
            // A late refresh still needs its reply, but must not start another check or repeat stale problems.
            self.reports_when_asked = false;
            self.call("shutdown", Value::Null, Purpose::Shutdown);
            // Other messages may still come before the answer, and can make us ask more. Only this answer counts.
            while self.calls.values().any(|call| matches!(call.purpose, Purpose::Shutdown))
                && self.next_input().is_some_and(|input| self.handle(input).is_ok())
            {}
        }
        self.clear_problems();
        if let Ok(process) = self.process {
            process.end(deadline);
        }
    }
}

/// Messages from the server.
impl Session {
    fn receive(&mut self, message: Message) -> Result<(), String> {
        match (message.method, message.id) {
            (Some(method), Some(id)) => self.reply(&method, &id),
            (Some(method), None) => self.notice(&method, message.params).map_err(|error| unreadable(&error))?,
            (None, id) => {
                let number = id.and_then(|id| id.as_u64()).unwrap_or_default();
                if let Some(call) = self.calls.remove(&number) {
                    return self.answered(call.purpose, message.error.map_or(Ok(message.result), Err));
                }
                if !self.abandoned.remove(&number) {
                    return Err("it answered something we did not ask".into());
                }
            }
        }
        Ok(())
    }

    /// Answers a request of the server. It may wait for this, so even one we do not know gets an answer.
    fn reply(&mut self, method: &str, id: &Value) {
        let result = match method {
            "client/registerCapability" | "client/unregisterCapability" | "window/workDoneProgress/create" => {
                Value::Null
            }
            "workspace/diagnostic/refresh" => {
                self.forget_reports();
                self.ask_for_all_problems();
                Value::Null
            }
            _ => {
                let error = json!({ "code": METHOD_NOT_FOUND, "message": format!("superedit does not know {method}") });
                return self.send(json!({ "id": id, "error": error }));
            }
        };
        self.send(json!({ "id": id, "result": result }));
    }

    fn notice(&mut self, method: &str, params: Value) -> Result<(), serde_json::Error> {
        let was_loading = self.loading();
        self.loading.hear(self.server, method, &params)?;
        if self.loading.must_start_again() {
            self.load_again();
        }
        if self.loading() != was_loading {
            self.show_loading();
            // What the server said before it had loaded the project was not worth much.
            if self.loading.is_going_on() {
                self.forget_reports();
            } else {
                self.ask_for_all_problems();
            }
        }
        if method == "textDocument/publishDiagnostics" {
            let published: PublishedDiagnostics = serde_json::from_value(params)?;
            // Our own spelling of the address.
            let address = address::to_path(&published.uri, HERE).and_then(|path| address::from_path(&path, HERE));
            if let Some(address) = address {
                if self.agent {
                    let Some(document) = self.documents.get_mut(&address) else { return Ok(()) };
                    // A build may finish long after its text has changed. Only join pushes for this exact version.
                    if published.version != Some(document.number) {
                        if !self.reports_when_asked && published.version.is_none() {
                            document.checked = true;
                            self.unchecked(&address);
                        }
                        return Ok(());
                    }
                }
                let found = answer::problems(published.diagnostics.clone(), self.server.name())?;
                if !self.reports_when_asked
                    && let Some(document) = self.documents.get_mut(&address)
                {
                    document.checked = true;
                    // ZLS does not say which text this is about. It looks at each one, so if this was not the newest, more comes at once.
                    // clangd says it, except when it takes back the problems of a document that was closed.
                    let newest = (self.server != Server::Clangd).then_some(document.number);
                    if let Some(number) = published.version.or(newest)
                        && let Some(stamp) = document.sent.get(&number)
                    {
                        document.last_report = Some((*stamp, found));
                        document.report = published.diagnostics;
                        document.sent = document.sent.split_off(&number);
                        self.show_last_report(&address);
                    }
                    return Ok(());
                }
                // A server that is asked sends only what an outside tool found in the saved text.
                let is_about_saved_text = !self.agent && self.reports_when_asked && !found.is_empty();
                let saved_text = is_about_saved_text.then(|| saved_text(&address)).flatten();
                let newest = self.documents.get(&address).map(|document| document.number);
                let knows_newest = published.version.is_none() || published.version == newest;
                // What rustc found before a save can arrive after it, and then names the text that was saved.
                let is_in_time =
                    knows_newest && self.loading.rustc_began.is_some_and(|began| is_older(&address, began));
                self.change_problems(&address, |problems| {
                    (problems.sent, problems.saved_text, problems.is_in_time) = (found, saved_text, is_in_time);
                });
            }
        }
        Ok(())
    }

    /// Makes ZLS load the project of the waiting rename once more. It does that when a `build.zig` it knows is saved.
    fn load_again(&mut self) {
        // ZLS says that it has finished a moment before it has, and ignores what it is told until then.
        thread::sleep(Duration::from_millis(50));
        let prepared = self.calls.values().filter_map(|call| match &call.purpose {
            Purpose::Prepare(question) => Some(question),
            _ => None,
        });
        let renames = self.waiting.iter().chain(prepared);
        let folders = renames.flat_map(|question| Path::new(&question.at.path).ancestors().skip(1));
        let builds: BTreeSet<_> =
            folders.map(|folder| folder.join("build.zig")).filter(|build| build.is_file()).collect();
        for address in builds.iter().filter_map(|build| address::from_path(build.to_str()?, HERE)) {
            self.loading.finished = Some(false);
            self.notify("textDocument/didSave", json!({ "textDocument": { "uri": address } }));
        }
    }

    /// Deals with the answer to something we asked.
    fn answered(&mut self, purpose: Purpose, answer: Result<Value, ServerError>) -> Result<(), String> {
        match purpose {
            Purpose::Initialize => {
                let answer = answer.map_err(|error| format!("it refused to start: {}", error.message))?;
                self.begin(&answer["capabilities"]);
            }
            Purpose::Shutdown => {}
            Purpose::Prepare(question) => self.prepared(question, answer),
            Purpose::Answer(question) => return self.finish(question, answer),
            Purpose::Problems(address) => {
                let document = &self.documents[&address];
                // TypeScript needs no permission to check its own files.
                let javascript = self.typescript && !Dialect::of(&document.path).is_some_and(Dialect::is_typed);
                match answer {
                    Ok(report) if javascript && !document.ask_again => {
                        let params = json!({ "textDocument": { "uri": address } });
                        self.call("custom/projectInfo", params, Purpose::Project(address, report));
                    }
                    other => self.problems_answered(address, other.ok(), None).map_err(|error| unreadable(&error))?,
                }
            }
            Purpose::Project(address, report) => {
                let config = answer.as_ref().ok().and_then(|info| info["configFilePath"].as_str());
                let unchecked = javascript_types(&self.documents[&address].text, config, self.settings_revision);
                self.problems_answered(address, Some(report), unchecked).map_err(|error| unreadable(&error))?;
            }
        }
        Ok(())
    }

    /// The server is ready to talk: tell it about every open document.
    fn begin(&mut self, capabilities: &Value) {
        self.initialized = true;
        self.typescript =
            self.server == Server::TypeScript && capabilities["diagnosticProvider"]["identifier"] == "typescript";
        self.reports_when_asked = !capabilities["diagnosticProvider"].is_null();
        self.files_depend = capabilities["diagnosticProvider"]["interFileDependencies"] != false;
        self.notify("initialized", json!({}));
        self.tell_changes_on_disk();
        let documents = std::mem::take(&mut self.documents);
        for (address, document) in &documents {
            self.open(address, document.number, &document.text);
        }
        self.documents = documents;
        self.ask_for_all_problems();
        self.show_loading();
    }

    fn loading(&self) -> bool {
        // rust-analyzer can answer with an empty list before its first report about loading.
        self.loading.is_going_on()
            || self.agent && self.server == Server::RustAnalyzer && self.loading.finished.is_none()
    }

    fn show_loading(&self) {
        self.show_state(if self.loading() { ToolState::Starting } else { ToolState::Ready });
    }
}

/// Questions from the interface.
impl Session {
    /// Asks the server every waiting question that it can answer now.
    fn ask_waiting(&mut self) {
        if !self.initialized {
            return;
        }
        let all_checked = self.documents.values().all(|document| document.reported == Some(document.version));
        for mut question in std::mem::take(&mut self.waiting) {
            let may_be_early = match question.ask_again_at {
                Some(time) => Instant::now() >= time,
                None => !question.waits_for_project(self.server),
            };
            question.is_early = match question.ask {
                LanguageAsk::Fixes { .. } => self.newest_report(&question.address).is_none(),
                _ => !self.server.is_ready(&self.loading, question.project.is_some(), all_checked),
            };
            let ready = may_be_early || !question.is_early;
            // Only the preparation makes ZLS load.
            if question.needs_preparation && (ready || self.server == Server::Zls) {
                question.needs_preparation = false;
                self.prepare(question);
            } else if ready {
                question.loaded_times = self.loading.times;
                let (method, mut params) = question.for_server();
                if matches!(question.ask, LanguageAsk::Fixes { .. }) {
                    // Ruff takes its edits from there, so a report on an older text would damage this one.
                    let report = self.newest_report(&question.address).unwrap_or(&Value::Null);
                    params["context"]["diagnostics"] = fixes::problems_at(question.at.point, report).into();
                }
                self.call(method, params, Purpose::Answer(question));
            } else {
                self.waiting.push(question);
            }
        }
    }

    /// What the server has said about the newest text of a document.
    fn newest_report(&self, address: &str) -> Option<&Value> {
        let document = self.documents.get(address)?;
        (document.reported == Some(document.version)).then_some(&document.report)
    }

    /// Asks what must be answered before a rename. The other two servers need no such question.
    fn prepare(&mut self, question: Question) {
        let made_up = question.made_up_file();
        let (method, params) = match self.server {
            Server::TypeScript => {
                let params = json!({ "textDocument": { "uri": question.address } });
                return self.call("custom/projectInfo", params, Purpose::Prepare(question));
            }
            // ZLS starts to load the project when it is asked about a public name, but the caret may be on anything.
            // So we ask about a name in a file that we make up, in the same folder.
            Server::Zls => (
                "textDocument/references",
                json!({
                    "textDocument": { "uri": made_up },
                    "position": { "line": 0, "character": "pub const ".len() },
                    "context": { "includeDeclaration": true },
                }),
            ),
            // rust-analyzer reads changed files one after another, and until then answers from the old ones without a word.
            // A document that is closed gets in the same line. So we close one that is not on disk, and ask until it is gone.
            _ => (VIEW_FILE, json!({ "uri": made_up })),
        };
        self.open(&made_up, 0, "pub const name = 0;");
        self.call(method, params, Purpose::Prepare(question));
        self.notify("textDocument/didClose", json!({ "textDocument": { "uri": made_up } }));
    }

    /// Takes in the answer to [`Self::prepare`].
    fn prepared(&mut self, mut question: Question, answer: Result<Value, ServerError>) {
        let still_knows_made_up_file = match &answer {
            // This is the file's text.
            Ok(_) => true,
            Err(error) => error.is_content_modified(),
        };
        if self.server == Server::RustAnalyzer && still_knows_made_up_file {
            let params = json!({ "uri": question.made_up_file() });
            return self.call(VIEW_FILE, params, Purpose::Prepare(question));
        }
        if self.server == Server::TypeScript {
            // Without a configuration, the name is missing or empty, and neither is in a folder.
            question.project =
                answer.ok().and_then(|info| Some(Path::new(info["configFilePath"].as_str()?).parent()?.into()));
        }
        self.waiting.push(question);
    }

    /// Passes the server's answer on. An error means that the server broke the protocol.
    fn finish(&mut self, mut question: Question, answer: Result<Value, ServerError>) -> Result<(), String> {
        // rust-analyzer says this while it loads the project or takes in a change on disk. The user did nothing wrong, so it is asked again.
        // If the user has typed in the meantime, the question is about a place that may be gone.
        let was_interrupted = answer.as_ref().is_err_and(ServerError::is_content_modified);
        let in_time = question.deadline().checked_duration_since(Instant::now()).is_some();
        if was_interrupted && in_time && !self.changed_since(&question.at.path, question.clock) {
            self.waiting.push(question);
            return Ok(());
        }
        // The answer can also be from before, and come only after the news that the project is loaded.
        let was_loaded = self.loading.finished == Some(true) && self.loading.times == question.loaded_times;
        let response = self.read_answer(&question, answer);
        let found_nothing = match &response {
            Ok(Response::Locations(found)) => found.is_empty(),
            Ok(Response::Uses { files, left_out, .. }) => files.is_empty() && left_out.is_empty(),
            _ => false,
        };
        match response {
            // rust-analyzer finds nothing until it has loaded the project, and does not say that this is why.
            Ok(Response::Locations(_) | Response::Uses { .. })
                if found_nothing && self.server == Server::RustAnalyzer && !was_loaded =>
            {
                question.ask_again_at = Some(Instant::now() + PAUSE);
                self.waiting.push(question);
            }
            Ok(Response::Documentation(text))
                if text.is_empty()
                    && (self.loading.is_going_on() || self.server == Server::RustAnalyzer && !was_loaded) =>
            {
                self.answer(question.id, Err(self.still_loading()));
            }
            Ok(Response::Fixes(fixes)) if fixes.is_empty() && question.is_early => {
                self.answer(question.id, Err(self.still_loading()));
            }
            Ok(response) => self.answer(question.id, Ok(response)),
            Err(Refusal::Failed(failure)) => self.answer(question.id, Err(failure)),
            Err(Refusal::Broken(reason)) => {
                // Giving up the server answers this question, like all others that are still open.
                self.waiting.push(question);
                return Err(reason);
            }
        }
        Ok(())
    }

    fn read_answer(&self, question: &Question, answer: Result<Value, ServerError>) -> Result<Response, Refusal> {
        // The new text of any document may use the name, or use it no more. The answer would not show that it is about older text.
        let is_outdated_rename = question.is_rename() && self.edited > question.clock;
        if is_outdated_rename || self.changed_since(&question.at.path, question.clock) {
            return Err(Failure::Stale.into());
        }
        let warning = question
            .is_about_project()
            .then(|| {
                let file = Path::new(&question.at.path);
                self.server.warning(&self.loading, file, question.project.as_deref(), &self.root)
            })
            .flatten();
        let is_about_fixes = matches!(question.ask, LanguageAsk::Fixes { .. });
        let answer = match answer {
            // rust-analyzer refuses to answer at all if one of its fixes would make a file.
            Err(error) if is_about_fixes && error.is_refusal() => Ok(Value::Null),
            answer => answer,
        };
        let mut answer = answer.map_err(|error| match (error.is_content_modified(), &warning) {
            (true, _) => Failure::Stale,
            (false, None) => Failure::Failed(error.message),
            (false, Some(warning)) => Failure::Failed(format!("{}\n{warning}", error.message)),
        })?;
        let is_too_early = is_about_fixes && self.keep_right_fixes(question, &mut answer);
        let find = |path: &str| self.find(path, question);
        let mut response = answer::read(&question.ask, &question.at, answer, &find)?;
        if let Response::Rename { files, warning: shown } = &mut response {
            self.check_files(files)?;
            *shown = warning;
        } else if let Response::Fixes(fixes) = &mut response {
            // Before a rename, such a server starts again. A fix is not worth that wait, so other files must not change.
            let knows_all = |files: &[FileEdits]| {
                !self.server.loses_track_of_files() || files.iter().all(|file| file.path == question.at.path)
            };
            fixes.retain(|fix| knows_all(&fix.files) && self.check_files(&fix.files).is_ok());
            if fixes.is_empty() && is_too_early {
                let reason = "rustc has not checked this text yet. Save it, and ask again in a moment.";
                return Err(Failure::Failed(reason.into()).into());
            }
        } else if let Response::Uses { warning: shown, .. } = &mut response {
            let name = self.server.name();
            let is_early = || format!("Some uses may be missing, because {name} is still loading the project.");
            *shown = question.is_early.then(is_early).or(warning);
        }
        Ok(response)
    }

    /// Leaves out of a list of fixes what is not for the caret or not for this text. Each server needs something else. Returns whether rustc
    /// found a problem here, but in an older text.
    fn keep_right_fixes(&self, question: &Question, answer: &mut Value) -> bool {
        let Some(document) = self.documents.get(&question.address) else { return false };
        match self.server {
            Server::Zls => {
                let report = self.newest_report(&question.address).unwrap_or(&Value::Null);
                fixes::keep_those_about(&fixes::problems_at(question.at.point, report), &document.text, answer);
            }
            Server::TypeScript => fixes::keep_those_for_a_problem(answer),
            Server::RustAnalyzer => {
                let problems = self.problems.get(&question.address);
                let saved = problems.and_then(|problems| problems.saved_text.as_deref());
                let has_seen = problems.is_some_and(|problems| problems.is_in_time) && saved == Some(&document.text);
                fixes::keep_those_that_fit(&question.address, has_seen, answer);
                let found = problems.filter(|_| !has_seen).map(|problems| problems.sent.clone()).unwrap_or_default();
                let found = change::follow(found, saved.unwrap_or(&document.text), &document.text);
                let is_here = |problem: &Diagnostic| (problem.start..=problem.end).contains(&question.at.point);
                return found.iter().any(is_here);
            }
            Server::Ty | Server::Ruff | Server::Clangd => {}
        }
        false
    }

    /// Finds the text of a file that an answer names: the open document, or the file on disk.
    fn find(&self, path: &str, question: &Question) -> Result<Source, Failure> {
        if self.changed_since(path, question.clock) {
            return Err(Failure::Stale);
        }
        let address = address::from_path(path, HERE).unwrap_or_default();
        if let Some(Document { path, version, number, text, .. }) = self.documents.get(&address) {
            let base = Base::Version(*version);
            return Ok(Source { path: path.clone(), text: text.clone(), base, number: Some(*number), has_mark: false });
        }
        let mut source = read_file(path)?;
        // TypeScript does not count this invisible first character in files it reads itself, so its edits would be off by one.
        source.has_mark = self.server == Server::TypeScript && source.text.starts_with('\u{feff}');
        if source.has_mark && (question.is_rename() || matches!(question.ask, LanguageAsk::Fixes { .. })) {
            return Err(Failure::Failed(format!(
                "{path} starts with a byte order mark. Open that file, then rename again."
            )));
        }
        Ok(source)
    }

    fn changed_since(&self, path: &str, clock: u64) -> bool {
        both_names(path).iter().filter_map(|name| self.changed.get(name)).any(|changed| *changed > clock)
    }

    /// Refuses a rename that reaches outside the open folder, such as into a library, or names one file in two ways.
    fn check_files(&self, files: &[FileEdits]) -> Result<(), Failure> {
        let open: HashSet<_> =
            self.documents.values().filter_map(|document| resolve(Path::new(&document.path))).collect();
        let mut seen = HashSet::new();
        for FileEdits { path, base, .. } in files {
            let Some(real) = resolve(Path::new(path)).filter(|real| real.starts_with(&self.root)) else {
                return Err(Failure::Failed(format!(
                    "This rename would change {path}, which is outside the open folder."
                )));
            };
            // The text on disk is not what the user sees if the file is open under its other name.
            let is_open_elsewhere = matches!(base, Base::Disk(_)) && open.contains(&real);
            if is_open_elsewhere || !seen.insert(real) {
                return Err(Failure::Failed(format!(
                    "This rename would change {path}, which also has another name, because a link leads to it."
                )));
            }
        }
        Ok(())
    }

    /// Takes out every question that has no answer yet.
    fn take_questions(&mut self) -> Vec<Question> {
        let mut questions = std::mem::take(&mut self.waiting);
        for (number, call) in self.calls.drain() {
            self.abandoned.insert(number);
            if let Purpose::Prepare(question) | Purpose::Answer(question) = call.purpose {
                questions.push(question);
            }
        }
        questions
    }

    /// Gives up on everything whose deadline has passed. An error means that the server never started.
    fn give_up_late_calls(&mut self) -> Result<(), String> {
        let now = Instant::now();
        let is_over = |deadline: Instant| now.checked_duration_since(deadline).is_some();
        let late: Vec<u64> = self
            .calls
            .iter()
            .filter(|(_, call)| call.deadline.is_some_and(is_over))
            .map(|(number, _)| *number)
            .collect();
        for number in late {
            let Some(call) = self.calls.remove(&number) else { continue };
            self.abandoned.insert(number);
            match call.purpose {
                Purpose::Initialize => return Err("it did not start in time".into()),
                Purpose::Prepare(question) => self.waiting.push(question),
                Purpose::Answer(question) => {
                    self.answer(
                        question.id,
                        Err(Failure::Failed(format!("{} did not answer in time.", self.server.name()))),
                    );
                }
                Purpose::Project(address, report) => {
                    self.problems_answered(address, Some(report), Some(UncheckedTypes::Unknown))
                        .map_err(|error| unreadable(&error))?;
                }
                Purpose::Shutdown | Purpose::Problems(_) => {}
            }
        }
        for question in std::mem::take(&mut self.waiting) {
            if is_over(question.deadline()) {
                self.answer(question.id, Err(self.still_loading()));
            } else {
                self.waiting.push(question);
            }
        }
        Ok(())
    }

    fn still_loading(&self) -> Failure {
        Failure::Failed(format!("{} is still loading the project. Try again in a moment.", self.server.name()))
    }

    /// Ends a server that cannot be used any more, and answers everything it owes us.
    fn give_up_server(&mut self, mut reason: String) {
        let Ok(process) = std::mem::replace(&mut self.process, Err(String::new())) else { return };
        let last_words = process.end(Instant::now()).recv_timeout(PATIENCE_AT_END).unwrap_or_default();
        if !last_words.is_empty() {
            reason = format!("{reason}. The last thing it wrote was: {last_words}");
        }
        self.process = Err(reason.clone());
        for question in self.take_questions() {
            self.refuse(question.id);
        }
        self.clear_problems();
        if self.agent {
            // An early reply during loading still leaves the agent waiting for the real check.
            for (address, document) in &self.documents {
                if (document.asked || self.loading())
                    && document.reported.is_none()
                    && self.problems.get(address).is_some_and(|problems| !problems.sent.is_empty())
                {
                    self.unchecked(address);
                }
            }
            reason.push_str("\nAsk again.");
        }
        self.show_state(ToolState::Stopped { last_error: reason });
    }

    fn refuse(&self, id: u64) {
        let reason = self.process.as_ref().err().map_or("", String::as_str);
        self.answer(id, Err(Failure::Failed(format!("{} is not running: {reason}", self.server.name()))));
    }
}

/// Problems in the user's code.
impl Session {
    /// Asks for the problems of every open document, because a change in one file can cause problems in another.
    fn ask_for_all_problems(&mut self) {
        if self.reports_when_asked {
            for address in self.documents.keys().cloned().collect::<Vec<_>>() {
                self.ask_for_problems(address);
            }
        }
    }

    /// Asks for the problems of one document, now or as soon as the last answer is here. So a slow server is not flooded.
    fn ask_for_problems(&mut self, address: String) {
        let Some(document) = self.documents.get_mut(&address) else { return };
        document.ask_again = document.asked;
        if !document.asked {
            document.asked = true;
            let params = json!({ "textDocument": { "uri": address } });
            self.call("textDocument/diagnostic", params, Purpose::Problems(address));
        }
    }

    /// Takes in the answer to [`Self::ask_for_problems`]. There is none if the server could not make a report.
    fn problems_answered(
        &mut self,
        address: String,
        answer: Option<Value>,
        unchecked: Option<UncheckedTypes>,
    ) -> serde_json::Result<()> {
        let loading = self.loading();
        let Some(document) = self.documents.get_mut(&address) else { return Ok(()) };
        // An unreadable answer ends the session. Until it is decoded the pull is still pending.
        let decode = |answer| {
            let report: DiagnosticReport = serde_json::from_value(answer)?;
            answer::problems(report.items, self.server.name())
        };
        let report = answer.as_ref().map_or(Value::Null, |answer| answer["items"].clone());
        let found = answer.map(decode).transpose()?;
        document.asked = false;
        let ask_again = document.ask_again;
        if let Some(found) = found {
            document.report = report;
            // Otherwise this is about an older text, or not about the whole project.
            if !ask_again && !loading {
                document.reported = Some(document.version);
            }
            self.change_problems(&address, |problems| {
                problems.asked = found;
                if !ask_again {
                    problems.unchecked_types = unchecked;
                }
            });
        } else if self.agent && !ask_again && !loading {
            self.unchecked(&address);
        }
        if ask_again {
            self.ask_for_problems(address);
        }
        Ok(())
    }

    fn unchecked(&self, address: &str) {
        let document = &self.documents[address];
        let tool = self.server.name().into();
        let (path, version) = (document.path.clone(), document.version);
        let items = self.problems.get(address).map(|problems| problems.sent.clone()).unwrap_or_default();
        self.tell(ToUi::Event(Event::Unchecked { tool, path, version, items }));
    }

    /// Shows what a server that is not asked has said last, if it was about a text that is the same as the newest one.
    ///
    /// clangd skips a text that it knows already. After a typo and Undo, its only report can be from before both, or arrive after them.
    fn show_last_report(&mut self, address: &str) {
        let Some(document) = self.documents.get_mut(address) else { return };
        let newest = document.sent.get(&document.number);
        if let Some((stamp, found)) = &document.last_report
            && newest == Some(stamp)
        {
            document.reported = Some(document.version);
            let found = found.clone();
            self.change_problems(address, |problems| problems.sent = found);
        }
    }

    /// A reload or refresh invalidates even reports on unchanged text. A server that only pushes may never repeat its report.
    fn forget_reports(&mut self) {
        if self.reports_when_asked {
            self.documents.values_mut().for_each(|document| document.reported = None);
            if self.agent {
                // A refresh can withdraw a report even when the text has not changed.
                self.problems.clear();
                for document in self.documents.values() {
                    let tool = self.server.name().into();
                    let (path, version) = (document.path.clone(), document.version);
                    self.tell(ToUi::Event(Event::Rechecking { tool, path, version }));
                }
            } else {
                for address in self.documents.keys().cloned().collect::<Vec<_>>() {
                    self.change_problems(&address, |_| {});
                }
            }
        }
    }

    /// Takes all problems off the screen. The next server does not know of them, so it would never say that one is solved.
    fn clear_problems(&mut self) {
        if self.agent {
            // A crash does not retract a report. The agent marks it incomplete when it hears Stopped.
            return;
        }
        for address in self.problems.keys().cloned().collect::<Vec<_>>() {
            self.forget_problems(&address);
        }
    }

    fn forget_problems(&mut self, address: &str) {
        if let Some(document) = self.documents.get_mut(address) {
            document.reported = None;
        }
        self.change_problems(address, |problems| {
            (problems.sent, problems.saved_text, problems.asked) = Default::default()
        });
    }

    /// Changes the problems of one file, and tells the interface if there is news.
    ///
    /// The same problems, or that there are still none, are news after an edit: the interface takes a problem off the screen when its text
    /// is replaced, as when `x: str = 1` becomes `y: str = 1`. It also shows whether the server has reported on the newest text.
    fn change_problems(&mut self, address: &str, change: impl FnOnce(&mut Problems)) {
        let document = self.documents.get(address);
        let problems = self.problems.entry(address.to_owned()).or_default();
        change(problems);
        let mut items = problems.sent.clone();
        if let Some(old) = &problems.saved_text
            && !items.is_empty()
        {
            let new = document.map(|document| Cow::from(&document.text)).or_else(|| saved_text(address).map(Cow::from));
            items = change::follow(items, old, new.as_deref().unwrap_or(old));
        }
        items.extend_from_slice(&problems.asked);
        let version = document.and_then(|document| document.reported);
        let news = (items, version, version.and(problems.unchecked_types.clone()));
        if problems.told != news {
            problems.told = news.clone();
            let path = document.map(|document| document.path.clone());
            let path = path.or_else(|| address::to_path(address, HERE)).unwrap_or_default();
            let tool = self.server.name().into();
            self.tell(ToUi::Event(Event::Diagnostics { tool, path, version, items: news.0, unchecked_types: news.2 }));
        }
    }
}

/// Sending.
impl Session {
    /// Sends a notice. Before the server has started this does nothing, because it is told everything once it has.
    fn notify(&mut self, method: &str, params: Value) {
        if self.initialized {
            self.send(json!({ "method": method, "params": params }));
        }
    }

    /// Asks the server something. The answer arrives in [`Self::answered`].
    fn call(&mut self, method: &str, params: Value, purpose: Purpose) {
        self.last_call += 1;
        let mut message = json!({ "id": self.last_call, "method": method });
        // Some servers refuse `null` where there are no parameters.
        if !params.is_null() {
            message["params"] = params;
        }
        let deadline = match &purpose {
            Purpose::Shutdown => Some(Instant::now() + PATIENCE_AT_END),
            Purpose::Prepare(question) => Some(question.deadline()),
            // It may have been asked before. The others have waited for the project first.
            Purpose::Answer(question) if !question.waits_for_project(self.server) => Some(question.deadline()),
            Purpose::Initialize if self.agent => None,
            Purpose::Problems(_) => None,
            _ => Some(Instant::now() + PATIENCE),
        };
        self.calls.insert(self.last_call, Call { purpose, deadline });
        self.send(message);
    }

    fn send(&mut self, message: Value) {
        if let Ok(process) = &mut self.process {
            process.send(message);
        }
    }

    fn answer(&self, id: u64, result: Result<Response, Failure>) {
        self.tell(ToUi::Response { id, result });
    }

    fn show_state(&self, state: ToolState) {
        self.tell(ToUi::Event(Event::Tool { name: self.server.name().into(), state }));
    }

    fn tell(&self, message: ToUi) {
        // Nobody listens any more only when the backend is ending. It will stop us too.
        let _ = self.send.send(message);
    }
}

impl Question {
    fn is_rename(&self) -> bool {
        matches!(self.ask, LanguageAsk::Rename { .. })
    }

    /// Whether the answer is complete only if the server sees the whole project.
    fn is_about_project(&self) -> bool {
        self.is_rename() || self.ask == LanguageAsk::Uses
    }

    /// Whether the answer would be wrong as long as the server loads the project. Until then, rust-analyzer does not know the edition of
    /// the code, and rustfmt refuses what is new in it.
    fn waits_for_project(&self, server: Server) -> bool {
        self.is_about_project()
            || (server == Server::RustAnalyzer
                && matches!(self.ask, LanguageAsk::Format { .. } | LanguageAsk::RustTests))
    }

    /// The address of a file that does not exist, in the same folder. See [`Session::prepare`].
    fn made_up_file(&self) -> String {
        format!("{}.{}.made-up", self.address, std::process::id())
    }

    /// How long this question may wait before it is asked.
    fn deadline(&self) -> Instant {
        self.since + PATIENCE
    }

    /// The question as the protocol puts it: a method and its parameters.
    fn for_server(&self) -> (&'static str, Value) {
        let mut params = json!({ "textDocument": { "uri": self.address }, "position": position(self.at.point) });
        let method = match &self.ask {
            LanguageAsk::Complete => "textDocument/completion",
            LanguageAsk::Definition => "textDocument/definition",
            LanguageAsk::Uses => {
                params["context"] = json!({ "includeDeclaration": true });
                "textDocument/references"
            }
            LanguageAsk::RustTests => {
                params["position"] = Value::Null;
                "experimental/runnables"
            }
            LanguageAsk::Rename { name } => {
                params["newName"] = name.as_str().into();
                "textDocument/rename"
            }
            LanguageAsk::Format { tab, spaces } => {
                params["options"] = json!({ "tabSize": tab, "insertSpaces": spaces });
                "textDocument/formatting"
            }
            LanguageAsk::Hover => "textDocument/hover",
            LanguageAsk::Fixes { .. } => {
                params["range"] = json!({ "start": params["position"], "end": params["position"] });
                const INVOKED: u8 = 1;
                params["context"] = json!({ "diagnostics": [], "triggerKind": INVOKED });
                "textDocument/codeAction"
            }
        };
        (method, params)
    }
}

/// The first message. It says who we are and what we understand, which decides what the server will send us.
fn hello(server: Server, folder_address: &str) -> Value {
    let documentation = if server.needs_markdown() { "markdown" } else { "plaintext" };
    json!({
        "processId": std::process::id(),
        "rootUri": folder_address,
        "workspaceFolders": [{ "uri": folder_address, "name": "folder" }],
        "capabilities": {
            "general": { "positionEncodings": ["utf-16"] },
            // clangd and ZLS report on their loading only with this.
            "window": { "workDoneProgress": true },
            "workspace": {
                // Otherwise some servers watch the folder themselves, and we could not tell when they have noticed a change.
                "didChangeWatchedFiles": { "dynamicRegistration": true },
                "diagnostics": { "refreshSupport": true },
            },
            // ZLS sends problems only with the first of these. TypeScript never does: it must be asked, which needs the second.
            "textDocument": {
                "publishDiagnostics": {},
                "diagnostic": {},
                "hover": { "contentFormat": [documentation] },
                // Nothing here says that edits could be asked for later, so they come at once. Without the kinds, only commands come.
                "codeAction": {
                    "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["", "quickfix", "refactor"] } },
                    "isPreferredSupport": true,
                },
            },
            // rust-analyzer reports on its loading only with this.
            "experimental": { "serverStatusNotification": true },
        },
    })
}

/// TypeScript identifies the project, but its LSP does not say whether the project checks JavaScript.
fn javascript_types(text: &str, config: Option<&str>, revision: u64) -> Option<UncheckedTypes> {
    use UncheckedTypes::*;
    let directive = answer::check_javascript(text);
    if directive == Some(false) {
        return Some(Directive);
    }
    let path = match config {
        Some("") => return directive.is_none().then_some(NoProject(revision)),
        Some(path) => path,
        None => return Some(Unknown),
    };
    // TypeScript returns forward slashes also on Windows. Use the same name as the file tree.
    let Some(path) = address::from_path(path, HERE).and_then(|uri| address::to_path(&uri, HERE)) else {
        return Some(Unknown);
    };
    let Ok(source) = read_file(&path) else { return Some(Unknown) };
    match serde_json::from_str::<Value>(source.text.trim_start_matches('\u{feff}')) {
        Ok(config) if config.get("extends").is_none() => {
            let options = &config["compilerOptions"];
            let is_checked = directive.is_some() || options["checkJs"] == true;
            (!is_checked || options["noCheck"] == true).then_some(Configure(path))
        }
        _ => Some(Unresolved { path, check: directive.is_some(), revision }),
    }
}

/// Reads a file from the disk.
fn read_file(path: &str) -> Result<Source, Failure> {
    let refused = |reason: io::Error| Failure::Failed(format!("{path} cannot be read: {reason}"));
    // The stamp is made of the place that is read, as the backend makes it for the window.
    let place = RealPlace::of(Path::new(path)).map_err(refused)?;
    // Opening a pipe would wait until another program writes to it.
    if !fs::metadata(&place.path).map_err(refused)?.is_file() {
        return Err(refused(io::Error::other("it is not a normal file")));
    }
    let mut bytes = vec![];
    let read = |file: File| file.take(text::MAX_BYTES as u64 + 1).read_to_end(&mut bytes);
    File::open(&place.path).and_then(read).map_err(refused)?;
    if bytes.len() > text::MAX_BYTES {
        return Err(Failure::TooLarge);
    }
    let base = Base::Disk(Stamp::of_file(&place, &bytes));
    let text = String::from_utf8(bytes).map_err(|_| Failure::Failed(format!("{path} is not UTF-8 text.")))?;
    Ok(Source { path: path.to_owned(), text, base, number: None, has_mark: false })
}

/// The text of a file as it is on the disk, if it can be read.
fn saved_text(address: &str) -> Option<String> {
    Some(read_file(&address::to_path(address, HERE)?).ok()?.text)
}

/// Whether a file was last written before this moment.
fn is_older(address: &str, moment: SystemTime) -> bool {
    let written = address::to_path(address, HERE).and_then(|path| fs::metadata(path).ok()?.modified().ok());
    written.is_some_and(|written| written < moment)
}

/// A path as it is, and with links followed. An answer may name a link to a file that changed, and a link can itself change.
fn both_names(path: &str) -> [PathBuf; 2] {
    let path = PathBuf::from(path);
    [resolve(&path).unwrap_or_else(|| path.clone()), path]
}

/// Follows all links in a path. A new document may not be on disk yet, but its folder is.
fn resolve(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok().or_else(|| Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?)))
}
