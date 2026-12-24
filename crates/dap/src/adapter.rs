//! Starts a debug adapter and carries messages to and from it, and holds everything that differs between the three we use.
//!
//! debugpy and lldb-dap talk through their input and output. js-debug instead prints a port number and waits for network
//! connections from this computer.
//!
//! Reading and writing happen on threads of their own, so an adapter that has frozen cannot freeze the [session](crate::Session).

use crate::{failed, replies::Message, session::Input};
use protocol::content_length::{read_frame, write_frame};
use protocol::{Failure, Launch, ToolCommand};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel};
use std::thread;
use std::time::Duration;

/// How long an adapter may take for one answer. Large programs can keep one busy for several seconds.
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);

/// The most text kept of what an adapter prints outside the protocol.
const MAX_PRINTED: u64 = 16 << 10;

/// The debuggers we use, and how to start each.
#[derive(Clone, Debug)]
pub enum Adapter {
    /// For Python: `python -P -m debugpy.adapter`. The program runs in the same Python, which must be 3.11 or later.
    ///
    /// Without `-P`, debugpy would run a `json.py` or `types.py` in our own working folder instead of Python's.
    Debugpy(ToolCommand),
    /// For JavaScript: `node path/to/dapDebugServer.js`.
    JsDebug(ToolCommand),
    /// For programs made by a compiler, such as Rust, C, C++ and Zig: `lldb-dap`.
    Lldb(ToolCommand),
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
            Self::Debugpy(_) => json!({
                "program": program, "args": args, "cwd": cwd, "console": "internalConsole", "subProcess": false,
            }),
            // Without `outputCapture`, js-debug passes on `console.log` but not `process.stdout.write`.
            Self::JsDebug(_) => json!({
                "type": "pwa-node", "request": "launch", "program": program, "args": args, "cwd": cwd,
                "outputCapture": "std", "autoAttachChildProcesses": false,
            }),
            Self::Lldb(_) => json!({ "program": program, "args": args, "cwd": cwd }),
        }
    }

    /// The request that ends the program. js-debug never answers `disconnect`.
    pub(crate) fn stop_request(&self) -> (&'static str, Value) {
        match self {
            Self::JsDebug(_) => ("terminate", json!({})),
            Self::Debugpy(_) | Self::Lldb(_) => ("disconnect", json!({ "terminateDebuggee": true })),
        }
    }
}

/// A running adapter. It is killed when this is dropped.
pub(crate) struct Process {
    child: Child,
    /// Gives what the adapter wrote to its error output, once, after it has ended.
    complaint: Receiver<String>,
    /// Where js-debug waits for connections.
    port: Option<u16>,
}

impl Process {
    /// Starts the adapter. js-debug soon sends an [`Input::FirstLine`] to `inputs`, for [`find_port`](Self::find_port).
    /// Call [`connect`](Self::connect) next.
    pub(crate) fn start(adapter: &Adapter, inputs: &SyncSender<Input>) -> Result<Self, Failure> {
        let (Adapter::Debugpy(tool) | Adapter::JsDebug(tool) | Adapter::Lldb(tool)) = adapter;
        let mut command = Command::new(&tool.program);
        command.args(&tool.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if adapter.is_js_debug() {
            command.args(["0", "127.0.0.1"]); // any free port
        }
        let mut child =
            command.spawn().map_err(|error| failed(format!("could not start {}: {error}", tool.program)))?;
        let (sender, complaint) = channel();
        printed(child.stderr.take(), |stream, text| stream.read_to_end(text), move |text| drop(sender.send(text)));
        if adapter.is_js_debug() {
            let inputs = inputs.clone();
            let tell = move |line| drop(inputs.send(Input::FirstLine(line)));
            printed(child.stdout.take(), |stream, text| stream.read_until(b'\n', text), tell);
        }
        Ok(Self { child, complaint, port: None })
    }

    /// Learns from js-debug's first line where it waits. The line is "Debug server listening at 127.0.0.1:41234".
    pub(crate) fn find_port(&mut self, line: &str) -> Result<(), Failure> {
        let port = line.trim_end().rsplit(':').next().and_then(|port| port.parse().ok());
        self.port = Some(port.ok_or_else(|| failed(self.last_words()))?);
        Ok(())
    }

    /// Opens a connection. Messages put into the returned sender go to the adapter. Its own go to `inputs`, marked with `number`.
    pub(crate) fn connect(&mut self, number: usize, inputs: SyncSender<Input>) -> io::Result<Sender<Value>> {
        if let Some(port) = self.port {
            let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
            read_messages(stream.try_clone()?, number, inputs);
            return Ok(write_messages(stream));
        }
        const ONCE: &str = "only js-debug gets a second connection";
        read_messages(self.child.stdout.take().expect(ONCE), number, inputs);
        Ok(write_messages(self.child.stdin.take().expect(ONCE)))
    }

    /// Ends the adapter and explains why it is of no use, in its own words if it left any.
    pub(crate) fn last_words(&mut self) -> String {
        self.kill();
        let complaint = self.complaint.recv_timeout(PATIENCE).unwrap_or_default();
        format!("the debugger stopped working\n{complaint}").trim_end().into()
    }

    fn kill(&mut self) {
        // Both fail only if the adapter has already ended, which is what we want.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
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

/// Tells the first part of what an adapter prints, as much as `read` takes.
fn printed(
    stream: Option<impl Read + Send + 'static>,
    read: fn(&mut dyn BufRead, &mut Vec<u8>) -> io::Result<usize>,
    tell: impl FnOnce(String) + Send + 'static,
) {
    let mut stream = BufReader::new(stream.expect("all three streams are pipes"));
    thread::spawn(move || {
        let mut bytes = Vec::new();
        // After an error, what was read before it is still worth showing.
        let _ = read(&mut stream.by_ref().take(MAX_PRINTED), &mut bytes);
        tell(String::from_utf8_lossy(&bytes).into_owned());
        // Nobody needs the rest, but an adapter whose pipe is full would freeze.
        let _ = io::copy(&mut stream, &mut io::sink());
    });
}

/// Ends a program by its process number, together with what it has started. Nothing happens if all of
/// that has already ended, or if it is known to be a stranger. Except on Windows, a child that has moved
/// to a process group of its own stays.
///
/// The standard library can only end programs it started.
pub(crate) fn kill_program(pid: u32) {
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
