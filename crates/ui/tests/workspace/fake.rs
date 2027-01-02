//! A backend whose every step is taken by the test, so that it can take them in any order.
//!
//! It keeps the rules of the real one. One worker reads files, one saves them, and one looks at what changed. Each does its work and
//! sends its messages in order, but nothing is said about the order between them. Its disk is a list of texts. Reading and saving
//! are done in the order asked, unless the test lets a save [overtake](Fake::let_save_overtake).
//!
//! A third worker is Git. It answers what the test has put into a [`Repo`]. A fourth is the local history, with the versions that the
//! test gave it.

use crate::screen::Screen;
use futures::channel::mpsc::{self, Sender};
use protocol::{
    Branch, ChangeKind, DebugRequest, Entry, Event, Failure, FileState, FileStatus, Followed, GitRequest,
    HistoryRequest, Hunk, HunkLine, LanguageAsk, LineChange, LineKind, Outbox, Place, Request, Response, Side,
    Snapshot, Stamp, SwitchTo, TerminalAction, ToBackend, ToUi, Version,
};
use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{MAIN_SEPARATOR_STR, Path};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{io, mem, thread};
use ui::Link;

pub const FOLDER: &str = if cfg!(windows) { "C:\\project" } else { "/project" };

/// The path of a file in the open folder. `name` can be `src/main.rs`.
pub fn path(name: &str) -> String {
    format!("{FOLDER}{MAIN_SEPARATOR_STR}{}", name.replace('/', MAIN_SEPARATOR_STR))
}

pub fn stamp(text: &str) -> Stamp {
    Stamp::of(text.as_bytes())
}

/// The backend and its disk. All clones are the same one.
#[derive(Clone, Default)]
pub struct Fake(Rc<RefCell<State>>);

#[derive(Default)]
pub struct State {
    /// The text of each file, by its path.
    pub disk: BTreeMap<String, String>,
    pub moved: Option<String>,
    /// The running backend. A test that takes it away before the interface starts another one can still speak for the old one.
    pub running: Option<Running>,
    /// How often the interface started a backend.
    pub starts: usize,
    /// Makes every start fail.
    pub cannot_start: bool,
    /// Every message from the interface, for all backends together.
    pub received: Vec<ToBackend>,
    /// Refuses all saves for this reason.
    pub save_failure: Option<Failure>,
    /// The names that Git ignores in every folder.
    pub ignored: BTreeSet<String>,
    /// Refuses to move anything to the trash for this reason.
    pub trash_failure: Option<Failure>,
    /// Refuses to say what is at a path.
    pub identity_failure: Option<Failure>,
    /// What each file held when the interface was last told its text.
    pub told: BTreeMap<String, String>,
    /// The path and the text of each file that a save replaced.
    pub overwritten: Vec<(String, String)>,
    /// Every text that a save has put into a file, or found there already.
    pub saved: BTreeSet<String>,
    /// What Git says. `None` if the folder is in no repository.
    pub repo: Option<Repo>,
    /// Lets all requests to Git wait, as behind a commit with a slow hook.
    pub git_waits: bool,
    /// The numbers of the requests for all files, if the test answers them itself.
    pub walks: Option<Vec<u64>>,
    /// What the local history has of each file, by its path and the oldest first: when it was recorded, and the text.
    pub history: BTreeMap<String, Vec<(u64, String)>>,
    /// What the local history says before it looks at that, each to one question.
    pub history_says: VecDeque<Result<Response, Failure>>,
    /// Lets all questions to the local history wait, as during the first recording of a large folder.
    pub history_waits: bool,
    /// How much room the local history says it takes.
    pub history_bytes: u64,
    /// What the local history was told to leave out.
    pub left_out: Vec<String>,
    /// The paths of the files that a link leads to by now.
    pub links: BTreeSet<String>,
    /// What runs in the terminals beside the shells.
    pub programs: Vec<(u64, String)>,
    /// Lets the question for these programs wait for ever.
    pub is_stuck: bool,
}

#[derive(Clone, Default)]
pub struct Repo {
    pub branch: String,
    /// The remote branch that the current one follows.
    pub follows: Option<Followed>,
    pub files: Vec<FileStatus>,
    /// The lines that changed in each file, by its path.
    pub changed_lines: BTreeMap<String, Vec<LineChange>>,
    /// What the last commit has of each file, and what is staged of it.
    pub last_commit: BTreeMap<String, String>,
    pub index: BTreeMap<String, String>,
    /// What changed in each file, by its path and whether that is staged.
    pub diffs: BTreeMap<(String, bool), Vec<Hunk>>,
    /// The names of the files that cannot be moved.
    pub stuck: BTreeSet<String>,
    /// The messages of all commits.
    pub commits: Vec<String>,
    pub branches: Vec<Branch>,
    /// Every switch that was asked for.
    pub switches: Vec<SwitchTo>,
    /// Why Git does not switch.
    pub refusal: Option<String>,
    /// Git says this to everything.
    pub failure: Option<Failure>,
}

