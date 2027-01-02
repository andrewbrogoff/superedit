//! Starts a debug adapter and carries messages to and from it, and holds everything that differs between the three we use.
//!
//! debugpy and lldb-dap talk through their input and output. js-debug instead prints a port number and waits for network
//! connections from this computer.
//!
//! Reading and writing happen on threads of their own, so an adapter that has frozen cannot freeze the [session](crate::Session).

use crate::{failed, replies::Message, session::Input};
use process_wrap::std::{ChildWrapper, CommandWrap};
use protocol::content_length::{read_frame, write_frame};
use protocol::{Failure, Launch, ToolCommand, Variables};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::slice::from_ref;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel};
use std::thread;
use std::time::{Duration, Instant};

/// How long an adapter may take for one answer. Large programs can keep one busy for several seconds.
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);

/// How long the adapter may take to end the program before we kill both, and how long we wait for its last words.
pub(crate) const GRACE: Duration = Duration::from_secs(2);

/// What Python needs for debugging, and how to get it.
///
/// Debian and Ubuntu refuse `pip install` outside of a virtual environment, so this shows how to make one. It also has the libraries
/// of the system, because a program without an environment of its own runs in it.
pub const PYTHON_HINT: &str = if cfg!(windows) {
    "Debugging Python needs Python 3.11 or newer with debugpy, which `python -m pip install debugpy` installs. \
    To use another Python, write the whole command into .config\\superedit\\tools.json in your home folder: \
    { \"python\": [\"C:\\\\path\\\\to\\\\python.exe\", \"-P\", \"-m\", \"debugpy.adapter\"] }"
} else {
    "Debugging Python needs Python 3.11 or newer with debugpy, which `python3 -m pip install debugpy` installs. \
    If pip refuses, give debugpy a place of its own: `python3 -m venv --system-site-packages \
    ~/.config/superedit/python && ~/.config/superedit/python/bin/pip install debugpy`. \
    Then write the whole command, with the name of your home folder, into ~/.config/superedit/tools.json: \
    { \"python3\": [\"/home/you/.config/superedit/python/bin/python\", \"-P\", \"-m\", \"debugpy.adapter\"] }"
};

/// The most text kept of what an adapter prints outside the protocol.
const MAX_PRINTED: u64 = 16 << 10;

/// The debuggers we use, and how to start each.
#[derive(Clone, Debug)]
pub enum Adapter {
    /// For Python: `python -P -m debugpy.adapter`, which must be 3.11 or later. The program runs in the Python named second, which
    /// needs no debugpy, or else in the same one.
    ///
    /// What to debug is a file that ends in `.py`, or a module such as `pytest`, which runs as with `python -m pytest`.
    ///
    /// Without `-P`, debugpy would run a `json.py` or `types.py` in our own working folder instead of Python's.
    Debugpy(ToolCommand, Option<Python>),
    /// For JavaScript: `node path/to/dapDebugServer.js`.
    JsDebug(ToolCommand),
    /// For programs made by a compiler, such as Rust, C, C++ and Zig: `lldb-dap`.
    Lldb(ToolCommand),
}

/// The Python that runs the user's program. The debugger itself goes on in its own.
#[derive(Clone, Debug)]
pub struct Python {
    /// Its path. A link must stay one, because Python finds the libraries by the place where it was started.
    pub interpreter: String,
    /// What the program gets instead of the debugger's own.
    pub variables: Variables,
}

impl Adapter {
    pub(crate) fn is_js_debug(&self) -> bool {
        matches!(self, Self::JsDebug(_))
    }

