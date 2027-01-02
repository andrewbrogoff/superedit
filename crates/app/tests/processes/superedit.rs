//! The test's side: starts an interface, talks through it, and keeps an eye on every process.

use crate::{PATIENCE, roles};
use protocol::{Event, Failure, Request, Response, ToBackend, ToUi, frame};
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{env, thread};

/// One running superedit, with a connection from each of its processes.
pub struct Superedit {
    /// What to start. This is the test program itself.
    pub program: PathBuf,
    interface: Option<Child>,
    input: Option<ChildStdin>,
    messages: Receiver<ToUi>,
    /// Where the processes connect to.
    address: String,
    arrivals: Receiver<Witness>,
    /// Those that connected, but were not asked for yet.
    waiting: Vec<Witness>,
    last_id: u64,
}

impl Superedit {
    pub fn start(tools: &str) -> Self {
        Self::start_in(Path::new("."), tools)
    }

    /// Starts an interface that passes everything on, and a backend with these tools. Debugged programs run in `folder`.
    pub fn start_in(folder: &Path, tools: &str) -> Self {
        let mut superedit = Self::prepare();
        superedit.run("interface", folder, tools);
        superedit
    }

    /// Starts an interface that never reads what the backend says.
    pub fn start_silent(tools: &str) -> Self {
        let mut superedit = Self::prepare();
        superedit.run("silent interface", Path::new("."), tools);
        superedit
    }

    /// Only listens for processes.
    pub fn prepare() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (arrived, arrivals) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let witness = Witness::new(stream.unwrap());
                if arrived.send(witness).is_err() {
                    return;
                }
            }
        });
        let messages = mpsc::channel().1;
        let program = env::current_exe().unwrap();
        Self { program, interface: None, input: None, messages, address, arrivals, waiting: Vec::new(), last_id: 0 }
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command.env(roles::ADDRESS, &self.address);
        command
    }

    /// This test program in another role.
    pub fn program(&self, role: &[&str]) -> Command {
        let mut command = self.command(&self.program);
        command.args(role);
        command
    }

    pub fn run(&mut self, role: &str, folder: &Path, tools: &str) {
        self.run_with(role, folder, tools, |_| {});
    }

    /// The same, after a last change to the command.
    pub fn run_with(&mut self, role: &str, folder: &Path, tools: &str, change: impl FnOnce(&mut Command)) {
        let mut command = self.program(&[role]);
        command.env(roles::TOOLS, tools).current_dir(folder).stdin(Stdio::piped()).stdout(Stdio::piped());
        if folder == Path::new(".") {
            // Only the real tools are looked up there. Cleaning up must work without it.
            command.env("PATH", "");
        }
        change(&mut command);
        let mut interface = command.spawn().unwrap();
        self.input = interface.stdin.take();
        let mut output = interface.stdout.take().unwrap();
        self.interface = Some(interface);
        // No message waits here, so a test that takes none is an interface that is stuck.
        let (send, messages) = mpsc::sync_channel(0);
        self.messages = messages;
        thread::spawn(move || {
            while let Ok(Some(message)) = frame::read_frame(&mut output) {
                if send.send(message).is_err() {
                    return;
                }
            }
        });
    }

    /// Waits for a process with this name to connect.
    pub fn meet(&mut self, name: &str) -> Witness {
        loop {
            if let Some(index) = self.waiting.iter().position(|witness| witness.name == name) {
                return self.waiting.remove(index);
            }
            let arrival = self.arrivals.recv_timeout(PATIENCE);
            self.waiting.push(arrival.unwrap_or_else(|_| panic!("{name} never started")));
        }
    }

    pub fn request(&mut self, body: Request) {
        self.last_id += 1;
        self.send(ToBackend::Request { id: self.last_id, body });
    }

    pub fn send(&mut self, message: ToBackend) {
        frame::write_frame(self.input.as_mut().unwrap(), &message).unwrap();
    }

    /// Sends a request and waits for the answer. News is skipped.
    pub fn ask(&mut self, body: Request) -> Result<Response, Failure> {
        self.request(body);
        loop {
            if let ToUi::Response { id, result } = self.next_message()
                && id == self.last_id
            {
                return result;
            }
        }
    }

    /// Finds the only program that the backend has started, by asking the system. For a real tool, which does not connect to us.
    pub fn only_child_of_backend(&mut self) -> String {
        let backend = self.meet("backend");
        let output = Command::new("ps").args(["-A", "-o", "ppid=", "-o", "pid="]).output().unwrap();
        let lines = String::from_utf8(output.stdout).unwrap();
        let mut processes = lines.lines().filter_map(|line| line.trim().split_once(' '));
        let (_, child) = processes.find(|(parent, _)| *parent == backend.process).unwrap();
        self.waiting.push(backend);
        child.trim().into()
    }

    /// The numbers of all processes that somebody here has started, directly or not. They have the address among their variables.
    #[cfg(target_os = "linux")]
    pub fn all_processes(&self) -> Vec<String> {
        let address = format!("{}={}", roles::ADDRESS, self.address);
        let has_address = |process: &std::fs::DirEntry| {
            let variables = std::fs::read(process.path().join("environ")).unwrap_or_default();
            variables.split(|byte| *byte == 0).any(|variable| variable == address.as_bytes())
        };
        let processes = std::fs::read_dir("/proc").unwrap().map(Result::unwrap).filter(has_address);
        let mut processes: Vec<_> = processes.map(|process| process.file_name().into_string().unwrap()).collect();
        processes.sort();
        processes
    }

    pub fn next_message(&mut self) -> ToUi {
        self.messages.recv_timeout(PATIENCE).expect("superedit said nothing more")
    }

    pub fn wait_for(&mut self, wanted: impl Fn(&Event) -> bool) {
        while !matches!(self.next_message(), ToUi::Event(event) if wanted(&event)) {}
    }

    pub fn wait_for_end_of_backend(&mut self) {
        self.wait_for(|event| *event == roles::end_of_backend());
    }

    /// Tells the interface to let its backend go. The interface itself stays.
    pub fn close_input(&mut self) {
        self.input = None;
    }

    pub fn kill_interface(&mut self) {
        let interface = self.interface.as_mut().unwrap();
        interface.kill().unwrap();
        interface.wait().unwrap();
    }

    /// Lets the interface end by itself, if it was not killed, and checks that whatever was still running goes with it.
    pub fn end(mut self) {
        self.close_input();
        // This is what it waits for.
        drop(self.meet("interface"));
        let start = Instant::now();
        while self.interface.as_mut().unwrap().try_wait().unwrap().is_none() {
            assert!(start.elapsed() < PATIENCE, "the interface did not end");
            thread::sleep(Duration::from_millis(20));
        }
        self.waiting.extend(self.arrivals.try_iter());
        for witness in self.waiting.drain(..) {
            witness.wait_until_gone();
        }
    }
}