/// Makes a hunk from lines that start with ` `, `+` or `-`, as Git writes them. A line with a `\` says that the one above it does not
/// end.
pub fn hunk(old_start: u32, new_start: u32, text: &str) -> Hunk {
    let mut lines: Vec<HunkLine> = Vec::new();
    for line in text.split('\n') {
        let kind = match &line[..1] {
            "+" => LineKind::Added,
            "-" => LineKind::Removed,
            "\\" => {
                lines.last_mut().unwrap().ends = false;
                continue;
            }
            _ => LineKind::Context,
        };
        lines.push(HunkLine { kind, text: line[1..].into(), ends: true });
    }
    Hunk { old_start, new_start, lines }
}

pub struct Running {
    outbox: Arc<Outbox>,
    send: Sender<ToUi>,
    /// What the file worker has to do.
    file_work: VecDeque<(u64, Request)>,
    /// The questions for a language server, until the test answers them.
    questions: VecDeque<(u64, Place, LanguageAsk)>,
    /// What the debugger was asked, until the test answers it.
    debugging: VecDeque<(u64, DebugRequest)>,
    git_work: VecDeque<(u64, Request)>,
    /// What goes over the network, and the second half of a pull, until the test answers it.
    remote_work: VecDeque<(u64, GitRequest)>,
    history_work: VecDeque<(u64, HistoryRequest)>,
    /// What the watcher has to look at. `None` until a folder is open.
    changed: Option<BTreeSet<String>>,
    /// Each with the path that it is about.
    from_files: VecDeque<(String, ToUi)>,
    from_watcher: VecDeque<ToUi>,
}

impl Fake {
    pub fn with_files(files: &[(&str, &str)]) -> Self {
        let fake = Self::default();
        fake.state().disk = files.iter().map(|(name, text)| (path(name), (*text).into())).collect();
        fake
    }

