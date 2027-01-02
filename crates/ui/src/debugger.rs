//! The program that is being debugged or run: what it does at the moment, and what the backend says about it.
//!
//! `starting` starts and stops it, and `breakpoints` knows where it is to stop. The tests of the project can take the place of the program,
//! see `test_run`.
//!
//! The backend can still talk about the program before this one, because it takes a while to end it. Such news must not change
//! anything. So two numbers are kept. `run` rises whenever the user starts or stops something, and an answer that belongs to an older run is
//! dropped. And as long as a `Stop` is not answered, all news are about the program that it ends.

use crate::backend::Asked;
use crate::document::explain;
use crate::editor::Editor;
use crate::file_commands::destination;
use crate::popup::Spot;
use crate::test_run::TestRun;
use crate::workspace::Workspace;
use gpui::{Context, Entity, Task, Window};
use protocol::{DebugRequest, Event, Failure, Request, Response, Stamp};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, hash_map::Entry};
use std::path::Path;
use std::time::SystemTime;

pub(crate) struct Debugger {
    pub state: State,
    /// Rises whenever the user starts or stops a program.
    pub run: u64,
    /// The requests to stop a program that were sent and not answered yet.
    unanswered_stops: usize,
    pub started: Started,
    /// The program that was started last.
    pub last: Option<String>,
    /// Whether that was without the debugger.
    pub is_plain: bool,
    /// The program that the user has chosen since then, to start it next.
    pub chosen: Option<String>,
    /// What the user has typed as the arguments of each program of this folder. They can hold a password, so no message repeats them.
    pub arguments: BTreeMap<String, String>,
    /// The tests that were started last. Their results stay while a program is debugged.
    pub tests: Option<TestRun>,
    /// Whether they were started after that program. Then `state` is about them.
    pub is_testing: bool,
    /// The built program that the user chose for this folder.
    pub built: Option<String>,
    /// A rename can finish while the user chooses a program or confirms a restart.
    pub choices: Vec<String>,
    /// Why the last start did not happen, as the window says it.
    pub failure: Option<String>,
    /// The files whose breakpoints were sent since the start and not answered yet, or not taken. What is said about those is about an
    /// older list.
    sent_breakpoints: HashMap<String, Sent>,
}

/// File stamps at launch. For tests they also follow later reads and writes.
#[derive(Clone)]
pub(crate) struct Started {
    /// What those held that we know, by path. `None` if we do not know it.
    pub files: HashMap<String, Option<Stamp>>,
    pub at: SystemTime,
    /// The adapter and the stamps keep the names at launch. A later stack can mention a file we have never opened.
    pub moves: Vec<(String, String)>,
}

impl Started {
    /// Before anything was started.
    pub fn nothing() -> Self {
        Self { files: HashMap::new(), at: SystemTime::UNIX_EPOCH, moves: Vec::new() }
    }

    pub fn current_path(&self, mut path: String) -> String {
        for (from, to) in &self.moves {
            if let Some(new) = destination(&path, from, to) {
                path = new;
            }
        }
        path
    }

    /// A file that has taken a vacated name has no place in the running program.
    pub fn original_path<'a>(&self, path: &'a str) -> Option<Cow<'a, str>> {
        let mut path = Cow::Borrowed(path);
        for (from, to) in self.moves.iter().rev() {
            if let Some(old) = destination(&path, to, from) {
                path = Cow::Owned(old);
            } else if Path::new(&*path).starts_with(from) {
                return None;
            }
        }
        Some(path)
    }

    /// Whether a file held this. `None` if nobody knows.
    pub fn is_same(&self, path: &str, stamp: Option<Stamp>) -> Option<bool> {
        let Some(path) = self.original_path(path) else { return Some(false) };
        self.matches_original(&path, stamp)
    }

    pub fn matches_original(&self, original: &str, stamp: Option<Stamp>) -> Option<bool> {
        self.files.get(original).map(|then| then.is_some() && *then == stamp)
    }
}

