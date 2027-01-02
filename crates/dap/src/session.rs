//! One debugged program, from launch to end.
//!
//! A [`Session`] is only a handle. The work is done by a [`Debugger`] on a thread of its own, which owns everything and so needs
//! no locks. It has one queue of [`Input`]s: requests from the user, and messages from the adapter.
//!
//! It carries out one request at a time: ask the adapter, wait for its answer, reply. Other adapter messages that arrive
//! during the wait are handled at once, and other requests are kept for later. Only a stop, or the end of the program
//! or of the adapter, ends the wait early.
//!
//! A program starts in this order, which the protocol prescribes:
//!
//! 1. We send `initialize` and get an answer.
//! 2. We send `launch`. The adapter says `initialized` when it can take breakpoints, and may answer `launch` before or after.
//! 3. We send the breakpoints of each file, and that errors pause the program too, then `configurationDone`. Now the program runs.
//!
//! js-debug does all this twice. Its first connection starts Node, then asks us to open a second one for the program itself.
//! Breakpoints, steps and variables use the second one, and only the first can end the program.

use crate::adapter::{Adapter, GRACE, PATIENCE, PYTHON_HINT, Process};
use crate::failed;
use crate::replies::{self, Breakpoint, Message};
use protocol::{DebugRequest, Event, Failure, Launch, Response, Step, ToUi};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io;
use std::iter;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Instant;

/// The most functions listed for one thread. After endless recursion there are too many to send.
const MAX_FRAMES: u32 = 1000;

/// The most elements shown of one array. lldb-dap and js-debug take many seconds to list large arrays.
const MAX_ELEMENTS: u64 = 100;

/// How many messages may wait for the session. When a program prints faster than we pass it on, this makes the program wait.
const MAX_WAITING: usize = 64;

/// Why nothing more can be asked after the program has run to its end.
const ENDED: &str = "the program has ended";

/// What the session's thread waits for.
pub(crate) enum Input {
    /// The user wants something.
    Request { id: u64, request: DebugRequest },
    /// The first line that js-debug printed. It says where js-debug waits for connections.
    FirstLine(String),
    /// An adapter sent a message, closed its output (`None`) or sent something unreadable.
    Adapter { connection: usize, message: io::Result<Option<Message>> },
    /// The [`Session`] is gone.
    Quit,
}

/// A program running under a debugger. Dropping it is the same as [`stop`](Self::stop).
pub struct Session {
    inputs: SyncSender<Input>,
    has_ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// Starts a program, and returns at once. Request `id` is answered when the program runs, or with the reason why it cannot.
    ///
    /// This usually takes a few seconds at most, but the adapter may take up to 20 for each of its answers. [`stop`](Self::stop)
    /// also ends a start that is under way.
    ///
    /// Events and answers go to `send`, so another thread must keep receiving them until the session is gone. A program that
    /// started, even if the launch then fails, gives one `DebugStarted` and later one `DebugEnded`.
    pub fn launch(id: u64, adapter: Adapter, launch: Launch, send: SyncSender<ToUi>) -> Session {
        let (inputs, received) = sync_channel(MAX_WAITING);
        let has_ended = Arc::new(AtomicBool::new(false));
        let mut debugger = Debugger {
            process: None,
            adapter,
            send,
            inputs: received,
            postponed: VecDeque::new(),
            connections: Vec::new(),
            last_request: 0,
            answers: HashMap::new(),
            first_line: None,
            initialized: false,
            program_configuration: None,
            breakpoints: HashMap::new(),
            panics: None,
            unexplained: None,
            long_arrays: HashMap::new(),
            started: false,
            pid: None,
            exit: None,
            in_control: false,
            over: None,
            has_ended: Arc::clone(&has_ended),
        };
        let own_inputs = inputs.clone();
        let thread = Some(thread::spawn(move || {
            let result = debugger.launch(launch, own_inputs);
            if let Err(failure) = &result {
                // Requests that already wait get the reason too.
                if let Failure::Failed(reason) = failure {
                    debugger.finish(reason);
                }
                debugger.shut_down();
            }
            let _ = debugger.send.send(ToUi::Response { id, result: result.map(|()| Response::Done) });
            debugger.run();
        }));
        Session { inputs, has_ended, thread }
    }