    pub fn state(&self) -> RefMut<'_, State> {
        self.0.borrow_mut()
    }

    /// Opens a window that uses this backend, and says that the folder is trusted. All tabs of the last time are there again.
    pub fn open(&self, state_dir: &Path) -> Screen {
        let mut screen = Screen::open(self.connect(), state_dir, FOLDER);
        if screen.sees("button:Trust") {
            screen.click("button:Trust");
        }
        self.work(&mut screen);
        if state_dir.join("folders.json").exists() {
            self.bring_back(&mut screen);
        }
        screen
    }

    /// Does everything there is to do, until all tabs of the last time are there again. Before that, a thread writes to the real disk.
    pub fn bring_back(&self, screen: &mut Screen) {
        let start = Instant::now();
        self.work(screen);
        while !screen.cx.read(|cx| screen.workspace.read(cx).is_back(cx)) {
            assert!(start.elapsed().as_secs() < 60, "the tabs never came back");
            thread::sleep(Duration::from_millis(1));
            self.work(screen);
        }
    }

    pub fn connect(&self) -> impl Fn() -> io::Result<Link> + 'static {
        let state = self.0.clone();
        move || {
            let mut state = state.borrow_mut();
            state.starts += 1;
            if state.cannot_start {
                return Err(io::Error::other("no such program"));
            }
            let (send, receive) = mpsc::channel(1000);
            let outbox = Arc::new(Outbox::new());
            state.running = Some(Running {
                outbox: outbox.clone(),
                send,
                file_work: VecDeque::new(),
                questions: VecDeque::new(),
                debugging: VecDeque::new(),
                git_work: VecDeque::new(),
                remote_work: VecDeque::new(),
                history_work: VecDeque::new(),
                changed: None,
                from_files: VecDeque::new(),
                from_watcher: VecDeque::new(),
            });
            Ok(Link { outbox, receive })
        }
    }

    /// Does everything there is to do, until nobody has anything left to say.
    pub fn work(&self, screen: &mut Screen) {
        self.work_with(|| screen.cx.run_until_parked());
    }

    /// The same, for a window that is not a [`Screen`]. `let_work` lets the interface do everything it can.
    pub fn work_with(&self, mut let_work: impl FnMut()) {
        let_work();
        let mut steps = 0;
        while self.take_messages()
            | self.do_file_work()
            | self.do_git_work()
            | self.do_history_work()
            | self.look_for_changes()
            | self.tell(true)
            | self.tell(false)
        {
            let_work();
            steps += 1;
            assert!(steps < 5000, "the window and the backend never come to rest");
        }
    }

    /// Takes what the interface has sent. Returns whether there was anything, like each of these steps.
    pub fn take_messages(&self) -> bool {
        const LAST: ToBackend = ToBackend::Close { path: String::new() };
        let mut state = self.state();
        let State { running: Some(running), disk, walks, programs, is_stuck, ignored, .. } = &mut *state else {
            return false;
        };
        // `next` waits if there is nothing, so this makes sure that there is something.
        running.outbox.push(LAST);
        let mut received = Vec::new();
        while let Some(message) = running.outbox.next().filter(|message| *message != LAST) {
            if let ToBackend::Request { id, body } = &message {
                if matches!(body, Request::OpenFolder { .. }) {
                    running.changed = Some(BTreeSet::new());
                    running.from_watcher.push_back(ToUi::Response { id: *id, result: Ok(Response::Done) });
                } else if let (Request::ListFiles { .. }, Some(walks)) = (body, &mut *walks) {
                    walks.push(*id);
                } else if let Request::ListFiles { path } = body {
                    let inside = disk.keys().filter_map(|file| Path::new(file).strip_prefix(path).ok());
                    let paths = inside.map(|file| file.to_str().unwrap().replace(MAIN_SEPARATOR_STR, "/")).collect();
                    let done = ToUi::Response { id: *id, result: Ok(Response::Paths { more: false, left_out: 0 }) };
                    running.from_watcher.extend([ToUi::Event(Event::Paths { id: *id, paths }), done]);
                } else if matches!(body, Request::Ignored { .. }) {
                    let result = Ok(Response::Ignored(ignored.clone()));
                    running.from_watcher.push_back(ToUi::Response { id: *id, result });
                } else if let Request::Indentation { path: file } = body {
                    // Only the rules in the open folder itself.
                    let rules = disk.get(&path(".editorconfig")).map_or("", String::as_str);
                    let below = file[FOLDER.len() + 1..].replace(MAIN_SEPARATOR_STR, "/");
                    let found = backend::indentation([(rules, below.as_str())].into_iter());
                    let result = Ok(Response::Indentation(found));
                    running.from_watcher.push_back(ToUi::Response { id: *id, result });
                } else if let Request::Language { at, ask } = body {
                    running.questions.push_back((*id, at.clone(), ask.clone()));
                } else if let Request::Debug(request) = body {
                    running.debugging.push_back((*id, request.clone()));
                } else if let Request::Git(
                    request @ (GitRequest::Fetch { .. } | GitRequest::FastForward { .. } | GitRequest::Push { .. }),
                ) = body
                {
                    running.remote_work.push_back((*id, request.clone()));
                } else if matches!(body, Request::Git(_) | Request::UndoFile { .. }) {
                    running.git_work.push_back((*id, body.clone()));
                } else if let Request::History(request) = body {
                    running.history_work.push_back((*id, request.clone()));
                } else if matches!(
                    body,
                    Request::Environment { .. }
                        | Request::ChooseEnvironment { .. }
                        | Request::RestartTool { .. }
                        | Request::StartTerminal { .. }
                        | Request::Search { .. }
                ) {
                    // The test answers, see `respond`.
                } else if let Request::Running { terminals } = body {
                    let programs = programs.iter().filter(|(terminal, _)| terminals.contains(terminal)).cloned();
                    let result = Ok(Response::Running { programs: programs.collect() });
                    let answer = ToUi::Response { id: *id, result };
                    running.from_watcher.extend((!*is_stuck).then_some(answer));
                } else if [Request::StopGit, Request::StopRemote].contains(body) {
                    let _ = running.send.try_send(ToUi::Response { id: *id, result: Ok(Response::Done) });
                } else {
                    running.file_work.push_back((*id, body.clone()));
                }
            }
            received.push(message);
        }
        let any = !received.is_empty();
        state.received.extend(received);
        any
    }

    /// Reads or writes one file.
    pub fn do_file_work(&self) -> bool {
        let state = &mut *self.state();
        let Some((id, request)) = state.running.as_mut().and_then(|running| running.file_work.pop_front()) else {
            return false;
        };
        let (path, result) = match request {
            Request::CheckJavaScript { path, .. } if !state.disk.contains_key(&path) => {
                state.change(path.clone(), Some(protocol::JSCONFIG.into()));
                (path, Ok(Response::Done))
            }
            Request::Create { path, .. } if !state.disk.contains_key(&path) => {
                state.change(path.clone(), Some(String::new()));
                (path, Ok(Response::Done))
            }
            Request::Move { from, to, .. } if state.disk.contains_key(&from) && !state.disk.contains_key(&to) => {
                let moving = Event::Moving { id, identity: "original".into() };
                state.running.as_mut().unwrap().from_files.push_back((from.clone(), ToUi::Event(moving)));
                let text = state.disk[&from].clone();
                state.change(from, None);
                state.change(to.clone(), Some(text));
                state.moved = Some(to.clone());
                (to, Ok(Response::Done))
            }
            Request::Trash { path, identity } => {
                let is_same = state.identity(&path) == Ok(Response::Identity(Some(identity)));
                let result = if is_same { state.trash(&path) } else { Err(Failure::Failed("it was replaced".into())) };
                (path, result)
            }
            Request::Identity { path } => {
                let identity = state.identity(&path);
                (path, identity)
            }
            Request::CheckMove { from, to } => {
                let identity = if !state.inside(&from).is_empty() || state.inside(&to).is_empty() {
                    Err(Failure::Stale)
                } else {
                    state.identity(&to)
                };
                (to, identity)
            }
            Request::CheckJavaScript { path, .. } | Request::Create { path, .. } | Request::Move { to: path, .. } => {
                (path, Err(Failure::Conflict))
            }
            Request::ReadDir { path } => (path.clone(), list(&state.disk, &path)),
            Request::ReadFile { path } => (path.clone(), state.read(&path)),
            Request::Save { snapshot, expected } => (snapshot.path.clone(), state.save(snapshot, expected)),
            other => panic!("nothing asks for this yet: {other:?}"),
        };
        state.running.as_mut().unwrap().from_files.push_back((path, ToUi::Response { id, result }));
        true
    }

    /// Asks Git one thing, and says at once what it answered.
    pub fn do_git_work(&self) -> bool {
        let state = &mut *self.state();
        let Some(running) = state.running.as_mut().filter(|_| !state.git_waits) else { return false };
        let Some((id, request)) = running.git_work.pop_front() else { return false };
        let result = match (&mut state.repo, request) {
            (Some(_), Request::UndoFile { path, seen }) => state.undo_file(path, seen),
            (Some(repo), request) => repo.answer(request, &state.disk),
            (None, Request::Git(GitRequest::ChangedLines { .. })) => {
                Ok(Response::ChangedLines { stamp: None, changes: Vec::new() })
            }
            _ => Err(no_repository()),
        };
        let _ = state.running.as_mut().unwrap().send.try_send(ToUi::Response { id, result });
        true
    }

    /// Asks the local history one thing, and says at once what it answered. A version is known by its time.
    pub fn do_history_work(&self) -> bool {
        let state = &mut *self.state();
        let Some(running) = state.running.as_mut().filter(|_| !state.history_waits) else { return false };
        let Some((id, request)) = running.history_work.pop_front() else { return false };
        if request == HistoryRequest::Kept {
            let kept = Response::Kept { bytes: state.history_bytes, left_out: state.left_out.clone() };
            let _ = running.send.try_send(ToUi::Response { id, result: Ok(kept) });
            return true;
        }
        if let HistoryRequest::Keep { path, .. } = &request {
            let text = state.disk[path].clone();
            state.history.entry(path.clone()).or_default().push((0, text));
        }
        let kept = |path: &str| state.history.get(path).into_iter().flatten();
        let (mut put_back, mut cleared) = (None, false);
        let result = state.history_says.pop_front().unwrap_or_else(|| match request {
            HistoryRequest::Versions { path, text } => {
                let others = kept(&path).rev().filter(|(_, kept)| Some(kept) != text.as_ref());
                let version =
                    |(time, _): &(u64, String)| Version { at: time.to_string(), time: *time, path: path.clone() };
                Ok(Response::Versions(others.map(version).collect()))
            }
            HistoryRequest::Read { at, path } => match kept(&path).find(|(time, _)| time.to_string() == at) {
                Some((_, text)) if text == NOT_TEXT => Err(Failure::Unsupported("only text can be opened".into())),
                Some((_, text)) => Ok(Response::File { text: text.clone(), stamp: stamp(text), through_link: false }),
                None => Err(Failure::Unsupported("it is no longer kept".into())),
            },
            // Whatever is kept of a file that is not on the disk. The time of its last version is when it went.
            HistoryRequest::Deleted => {
                let gone = state.history.iter().filter(|(path, _)| !state.disk.contains_key(*path));
                let last = gone.filter_map(|(path, kept)| Some((path, kept.last()?.0)));
                let mut versions: Vec<_> =
                    last.map(|(path, time)| Version { at: time.to_string(), time, path: path.clone() }).collect();
                versions.sort_by_key(|version| std::cmp::Reverse(version.time));
                Ok(Response::Versions(versions))
            }
            HistoryRequest::PutBack { at, path } => {
                let text = kept(&path).find(|(time, _)| time.to_string() == at).map(|(_, text)| text.clone());
                put_back = text.filter(|_| !state.disk.contains_key(&path)).map(|text| (path, text));
                let refusal = || Failure::Unsupported("something has its name by now".into());
                put_back.as_ref().map(|_| Response::Done).ok_or_else(refusal)
            }
            HistoryRequest::LeaveOut { path, leave } => {
                state.left_out.retain(|out| *out != path);
                state.left_out.extend(leave.then_some(path));
                Ok(Response::Done)
            }
            HistoryRequest::Clear { leaving_out } => {
                state.left_out.extend(leaving_out);
                cleared = true;
                Ok(Response::Done)
            }
            HistoryRequest::Keep { path, stamp: asked } => {
                let is_same = kept(&path).next_back().is_some_and(|(_, text)| stamp(text) == asked);
                if is_same { Ok(Response::Done) } else { Err(Failure::Stale) }
            }
            HistoryRequest::Kept => unreachable!("it was answered above"),
        });
        let _ = running.send.try_send(ToUi::Response { id, result });
        if let Some((path, text)) = put_back {
            state.change(path, Some(text));
        }
        if cleared {
            state.history.clear();
        }
        true
    }

    /// Whether the interface has asked for the end of a commit.
    pub fn is_told_to_stop(&self) -> bool {
        self.take_messages();
        let is_stop = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::StopGit, .. });
        self.state().received.iter().any(is_stop)
    }

    /// Ends the commit that Git is busy with, because the user has stopped it.
    pub fn stop_commit(&self, made: Option<bool>, said: &str, screen: &mut Screen) {
        assert!(self.is_told_to_stop());
        {
            let state = &mut *self.state();
            let running = state.running.as_mut().unwrap();
            let (id, commit) = running.git_work.pop_front().unwrap();
            assert!(matches!(commit, Request::Git(GitRequest::Commit { .. })));
            if made == Some(true) {
                state.repo.as_mut().unwrap().answer(commit, &state.disk).unwrap();
            }
            let result = Ok(Response::CommitStopped { made, said: said.into() });
            running.send.try_send(ToUi::Response { id, result }).unwrap();
            state.git_waits = false;
        }
        self.settle(screen);
    }

    /// Ends the switch that Git is busy with.
    pub fn end_switch(&self, result: Result<Response, Failure>, screen: &mut Screen) {
        self.take_messages();
        {
            let state = &mut *self.state();
            let running = state.running.as_mut().unwrap();
            let (id, switch) = running.git_work.pop_front().unwrap();
            assert!(matches!(switch, Request::Git(GitRequest::Switch(_))));
            running.send.try_send(ToUi::Response { id, result }).unwrap();
            state.git_waits = false;
        }
        self.settle(screen);
    }

    /// Answers a fetch, a push or the second half of a pull.
    #[track_caller]
    pub fn end_remote(&self, asked: GitRequest, result: Result<Response, Failure>, screen: &mut Screen) {
        self.work(screen);
        let (id, request) = self.state().running.as_mut().unwrap().remote_work.pop_front().unwrap();
        assert_eq!(request, asked);
        self.respond(id, result);
        self.settle(screen);
    }

    /// Changes what Git says, and lets the window know that something has changed.
    pub fn change_repo(&self, screen: &mut Screen, change: impl FnOnce(&mut Repo)) {
        change(self.state().repo.get_or_insert_default());
        self.say(Event::GitChanged, screen);
        self.settle(screen);
    }

    /// Does everything there is to do, also what waits for a pause.
    pub fn settle(&self, screen: &mut Screen) {
        for _ in 0..2 {
            self.work(screen);
            screen.wait(100);
        }
        self.work(screen);
    }

    /// Looks at each file that changed, and notes what to say about it.
    pub fn look_for_changes(&self) -> bool {
        let state = &mut *self.state();
        let Some(running) = &mut state.running else { return false };
        let Some(changed) = &mut running.changed else { return false };
        let changed = std::mem::take(changed);
        let any = !changed.is_empty();
        for path in changed {
            let folder = Path::new(&path).parent().unwrap().to_str().unwrap().into();
            running.from_watcher.push_back(ToUi::Event(Event::DirChanged { path: folder }));
            let stamp = state.disk.get(&path).map(|text| stamp(text));
            running.from_watcher.push_back(ToUi::Event(Event::FileChanged { path, stamp }));
        }
        any
    }

    /// Gives the interface the next message of the file worker or of the watcher.
    pub fn tell(&self, of_files: bool) -> bool {
        let state = &mut *self.state();
        let Some(running) = &mut state.running else { return false };
        let message = if of_files {
            let Some((path, message)) = running.from_files.pop_front() else { return false };
            if let ToUi::Response { result: Ok(Response::File { text, .. }), .. } = &message {
                state.told.insert(path, text.clone());
            }
            message
        } else {
            let Some(message) = running.from_watcher.pop_front() else { return false };
            message
        };
        // It fails if the window was closed.
        let _ = running.send.try_send(message);
        true
    }

    /// Lets the next save be done, or the last one be answered, before everything that was to be read. Returns whether there was any.
    pub fn let_save_overtake(&self) -> bool {
        fn overtake<T>(queue: &mut VecDeque<T>, is_save: impl Fn(&T) -> bool) -> bool {
            let Some(index) = queue.iter().position(is_save).filter(|index| *index > 0) else { return false };
            let save = queue.remove(index).unwrap();
            queue.push_front(save);
            true
        }
        let mut state = self.state();
        let Some(running) = &mut state.running else { return false };
        let is_answer = |message: &ToUi| matches!(message, ToUi::Response { result: Ok(Response::Saved { .. }), .. });
        overtake(&mut running.file_work, |(_, request)| matches!(request, Request::Save { .. }))
            | overtake(&mut running.from_files, |(_, message)| is_answer(message))
    }

    /// What the file worker is about to say comes in the opposite order. The real one never does this, but nothing promises that.
    pub fn turn_answers_around(&self) {
        self.state().running.as_mut().unwrap().from_files.make_contiguous().reverse();
    }

    /// Sends news as it is, true or not.
    pub fn say(&self, event: Event, screen: &mut Screen) {
        self.send(event);
        screen.cx.run_until_parked();
    }

    /// The same, for a window that is not a [`Screen`].
    pub fn send(&self, event: Event) {
        self.state().running.as_mut().unwrap().send.try_send(ToUi::Event(event)).unwrap();
    }

    /// Answers a request for all files.
    pub fn list(&self, id: u64, paths: &[&str], result: Result<Response, Failure>, screen: &mut Screen) {
        self.say(Event::Paths { id, paths: paths.iter().map(|path| path.to_string()).collect() }, screen);
        self.state().running.as_mut().unwrap().send.try_send(ToUi::Response { id, result }).unwrap();
        screen.cx.run_until_parked();
    }

    /// The questions for a language server that were not answered yet.
    pub fn questions(&self) -> Vec<(Place, LanguageAsk)> {
        self.take_messages();
        let state = self.state();
        state
            .running
            .iter()
            .flat_map(|running| &running.questions)
            .map(|(_, at, ask)| (at.clone(), ask.clone()))
            .collect()
    }

    /// Answers the first of them.
    #[track_caller]
    pub fn answer(&self, result: Result<Response, Failure>, screen: &mut Screen) {
        self.send_answer(result);
        screen.cx.run_until_parked();
    }

    /// Answers the last of them.
    #[track_caller]
    pub fn answer_newest(&self, result: Result<Response, Failure>, screen: &mut Screen) {
        self.take_messages();
        self.state().running.as_mut().unwrap().questions.rotate_right(1);
        self.answer(result, screen);
    }

    /// Like [`Self::answer`], for a window that is not a [`Screen`].
    #[track_caller]
    pub fn send_answer(&self, result: Result<Response, Failure>) {
        self.take_messages();
        let id = self.state().running.as_mut().unwrap().questions.pop_front().expect("nothing was asked").0;
        self.state().running.as_mut().unwrap().send.try_send(ToUi::Response { id, result }).unwrap();
    }

    /// What the debugger was asked and has not answered yet.
    pub fn debugging(&self) -> Vec<DebugRequest> {
        self.take_messages();
        let state = self.state();
        state.running.iter().flat_map(|running| &running.debugging).map(|(_, request)| request.clone()).collect()
    }

    /// Answers the first of them.
    #[track_caller]
    pub fn answer_debugging(&self, result: Result<Response, Failure>, screen: &mut Screen) {
        self.send_from_debugger(result);
        screen.cx.run_until_parked();
    }

    /// The same, for a window that is not a [`Screen`].
    #[track_caller]
    pub fn send_from_debugger(&self, result: Result<Response, Failure>) {
        self.take_messages();
        let id = self.state().running.as_mut().unwrap().debugging.pop_front().expect("nothing was asked").0;
        self.state().running.as_mut().unwrap().send.try_send(ToUi::Response { id, result }).unwrap();
    }

    /// The numbers of all terminals that were asked for, in order.
    pub fn terminals(&self) -> Vec<u64> {
        self.take_messages();
        let start = |message: &ToBackend| match message {
            ToBackend::Request { id, body: Request::StartTerminal { .. } } => Some(*id),
            _ => None,
        };
        self.state().received.iter().filter_map(start).collect()
    }

    /// What a terminal was told, except how much of its output has been read.
    pub fn told(&self, terminal: u64) -> Vec<TerminalAction> {
        self.take_messages();
        let told = |message: &ToBackend| match message {
            ToBackend::Terminal { action: TerminalAction::Parsed { .. }, .. } => None,
            ToBackend::Terminal { id, action } if *id == terminal => Some(action.clone()),
            _ => None,
        };
        self.state().received.iter().filter_map(told).collect()
    }

    /// Answers a request by its number.
    #[track_caller]
    pub fn respond(&self, id: u64, result: Result<Response, Failure>) {
        self.state().running.as_mut().unwrap().send.try_send(ToUi::Response { id, result }).unwrap();
    }

    /// Another program writes a file, or deletes it.
    pub fn write(&self, name: &str, text: Option<&str>) {
        self.state().change(path(name), text.map(String::from));
    }

    pub fn read(&self, name: &str) -> Option<String> {
        self.state().disk.get(&path(name)).cloned()
    }

    /// The queue of the running backend.
    pub fn outbox(&self) -> Arc<Outbox> {
        self.state().running.as_ref().unwrap().outbox.clone()
    }

    /// The backend dies. What it had not said yet is lost.
    pub fn end(&self, screen: &mut Screen) {
        self.state().running = None;
        screen.cx.run_until_parked();
    }

    /// The saves that were asked for, in order.
    pub fn saves(&self) -> Vec<(Snapshot, Option<Stamp>)> {
        self.take_messages();
        let of_save = |message: &ToBackend| match message {
            ToBackend::Request { body: Request::Save { snapshot, expected }, .. } => {
                Some((snapshot.clone(), *expected))
            }
            _ => None,
        };
        self.state().received.iter().filter_map(of_save).collect()
    }
}

