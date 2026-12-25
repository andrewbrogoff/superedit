//! The program that is being debugged: what it does at the moment, and what the backend says about it.
//!
//! `starting` starts and stops it, and `breakpoints` knows where it is to stop.
//!
//! The backend can still talk about the program before this one, because it takes a while to end it. Such news must not change
//! anything. So two numbers are kept. `run` rises whenever the user starts or stops something, and an answer that belongs to an older run is
//! dropped. And as long as a `Stop` is not answered, all news are about the program that it ends.

use crate::backend::Asked;
use crate::document::explain;
use crate::editor::Editor;
use crate::workspace::Workspace;
use gpui::{Context, Entity, Task, Window};
use protocol::{DebugRequest, Event, Failure, Request, Response, Stamp};
use std::collections::{HashMap, hash_map::Entry};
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
    /// The built program that the user chose for this folder.
    pub built: Option<String>,
    /// The files whose breakpoints were sent since the start and not answered yet.
    sent_breakpoints: HashMap<String, Sent>,
    /// Where the debugger has the breakpoints of each file, as far as we know. A file without any may be missing.
    pub known_breakpoints: HashMap<String, Vec<u32>>,
}

/// The files at the time when the program was started.
pub(crate) struct Started {
    /// What those held that we know, by path. `None` if we do not know it.
    pub files: HashMap<String, Option<Stamp>>,
    pub at: SystemTime,
}

impl Started {
    /// Whether a file held this. `None` if nobody knows.
    pub fn is_same(&self, path: &str, stamp: Option<Stamp>) -> Option<bool> {
        self.files.get(path).map(|then| then.is_some() && *then == stamp)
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
    /// Starting the program of this run.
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
    Stop,
}

impl Debugger {
    pub fn new() -> Self {
        Self {
            state: State::Over(String::new()),
            run: 0,
            unanswered_stops: 0,
            started: Started { files: HashMap::new(), at: SystemTime::UNIX_EPOCH },
            last: None,
            built: None,
            sent_breakpoints: HashMap::new(),
            known_breakpoints: HashMap::new(),
        }
    }

    /// What it does, in a few words.
    pub fn doing(&self) -> &str {
        match &self.state {
            State::Over(how) => how,
            State::Saving | State::Checking(_) | State::Starting => "Starting…",
            State::Running => "Running",
            State::Paused { .. } => "Paused",
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Over(_))
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.state, State::Paused { .. })
    }

    /// Whether the backend knows of the program.
    pub fn was_sent(&self) -> bool {
        self.is_active() && !matches!(self.state, State::Saving | State::Checking(_))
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
            DebugAsk::Source { number, frame, by_user, acts } if self.is_about_this_stop(number) => {
                self.source_was_read((frame, by_user, acts), result, window, cx);
            }
            DebugAsk::Inside { number, place } if self.is_about_this_stop(number) => {
                self.inside_was_told(&place, result, cx);
            }
            _ => {}
        }
        self.show_stop(cx);
        cx.notify();
    }

    pub(crate) fn launch_was_answered(&mut self, run: u64, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        if let Err(failure) = result
            && run == self.debugger.run
        {
            let program = self.debugger.last.as_deref().map_or(String::new(), |path| self.path_inside(path));
            self.tell(format!("{program} was not started: {}", explain(failure)), cx);
            self.program_is_over("Not started", cx);
        }
    }

    /// The debugger tells where it has put a list right before it answers it.
    fn breakpoints_were_answered(&mut self, path: &str, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        if let Entry::Occupied(mut sent) = self.debugger.sent_breakpoints.entry(path.into()) {
            sent.get_mut().count -= 1;
            if sent.get().count > 0 {
                return;
            }
            let placed = sent.remove().placed;
            if let Err(failure) = result {
                self.breakpoints_failed(path, failure, cx);
            } else if let Some(lines) = placed {
                self.breakpoints_were_placed(path, &lines, cx);
            }
        }
    }

    pub(crate) fn debugger_said(&mut self, event: Event, cx: &mut Context<Self>) {
        if self.debugger.unanswered_stops > 0 {
            return;
        }
        match event {
            Event::Breakpoints { path, lines } if self.debugger.was_sent() => {
                match self.debugger.sent_breakpoints.get_mut(&path) {
                    Some(sent) => sent.placed = Some(lines),
                    None => self.breakpoints_were_placed(&path, &lines, cx),
                }
            }
            Event::DebugStarted { .. } if matches!(self.debugger.state, State::Starting) => {
                self.debugger.state = State::Running;
            }
            _ if !matches!(self.debugger.state, State::Running | State::Paused { .. }) => {} // This is about an older program.
            Event::Stopped { thread, reason } => {
                self.has_stopped(thread, &reason, cx);
                self.show_stop(cx);
            }
            Event::Output { text } => {
                // Nothing else changes, and there can be very many of these.
                return self.debug_panel.printout.update(cx, |printout, cx| printout.print(&text, cx));
            }
            Event::DebugEnded { exit } => {
                let how = exit.map_or("Ended".into(), |code| format!("Ended with exit code {code}"));
                self.program_is_over(&how, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Must be called whenever there is no program any more, for whichever reason. Nothing on the screen may look as if there was one.
    pub(crate) fn program_is_over(&mut self, how: &str, cx: &mut Context<Self>) {
        self.debugger.state = State::Over(how.into());
        self.debugger.sent_breakpoints.clear();
        self.forget_placed_breakpoints(cx);
        self.paused.end();
        self.mark_paused_lines(cx);
        cx.notify();
    }

    /// The backend is gone. Nothing that was asked will be answered.
    pub(crate) fn debugger_is_gone(&mut self, cx: &mut Context<Self>) {
        if self.debugger.is_active() {
            self.program_is_over("The backend ended, and the program with it", cx);
        }
        self.debugger.unanswered_stops = 0;
    }

    /// Tells the debugger about the breakpoints of a document, if there is a program.
    pub(crate) fn send_breakpoints(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let editor = editor.read(cx);
        if let Some(path) = editor.document.path().map(String::from)
            && self.debugger.was_sent()
        {
            self.send_lines(path, editor.breakpoints(), cx);
        }
    }

    fn send_lines(&mut self, path: String, lines: Vec<u32>, cx: &mut Context<Self>) {
        self.debugger.known_breakpoints.insert(path.clone(), lines.clone());
        let run = self.debugger.run;
        let request = DebugRequest::Breakpoints { path: path.clone(), lines };
        self.ask_debugger(request, DebugAsk::Breakpoints { run, path }, cx);
    }

    /// Must be called after each change of a document. The debugger counts the lines of the text at the start. If Undo has brought that
    /// one back, what was lost or sent since is put right.
    pub(crate) fn look_for_return(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Editor { document, started_with, .. } = editor.read(cx);
        if *started_with == Some(document.state()) {
            if let Some(path) = document.path().map(String::from) {
                self.correct_breakpoints(&path, editor.read(cx).breakpoints(), cx);
            }
            self.mark_paused_line(editor, cx);
        }
    }

    /// Sends the breakpoints of a file that is as it was at the start, unless the debugger has them there already.
    pub(crate) fn correct_breakpoints(&mut self, path: &str, lines: Vec<u32>, cx: &mut Context<Self>) {
        if self.debugger.was_sent() && *self.debugger.known_breakpoints.entry(path.into()).or_default() != lines {
            self.send_lines(path.into(), lines, cx);
        }
    }
}