    /// What the `launch` request says.
    ///
    /// Programs started by the debugged one run freely. By default debugpy and js-debug would hold each of them until
    /// we debug it too, so the program would wait for them forever.
    pub(crate) fn configuration(&self, launch: &Launch) -> Value {
        let Launch { program, args, cwd, .. } = launch;
        match self {
            Self::Debugpy(tool, python) => {
                let kind = if program.ends_with(".py") { "program" } else { "module" };
                let mut configuration = json!({
                    kind: program, "args": args, "cwd": cwd, "console": "internalConsole", "subProcess": false,
                });
                // Without these, the program runs in debugpy's own Python.
                let Some(python) = python else { return configuration };
                configuration["python"] = python.interpreter.as_str().into();
                let variables = python.variables.iter().map(|(name, value)| (*name, value.to_string_lossy()));
                configuration["env"] = variables.collect();
                // The helper that starts and ends the program would also run in the program's Python. If that hangs at its start,
                // nobody could end it. The user's command can start with another tool, as in `uv run python`, which cannot run the helper.
                let name = Path::new(&tool.program).file_name().unwrap_or_default();
                if name.to_string_lossy().starts_with("python") {
                    configuration["debugLauncherPython"] = tool.program.as_str().into();
                }
                configuration
            }
            // Without `outputCapture`, js-debug passes on `console.log` but not `process.stdout.write`.
            Self::JsDebug(_) => {
                // It leaves out an empty argument in `args`. In `runtimeArgs`, where the program can stand too, it only leaves out
                // `--inspect-brk`. So that one gets lost only before an empty one.
                let last_empty = args.iter().rposition(String::is_empty);
                let (start, rest) = args.split_at(last_empty.map_or(0, |index| index + 1));
                json!({
                    "type": "pwa-node", "request": "launch", "cwd": cwd, "outputCapture": "std", "autoAttachChildProcesses": false,
                    "runtimeArgs": ([from_ref(program), start].concat()), "args": rest,
                })
            }
            Self::Lldb(_) => json!({ "program": program, "args": args, "cwd": cwd }),
        }
    }

    /// The request that makes the program pause at an error that it does not handle itself. A crash always pauses it.
    ///
    /// lldb-dap has no word for a panic of Rust, but every panic goes through the function `rust_panic`, after its message was printed.
    /// A panic that the program catches does so too. The breakpoint is set with a command of lldb, because the usual request puts it
    /// behind the first lines of the function. On Windows, that is behind a call that never returns.
    pub(crate) fn errors_request(&self) -> (&'static str, Value) {
        match self {
            Self::Debugpy(..) | Self::JsDebug(_) => ("setExceptionBreakpoints", json!({ "filters": ["uncaught"] })),
            Self::Lldb(_) => {
                let command = "`breakpoint set --skip-prologue false --name rust_panic";
                ("evaluate", json!({ "context": "repl", "expression": command }))
            }
        }
    }

    /// The request that ends the program. js-debug never answers `disconnect`. It also deletes its files in the temporary folder now,
    /// which it could not do if we just killed it.
    pub(crate) fn stop_request(&self) -> (&'static str, Value) {
        match self {
            Self::JsDebug(_) => ("terminate", json!({})),
            Self::Debugpy(..) | Self::Lldb(_) => ("disconnect", json!({ "terminateDebuggee": true })),
        }
    }
}

/// A running adapter. It is killed when this is dropped.
pub(crate) struct Process {
    /// js-debug holds its program together with itself, in a process group or, on Windows, a job. It is the only one that never says
    /// which process it started.
    child: Box<dyn ChildWrapper>,
    /// Gives what the adapter writes to its error output, line by line.
    complaint: Receiver<String>,
    /// Where js-debug waits for connections.
    port: Option<u16>,
}

