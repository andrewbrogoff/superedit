//! Uses a session as the backend does: sends requests, and receives answers and events.

use dap::{Adapter, Session};
use protocol::{DebugRequest, Event, Failure, Frame, Launch, Response, Step, ToUi, Variable};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

/// Longer than the session itself waits for an adapter, so reaching it means that something never comes.
pub const FOREVER: Duration = Duration::from_secs(30);

/// The number of a request, and its answer.
pub type Answer = (u64, Result<Response, Failure>);

pub struct User {
    session: Option<Session>,
    received: Receiver<ToUi>,
    requests: u64,
    /// Every event so far.
    pub events: Vec<Event>,
    /// How many of them [`User::wait_for`] has looked at.
    seen: usize,
}

impl User {
    /// Launches a program and waits until it runs. If that fails, gives the reason and the events sent before it.
    pub fn launch(adapter: Adapter, launch: Launch) -> Result<User, (Failure, Vec<Event>)> {
        let mut user = User::start(adapter, launch);
        match user.answer(0) {
            Ok(_) => Ok(user),
            Err(failure) => {
                assert!(user.has_ended());
                Err((failure, user.stop().1))
            }
        }
    }

    /// Launches a program without waiting. The launch is request 0.
    pub fn start(adapter: Adapter, launch: Launch) -> User {
        // Room for everything a test's program can say while nobody listens.
        let (send, received) = sync_channel(1000);
        let session = Some(Session::launch(0, adapter, launch, send));
        User { session, received, requests: 0, events: Vec::new(), seen: 0 }
    }

    pub fn has_ended(&self) -> bool {
        self.session.as_ref().unwrap().has_ended()
    }

    /// Sends a request without waiting. Returns its number.
    pub fn send(&mut self, request: DebugRequest) -> u64 {
        self.requests += 1;
        self.session.as_ref().unwrap().request(self.requests, request);
        self.requests
    }

    /// Sends a request and waits for its answer.
    pub fn ask(&mut self, request: DebugRequest) -> Result<Response, Failure> {
        let number = self.send(request);
        self.answer(number)
    }

    /// Waits for the answer to a request.
    pub fn answer(&mut self, number: u64) -> Result<Response, Failure> {
        let start = Instant::now();
        loop {
            match self.receive(start).expect("an answer") {
                ToUi::Response { id, result } if id == number => return result,
                ToUi::Event(event) => self.events.push(event),
                other => panic!("answered twice: {other:?}"),
            }
        }
    }

    /// Waits for the next message. A program that prints without end must not keep a broken test going, so all waits for
    /// one thing count from the same start.
    fn receive(&self, start: Instant) -> Result<ToUi, RecvTimeoutError> {
        let left = FOREVER.checked_sub(start.elapsed()).ok_or(RecvTimeoutError::Timeout)?;
        self.received.recv_timeout(left)
    }