impl State {
    fn read(&self, path: &str) -> Result<Response, Failure> {
        match self.disk.get(path) {
            Some(text) if is_large(text) => Ok(Response::Start { text: LARGE.into(), stamp: stamp(text) }),
            Some(text) if text == NOT_TEXT => Err(Failure::Unsupported("only text can be opened".into())),
            Some(text) => {
                Ok(Response::File { text: text.clone(), stamp: stamp(text), through_link: self.links.contains(path) })
            }
            None => Err(Failure::Failed(format!("{path}: no such file"))),
        }
    }

    fn save(&mut self, snapshot: Snapshot, expected: Option<Stamp>) -> Result<Response, Failure> {
        let Snapshot { path, version, text } = snapshot;
        if let Some(failure) = &self.save_failure {
            return Err(failure.clone());
        }
        let old = self.disk.get(&path).cloned();
        if old.as_deref().is_some_and(is_large) {
            return Err(Failure::Failed("the file has grown past the size".into()));
        }
        let saved = Ok(Response::Saved { version, stamp: stamp(&text) });
        if old.as_ref() != Some(&text) && old.as_deref().map(stamp) != expected {
            return Err(Failure::Conflict);
        }
        self.saved.insert(text.clone());
        if old.as_ref() == Some(&text) {
            return saved;
        }
        self.overwritten.extend(old.map(|old| (path.clone(), old)));
        // The watcher also sees the temporary file come and go.
        let name = Path::new(&path).file_name().unwrap().to_str().unwrap();
        let temporary = Path::new(&path).with_file_name(protocol::temporary_save_name(name, 0));
        self.change(temporary.to_str().unwrap().into(), None);
        self.change(path, Some(text));
        saved
    }