/// The connection of one process, which lasts exactly as long as the process.
pub struct Witness {
    name: String,
    pub process: String,
    connection: BufReader<TcpStream>,
}

impl Witness {
    /// The first line is a name and a process number. The programs of the `dap` tests send their folder instead.
    fn new(connection: TcpStream) -> Self {
        connection.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut connection = BufReader::new(connection);
        let mut line = String::new();
        connection.read_line(&mut line).unwrap();
        let line = line.trim_end().rsplit(['/', '\\']).next().unwrap();
        let (name, process) = line.split_once(' ').unwrap_or((line, ""));
        Self { name: name.into(), process: process.into(), connection }
    }

    /// Waits until the process is gone. If it is a backend, its whole group must go too. This finds real tools, which do not
    /// connect to us.
    pub fn wait_until_gone(mut self) {
        self.last_words();
        let start = Instant::now();
        while cfg!(unix) && self.name == "backend" && group_exists(&self.process) {
            assert!(start.elapsed() < PATIENCE, "something in the group of the backend is still running");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until the process is gone. Returns what it said last.
    pub fn last_words(&mut self) -> String {
        let mut words = Vec::new();
        if let Err(error) = self.connection.read_to_end(&mut words) {
            // This is how Windows reports a killed process.
            assert_eq!(error.kind(), ErrorKind::ConnectionReset, "{} is still running", self.name);
        }
        String::from_utf8(words).unwrap()
    }

    pub fn is_there(&mut self) -> bool {
        self.set_patience(Duration::from_millis(1));
        let answer = self.connection.fill_buf().map(<[u8]>::len);
        self.set_patience(PATIENCE);
        matches!(answer, Err(error) if is_timeout(error.kind()))
    }

    /// Waits for the next line, which is a number.
    pub fn next_number(&mut self) -> usize {
        let mut line = String::new();
        self.connection.read_line(&mut line).unwrap();
        line.trim_end().parse().expect("the process ended")
    }

    pub fn wait_for_number(&mut self, number: usize) {
        while self.next_number() < number {}
    }

    /// Waits until the process is gone. Returns the last number that was not read yet.
    pub fn last_number(&mut self) -> Option<usize> {
        self.last_words().lines().next_back().map(|number| number.parse().unwrap())
    }

    /// Waits for the first number, then reads on until no more come. Returns the last.
    pub fn numbers_until_quiet(&mut self) -> usize {
        let mut text = Vec::new();
        self.connection.read_until(b'\n', &mut text).unwrap();
        self.set_patience(Duration::from_secs(1));
        let error = self.connection.read_to_end(&mut text).expect_err("the process ended");
        assert!(is_timeout(error.kind()), "{error}");
        self.set_patience(PATIENCE);
        String::from_utf8(text).unwrap().lines().last().unwrap().parse().unwrap()
    }

    fn set_patience(&self, patience: Duration) {
        self.connection.get_ref().set_read_timeout(Some(patience)).unwrap();
    }

    pub fn kill(&self) {
        kill(&self.process);
    }

    pub fn freeze(&self) {
        freeze(&self.process);
    }
}

fn group_exists(group: &str) -> bool {
    let output = Command::new("ps").args(["-A", "-o", "pgid=", "-o", "stat="]).output().unwrap();
    let processes = String::from_utf8(output.stdout).unwrap();
    // One with the state Z has ended, but its parent has not asked how yet.
    processes
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .any(|(its_group, state)| its_group == group && !state.trim().starts_with('Z'))
}

/// Ends a process at once, as the system does when it runs out of memory.
fn kill(process: &str) {
    let (program, args) =
        if cfg!(windows) { ("taskkill", ["/F", "/PID", process]) } else { ("kill", ["-s", "KILL", process]) };
    assert!(Command::new(program).args(args).stdout(Stdio::null()).status().unwrap().success());
}

/// Stops a process without ending it. Windows has no such thing.
pub fn freeze(process: &str) {
    assert!(Command::new("kill").args(["-s", "STOP", process]).status().unwrap().success());
}

fn is_timeout(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::WouldBlock | ErrorKind::TimedOut)
}