    /// Waits for an event that `wanted` accepts, and skips the others.
    #[track_caller]
    pub fn wait_for<T>(&mut self, wanted: impl Fn(&Event) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            while let Some(event) = self.events.get(self.seen) {
                self.seen += 1;
                if let Some(found) = wanted(event) {
                    return found;
                }
            }
            match self.receive(start) {
                Ok(ToUi::Event(event)) => self.events.push(event),
                other => panic!("no such event, but {other:?} after {:#?}", self.events),
            }
        }
    }

    /// Waits until a file's breakpoints are on these lines. js-debug says so only after the program has loaded the file.
    pub fn wait_for_breakpoints(&mut self, wanted: &str, places: &[Option<u32>]) {
        let is_wanted =
            |event: &Event| matches!(event, Event::Breakpoints { path, lines } if path == wanted && lines == places);
        if !self.events.iter().any(is_wanted) {
            self.wait_for(|event| is_wanted(event).then_some(()));
        }
    }

    /// Waits until the program pauses. Returns the thread and the reason.
    #[track_caller]
    pub fn wait_for_stop(&mut self) -> (i64, String) {
        let stop = self.wait_for(|event| match event {
            Event::Stopped { thread, reason } => Some(Some((*thread, reason.clone()))),
            Event::DebugEnded { .. } => Some(None),
            _ => None,
        });
        // Not in a closure, or the message would not name the line of the test.
        let Some(stop) = stop else { panic!("the program ended instead of stopping: {:#?}", self.events) };
        stop
    }

    pub fn wait_for_end(&mut self) -> Option<i32> {
        let exit = self.wait_for(|event| match event {
            Event::DebugEnded { exit } => Some(*exit),
            _ => None,
        });
        assert!(self.has_ended());
        exit
    }

    /// Takes a step and waits until the program pauses again.
    #[track_caller]
    pub fn step(&mut self, thread: i64, step: Step) {
        assert_eq!(self.ask(DebugRequest::Step { thread, step }), Ok(Response::Done));
        self.wait_for_stop();
    }

    pub fn stack(&mut self, thread: i64) -> Vec<Frame> {
        match self.ask(DebugRequest::Stack { thread }) {
            Ok(Response::Frames(frames)) => frames,
            other => panic!("{other:?}"),
        }
    }

    pub fn variables(&mut self, reference: i64) -> Vec<Variable> {
        match self.ask(DebugRequest::Variables { reference }) {
            Ok(Response::Variables(variables)) => variables,
            other => panic!("{other:?}"),
        }
    }

    /// What an expression gives in a frame, or why it gives nothing.
    pub fn evaluate(&mut self, frame: i64, expression: &str) -> Result<Variable, String> {
        self.worked_out(DebugRequest::Evaluate { frame, expression: expression.into() })
    }

    /// What is found under these names in a frame, such as `self.items`.
    pub fn value(&mut self, frame: i64, names: &str) -> Result<Variable, String> {
        self.worked_out(DebugRequest::Value { frame, names: names.split('.').map(String::from).collect() })
    }

    fn worked_out(&mut self, request: DebugRequest) -> Result<Variable, String> {
        match self.ask(request) {
            Ok(Response::Variables(mut found)) if found.len() == 1 => Ok(found.remove(0)),
            Err(Failure::Failed(reason)) => Err(reason),
            other => panic!("{other:?}"),
        }
    }

    /// The variables of the function the thread is in.
    pub fn locals(&mut self, thread: i64) -> Vec<Variable> {
        let frame = self.stack(thread)[0].id;
        match self.ask(DebugRequest::Scopes { frame }) {
            Ok(Response::Variables(scopes)) => self.variables(scopes[0].reference),
            other => panic!("{other:?}"),
        }
    }

    /// Ends the session. Returns the answers not received yet, and every event since the launch.
    pub fn stop(mut self) -> (Vec<Answer>, Vec<Event>) {
        // The program may still print a lot, so receive while it is being stopped.
        let session = self.session.take().unwrap();
        thread::spawn(|| session.stop());
        let mut answers = Vec::new();
        let start = Instant::now();
        loop {
            match self.receive(start) {
                Ok(ToUi::Response { id, result }) => answers.push((id, result)),
                Ok(ToUi::Event(event)) => self.events.push(event),
                Err(RecvTimeoutError::Disconnected) => return (answers, self.events),
                Err(RecvTimeoutError::Timeout) => panic!("the session still holds on to its sender"),
            }
        }
    }

    /// Everything the program printed so far.
    pub fn output(&self) -> String {
        let text = self.events.iter().filter_map(|event| match event {
            Event::Output { text } => Some(text.as_str()),
            _ => None,
        });
        text.collect()
    }
}

pub fn last_event_is_the_end(events: &[Event]) {
    let ends = events.iter().filter(|event| matches!(event, Event::DebugEnded { .. })).count();
    assert!(ends == 1 && matches!(events.last(), Some(Event::DebugEnded { .. })), "{events:#?}");
}
