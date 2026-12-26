//! Commands for terminal workers, and the worker of a running terminal. Closing the socket cancels registration or wakes a running
//! terminal, even when neither side of its pseudo terminal has any room left.

use super::flow::{Flow, MOST_IN_PIECE};
use super::{Activity, Launch, Terminal, WindowSize, shell, start};
use crate::environment;
use protocol::{Event, Failure, MOST_TERMINAL_INPUT, Response, TerminalAction, TerminalSize, ToUi};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Error, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

/// A program that left the session can hold the terminal open for ever. So after the end of the others, the output ends too when it
/// has been quiet for this long, or after this many bytes. The system keeps far less than that for us.
const QUIET: Duration = Duration::from_millis(250);
const MOST_AFTER_END: usize = 1 << 20;

type Question = Sender<io::Result<Vec<String>>>;

/// The dispatcher keeps one sender for each start on this connection.
#[derive(Default)]
pub struct Terminals(HashMap<u64, Worker>);

struct Worker {
    wake: UnixStream,
    actions: Sender<TerminalAction>,
    questions: Sender<Question>,
    registered: bool,
}

/// The worker's end of the connection.
pub struct Control {
    id: u64,
    socket: UnixStream,
    actions: Receiver<TerminalAction>,
    questions: Receiver<Question>,
    /// Never full. A thread of its own waits for a slow window, so that this one can always hear Stop.
    send: Sender<ToUi>,
    /// What the program has not taken yet.
    input: VecDeque<u8>,
    flow: Flow,
}

impl Terminals {
    /// Starts the user's shell in the open folder, which they trust. A thread of its own answers the request, unless this fails.
    pub(crate) fn start(
        &mut self,
        id: u64,
        folder: PathBuf,
        size: TerminalSize,
        send: SyncSender<ToUi>,
    ) -> Result<(), Failure> {
        let mut control = self.add(id, send).map_err(|error| Failure::Failed(error.to_string()))?;
        thread::spawn(move || {
            let started = control.start_shell(&folder, size);
            let result = match &started {
                Ok((shell, _)) => Ok(Response::TerminalStarted { shell: shell.clone() }),
                Err(error) => Err(Failure::Failed(error.to_string())),
            };
            let _ = control.send.send(ToUi::Response { id, result });
            control.run(started.map(|(_, terminal)| terminal));
        });
        Ok(())
    }

    /// Reserve the number before the starter can ask to be registered.
    pub fn add(&mut self, id: u64, send: SyncSender<ToUi>) -> io::Result<Control> {
        // A shell may have exited without Stop. This end only writes, so a read can only see EOF or WouldBlock.
        self.0.retain(|_, worker| !matches!(worker.wake.read(&mut [0]), Ok(0)));
        if self.0.contains_key(&id) {
            return Err(Error::other("the terminal is already running"));
        }
        let (wake, socket) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (action, actions) = mpsc::channel();
        let (question, questions) = mpsc::channel();
        self.0.insert(id, Worker { wake, actions: action, questions: question, registered: false });
        let (queue, messages) = mpsc::channel();
        // Sending fails only while the backend ends.
        thread::spawn(move || messages.into_iter().for_each(|message| drop(send.send(message))));
        Ok(Control { id, socket, actions, questions, send: queue, input: VecDeque::new(), flow: Flow::default() })
    }

    /// Passes on what the window wants, without waiting for the worker.
    pub fn tell(&mut self, id: u64, action: TerminalAction) {
        match action {
            TerminalAction::Stop => drop(self.0.remove(&id)),
            TerminalAction::Registered => {
                if let Some(worker) = self.0.get_mut(&id)
                    && !worker.registered
                {
                    worker.registered = worker.wake.write_all(b"R").is_ok();
                }
            }
            action => {
                if let Some(worker) = self.0.get_mut(&id)
                    && worker.registered
                    && worker.actions.send(action).is_ok()
                {
                    worker.wake();
                }
            }
        }
    }

    pub(crate) fn running(&mut self, ids: Vec<u64>) -> impl FnOnce() -> Result<Response, Failure> + use<> {
        let mut replies = Vec::new();
        for id in ids {
            if let Some(worker) = self.0.get_mut(&id)
                && worker.registered
            {
                let (send, reply) = mpsc::channel();
                if worker.questions.send(send).is_ok() {
                    worker.wake();
                    replies.push((id, reply));
                }
            }
        }
        move || {
            let end = Instant::now() + Duration::from_secs(2);
            let mut programs = Vec::new();
            for (id, reply) in replies {
                let names = match reply.recv_timeout(end.saturating_duration_since(Instant::now())) {
                    Ok(names) => names.map_err(|error| Failure::Failed(error.to_string()))?,
                    Err(RecvTimeoutError::Disconnected) => continue,
                    Err(RecvTimeoutError::Timeout) => {
                        return Err(Failure::Failed("the terminal took too long to answer".into()));
                    }
                };
                programs.extend(names.into_iter().map(|name| (id, name)));
            }
            Ok(Response::Running { programs })
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing alone may come too late: a program that is just being started has a copy of the socket for a moment.
        let _ = self.wake.shutdown(Shutdown::Both);
    }
}

impl Worker {
    /// A full socket already wakes the worker, which takes all that waits for it together.
    fn wake(&mut self) {
        let _ = self.wake.write(b"?");
    }
}

impl Control {
    fn start_shell(&mut self, folder: &Path, size: TerminalSize) -> io::Result<(String, Terminal)> {
        let shell = shell()?;
        let program = shell.program.clone();
        // The user may need this very terminal to repair a broken environment, so that is no reason to refuse one.
        let variables = environment::python(folder).unwrap_or_default().variables;
        let changes =
            variables.into_iter().filter_map(|(name, value)| Some((name.into(), Some(value.into_string().ok()?))));
        let terminal = start(folder, folder, Launch::Shell(shell), changes.collect(), cells(size), |leader| {
            self.register(leader)
        })?;
        Ok((program, terminal))
    }

