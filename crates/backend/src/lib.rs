//! The second process of superedit: it works with files and outside tools, so that nothing slow or broken can freeze typing.
//!
//! [`run`] reads requests from the interface and answers each one exactly once. It owns nothing that could be lost: the
//! interface keeps all text, and starts a new backend if this one dies.
//!
//! The thread that calls [`run`] only passes requests on, so it always notices when the interface goes away. The work happens on
//! other threads, and each is free to be slow:
//!
//! - one reads files and folders (`files.rs`);
//! - one saves files (`save.rs`), makes and renames them (`names.rs`), and says which file is at a path, because each save makes it another
//!   one. On Linux it also moves things to the trash (`trash.rs`), which is only a rename. Windows and macOS can take long for that, so
//!   there each move has a thread of its own. All of that takes turns with a switch to another branch and with a pull (`turns.rs`);
//! - one watches the open folder (`watch.rs`), and one finds all files in it (`walk.rs`);
//! - one reads the rules of Git for the colours of the tree, also in `walk.rs`, and those for the indentation (`indentation.rs`);
//! - six search the text of these files, four of which read them (`search.rs`);
//! - one serves each language server (`language.rs`), and one the user's program and the tests (`debug.rs`);
//! - one serves Git (`git.rs`) and new projects (`new_project.rs`, `new_environment.rs` and `clone.rs`), and another one what Git does over the
//!   network, so that a slow server holds up nothing else;
//! - one looks for the tools that the user can choose (`environment.rs`), because each of them is asked for its version;
//! - one records the local history of the open folder (`history.rs`);
//! - two serve each terminal (`terminal.rs`): one works with the system, and one waits for the interface when that is slow;
//! - one writes all answers and news to the interface.

mod agent;
pub mod cargo_tests;
mod clone;
mod debug;
mod debugged_test;
mod environment;
mod files;
mod git;
mod history;
mod indentation;
mod language;
mod names;
mod new_environment;
mod new_project;
mod program_run;
mod save;
mod search;
#[cfg_attr(windows, path = "terminal/windows.rs")]
pub mod terminal;
mod test_report;
mod test_run;
mod tools;
mod trash;
mod turns;
mod walk;
mod watch;

pub use ::git::INHERITED as GIT_OVERRIDES;
pub use environment::{home_of, listed_toolchain, minimum_zig_version, tool_version, toolchain};
pub use history::history_paths;
pub use indentation::indentation;
pub use names::{Rights, create_whole};
pub use new_project::package_name;
pub use search::{Only, only_in};
pub use test_run::cargo_selection;
pub use tools::find_tool;