/// The lists of breakpoints of a file that are on their way.
#[derive(Default)]
pub(crate) struct Sent {
    count: usize,
    /// Where the debugger has put them, as told last. That may be an answer to an older list, unless `count` is 0.
    placed: Option<Vec<Option<u32>>>,
}

/// What the program does.
pub(crate) enum State {
    /// Nothing. This says how it ended, and nothing before the first start.
    Over(String),
    /// Unsaved text is being saved.
    Saving,
    /// The times of the program and of its source are being read.
    Checking(#[expect(dead_code, reason = "dropping it ends the task")] Task<()>),
    /// The backend was asked to start it.
    Starting,
    Running,
    /// One of its threads has stopped. See `paused`.
    Paused {
        thread: i64,
    },
}

/// What a request to the debugger was for.
pub(crate) enum DebugAsk {
    /// Starting the program or the tests of this run.
    Launch {
        run: u64,
    },
    /// Changing the breakpoints of a file.
    Breakpoints {
        run: u64,
        path: String,
    },
    // What follows counts only as long as `Paused` has the same number.
    Step {
        number: u64,
        thread: i64,
    },
    Stack {
        number: u64,
    },
    /// The file of a function on the stack, see `source_was_read`.
    Source {
        path: String,
        also_open: bool,
        number: u64,
        frame: usize,
        by_user: bool,
        acts: u64,
    },
    /// The groups of variables, or what is inside one of them.
    Inside {
        number: u64,
        place: Vec<usize>,
    },
    /// What the user has typed.
    Expression {
        number: u64,
    },
    /// The name at `at`, which the mouse or a key has asked about.
    Value {
        number: u64,
        spot: Spot,
        at: usize,
        by_mouse: bool,
    },
    Stop,
}

impl Debugger {
    pub fn new() -> Self {
        Self {
            state: State::Over(String::new()),
            run: 0,
            unanswered_stops: 0,
            started: Started::nothing(),
            last: None,
            is_plain: false,
            chosen: None,
            arguments: BTreeMap::new(),
            tests: None,
            is_testing: false,
            built: None,
            choices: Vec::new(),
            failure: None,
            sent_breakpoints: HashMap::new(),
        }
    }

    /// What the program does, or the tests if they were started last, in a few words.
    pub fn doing(&self) -> String {
        let Some(tests) = self.current_tests() else { return self.doing_now().into() };
        // There is little room, so this must not be at the end.
        let is_outdated = if tests.is_outdated() { ", out of date" } else { "" };
        format!("Tests{is_outdated}: {}{}", self.tests_doing(), tests.of_what())
    }

    fn doing_now(&self) -> &str {
        match &self.state {
            State::Over(_) if self.unanswered_stops > 0 => "Stopping…",
            State::Over(how) => how,
            State::Saving | State::Checking(_) | State::Starting => "Starting…",
            State::Running => "Running",
            State::Paused { .. } => "Paused",
        }
    }

    /// What the tests do, or how they ended.
    pub fn tests_doing(&self) -> String {
        let Some(tests) = &self.tests else { return String::new() };
        match &self.state {
            State::Checking(_) if self.is_testing => "Waiting for rust-analyzer…".into(),
            State::Running if self.is_testing => tests.progress("Running"),
            _ if self.is_testing => self.doing_now().into(),
            _ => tests.how.clone(),
        }
    }

    /// The tests, if they were started last.
    pub fn current_tests(&self) -> Option<&TestRun> {
        self.tests.as_ref().filter(|_| self.is_testing)
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Over(_))
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.state, State::Paused { .. })
    }

    /// Whether the backend knows of the program or the tests.
    pub fn was_sent(&self) -> bool {
        self.is_active() && !matches!(self.state, State::Saving | State::Checking(_))
    }

    /// Whether what was started last is debugged. That is a program or a single test.
    pub fn uses_debugger(&self) -> bool {
        self.current_tests().map_or(!self.is_plain, |tests| tests.selected.is_debugged)
    }

    /// Whether the panel Debug is about what was started last. Otherwise that is only in the panel Tests.
    pub fn is_in_debug_panel(&self) -> bool {
        !self.is_testing || self.uses_debugger()
    }

    /// Whether there is a debugger that knows of the program.
    pub fn has_debugger(&self) -> bool {
        self.was_sent() && self.uses_debugger()
    }
}