    /// Whether the program has ended or could not be started, so that only another session can run one. This is true at the latest
    /// when the interface is told.
    pub fn has_ended(&self) -> bool {
        self.has_ended.load(Ordering::Acquire)
    }

    /// Asks for something. The answer goes to the sender given to [`launch`](Self::launch), exactly once, whatever happens to the debugger.
    ///
    /// Requests are carried out one after another, each in up to 20 seconds. Listing a C++ container with very many elements, or a
    /// JavaScript object with 100,000 keys, can take longer and then fails. Meanwhile only a stop gets through.
    pub fn request(&self, id: u64, request: DebugRequest) {
        self.inputs.send(Input::Request { id, request }).expect("the thread runs until this session is dropped");
    }

    /// Ends the program, then the adapter. Returns when both are gone, after about two seconds at most.
    pub fn stop(self) {}
}

impl Drop for Session {
    fn drop(&mut self) {
        // Both fail only if the thread has panicked, and then there is nothing left to stop.
        let _ = self.inputs.send(Input::Quit);
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

/// Everything known about one debugged program.
struct Debugger {
    adapter: Adapter,
    /// The running adapter, from [`launch`](Self::launch) to [`shut_down`](Self::shut_down).
    process: Option<Process>,
    send: SyncSender<ToUi>,
    inputs: Receiver<Input>,
    /// Requests that arrived while another was being carried out.
    postponed: VecDeque<Input>,
    /// The way to the adapter: one connection, or two for js-debug. Requests about the program go to the last.
    connections: Vec<Sender<Value>>,
    last_request: i64,
    /// Our requests that nobody has picked up the answer of, by number. `None` until it is there.
    answers: HashMap<i64, Option<Result<Value, Failure>>>,
    /// What js-debug printed first.
    first_line: Option<String>,
    /// Whether the newest connection can take breakpoints.
    initialized: bool,
    /// What js-debug wants us to launch on the second connection.
    program_configuration: Option<Value>,
    /// The breakpoints of each file, in the order they were asked for. The number is the line that was asked for.
    breakpoints: HashMap<String, Vec<(u32, Breakpoint)>>,
    /// The adapter's number for the place where Rust panics.
    panics: Option<i64>,
    /// An error of JavaScript that the interface was not told yet: the number of our question which one it is, the thread, and what
    /// to say if that is refused.
    unexplained: Option<(i64, i64, String)>,
    /// The number of elements of each array that is too long to show, by its reference. `u64::MAX` if nobody knows it.
    long_arrays: HashMap<i64, u64>,
    /// Whether the interface was told that the program runs, so that it must also be told of the end.
    started: bool,
    /// The program's process number, while it may be running.
    pid: Option<u32>,
    exit: Option<i32>,
    /// Whether the adapter can end the program for us. Not any more once one of them has ended.
    in_control: bool,
    /// Why nothing more can be asked, once that is so.
    over: Option<String>,
    /// Tells the [`Session`] that [`shut_down`](Self::shut_down) was called.
    has_ended: Arc<AtomicBool>,
}

impl Debugger {
    fn launch(&mut self, launch: Launch, inputs: SyncSender<Input>) -> Result<(), Failure> {
        let mut configuration = self.adapter.configuration(&launch);
        self.process = Some(Process::start(&self.adapter, &inputs)?);
        if self.adapter.is_js_debug() {
            // Now, because js-debug would live on if the backend died before anybody knows its number.
            let pid = self.process().id();
            self.program_started(Some(pid));
            let line = self.wait(|debugger| debugger.first_line.take())?;
            if !self.process().find_port(&line) {
                self.adapter_ended();
                return self.wait(|_| None); // This gives the reason.
            }
        }
        self.connect(&inputs)?;
        self.in_control = true;
        if self.adapter.is_js_debug() {
            self.start(configuration, Vec::new())?;
            configuration = self.wait(|debugger| debugger.program_configuration.take())?;
            self.connect(&inputs)?;
        }
        self.start(configuration, launch.breakpoints)?;
        self.wait(|debugger| debugger.started.then_some(()))
    }

    fn connect(&mut self, inputs: &SyncSender<Input>) -> Result<(), Failure> {
        let number = self.connections.len();
        let connection = self.process().connect(number, inputs.clone()).map_err(failed)?;
        self.connections.push(connection);
        self.initialized = false;
        Ok(())
    }

    fn process(&mut self) -> &mut Process {
        self.process.as_mut().expect("the adapter runs while a program is launched")
    }

    /// The three steps at the top of this file, on the newest connection.
    fn start(&mut self, configuration: Value, breakpoints: Vec<(String, Vec<u32>)>) -> Result<(), Failure> {
        self.ask(
            "initialize",
            json!({
                "adapterID": "superedit", "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true,
                "supportsStartDebuggingRequest": true,
            }),
        )?;
        let launch = self.tell_adapter("launch", configuration);
        self.wait(|debugger| match debugger.answers.get(&launch) {
            Some(Some(Err(refusal))) => Some(Err(refusal.clone())),
            _ => debugger.initialized.then_some(Ok(())),
        })??;
        for (path, lines) in breakpoints {
            self.set_breakpoints(path, &lines)?;
        }
        let (command, arguments) = self.adapter.errors_request();
        // A debugger that cannot do this is still of use.
        if let Ok(answer) = self.ask(command, arguments) {
            self.panics = replies::breakpoint_of_lldb(&answer);
        }
        let done = self.tell_adapter("configurationDone", json!({}));
        // lldb-dap refuses both if the program does not exist, and says so only here.
        self.answer(launch)?;
        self.answer(done).map(|_| ())
    }

    /// Carries out requests and handles events until the session is dropped, which can be long after the program has ended.
    fn run(mut self) {
        loop {
            if self.over.is_some() {
                self.shut_down();
            }
            match self.postponed.pop_front().map_or_else(|| self.inputs.recv(), Ok) {
                Ok(Input::Request { id, request }) => {
                    let result = self.carry_out(request);
                    let _ = self.send.send(ToUi::Response { id, result });
                }
                Ok(Input::Adapter { connection, message }) => self.handle(connection, message),
                Ok(Input::FirstLine(_)) => {} // It came too late.
                Ok(Input::Quit) | Err(_) => return self.shut_down(),
            }
        }
    }

    fn carry_out(&mut self, request: DebugRequest) -> Result<Response, Failure> {
        match request {
            DebugRequest::Launch(_)
            | DebugRequest::Run { .. }
            | DebugRequest::RunTests(..)
            | DebugRequest::DebugTest { .. } => {
                // If this waited behind a launch that failed, no program is being debugged, and only the reason helps.
                let reason = self.over.as_deref().filter(|reason| *reason != ENDED);
                Err(failed(reason.unwrap_or("a program is already being debugged")))
            }
            DebugRequest::Breakpoints { path, lines } => {
                self.unless_it_ends(|debugger| debugger.set_breakpoints(path, &lines))
            }
            DebugRequest::Step { thread, step } => self.step(thread, step),
            DebugRequest::Stack { thread } => {
                let range = json!({ "threadId": thread, "startFrame": 0, "levels": MAX_FRAMES });
                replies::frames(self.ask("stackTrace", range)?).map(Response::Frames)
            }
            DebugRequest::Scopes { frame } => {
                replies::scopes(self.ask("scopes", json!({ "frameId": frame }))?).map(Response::Variables)
            }
            DebugRequest::Variables { reference } => self.variables(reference),
            DebugRequest::Evaluate { frame, expression } => self.work_out_typed(frame, &expression),
            DebugRequest::Value { frame, names } => self.value(frame, &names),
            DebugRequest::Stop => {
                self.shut_down();
                Ok(Response::Done)
            }
        }
    }

    fn step(&mut self, thread: i64, step: Step) -> Result<Response, Failure> {
        let command = match step {
            Step::Continue => "continue",
            Step::Over => "next",
            Step::Into => "stepIn",
            Step::Out => "stepOut",
        };
        self.unless_it_ends(|debugger| debugger.ask(command, json!({ "threadId": thread })).map(drop))
    }

    /// Asks for something that means nothing any more if the program ends meanwhile, so that this is no failure.
    ///
    /// js-debug answers on one connection and tells the end of the program on the other, so the end can also come before the answer.
    fn unless_it_ends(&mut self, ask: impl FnOnce(&mut Self) -> Result<(), Failure>) -> Result<Response, Failure> {
        let was_over = self.over.is_some();
        let answer = ask(self);
        if !was_over && self.over.as_deref() == Some(ENDED) {
            return Ok(Response::Done);
        }
        answer.map(|()| Response::Done)
    }

    fn set_breakpoints(&mut self, path: String, lines: &[u32]) -> Result<(), Failure> {
        // js-debug has a place for only one of two breakpoints in the same line. It has none at all if it gets the lines that it already
        // has, in whichever order. But then we know the places.
        let wanted: BTreeSet<u32> = lines.iter().copied().collect();
        // If the question fails, nobody knows which ones the debugger has. So they are forgotten before.
        let had = self.breakpoints.remove(&path).map(BTreeMap::from_iter);
        let places = match had.filter(|had| self.over.is_none() && had.keys().eq(&wanted)) {
            Some(places) => places,
            None => {
                let lines: Vec<_> = wanted.iter().map(|line| json!({ "line": replies::to_adapter(*line) })).collect();
                let body = self.ask("setBreakpoints", json!({ "source": { "path": path }, "breakpoints": lines }))?;
                let answers = replies::breakpoints(body)?.into_iter().chain(iter::repeat(Breakpoint::default()));
                wanted.into_iter().zip(answers).collect()
            }
        };
        let breakpoints: Vec<_> = lines.iter().map(|line| (*line, places[line].clone())).collect();
        self.tell(breakpoints_event(&path, &breakpoints));
        self.breakpoints.insert(path, breakpoints);
        Ok(())
    }

    fn work_out_typed(&mut self, frame: i64, expression: &str) -> Result<Response, Failure> {
        if let Adapter::Lldb(_) = self.adapter {
            let names: Vec<_> = expression.trim().split('.').map(String::from).collect();
            if let Ok(value) = self.value(frame, &names) {
                return Ok(value);
            }
            if replies::has_part_of_tuple(expression) {
                return Err(failed("lldb cannot read a part of a tuple such as .0 in here. Write .__0 for it"));
            }
        }
        let start = Instant::now();
        // Not "repl", and not without a word: then lldb takes commands of its own too, such as `platform shell`.
        self.work_out(frame, expression, expression, "watch").map_err(|failure| match self.over {
            None if start.elapsed() >= PATIENCE => {
                let limit = PATIENCE.as_secs();
                failed(format!(
                    "This takes longer than {limit} seconds. The program cannot go on before it ends. Stop ends both."
                ))
            }
            _ => failure,
        })
    }

    fn value(&mut self, frame: i64, names: &[String]) -> Result<Response, Failure> {
        let is_name = |name: &String| {
            !name.is_empty() && name.chars().all(|sign| sign.is_alphanumeric() || matches!(sign, '_' | '$' | '#'))
        };
        let Some((first, inside)) = names.split_first().filter(|_| names.iter().all(is_name)) else {
            return Err(failed("only names can be looked up"));
        };
        let name = names.join(".");
        let mut path = name.clone();
        if let Adapter::Lldb(_) = self.adapter {
            // lldb wants `->` after a pointer, in Rust and Zig too, and calls the parts of a tuple `__0` and `__1`.
            path = first.clone();
            for name in inside {
                let part = if name.starts_with(|sign: char| sign.is_ascii_digit()) { "__" } else { "" };
                let direct = format!("{path}.{part}{name}");
                let is_there = self.work_out(frame, &direct, &direct, "hover").is_ok();
                path = if is_there { direct } else { format!("{path}->{part}{name}") };
            }
        }
        // For lldb, this word forbids everything but a path to a variable. The other two work out whatever they get.
        self.work_out(frame, &path, &name, "hover")
    }

    fn work_out(&mut self, frame: i64, expression: &str, name: &str, context: &str) -> Result<Response, Failure> {
        let arguments = json!({ "expression": expression, "frameId": frame, "context": context });
        let (variable, elements) = replies::evaluated(self.ask("evaluate", arguments)?, name)?;
        // lldb-dap does not say it here, and then it can be any number.
        let unknown = if let Adapter::Lldb(_) = self.adapter { u64::MAX } else { 0 };
        self.note_length(&variable, elements.unwrap_or(unknown));
        Ok(Response::Variables(vec![variable]))
    }

    fn note_length(&mut self, variable: &protocol::Variable, elements: u64) {
        if elements > MAX_ELEMENTS {
            self.long_arrays.insert(variable.reference, elements);
        }
    }

    fn variables(&mut self, reference: i64) -> Result<Response, Failure> {
        let length = self.long_arrays.get(&reference).copied();
        let arguments = match length {
            None => json!({ "variablesReference": reference }),
            Some(_) => {
                json!({ "variablesReference": reference, "filter": "indexed", "start": 0, "count": MAX_ELEMENTS })
            }
        };
        let mut variables = Vec::new();
        for (variable, elements) in replies::variables(self.ask("variables", arguments)?)? {
            self.note_length(&variable, elements);
            variables.push(variable);
        }
        if let Some(length) = length.filter(|_| variables.len() as u64 >= MAX_ELEMENTS) {
            let value = match length {
                u64::MAX => format!("no more than {MAX_ELEMENTS} are shown"),
                _ => format!("only the first {MAX_ELEMENTS} of {length} are shown"),
            };
            variables.push(protocol::Variable { name: "…".into(), value, reference: 0 });
        }
        Ok(Response::Variables(variables))
    }

    /// Sends a request to the adapter and waits for the answer.
    fn ask(&mut self, command: &str, arguments: Value) -> Result<Value, Failure> {
        let number = self.tell_adapter(command, arguments);
        self.answer(number)
    }

    /// Sends a request on the newest connection. Returns its number, which [`answer`](Self::answer) needs.
    fn tell_adapter(&mut self, command: &str, arguments: Value) -> i64 {
        let request = json!({ "type": "request", "command": command, "arguments": arguments });
        // There is no connection if the adapter could not be started. Then the request fails because all is over.
        let number = self.post(self.connections.len().saturating_sub(1), request);
        self.answers.insert(number, None);
        number
    }

    /// Puts a number on a message and sends it.
    fn post(&mut self, connection: usize, mut message: Value) -> i64 {
        self.last_request += 1;
        message["seq"] = self.last_request.into();
        // While we end the program, the second connection is already gone.
        if let Some(connection) = self.connections.get(connection) {
            // It fails only if the adapter has ended, which we also hear from the other direction.
            let _ = connection.send(message);
        }
        self.last_request
    }

    fn answer(&mut self, number: i64) -> Result<Value, Failure> {
        let answer = self.wait(|debugger| debugger.answers.get_mut(&number)?.take());
        self.answers.remove(&number);
        answer?
    }

    /// Handles what arrives until `found` gives something. Fails if the session is over or the adapter takes too long.
    fn wait<T>(&mut self, found: impl Fn(&mut Self) -> Option<T>) -> Result<T, Failure> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = found(self) {
                return Ok(found);
            }
            if let Some(reason) = &self.over {
                return Err(failed(reason));
            }
            if !self.receive(deadline) {
                let silence = format!("the debugger did not answer within {} seconds", PATIENCE.as_secs());
                return Err(failed(self.with_hint(silence)));
            }
        }
    }