use history::Work;
use language::{Language, NEVER_POISONED};
use protocol::{
    DebugRequest, Event, Failure, GitRequest, HistoryRequest, Outcome, Request, Response, ToBackend, ToUi,
    UncheckedTypes, frame,
};
use std::io::{self, ErrorKind, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{mem, thread};

/// How many messages may wait for a slow interface. Then the threads that send more have to wait, so memory stays small.
const WAITING_MESSAGES: usize = 16;

/// How long the threads get to finish at the end. The promise is five seconds in all; stopping a stubborn tool takes two.
const STOP_LIMIT: Duration = Duration::from_secs(3);

/// Serves the interface until `input` ends, then stops all work and returns within five seconds.
///
/// Work that is stuck, for example on a network disk that went away, is left behind. It ends with the process.
/// Input that cannot be understood ends the backend in the same way, and gives an error.
///
/// Every message for the interface goes to `output`, which writes it to the pipe. The caller can thus see what passes.
pub fn run(input: impl Read, output: impl FnMut(&ToUi) -> io::Result<()> + Send + 'static) -> io::Result<()> {
    run_with_terminals(input, output, terminal::Terminals::default())
}

/// Like [`run`], with terminal workers already waiting for registration.
pub fn run_with_terminals(
    mut input: impl Read,
    output: impl FnMut(&ToUi) -> io::Result<()> + Send + 'static,
    terminals: terminal::Terminals,
) -> io::Result<()> {
    let (send, messages) = mpsc::sync_channel(WAITING_MESSAGES);
    let (writer_is_alive, writer_ended) = mpsc::channel::<()>();
    thread::spawn(move || {
        write_messages(output, messages);
        drop(writer_is_alive);
    });

    let mut dispatcher = Dispatcher::new(send, terminals);
    let result = loop {
        match frame::read_frame(&mut input) {
            Ok(Some(message)) => dispatcher.handle(message),
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    dispatcher.stop();

    // Every other thread but the recorder of the local history holds a sender for the writer, so the writer ends after them.
    // Waiting for it is enough.
    let _ = writer_ended.recv_timeout(STOP_LIMIT);
    result
}

/// Sends everything to the interface until no thread is left that could send more.
///
/// If the interface is gone, every write fails. The loop goes on all the same, because its end tells [`run`] that the other
/// threads have finished their work.
fn write_messages(mut output: impl FnMut(&ToUi) -> io::Result<()>, messages: Receiver<ToUi>) {
    for message in messages {
        let result = output(&message);
        if let (Err(error), ToUi::Response { id, .. }) = (result, message)
            && error.kind() == ErrorKind::InvalidData
        {
            // The answer was too large and nothing was written. The request still needs an answer.
            let failure = Failure::Failed(error.to_string());
            let _ = output(&ToUi::Response { id, result: Err(failure) });
        }
    }
}

/// Gives each message to the thread that does the work. It never waits for one of them.
struct Dispatcher {
    terminals: terminal::Terminals,
    questions: Option<Worker>,
    files: Worker,
    saves: Worker,
    rules: Worker,
    git: Worker,
    /// For a fetch or a push. Git itself allows both while it does something else in the same repository.
    network: Worker,
    turns: Arc<Mutex<turns::Turns>>,
    /// The last commit, switch of the branch, new project or clone.
    last_change: Stoppable,
    /// The last fetch, pull or push.
    last_remote: Stoppable,
    environments: Worker,
    chosen: environment::Chosen,
    /// Stops what `environments` does for a folder that is no longer open or trusted.
    stop_search: Arc<AtomicBool>,
    /// `None` tells the debugger that another folder is opened.
    debug: Sender<debug::Work>,
    /// Stop and a change of folder must reach a start that waits, or checks a version, while the debugger thread is busy.
    starts_wanted: Arc<()>,
    language: Arc<Language>,
    /// Ends the watching of the open folder when dropped.
    watch: Option<watch::Handle>,
    /// Ends the last walk through a folder when dropped, so there is only one at a time.
    walk: Option<walk::Handle>,
    /// The same for the last search in all files.
    search: Option<search::Handle>,
    /// The open folder, if the user trusts it.
    trusted_folder: Option<PathBuf>,
    /// Set when the user no longer trusts it, or opens another one. What waits behind other work looks at it when it begins.
    is_untrusted: Arc<AtomicBool>,
    agent: Option<Arc<agent::Copy>>,
    /// Names in the tree are confined to this folder even without trust.
    folder: Option<PathBuf>,
    /// Ends the recording of the open folder when dropped. `None` if it is not recorded.
    history: Option<history::Handle>,
    /// The recorder does not own a sender, so that the writer can end without it.
    send: Arc<SyncSender<ToUi>>,
}

impl Dispatcher {
    fn new(send: SyncSender<ToUi>, terminals: terminal::Terminals) -> Self {
        let (debug, debug_requests) = mpsc::channel();
        let chosen = environment::Chosen::default();
        let debug_send = send.clone();
        thread::spawn(move || debug::run(debug_requests, debug_send));
        Self {
            terminals,
            questions: None,
            files: Worker::start(send.clone()),
            saves: Worker::start(send.clone()),
            rules: Worker::start(send.clone()),
            git: Worker::start(send.clone()),
            network: Worker::start(send.clone()),
            turns: Arc::default(),
            last_change: Stoppable::default(),
            last_remote: Stoppable::default(),
            environments: Worker::start(send.clone()),
            stop_search: Arc::default(),
            debug,
            starts_wanted: Arc::default(),
            language: Arc::new(Language::start(&send)),
            chosen,
            watch: None,
            walk: None,
            search: None,
            trusted_folder: None,
            is_untrusted: Arc::default(),
            agent: None,
            folder: None,
            history: None,
            send: Arc::new(send),
        }
    }

    fn handle(&mut self, message: ToBackend) {
        match message {
            // Only language servers care about text that is not saved.
            ToBackend::Sync(snapshot) => self.language.sync(&snapshot),
            ToBackend::Close { path } => self.language.close(&path),
            ToBackend::Request { id, body } => self.request(id, body),
            ToBackend::Cancel { id } => self.language.cancel(id),
            ToBackend::Terminal { id, action } => self.terminals.tell(id, action),
        }
    }

    fn request(&mut self, id: u64, body: Request) {
        match body {
            Request::Running { terminals } => {
                let worker = self.questions.get_or_insert_with(|| Worker::start(SyncSender::clone(&self.send)));
                worker.run(id, self.terminals.running(terminals));
            }
            Request::OpenAgentFolder { path, chosen } => {
                self.agent = Some(Arc::default());
                self.open_folder(id, path, true, chosen, None);
            }
            Request::ReadSource { path } => {
                let copy = self.agent.clone().zip(self.trusted_folder.clone());
                self.files.run(id, move || {
                    let (copy, folder) = copy.ok_or(Failure::Untrusted)?;
                    copy.read(&folder, &path)
                });
            }
            Request::OpenFolder { path, trusted, chosen, history } => {
                self.agent = None;
                self.open_folder(id, path, trusted, chosen, history);
            }
            Request::Create { .. }
            | Request::Move { .. }
            | Request::CheckMove { .. }
            | Request::Trash { .. }
            | Request::Identity { .. } => {
                let folder = self.folder.clone();
                let send = SyncSender::clone(&self.send);
                // Reading does not wait for a switch, so what writes must be on another thread.
                let (worker, turn) = match body {
                    Request::CheckMove { .. } => (&self.files, None),
                    _ => (&self.saves, Some(self.turn_to_write())),
                };
                // The system trash can wait for the desktop. It must not hold up other saves.
                #[cfg(any(windows, target_os = "macos"))]
                let worker = if let Request::Trash { .. } = body { &Worker::start(send.clone()) } else { worker };
                worker.run(id, move || {
                    turn.iter().for_each(|turn| turn.wait(|| false));
                    names::change(folder.as_deref(), body, |identity| {
                        let _ = send.send(ToUi::Event(protocol::Event::Moving { id, identity }));
                    })
                });
            }
            Request::ReadDir { path } => self.files.run(id, move || files::read_dir(&path)),
            Request::Ignored { root, path } => self.rules.run(id, move || walk::ignored(&root, &path)),
            Request::Indentation { path } => {
                self.rules.run(id, move || Ok(Response::Indentation(indentation::indentation_of(&path))));
            }
            Request::ReadFile { path } => {
                let folder = self.trusted_folder.clone();
                self.files.run(id, move || files::read_file(&path, folder.as_deref()));
            }
            Request::ListFiles { path } => self.walk = Some(walk::start(id, path, SyncSender::clone(&self.send))),
            Request::Search { path, query, only, unsaved } => {
                self.search = Some(search::start(id, path, query, only, unsaved, SyncSender::clone(&self.send)));
            }
            Request::Save { snapshot, expected } => {
                let (language, history) = (Arc::clone(&self.language), self.history_listener());
                let turn = self.turn_to_write();
                self.saves.run(id, move || {
                    turn.wait(|| false);
                    let saved = save::save(&snapshot, expected)?;
                    language.saved(&snapshot.path);
                    history::tell(&history, Work::Record { paths: vec![snapshot.path.into()], immediate: true });
                    Ok(saved)
                });
            }
            Request::CreateProject { path, kind, parent, repository, environment } => self
                .make(id, move |stop, tell| {
                    new_project::create(&path, kind, parent, repository, environment, stop, tell)
                }),
            Request::Clone { address, path, parent, finished } => {
                self.make(id, move |stop, tell| clone::clone(&address, &path, parent, finished, stop, tell));
            }
            // The worker for Git is busy with what is to be stopped. The trust may be gone since that began.
            Request::StopGit => {
                self.last_change.stop(&self.files);
                self.files.run(id, || Ok(Response::Done));
            }
            Request::StopRemote => {
                self.last_remote.stop(&self.files);
                self.files.run(id, || Ok(Response::Done));
            }
            Request::CheckJavaScript { .. }
            | Request::StartTerminal { .. }
            | Request::Language { .. }
            | Request::RestartTool { .. }
            | Request::Git(_)
            | Request::UndoFile { .. }
            | Request::Debug(_)
            | Request::History(_)
            | Request::Environment { .. }
            | Request::ChooseEnvironment { .. } => self.tool_request(id, body),
        }
    }

    fn open_folder(
        &mut self,
        id: u64,
        path: String,
        trusted: bool,
        chosen: Vec<(String, String)>,
        history: Option<String>,
    ) {
        // A search or terminal still starting in the previous folder holds its own map.
        self.chosen = Arc::new(Mutex::new(chosen.into_iter().collect()));
        let folder = PathBuf::from(path);
        // Answering the trust question opens the same folder again.
        if self.folder.as_ref() != Some(&folder) {
            self.search = None;
        }
        // Without trust, no hook may go on, and nothing may go to a server.
        if self.folder.as_ref() != Some(&folder) || !trusted {
            self.last_remote.stop(&self.files);
        }
        self.folder = Some(folder.clone());
        self.trusted_folder = trusted.then(|| folder.clone());
        mem::take(&mut self.is_untrusted).store(true, Relaxed);
        mem::take(&mut self.stop_search).store(true, Relaxed);
        self.starts_wanted = Arc::default();
        self.debug.send(None).expect(WORKER_CRASHED);
        // Every worker hears that nobody holds its other end any more. One that is still starting gives up before the shell runs.
        drop(std::mem::take(&mut self.terminals));
        self.language.open_folder(&folder, trusted, self.agent.is_some(), &self.chosen);
        let state = history.filter(|_| trusted).map(PathBuf::from);
        let start = |state| history::start(state, folder.clone(), Arc::downgrade(&self.send));
        self.history = state.clone().map(start);
        // The old watching ends first. Only news that is being sent at this moment can still arrive after the answer.
        self.watch = None;
        let (send, language) = (SyncSender::clone(&self.send), Arc::clone(&self.language));
        self.watch = Some(watch::start(id, folder, trusted, send, language, self.history_listener(), state));
    }

    /// Makes a new folder with `make`, which hears when to stop and tells what it does. It runs nothing of a folder, so it needs no trust.
    fn make(
        &mut self,
        id: u64,
        make: impl FnOnce(&AtomicBool, &dyn Fn(Event)) -> Result<Response, Failure> + Send + 'static,
    ) {
        self.last_change = Stoppable::default();
        let (stop, tell) = (Arc::clone(&self.last_change.stop), self.teller());
        self.git.run(id, move || make(&stop, &tell));
    }

    /// How the work for Git tells which programs it runs.
    fn teller(&self) -> impl Fn(Event) + Send + 'static {
        let send = SyncSender::clone(&self.send);
        // Sending fails only while the backend ends.
        move |event| drop(send.send(ToUi::Event(event)))
    }

    fn turn_to_write(&self) -> turns::Turn {
        self.turns.lock().expect(NEVER_POISONED).for_write()
    }

    fn history_listener(&self) -> history::Listener {
        self.history.as_ref().map(Arc::downgrade).unwrap_or_default()
    }

    /// Passes on a request that can make a tool run code from the folder, but only if the user trusts the folder.
    fn tool_request(&mut self, id: u64, body: Request) {
        let Some(folder) = self.trusted_folder.clone() else {
            // The thread that reads answers, because sending from this thread could wait for the interface.
            return self.files.run(id, || Err(Failure::Untrusted));
        };
        let is_untrusted = Arc::clone(&self.is_untrusted);
        let still_trusted = move || if is_untrusted.load(Relaxed) { Err(Failure::Untrusted) } else { Ok(()) };
        match body {
            Request::CheckJavaScript { file, path } => {
                let (language, history) = (Arc::clone(&self.language), self.history_listener());
                let turn = self.turn_to_write();
                self.saves.run(id, move || {
                    turn.wait(|| false);
                    still_trusted()?;
                    // The user agreed to this place. A project file can have come or gone since.
                    if language::javascript_project(&folder, &file) != Some(UncheckedTypes::Create(path.clone())) {
                        return Err(Failure::Failed("the project files have changed. Try again.".into()));
                    }
                    names::create_whole(&folder, files::exact(&path)?, protocol::JSCONFIG.as_bytes(), Rights::Usual)
                        .map_err(|error| files::failed(&path, error))?;
                    language.saved(&path);
                    history::tell(&history, Work::Record { paths: vec![path.into()], immediate: true });
                    Ok(Response::Done)
                });
            }
            Request::Git(request) => self.git_request(id, folder, request, still_trusted),
            // By the thread of the commits, switches and pulls, so it waits for them: they can change what is staged, and the file.
            // A save is another thread's. Both look whether the file is still the same, and then one could replace the other's.
            Request::UndoFile { path, seen } => {
                let turns = Arc::clone(&self.turns);
                self.git.run(id, move || {
                    let turn = turns.lock().expect(NEVER_POISONED).for_switch();
                    turn.wait(|| false);
                    still_trusted()?;
                    git::undo_file(&folder, &path, seen)
                });
            }
            Request::StartTerminal { size } => {
                let chosen = Arc::clone(&self.chosen);
                let started = self.terminals.start(id, folder, size, chosen, SyncSender::clone(&self.send));
                if let Err(failure) = started {
                    self.files.run(id, || Err(failure));
                }
            }
            Request::Debug(request) => {
                if matches!(request, DebugRequest::Stop) {
                    self.starts_wanted = Arc::default();
                }
                // The next folder can be open by the time the debugger handles this request.
                let python = environment::choice(&self.chosen, "Python");
                let work = (id, folder, request, python, Arc::downgrade(&self.starts_wanted));
                self.debug.send(Some(work)).expect(WORKER_CRASHED);
            }
            Request::Language { at, ask } => {
                if let Err(failure) = self.language.ask(id, at, ask) {
                    self.files.run(id, || Err(failure));
                }
            }
            Request::RestartTool { name } => {
                self.language.restart(&name);
                self.files.run(id, || Ok(Response::Done));
            }
            Request::Environment { language } => {
                // Only the newest search counts. An older one may wait for a tool that hangs, and nobody reads its answer.
                mem::take(&mut self.stop_search).store(true, Relaxed);
                let (chosen, stop, send) = (Arc::clone(&self.chosen), Arc::clone(&self.stop_search), self.send.clone());
                let tell = move |event| drop(send.send(ToUi::Event(event)));
                let search = move || environment::offers(&language, &folder, &chosen, &|| stop.load(Relaxed), &tell);
                self.environments.run(id, search);
            }
            Request::ChooseEnvironment { language, choice } => {
                let mut chosen = self.chosen.lock().expect("no code panics while holding this lock");
                match choice {
                    Some(choice) => chosen.insert(language.clone(), choice),
                    None => chosen.remove(&language),
                };
                drop(chosen);
                self.language.chose(&language, &self.chosen);
                self.files.run(id, || Ok(Response::Done));
            }
            Request::History(request) => match &self.history {
                Some(history) => {
                    let writes = matches!(request, HistoryRequest::PutBack { .. });
                    let turn = writes.then(|| self.turn_to_write());
                    history.send(Work::Answer(id, request, turn)).expect(WORKER_CRASHED);
                }
                None => {
                    let reason = "no local history is recorded here".into();
                    self.files.run(id, || Err(Failure::Unsupported(reason)));
                }
            },
            _ => unreachable!("`request` passes on only these"),
        }
    }

    fn git_request(
        &mut self,
        id: u64,
        folder: PathBuf,
        request: GitRequest,
        still_trusted: impl Fn() -> Result<(), Failure> + Send + 'static,
    ) {
        let (said, tell) = (String::new(), self.teller());
        let not_done =
            Response::Remote { outcome: Outcome::NotDone { has_begun: false, was_stopped: true }, said: String::new() };
        let (worker, last, stopped) = match &request {
            GitRequest::Commit { .. } => {
                (&self.git, &mut self.last_change, Some(Response::CommitStopped { made: Some(false), said }))
            }
            GitRequest::Switch(_) => {
                let stopped = Response::Switched { switched: false, has_begun: false, said };
                (&self.git, &mut self.last_change, Some(stopped))
            }
            GitRequest::FastForward { .. } => (&self.git, &mut self.last_remote, Some(not_done)),
            GitRequest::Fetch { .. } | GitRequest::Push { .. } => {
                (&self.network, &mut self.last_remote, Some(not_done))
            }
            _ => (&self.git, &mut self.last_change, None),
        };
        let next = stopped.map(|stopped| last.replace(Next { id, stopped }));
        let (stop, turns) = (Arc::clone(&last.stop), Arc::clone(&self.turns));
        worker.run_unless_answered(id, move || {
            if let Some(next) = next {
                next.lock().expect(NEVER_POISONED).take()?;
            }
            let writes_files = matches!(request, GitRequest::Switch(_) | GitRequest::FastForward { .. });
            // Not before Git gets to it. It can be busy with a commit whose hook takes minutes, and no save waits for that.
            let turn = writes_files.then(|| turns.lock().expect(NEVER_POISONED).for_switch());
            turn.iter().for_each(|turn| turn.wait(|| stop.load(Relaxed)));
            Some(still_trusted().and_then(|()| git::run(&folder, request, &stop, &tell)))
        });
    }

    /// Tells every thread that no more work will come. The others notice when their queue is dropped here.
    fn stop(self) {
        // The window ends this backend also when the user takes their trust back, and that news does not always come through before.
        self.is_untrusted.store(true, Relaxed);
        // Whoever started us kills what is still there after a few seconds. A hook that is asked before that can tidy up.
        self.last_change.stop(&self.files);
        self.last_remote.stop(&self.files);
        self.stop_search.store(true, Relaxed);
        self.language.stop();
    }
}

/// Without this thread its requests would never be answered. The backend ends too, and the interface starts a new one.
const WORKER_CRASHED: &str = "a worker thread crashed";

/// Work of Git that the user can stop. Of each kind they can stop only the last one.
#[derive(Default)]
struct Stoppable {
    /// Until Git begins with it. Whoever takes it out answers the request.
    next: Arc<Mutex<Option<Next>>>,
    /// Stops it when set. Each has its own, so that a late stop never reaches the next one.
    stop: Arc<AtomicBool>,
}

/// What Git has not begun.
struct Next {
    id: u64,
    /// The answer if it is stopped now.
    stopped: Response,
}

impl Stoppable {
    fn replace(&mut self, next: Next) -> Arc<Mutex<Option<Next>>> {
        *self = Self { next: Arc::new(Mutex::new(Some(next))), stop: Arc::default() };
        Arc::clone(&self.next)
    }

    /// Git may hang with something else, so that this does not even begin. Its answer must not wait for that. So another worker gives it.
    fn stop(&self, other: &Worker) {
        self.stop.store(true, Relaxed);
        if let Some(Next { id, stopped }) = self.next.lock().expect(NEVER_POISONED).take() {
            other.run(id, || Ok(stopped));
        }
    }
}

/// `None` if the request has its answer already.
type Job = Box<dyn FnOnce() -> Option<Result<Response, Failure>> + Send>;

/// A thread that does one job after the other, and answers the request that each belongs to.
struct Worker {
    jobs: Sender<(u64, Job)>,
}

impl Worker {
    fn start(send: SyncSender<ToUi>) -> Self {
        let (jobs, queue) = mpsc::channel::<(u64, Job)>();
        thread::spawn(move || {
            for (id, job) in queue {
                if let Some(result) = job() {
                    // Sending fails only while the backend ends. Work already asked for, such as a save, is still finished.
                    let _ = send.send(ToUi::Response { id, result });
                }
            }
        });
        Self { jobs }
    }

    fn run(&self, id: u64, job: impl FnOnce() -> Result<Response, Failure> + Send + 'static) {
        self.run_unless_answered(id, || Some(job()));
    }

    fn run_unless_answered(&self, id: u64, job: impl FnOnce() -> Option<Result<Response, Failure>> + Send + 'static) {
        self.jobs.send((id, Box::new(job))).expect(WORKER_CRASHED);
    }
}