    /// Makes a file as it is staged, if it and that are still what the user has seen.
    fn undo_file(&mut self, path: String, seen: Option<FileState>) -> Result<Response, Failure> {
        let repo = self.repo.as_mut().expect("only then this is asked");
        let staged = repo.index.get(&path).ok_or(Failure::Unsupported("Git does not follow it yet".into()))?;
        let now = FileState {
            file: self.disk.get(&path).map(|text| stamp(text)),
            changes: stamp(staged),
            is_staged: repo.files.iter().any(|file| file.path == path && file.staged.is_some()),
            is_text: !staged.contains('\0'),
        };
        let Some(seen) = seen else { return Ok(Response::ToUndo(now)) };
        if seen != now {
            return Err(Failure::Stale);
        }
        let text = staged.clone();
        repo.files.iter_mut().filter(|file| file.path == path).for_each(|file| file.unstaged = None);
        repo.files.retain(|file| file.staged.is_some() || file.unstaged.is_some());
        self.change(path, Some(text));
        Ok(Response::Done)
    }

    /// The files at this path and below it.
    fn inside(&self, path: &str) -> Vec<String> {
        self.disk.keys().filter(|file| Path::new(file).starts_with(path)).cloned().collect()
    }

    /// Enough to tell a file from a folder that took its place.
    fn identity(&self, path: &str) -> Result<Response, Failure> {
        if let Some(failure) = &self.identity_failure {
            return Err(failure.clone());
        }
        let identity = match self.disk.contains_key(path) {
            _ if self.moved.as_deref() == Some(path) => Some("original"),
            true => Some("file"),
            false => (!self.inside(path).is_empty()).then_some("folder"),
        };
        Ok(Response::Identity(identity.map(String::from)))
    }