    /// Waits for one input and handles it, or keeps it for later if it is a request. Returns `false` once it is too late.
    fn receive(&mut self, deadline: Instant) -> bool {
        // Looking at the clock first matters: a program that prints without end always has a next message ready.
        let Some(left) = deadline.checked_duration_since(Instant::now()) else { return false };
        match self.inputs.recv_timeout(left) {
            Ok(Input::Adapter { connection, message }) => self.handle(connection, message),
            Ok(Input::FirstLine(line)) => self.first_line = Some(line),
            Ok(request) => {
                if matches!(request, Input::Quit | Input::Request { request: DebugRequest::Stop, .. }) {
                    self.finish("the program was stopped");
                }
                self.postponed.push_back(request);
            }
            Err(_) => return false,
        }
        true
    }

    fn handle(&mut self, connection: usize, message: io::Result<Option<Message>>) {
        if self.process.is_none() {
            return; // Said before the end, and read after we told the interface about it.
        }
        match message {
            Ok(Some(Message::Response { request_seq, success, message, body })) => {
                if let Some((_, thread, words)) = self.unexplained.take_if(|(number, ..)| *number == request_seq) {
                    let reason = body["exceptionId"].as_str().map_or(words, String::from);
                    self.tell_error(thread, reason);
                }
                // An answer that nobody waits for, or a second one, is dropped.
                if let Some(answer @ None) = self.answers.get_mut(&request_seq) {
                    *answer = Some(if success { Ok(body) } else { Err(replies::refusal(message, &body)) });
                }
            }
            Ok(Some(Message::Event { event, body })) => self.handle_event(connection, &event, &body),
            Ok(Some(Message::Request { seq, command, arguments })) => {
                let accept = self.adapter.is_js_debug() && connection == 0 && command == "startDebugging";
                if accept {
                    self.program_configuration = Some(arguments["configuration"].clone());
                }
                let answer = json!({ "type": "response", "request_seq": seq, "command": command, "success": accept });
                self.post(connection, answer);
            }
            Ok(None) => self.adapter_ended(),
            Err(error) => {
                self.in_control = false;
                self.finish(&format!("the debugger sent something we cannot read: {error}"));
            }
        }
    }