impl Process {
    /// Starts the adapter. js-debug soon sends an [`Input::FirstLine`] to `inputs`, for [`find_port`](Self::find_port).
    /// Call [`connect`](Self::connect) next.
    pub(crate) fn start(adapter: &Adapter, inputs: &SyncSender<Input>) -> Result<Self, Failure> {
        let (Adapter::Debugpy(tool, _) | Adapter::JsDebug(tool) | Adapter::Lldb(tool)) = adapter;
        let mut command = Command::new(&tool.program);
        command.args(&tool.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if adapter.is_js_debug() {
            command.args(["0", "127.0.0.1"]); // any free port
        }
        let mut command = CommandWrap::from(command);
        if adapter.is_js_debug() {
            #[cfg(unix)]
            command.wrap(process_wrap::std::ProcessGroup::leader());
            #[cfg(windows)]
            command.wrap(process_wrap::std::JobObject);
        }
        let mut child =
            command.spawn().map_err(|error| failed(format!("could not start {}: {error}", tool.program)))?;
        let (sender, complaint) = channel();
        printed(child.stderr().take(), move |line| !line.is_empty() && sender.send(line).is_ok());
        if adapter.is_js_debug() {
            let inputs = inputs.clone();
            printed(child.stdout().take(), move |line| {
                let _ = inputs.send(Input::FirstLine(line));
                false
            });
        }
        Ok(Self { child, complaint, port: None })
    }

    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    /// Learns from js-debug's first line where it waits. The line is "Debug server listening at 127.0.0.1:41234". Returns whether
    /// it says so.
    pub(crate) fn find_port(&mut self, line: &str) -> bool {
        self.port = line.trim_end().rsplit(':').next().and_then(|port| port.parse().ok());
        self.port.is_some()
    }

    /// Opens a connection. Messages put into the returned sender go to the adapter. Its own go to `inputs`, marked with `number`.
    pub(crate) fn connect(&mut self, number: usize, inputs: SyncSender<Input>) -> io::Result<Sender<Value>> {
        if let Some(port) = self.port {
            let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
            read_messages(stream.try_clone()?, number, inputs);
            return Ok(write_messages(stream));
        }
        const ONCE: &str = "only js-debug gets a second connection";
        read_messages(self.child.stdout().take().expect(ONCE), number, inputs);
        Ok(write_messages(self.child.stdin().take().expect(ONCE)))
    }

    /// Ends the adapter and explains why it is of no use, in its own words if it left any.
    pub(crate) fn last_words(&mut self) -> String {
        // Without waiting for its end. That would free its number, and the kill in `drop` could hit a stranger.
        let _ = self.child.inner_mut().start_kill();
        // Something that the adapter has started can hold its error output open for ever.
        let deadline = Instant::now() + GRACE;
        let next = || self.complaint.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok();
        let complaint: String = std::iter::from_fn(next).collect();
        format!("the debugger stopped working\n{complaint}").trim_end().into()
    }

    /// Ends a program by its process number, together with what it has started. js-debug's own number stands for its program, which
    /// ends together with js-debug itself.
    pub(crate) fn kill_program(&mut self, pid: u32) {
        if pid == self.id() {
            // It fails if all of them have ended.
            let _ = self.child.start_kill();
        } else {
            kill_program(pid);
        }
    }
}

impl Drop for Process {
    /// Ends only the adapter. What a JavaScript program leaves running when it ends by itself goes on, as in a terminal.
    fn drop(&mut self) {
        // It fails only if the adapter has already ended, which is what we want.
        let _ = self.child.inner_mut().kill();
    }
}

/// Passes on every message from the adapter, and at last the end of its output or the error that makes the rest unreadable.
fn read_messages(output: impl Read + Send + 'static, connection: usize, inputs: SyncSender<Input>) {
    let mut output = BufReader::new(output);
    thread::spawn(move || {
        loop {
            let message = read_frame::<Message>(&mut output);
            let last = !matches!(message, Ok(Some(_)));
            // It fails once the session is over. Then the adapter is killed, so its output soon ends too.
            let _ = inputs.send(Input::Adapter { connection, message });
            if last {
                return;
            }
        }
    });
}

/// Sends what is put into the returned sender.
fn write_messages(mut input: impl Write + Send + 'static) -> Sender<Value> {
    let (sender, messages) = channel::<Value>();
    thread::spawn(move || {
        for message in messages {
            // An adapter that cannot be written to has ended. Its output says so too, and is what the session listens to.
            if write_frame(&mut input, &message).is_err() {
                return;
            }
        }
    });
    sender
}

/// Tells each line that an adapter prints, until `tell` wants no more. The end, or too much text, is told as an empty line.
fn printed(stream: Option<impl Read + Send + 'static>, mut tell: impl FnMut(String) -> bool + Send + 'static) {
    let mut stream = BufReader::new(stream.expect("all three streams are pipes"));
    thread::spawn(move || {
        let mut start = stream.by_ref().take(MAX_PRINTED);
        let mut next_line = || {
            let mut line = Vec::new();
            // After an error, what was read before it is still worth showing.
            let _ = start.read_until(b'\n', &mut line);
            String::from_utf8_lossy(&line).into_owned()
        };
        while tell(next_line()) {}
        // Whoever waits for more need not wait until the rest is read.
        drop(tell);
        // Nobody needs the rest, but an adapter whose pipe is full would freeze.
        let _ = io::copy(&mut stream, &mut io::sink());
    });
}

/// Ends a program by its process number, together with what it has started. Nothing happens if all of
/// that has already ended, or if it is known to be a stranger. Except on Windows, a child that has moved
/// to a process group of its own stays.
///
/// The standard library can only end programs it started.
fn kill_program(pid: u32) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        // debugpy and lldb-dap give the program a group of its own, and what it starts belongs to that too.
        let group = i32::try_from(pid).ok().and_then(Pid::from_raw).filter(|group| !is_stranger(*group));
        let _ = group.map(|group| kill_process_group(group, Signal::KILL));
    }
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// As in `cleanup.rs` of the `app` crate, which explains it. But here we compare with our own session, even if we are not its first
/// program.
#[cfg(unix)]
fn is_stranger(first: rustix::process::Pid) -> bool {
    use nix::unistd::{Pid, getsid};
    getsid(Some(Pid::from_raw(first.as_raw_pid()))).is_ok_and(|session| Ok(session) != getsid(None))
}
