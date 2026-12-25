//! The program that is being debugged: what it does at the moment, and what the backend says about it.
//!
//! `starting` starts and stops it, and `breakpoints` knows where it is to stop.
//!
//! The backend can still talk about the program before this one, because it takes a while to end it. Such news must not change
//! anything. So two numbers are kept. `run` rises whenever the user starts or stops something, and an answer that belongs to an older run is
//! dropped. And news belong to this program only after the `DebugStarted` that follows the answers to all earlier starts.

use crate::backend::Asked;
use crate::document::explain;
use crate::editor::Editor;
use crate::workspace::Workspace;
use gpui::{Context, Entity, Task};
use protocol::{DebugRequest, Event, Failure, Request, Response};
use std::collections::HashMap;

pub(crate) struct Debugger {
    pub state: State,
    /// Rises whenever the user starts or stops a program.
    pub run: u64,
    /// The starts that were sent and not answered yet.
    unanswered: usize,
    /// The program that was started last.
    pub last: Option<String>,
    /// The built program that the user chose for this folder.
    pub built: Option<String>,
    /// How many lists of breakpoints were sent for a file and not answered yet.
    sent_breakpoints: HashMap<String, usize>,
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
}

/// What a request to the debugger was for.
pub(crate) enum DebugAsk {
    /// Starting the program of this run.
    Launch {
        run: u64,
    },
    /// Changing the breakpoints of a file.
    Breakpoints {
        path: String,
    },
    Stop,
}

impl Debugger {
    pub fn new() -> Self {
        Self {
            state: State::Over(String::new()),
            run: 0,
            unanswered: 0,
            last: None,
            built: None,
            sent_breakpoints: HashMap::new(),
        }
    }

    /// What it does, in a few words.
    pub fn doing(&self) -> &str {
        match &self.state {
            State::Over(how) => how,
            State::Saving | State::Checking(_) | State::Starting => "Starting…",
            State::Running => "Running",
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Over(_))
    }

    /// Whether the backend knows of the program.
    pub fn was_sent(&self) -> bool {
        self.is_active() && !matches!(self.state, State::Saving | State::Checking(_))
    }
}

impl Workspace {
    pub(crate) fn ask_debugger(&mut self, request: DebugRequest, asked: DebugAsk, cx: &mut Context<Self>) {
        match &asked {
            DebugAsk::Launch { .. } => self.debugger.unanswered += 1,
            DebugAsk::Breakpoints { path } => *self.debugger.sent_breakpoints.entry(path.clone()).or_default() += 1,
            DebugAsk::Stop => {}
        }
        self.ask(Request::Debug(request), Asked::Debug(asked), cx);
    }

    pub(crate) fn debugger_answered(
        &mut self,
        asked: DebugAsk,
        result: Result<Response, Failure>,
        cx: &mut Context<Self>,
    ) {
        match asked {
            DebugAsk::Launch { run } => {
                self.debugger.unanswered = self.debugger.unanswered.saturating_sub(1);
                if let Err(failure) = result
                    && run == self.debugger.run
                {
                    let program = self.debugger.last.as_deref().map_or(String::new(), |path| self.path_inside(path));
                    self.tell(format!("{program} was not started: {}", explain(failure)), cx);
                    self.program_is_over("Not started", cx);
                }
            }
            DebugAsk::Breakpoints { path } => {
                self.debugger.sent_breakpoints.entry(path).and_modify(|count| *count = count.saturating_sub(1));
            }
            DebugAsk::Stop => {}
        }
        cx.notify();
    }

    pub(crate) fn debugger_said(&mut self, event: Event, cx: &mut Context<Self>) {
        let is_known = self.debugger.unanswered <= 1;
        match event {
            Event::Breakpoints { path, lines } if self.debugger.was_sent() => {
                // If another list is on its way, this one is about an older one.
                if self.debugger.sent_breakpoints.get(&path).is_none_or(|count| *count <= 1) {
                    self.breakpoints_were_placed(&path, &lines, cx);
                }
            }
            Event::DebugStarted { .. } if is_known && matches!(self.debugger.state, State::Starting) => {
                self.debugger.state = State::Running;
            }
            _ if !matches!(self.debugger.state, State::Running) => {} // This is about an older program.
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
        self.forget_placed_breakpoints(cx);
        cx.notify();
    }

    /// The backend is gone, or another folder is open. Nothing that was asked will be answered.
    pub(crate) fn debugger_is_gone(&mut self, how: &str, cx: &mut Context<Self>) {
        if self.debugger.is_active() {
            self.debugger.run += 1;
            self.program_is_over(how, cx);
        }
        self.debugger.unanswered = 0;
        self.debugger.sent_breakpoints.clear();
    }

    /// Tells the debugger about the breakpoints of a document, if there is a program.
    pub(crate) fn send_breakpoints(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let editor = editor.read(cx);
        if let Some(path) = editor.document.path().map(String::from)
            && self.debugger.was_sent()
        {
            let request = DebugRequest::Breakpoints { path: path.clone(), lines: editor.breakpoints() };
            self.ask_debugger(request, DebugAsk::Breakpoints { path }, cx);
        }
    }
}