    fn adapter_ended(&mut self) {
        self.in_control = false;
        if self.over.is_some() {
            return;
        }
        // The program goes first, because it may hold the adapter's error output open.
        self.end_program();
        if let Some(process) = &mut self.process {
            let last_words = process.last_words();
            self.finish(&self.with_hint(last_words));
        }
    }

    /// Adds how to install debugpy, if it has never worked here. Python itself only says that a module is missing. If the user's
    /// setting names Python and nothing else, it says nothing at all.
    fn with_hint(&self, reason: String) -> String {
        let is_missing = !self.started && matches!(self.adapter, Adapter::Debugpy(..));
        if is_missing { format!("{reason}\n{PYTHON_HINT}") } else { reason }
    }

    fn handle_event(&mut self, connection: usize, event: &str, body: &Value) {
        match event {
            "initialized" => self.initialized = true,
            "process" => {
                let pid = body["systemProcessId"].as_u64().and_then(|pid| u32::try_from(pid).ok());
                // When we end the program by its number, 0 would mean ourselves, and 1 every program of this user. A debugger in a
                // container can say 1.
                self.program_started(pid.filter(|pid| !matches!(pid, 0 | 1)));
            }
            "breakpoint" => self.move_breakpoint(&body["breakpoint"]),
            "stopped" => {
                self.long_arrays.clear();
                self.stopped(connection, body);
            }
            // Other categories are the debugger's own remarks and statistics.
            "output" if matches!(body["category"].as_str(), Some("stdout" | "stderr")) => {
                let text = body["output"].as_str().unwrap_or_default().into();
                self.tell(Event::Output { text });
            }
            // Windows gives codes above the largest `i32` after a crash. Like Rust itself, we show them as negative.
            "exited" => self.exit = body["exitCode"].as_i64().map(|code| code as i32),
            "terminated" if connection == 0 => {
                self.in_control = false;
                self.pid = None;
                self.finish(ENDED);
            }
            _ => {}
        }
    }