    fn trash(&mut self, path: &str) -> Result<Response, Failure> {
        if let Some(failure) = &self.trash_failure {
            return Err(failure.clone());
        }
        for file in self.inside(path) {
            self.change(file, None);
        }
        Ok(Response::Done)
    }

    fn change(&mut self, path: String, text: Option<String>) {
        if let Some(changed) = self.running.as_mut().and_then(|running| running.changed.as_mut()) {
            changed.insert(path.clone());
        }
        match text {
            Some(text) => self.disk.insert(path, text),
            None => self.disk.remove(&path),
        };
    }
}

/// What the backend says about a folder that is in no repository.
pub fn no_repository() -> Failure {
    Failure::Unsupported(format!("{FOLDER} is not in a Git repository."))
}

impl Repo {
    /// What a commit would depend on.
    fn stamp(&self) -> Stamp {
        let staged: Vec<_> = self.files.iter().filter(|file| file.staged.is_some()).map(|file| &file.path).collect();
        let hunks: Vec<_> =
            self.diffs.iter().filter(|((_, is_staged), hunks)| *is_staged && !hunks.is_empty()).collect();
        stamp(&format!("{} {} {staged:?} {hunks:?}", self.branch, self.commits.len()))
    }

    /// Moves all of a file to the other side. Doing it twice is harmless.
    fn move_file(&mut self, path: &str, side: Side) {
        let moved = mem::take(self.hunks(path, side));
        self.hunks(path, if side == Side::Staged { Side::Unstaged } else { Side::Staged }).extend(moved);
        for file in self.files.iter_mut().filter(|file| file.path == path) {
            match side {
                Side::Unstaged => {
                    let moved = file.unstaged.take().map(|kind| match kind {
                        ChangeKind::Untracked => ChangeKind::Added,
                        ChangeKind::Conflicted => ChangeKind::Modified,
                        kind => kind,
                    });
                    file.staged = moved.or(file.staged);
                }
                Side::Staged => {
                    let moved = file.staged.take();
                    let is_new = moved == Some(ChangeKind::Added);
                    file.unstaged = if is_new { Some(ChangeKind::Untracked) } else { moved }.or(file.unstaged);
                }
            }
        }
    }