    /// Use in the registration callback of `start`. Losing the trust in the folder closes the socket, as Stop does.
    pub fn register(&mut self, leader: u32) -> io::Result<()> {
        let _ = self.send.send(ToUi::Event(Event::TerminalSession { id: self.id, leader }));
        self.socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        // Nothing but Registered comes first. The end can be right behind it, and `step` looks for the rest before it waits.
        let registered = self.socket.read(&mut [0])?;
        self.socket.set_nonblocking(true)?;
        if registered == 0 || matches!(self.socket.read(&mut [0]), Ok(0)) {
            return Err(Error::other("the terminal start was cancelled"));
        }
        Ok(())
    }

    /// Serves the terminal until all of it is over, and says so. That finishes the registration even if the folder changed or the
    /// starter failed after Registered.
    pub fn run(mut self, started: io::Result<Terminal>) {
        let (code, reason) = match started {
            Ok(terminal) => self.serve(terminal),
            Err(error) => (None, error.to_string()),
        };
        let _ = self.send.send(ToUi::Event(Event::TerminalEnded { id: self.id, code, reason }));
    }

    /// Returns the exit code of the program, and what the user should know about the end.
    fn serve(&mut self, mut terminal: Terminal) -> (Option<i32>, String) {
        let mut code = None;
        let mut result = loop {
            match self.step(&mut terminal, None) {
                Ok(Activity { exit: Some(exit), .. }) => {
                    code = exit.exit_status();
                    break Ok(());
                }
                Ok(_) => {}
                Err(error) => break Err(error),
            }
        };
        let left = terminal.stop(|terminal, time| {
            let end = Instant::now() + time;
            while let rest = end.saturating_duration_since(Instant::now())
                && !rest.is_zero()
            {
                if result.is_ok() {
                    result = self.step(terminal, Some(rest)).map(drop);
                } else if terminal.wait(None, &mut [0; MOST_IN_PIECE], &[], Some(rest)).is_err() {
                    thread::sleep(rest);
                }
            }
        });
        let mut bytes_left = MOST_AFTER_END;
        while result.is_ok() && !terminal.is_drained() && bytes_left > 0 {
            match self.step(&mut terminal, Some(QUIET)) {
                Ok(Activity { control: false, written: 0, read: None, .. }) if self.flow.room() > 0 => break,
                Ok(activity) => bytes_left = bytes_left.saturating_sub(activity.read.unwrap_or(0)),
                Err(error) => result = Err(error),
            }
        }
        let left = match left {
            Ok(names) if names.is_empty() => String::new(),
            Ok(names) => format!("Still running: {}", names.join(", ")),
            Err(error) => error.to_string(),
        };
        let reasons = [result.err().map_or(String::new(), |error| error.to_string()), left];
        (code, reasons.into_iter().filter(|reason| !reason.is_empty()).collect::<Vec<_>>().join(". "))
    }

    /// Does what the window has asked for, then waits until something happens, but no longer than `limit`. An error ends the terminal
    /// at once. It has no text if the user wanted that.
    fn step(&mut self, terminal: &mut Terminal, limit: Option<Duration>) -> io::Result<Activity> {
        for action in self.actions.try_iter() {
            match action {
                TerminalAction::Input(bytes) if self.input.len() + bytes.len() > MOST_TERMINAL_INPUT => {
                    let _ = self.send.send(ToUi::Event(Event::InputRefused { id: self.id }));
                }
                TerminalAction::Input(bytes) => self.input.extend(bytes),
                TerminalAction::Resize(size) => terminal.resize(cells(size))?,
                TerminalAction::Parsed { through } if !self.flow.confirm(through) => {
                    return Err(Error::other("the window confirmed output that it did not get"));
                }
                TerminalAction::Parsed { .. } => {}
                TerminalAction::Registered | TerminalAction::Stop => unreachable!("`tell` keeps these two"),
            }
        }
        for answer in self.questions.try_iter() {
            let _ = answer.send(terminal.programs());
        }
        let mut output = [0; MOST_IN_PIECE];
        let output = &mut output[..self.flow.room()];
        let activity = terminal.wait(Some(&self.socket), output, self.input.as_slices().0, limit)?;
        self.input.drain(..activity.written);
        if let Some(count @ 1..) = activity.read {
            self.flow.sent(count);
            let _ = self.send.send(ToUi::Event(Event::TerminalOutput { id: self.id, bytes: output[..count].into() }));
        }
        if activity.control && self.socket.read(&mut [0; 256])? == 0 {
            return Err(Error::other(""));
        }
        Ok(activity)
    }
}

fn cells(size: TerminalSize) -> WindowSize {
    let TerminalSize { columns, rows, cell_width, cell_height } = size;
    WindowSize { num_lines: rows, num_cols: columns, cell_width, cell_height }
}