    /// Tells the interface why the program has paused. For an error, that is what the program itself would call it.
    fn stopped(&mut self, connection: usize, body: &Value) {
        let word = |name: &str| body[name].as_str().unwrap_or_default();
        let (reason, details) = (word("reason"), word("description"));
        let is_error = reason == "exception";
        let thread = body["threadId"].as_i64().unwrap_or_default();
        let ask = |command| json!({ "type": "request", "command": command, "arguments": { "threadId": thread } });
        let has_hit = |place| body["hitBreakpointIds"].as_array().is_some_and(|hit| hit.contains(&json!(place)));
        let reason = match &self.adapter {
            // Such as `sys.exit(3)`. The program ends as it wants to.
            Adapter::Debugpy(..) if is_error && word("text") == "SystemExit" => {
                self.post(connection, ask("continue"));
                return;
            }
            // This is what it says about an error without a message.
            Adapter::Debugpy(..) if is_error && details == "exception: no description" => word("text").into(),
            Adapter::Debugpy(..) if !word("text").is_empty() => {
                [word("text"), details].join(": ").trim_end_matches(": ").into()
            }
            Adapter::JsDebug(_) if is_error => {
                let question = self.post(connection, ask("exceptionInfo"));
                self.unexplained = Some((question, thread, details.into()));
                return;
            }
            Adapter::Lldb(_) if self.panics.is_some_and(has_hit) => "a panic, and the output says why".into(),
            // Only this says which kind of crash it is, such as "signal SIGSEGV".
            _ if is_error && !details.is_empty() => details.into(),
            _ => reason.into(),
        };
        if is_error { self.tell_error(thread, reason) } else { self.tell(Event::Stopped { thread, reason }) }
    }