impl Workspace {
    pub(crate) fn ask_debugger(&mut self, request: DebugRequest, asked: DebugAsk, cx: &mut Context<Self>) {
        match &asked {
            DebugAsk::Stop => self.debugger.unanswered_stops += 1,
            DebugAsk::Breakpoints { path, .. } => {
                self.debugger.sent_breakpoints.entry(path.clone()).or_default().count += 1;
            }
            _ => {}
        }
        self.ask(Request::Debug(request), Asked::Debug(asked), cx);
    }

    pub(crate) fn debugger_answered(
        &mut self,
        asked: DebugAsk,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match asked {
            DebugAsk::Launch { run } => self.launch_was_answered(run, result, cx),
            DebugAsk::Stop => self.debugger.unanswered_stops = self.debugger.unanswered_stops.saturating_sub(1),
            DebugAsk::Breakpoints { run, path } if run == self.debugger.run => {
                self.breakpoints_were_answered(&path, result, cx);
            }
            DebugAsk::Step { number, thread } => {
                if let Err(failure) = result {
                    self.step_failed(number, thread, failure, cx);
                }
            }
            DebugAsk::Stack { number } if self.is_about_this_stop(number) => self.stack_was_told(result, window, cx),
            DebugAsk::Source { path, also_open, number, frame, by_user, acts } => {
                if self.is_about_this_stop(number) {
                    self.source_was_read(path, (frame, by_user || also_open, acts), result, window, cx);
                } else if also_open {
                    self.show_file(path, result, window, cx);
                }
            }
            DebugAsk::Inside { number, place } if self.is_about_this_stop(number) => {
                self.inside_was_told(&place, result, cx);
            }
            DebugAsk::Expression { number } => {
                self.was_worked_out(number, result, cx);
                self.look_up_next(window, cx);
            }
            DebugAsk::Value { number, spot, at, by_mouse } => {
                self.value_was_told((number, spot, at, by_mouse), result, window, cx);
                self.look_up_next(window, cx);
            }
            _ => {}
        }
        self.show_stop(cx);
        cx.notify();
    }

    pub(crate) fn launch_was_answered(&mut self, run: u64, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        if run != self.debugger.run {
            return;
        }
        match result {
            Err(failure) => self.not_started(&format!(": {}", explain(failure)), cx),
            Ok(response) => {
                if let (Response::TestsStarted { command }, Some(tests)) = (response, &mut self.debugger.tests) {
                    tests.command = Some(command);
                }
                self.forget_failure();
            }
        }
    }

    /// The debugger tells where it has put a list right before it answers it.
    fn breakpoints_were_answered(&mut self, path: &str, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        if let Entry::Occupied(mut sent) = self.debugger.sent_breakpoints.entry(path.into()) {
            sent.get_mut().count -= 1;
            if sent.get().count > 0 {
                return;
            }
            let path = self.debugger.started.current_path(path.into());
            if let Err(failure) = result {
                self.breakpoints_failed(&path, failure, cx);
            } else if let Some(lines) = sent.remove().placed {
                self.breakpoints_were_placed(&path, &lines, cx);
            }
        }
    }