    fn answer(&mut self, request: Request, disk: &BTreeMap<String, String>) -> Result<Response, Failure> {
        let Request::Git(request) = request else { unreachable!("Git was asked {request:?}") };
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        match request {
            GitRequest::Status => {
                let (branch, follows, files) = (self.branch.clone(), self.follows.clone(), self.files.clone());
                Ok(Response::Status { branch, follows, files, stamp: self.stamp() })
            }
            GitRequest::ChangedLines { path } => Ok(Response::ChangedLines {
                stamp: disk.get(&path).map(|text| stamp(text)),
                changes: self.changed_lines.get(&path).cloned().unwrap_or_default(),
            }),
            GitRequest::LastCommit { path } => {
                let text = self.last_commit.get(&path).cloned();
                let text = text.ok_or(Failure::Unsupported("it is not in the last commit".into()))?;
                Ok(Response::File { stamp: stamp(&text), text, through_link: false })
            }
            GitRequest::ApplyFiles { paths, side, solved } => {
                let is_in_conflict = |file: &&FileStatus| file.unstaged == Some(ChangeKind::Conflicted);
                let mut conflicts = self.files.iter().filter(is_in_conflict).map(|file| &file.path);
                if !solved && conflicts.any(|path| paths.contains(path)) {
                    return Err(Failure::Failed("clash is in conflict by now".into()));
                }
                let (stuck, paths): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| self.stuck.contains(path));
                paths.iter().for_each(|path| self.move_file(path, side));
                Ok(Response::LeftOut(stuck.into_iter().map(|path| (path, "Git ignores it".into())).collect()))
            }
            GitRequest::ApplyFile { path, side, diff } => {
                if stamp(&format!("{:?}", self.hunks(&path, side))) != diff {
                    return Err(Failure::Stale);
                }
                self.move_file(&path, side);
                Ok(Response::Done)
            }
            GitRequest::Diff { path, side } => {
                let hunks = self.hunks(&path, side).clone();
                Ok(Response::Diff { stamp: stamp(&format!("{hunks:?}")), hunks })
            }
            GitRequest::ApplyLines { path, side, diff, old, new } => {
                let own = self.hunks(&path, side);
                if stamp(&format!("{own:?}")) != diff {
                    return Err(Failure::Stale);
                }
                // To take a part of a change apart is the work of the real one. Here the rest of that change goes along.
                let is_chosen = |hunk: &Hunk| {
                    let (mut next_old, mut next_new) = (hunk.old_start, hunk.new_start);
                    hunk.lines.iter().any(|line| {
                        let (is_old, is_new) = (line.kind != LineKind::Added, line.kind != LineKind::Removed);
                        let is_chosen = !is_new && old.contains(&next_old) || !is_old && new.contains(&next_new);
                        (next_old, next_new) = (next_old + u32::from(is_old), next_new + u32::from(is_new));
                        is_chosen
                    })
                };
                let moved: Vec<_> = own.extract_if(.., |hunk| is_chosen(hunk)).collect();
                let is_empty = own.is_empty();
                let other = if side == Side::Staged { Side::Unstaged } else { Side::Staged };
                self.hunks(&path, other).extend(moved);
                let file = self.files.iter_mut().find(|file| file.path == path).expect("only what changed is moved");
                let (from, to) = match side {
                    Side::Unstaged => (&mut file.unstaged, &mut file.staged),
                    Side::Staged => (&mut file.staged, &mut file.unstaged),
                };
                *to = *from;
                from.take_if(|_| is_empty);
                Ok(Response::Done)
            }
            GitRequest::Branches => Ok(Response::Branches(self.branches.clone())),
            GitRequest::Switch(to) => {
                self.switches.push(to.clone());
                if let Some(said) = self.refusal.clone() {
                    return Ok(Response::Switched { switched: false, has_begun: false, said });
                }
                let (SwitchTo::Local(name) | SwitchTo::Remote(name) | SwitchTo::New(name)) = to;
                self.branch = name;
                Ok(Response::Switched { switched: true, has_begun: true, said: String::new() })
            }
            GitRequest::Commit { seen, .. } if seen != self.stamp() => Err(Failure::Stale),
            GitRequest::Commit { message, .. } => {
                self.diffs.retain(|(_, is_staged), _| !is_staged);
                self.files.iter_mut().for_each(|file| file.staged = None);
                self.files.retain(|file| file.unstaged.is_some());
                self.commits.push(message);
                Ok(Response::Done)
            }
            _ => unreachable!("the test answers, see `end_remote`"),
        }
    }

    pub fn hunks(&mut self, path: &str, side: Side) -> &mut Vec<Hunk> {
        self.diffs.entry((path.into(), side == Side::Staged)).or_default()
    }
}

/// The content of a file that the backend refuses to open.
pub const NOT_TEXT: &str = "not text";

/// This has exactly the size of the largest document. If a file has more behind it, only this much of it is read.
pub const LARGE: &str = "large file\n";

fn is_large(text: &str) -> bool {
    text.starts_with(LARGE) && text != LARGE
}

/// Folders first, then files, each by name. A folder without files does not exist, except the open one.
fn list(disk: &BTreeMap<String, String>, folder: &str) -> Result<Response, Failure> {
    let mut entries = BTreeSet::new();
    for path in disk.keys().filter_map(|path| Path::new(path).strip_prefix(folder).ok()) {
        let mut parts = path.components().map(|part| part.as_os_str().to_str().unwrap().to_owned());
        let name = parts.next().unwrap();
        let is_file = parts.next().is_none();
        entries.insert((is_file, name));
    }
    if entries.is_empty() && folder != FOLDER {
        return Err(Failure::Failed("no such folder".into()));
    }
    Ok(Response::Entries(entries.into_iter().map(|(is_file, name)| Entry { name, is_dir: !is_file }).collect()))
}