    /// A program can call its errors anything. `throw "step"` must not look like the end of a step.
    fn tell_error(&mut self, thread: i64, error: String) {
        let is_usual = matches!(error.as_str(), "" | "breakpoint" | "step" | "pause");
        let reason = if is_usual { format!("an error: \"{error}\"") } else { error };
        self.tell(Event::Stopped { thread, reason });
    }

    fn program_started(&mut self, pid: Option<u32>) {
        if !mem::replace(&mut self.started, true) {
            self.pid = pid;
            self.tell(Event::DebugStarted { pid });
        }
    }

    fn move_breakpoint(&mut self, news: &Value) {
        let Ok(news @ Breakpoint { id: Some(_), .. }) = Breakpoint::deserialize(news) else { return };
        let mut files = self.breakpoints.iter_mut();
        let Some((path, breakpoints)) =
            files.find(|(_, all)| all.iter().any(|(_, old)| old.id == news.id && *old != news))
        else {
            return;
        };
        for (_, breakpoint) in breakpoints.iter_mut().filter(|(_, old)| old.id == news.id) {
            *breakpoint = news.clone();
        }
        let event = breakpoints_event(path, breakpoints);
        self.tell(event);
    }

    /// Notes that nothing more can be asked. The first reason counts, because the rest follow from it.
    fn finish(&mut self, reason: &str) {
        self.over.get_or_insert_with(|| reason.into());
    }