    pub(crate) fn debugger_said(&mut self, event: Event, window: &Window, cx: &mut Context<Self>) {
        if self.debugger.unanswered_stops > 0 {
            return;
        }
        match event {
            Event::Breakpoints { path, lines } if self.debugger.has_debugger() => {
                match self.debugger.sent_breakpoints.get_mut(&path) {
                    Some(sent) => sent.placed = Some(lines),
                    None => self.breakpoints_were_placed(&self.debugger.started.current_path(path), &lines, cx),
                }
            }
            Event::DebugStarted { .. } if matches!(self.debugger.state, State::Starting) => {
                self.debugger.state = State::Running;
                self.debugger.tests.iter_mut().for_each(|tests| tests.started = cx.background_executor().now());
            }
            _ if !matches!(self.debugger.state, State::Running | State::Paused { .. }) => {} // This is about an older program.
            Event::Stopped { thread, reason } => {
                self.has_stopped(thread, &reason, cx);
                self.show_stop(cx);
            }
            Event::Output { text } => {
                // Nothing else changes, and there can be very many of these.
                return self
                    .current_outputs()
                    .for_each(|output| output.update(cx, |printout, cx| printout.print(&text, cx)));
            }
            Event::Tests(news) => self.add_test_results(news),
            Event::DebugEnded { exit } => {
                let how = match &mut self.debugger.tests {
                    Some(tests) if self.debugger.is_testing => tests.end(exit, cx.background_executor().now()),
                    _ => match exit {
                        Some(code) => format!("Ended with exit code {code}"),
                        None if self.debugger.is_plain => "Ended by a signal, and the output says which".into(),
                        None => "Ended".into(),
                    },
                };
                self.program_is_over(&how, cx);
                self.offer_found_tests(window, cx);
                self.match_rust_tests(None, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Must be called whenever there is no program any more, for whichever reason. Nothing on the screen may look as if there was one.
    pub(crate) fn program_is_over(&mut self, how: &str, cx: &mut Context<Self>) {
        self.debugger.state = State::Over(how.into());
        if let Some(tests) = self.debugger.tests.as_mut().filter(|_| self.debugger.is_testing) {
            if tests.origin.is_some() {
                tests.lose_line(); // Its line still belongs to the unsaved text, not to a run on disk.
            }
            tests.how = how.into();
        }
        self.debugger.sent_breakpoints.clear();
        self.debugger.started.moves.clear();
        self.forget_placed_breakpoints(cx);
        self.paused.end();
        self.mark_paused_lines(cx);
        cx.notify();
    }

    /// The backend is gone. Nothing that was asked will be answered.
    pub(crate) fn debugger_is_gone(&mut self, cx: &mut Context<Self>) {
        self.missed_test_changes(cx);
        let (is_active, is_testing) = (self.debugger.is_active(), self.debugger.is_testing);
        if !(is_active && is_testing) {
            self.tests_are_outdated("some changes may have been missed.", cx);
        }
        if is_active {
            let what = if is_testing { "the tests" } else { "the program" };
            self.program_is_over(&format!("The backend ended, and {what} with it"), cx);
        }
        self.debugger.unanswered_stops = 0;
        (self.expressions.is_waiting, self.expressions.waits_for_value) = (false, false);
    }

    /// Tells the debugger about the breakpoints of a document, if there is a program.
    pub(crate) fn send_breakpoints(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let editor = editor.read(cx);
        // The program knows nothing of a new document, but it may use the file that is at its place.
        if let Some(path) = editor.document.path().filter(|_| !editor.document.is_new).map(String::from) {
            self.send_lines(path, editor.breakpoints(), cx);
        }
    }

    pub(crate) fn send_lines(&mut self, path: String, lines: Vec<u32>, cx: &mut Context<Self>) {
        if self.debugger.has_debugger() {
            let Some(original) = self.debugger.started.original_path(&path) else { return };
            let run = self.debugger.run;
            let path = original.into_owned();
            let request = DebugRequest::Breakpoints { path: path.clone(), lines };
            self.ask_debugger(request, DebugAsk::Breakpoints { run, path }, cx);
        }
    }

    /// Must be called after each change of a document. The debugger counts the lines of the text at the start. If Undo has brought that
    /// one back, the debugger gets the breakpoints as they are now, and says where each one is.
    pub(crate) fn look_for_return(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Editor { document, started_with, .. } = editor.read(cx);
        if *started_with == Some(document.state()) {
            self.send_breakpoints(editor, cx);
            self.mark_paused_line(editor, cx);
        }
    }
}