    /// Ends the program, then the adapter, and tells the interface. Does nothing the second time.
    fn shut_down(&mut self) {
        if self.has_ended.swap(true, Ordering::Release) {
            return;
        }
        self.finish("the program was stopped");
        // If the debugger says later how the program ended, that was our doing and means nothing to the user.
        let exit = self.exit;
        // On Windows, taskkill can use much of the time the backend gives us to stop both processes.
        let deadline = Instant::now() + GRACE;
        // Not left to the debugger, because lldb-dap would end only the program itself and not what that has started.
        // js-debug would end with its program here, so it is asked first.
        if !self.adapter.is_js_debug() {
            self.end_program();
        }
        let program = self.pid;
        if self.in_control {
            // Of js-debug's two connections, only the first can end the program.
            self.connections.truncate(1);
            let (command, arguments) = self.adapter.stop_request();
            let request = self.tell_adapter(command, arguments);
            while self.in_control && self.answers[&request].is_none() && self.receive(deadline) {}
        }
        // If the launch failed, we may have heard of the program only now. And js-debug forgets what its program has started.
        self.pid = self.pid.or(program);
        self.end_program();
        self.process = None;
        if self.started {
            self.tell(Event::DebugEnded { exit });
        }
    }

    /// Ends the program and what it has started, if we know its number.
    fn end_program(&mut self) {
        if let (Some(pid), Some(process)) = (self.pid.take(), &mut self.process) {
            process.kill_program(pid);
        }
    }

    /// Sends an event to the interface. If nobody receives any more, there is nobody to tell.
    fn tell(&self, event: Event) {
        let _ = self.send.send(ToUi::Event(event));
    }
}

fn breakpoints_event(path: &str, breakpoints: &[(u32, Breakpoint)]) -> Event {
    Event::Breakpoints { path: path.into(), lines: breakpoints.iter().map(|(_, place)| place.line).collect() }
}
