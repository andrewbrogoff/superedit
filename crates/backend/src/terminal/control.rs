//! Commands for terminal workers. Stop wakes the worker even when neither side of its pseudo terminal
//! has any room left. The same queues and flow limits apply to both systems.

#[cfg(unix)]
use super::can_read;
use super::flow::{Flow, MOST_IN_PIECE};
#[cfg(unix)]
use super::keep_first;
use super::{Activity, Launch, Terminal, WindowSize, shell, start};
use crate::environment::{self, Chosen};
use protocol::{Event, Failure, MOST_TERMINAL_INPUT, Response, TerminalAction, TerminalSize, ToUi};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Error};
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::net::Shutdown;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

/// A program that left the session can hold the terminal open for ever. So after the end of the others, the output ends too when it
/// has been quiet for this long, or after this many bytes. The system keeps far less than that for us.
#[cfg(unix)]
const QUIET: Duration = Duration::from_millis(250);
#[cfg(unix)]
const MOST_AFTER_END: usize = 1 << 20;

type Question = Sender<io::Result<Vec<String>>>;

/// The dispatcher keeps one sender for each start on this connection.
#[derive(Default)]
pub struct Terminals(HashMap<u64, Worker>);

struct Worker {
    #[cfg(unix)]
    wake: UnixStream,
    #[cfg(windows)]
    wake: flume::Sender<()>,
    shared: Arc<Shared>,
    actions: Sender<TerminalAction>,
    questions: Sender<Question>,
}

/// What the worker must know at once, however much waits in the queue and the socket.
#[derive(Default)]
struct Shared {
    /// The user pressed Stop, trusts the folder no longer or has opened another one.
    is_stopped: AtomicBool,
    /// Ready to answer Running, including while the last background programs are being stopped.
    registered: AtomicBool,
    /// Only while the shell runs. A start or an end can take seconds, and nobody would count what comes in meanwhile.
    takes_input: AtomicBool,
}

/// The worker's end of the connection.
pub struct Control {
    id: u64,
    #[cfg(unix)]
    socket: UnixStream,
    #[cfg(windows)]
    socket: flume::Receiver<()>,
    shared: Arc<Shared>,
    actions: Receiver<TerminalAction>,
    questions: Receiver<Question>,
    /// Never full. A thread of its own waits for a slow window, so that this one can always hear Stop.
    send: Sender<ToUi>,
    /// What the program has not taken yet.
    input: VecDeque<u8>,
    pub(super) flow: Flow,
}

impl Terminals {
    /// Starts the user's shell in the open folder, which they trust. A thread of its own answers the request, unless this fails.
    pub(crate) fn start(
        &mut self,
        id: u64,
        folder: PathBuf,
        size: TerminalSize,
        chosen: Chosen,
        send: SyncSender<ToUi>,
    ) -> Result<(), Failure> {
        let mut control = self.add(id, send).map_err(|error| Failure::Failed(error.to_string()))?;
        thread::spawn(move || {
            let started = control.start_shell(&folder, &chosen, size);
            let result = match &started {
                Ok((response, _)) => {
                    #[cfg(windows)]
                    control.shared.registered.store(true, Relaxed);
                    control.shared.takes_input.store(true, Relaxed);
                    Ok(response.clone())
                }
                Err(error) => Err(Failure::Failed(error.to_string())),
            };
            let _ = control.send.send(ToUi::Response { id, result });
            control.run(started.map(|(_, terminal)| terminal));
        });
        Ok(())
    }

    /// Reserve the number while the terminal starts.
    pub fn add(&mut self, id: u64, send: SyncSender<ToUi>) -> io::Result<Control> {
        // A shell may have exited without Stop. Then nobody else holds this.
        self.0.retain(|_, worker| Arc::strong_count(&worker.shared) > 1);
        if self.0.contains_key(&id) {
            return Err(Error::other("the terminal is already running"));
        }
        #[cfg(unix)]
        let (wake, socket) = UnixStream::pair()?;
        #[cfg(unix)]
        wake.set_nonblocking(true)?;
        #[cfg(windows)]
        let (wake, socket) = flume::bounded(1);
        let (action, actions) = mpsc::channel();
        let (question, questions) = mpsc::channel();
        let shared = Arc::<Shared>::default();
        self.0.insert(id, Worker { wake, shared: Arc::clone(&shared), actions: action, questions: question });
        let (queue, messages) = mpsc::channel();
        // Sending fails only while the backend ends.
        thread::spawn(move || messages.into_iter().for_each(|message| drop(send.send(message))));
        Ok(Control {
            id,
            socket,
            shared,
            actions,
            questions,
            send: queue,
            input: VecDeque::new(),
            flow: Flow::default(),
        })
    }

    /// Passes on what the window wants, without waiting for the worker.
    pub fn tell(&mut self, id: u64, action: TerminalAction) {
        match action {
            TerminalAction::Stop => drop(self.0.remove(&id)),
            TerminalAction::Registered => {
                #[cfg(unix)]
                if let Some(worker) = self.0.get_mut(&id)
                    && !worker.shared.registered.load(Relaxed)
                {
                    worker.shared.registered.store(worker.wake.write_all(b"R").is_ok(), Relaxed);
                }
            }
            action => {
                let Some(worker) = self.0.get_mut(&id) else { return };
                let registered = worker.shared.registered.load(Relaxed);
                let is_wanted = match action {
                    // The window says each size once, also while the shell starts. It then waits in the queue.
                    TerminalAction::Resize(_) => true,
                    TerminalAction::Input(_) | TerminalAction::Answer(_) => worker.shared.takes_input.load(Relaxed),
                    _ => registered,
                };
                // Windows can finish starting between the load and the send. Only Unix needs Registered as its first byte.
                if is_wanted && worker.actions.send(action).is_ok() && (cfg!(windows) || registered) {
                    worker.wake();
                }
            }
        }
    }

    pub(crate) fn running(&mut self, ids: Vec<u64>) -> impl FnOnce() -> Result<Response, Failure> + use<> {
        let mut replies = Vec::new();
        for id in ids {
            if let Some(worker) = self.0.get_mut(&id)
                && worker.shared.registered.load(Relaxed)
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
        self.shared.is_stopped.store(true, Relaxed);
        // Closing alone may not wake it: a program that is just being started has a copy of the socket for a moment.
        #[cfg(unix)]
        let _ = self.wake.shutdown(Shutdown::Both);
    }
}

impl Worker {
    /// One wakeup suffices for all waiting commands.
    fn wake(&mut self) {
        #[cfg(unix)]
        let _ = self.wake.write(b"?");
        #[cfg(windows)]
        let _ = self.wake.try_send(());
    }
}

impl Control {
    #[cfg_attr(windows, expect(unused_mut, unused_variables, reason = "the order is kept only in the shells of Unix"))]
    fn start_shell(&mut self, folder: &Path, chosen: &Chosen, size: TerminalSize) -> io::Result<(Response, Terminal)> {
        let mut shell = shell()?;
        let program = shell.program.clone();
        let (variables, first, left_out) = environment::for_terminal(folder, chosen);
        let changes =
            variables.into_iter().filter_map(|(name, value)| Some((name.into(), Some(value.into_string().ok()?))));
        let mut changes = changes.collect();
        #[cfg(unix)]
        if let Some(first) = first.and_then(|first| first.into_string().ok()) {
            // If no file of ours can be made, the shell starts all the same, and its settings decide the order as they always did.
            let _ = keep_first(&mut shell, &mut changes, first, &["/etc/zshenv", "/etc/zsh/zshenv"]);
        }
        let cancelled = self.cancelled();
        #[cfg(unix)]
        let register = |leader| self.register(leader);
        // The outer job already covers this host if the backend dies.
        #[cfg(windows)]
        let register = |_| Ok(());
        let terminal = start(folder, folder, Launch::Shell(shell), changes, cells(size), register, &cancelled)?;
        Ok((Response::TerminalStarted { shell: program, left_out }, terminal))
    }

    /// For the `cancelled` of `start`.
    pub fn cancelled(&self) -> impl Fn() -> bool + use<> {
        let shared = Arc::clone(&self.shared);
        move || shared.is_stopped.load(Relaxed)
    }

    /// Use in the registration callback of `start`. Stop ends the wait too, and `start` asks `cancelled` after this.
    #[cfg(unix)]
    pub fn register(&mut self, leader: u32) -> io::Result<()> {
        let _ = self.send.send(ToUi::Event(Event::TerminalSession { id: self.id, leader }));
        // Before Registered nothing else is sent. The starter waits no longer than this either.
        if !can_read(&self.socket, Instant::now() + Duration::from_secs(10))? {
            return Err(Error::other("the window did not register the terminal in ten seconds"));
        }
        self.socket.set_nonblocking(true)?;
        let _ = self.socket.read(&mut [0]);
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
        let exit = loop {
            match self.step(&mut terminal, None) {
                Ok(Activity { exit: Some(exit), .. }) => break Ok(exit),
                Ok(_) => {}
                Err(error) => break Err(error),
            }
        };
        self.shared.takes_input.store(false, Relaxed);
        self.finish(terminal, exit)
    }

    #[cfg(unix)]
    fn finish(
        &mut self,
        mut terminal: Terminal,
        exit: io::Result<rustix::process::WaitIdStatus>,
    ) -> (Option<i32>, String) {
        let (code, signal, mut result) = match exit {
            Ok(exit) => (exit.exit_status(), exit.terminating_signal(), Ok(())),
            Err(error) => (None, None, Err(error)),
        };
        let mut tail = Vec::new();
        let mut truncated = false;
        let left = terminal.stop(|terminal, time| {
            let end = Instant::now() + time;
            loop {
                let rest = end.saturating_duration_since(Instant::now());
                if rest.is_zero() {
                    break;
                }
                if result.is_ok() && tail.is_empty() && self.flow.room() > 0 {
                    result = self.step(terminal, Some(rest)).map(drop);
                    continue;
                }
                if result.is_ok() {
                    result = self.commands(terminal);
                }
                // A job can block writing its last message before it saves. Drain even after the buffer fills.
                let mut bytes = [0; MOST_IN_PIECE];
                match terminal.wait(None, &mut bytes, &[], Some(rest)) {
                    Ok(Activity { read: Some(count), .. }) if result.is_ok() => {
                        let keep = count.min(MOST_AFTER_END - tail.len());
                        tail.extend_from_slice(&bytes[..keep]);
                        truncated |= keep < count;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if result.is_ok() {
                            result = Err(error);
                        }
                        thread::sleep(rest);
                    }
                }
            }
        });
        let mut bytes_left = MOST_AFTER_END - tail.len();
        if result.is_ok() {
            result = self.send_tail(&mut terminal, &tail);
        }
        while result.is_ok() && !terminal.is_drained() && bytes_left != 0 {
            match self.step(&mut terminal, Some(QUIET)) {
                // Nothing came although there was room for it, so the last output is through.
                Ok(Activity { control: false, written: 0, read: None, .. }) if self.flow.room() > 0 => break,
                Ok(activity) => bytes_left = bytes_left.saturating_sub(activity.read.unwrap_or(0)),
                Err(error) => result = Err(error),
            }
        }
        let mut reasons = vec![result.err().map_or(String::new(), |error| error.to_string())];
        if let Some(signal) = signal {
            reasons.push(format!("Ended by signal {signal}"));
        }
        if truncated {
            reasons.push("Terminal output exceeded the 1 MiB shutdown limit. Some output was left out".into());
        } else if bytes_left == 0 && !terminal.is_drained() {
            reasons.push("Terminal output reached the 1 MiB shutdown limit".into());
        }
        match left {
            Ok(names) => reasons.extend(names.into_iter().map(|name| format!("{name} is still running"))),
            Err(error) => reasons.push(error.to_string()),
        }
        reasons.retain(|reason| !reason.is_empty());
        (code, reasons.join(". "))
    }

    /// Send the bytes saved during shutdown before reading any more from the terminal.
    #[cfg(unix)]
    fn send_tail(&mut self, terminal: &mut Terminal, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            self.commands(terminal)?;
            let count = self.flow.room().min(bytes.len());
            if count == 0 {
                if terminal.wait(Some(&self.socket), &mut [], &[], Some(QUIET))?.control {
                    let _ = self.socket.read(&mut [0; 256])?;
                }
            } else {
                self.output(&bytes[..count]);
                bytes = &bytes[count..];
            }
        }
        Ok(())
    }

    fn output(&mut self, bytes: &[u8]) {
        self.flow.sent(bytes.len());
        let _ = self.send.send(ToUi::Event(Event::TerminalOutput { id: self.id, bytes: bytes.into() }));
    }

    fn commands(&mut self, terminal: &mut Terminal) -> io::Result<()> {
        if self.shared.is_stopped.load(Relaxed) {
            return Err(Error::other(""));
        }
        for action in self.actions.try_iter() {
            let is_from_the_user = matches!(action, TerminalAction::Input(_));
            match action {
                TerminalAction::Input(bytes) | TerminalAction::Answer(bytes)
                    if self.input.len() + bytes.len() > MOST_TERMINAL_INPUT =>
                {
                    if is_from_the_user {
                        let _ = self.send.send(ToUi::Event(Event::InputRefused { id: self.id }));
                    }
                }
                TerminalAction::Input(bytes) | TerminalAction::Answer(bytes) => {
                    if is_from_the_user {
                        terminal.before_a_key();
                    }
                    self.input.extend(bytes);
                }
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
        Ok(())
    }

    /// Does what the window has asked for, then waits until something happens, but no longer than `limit`. An error ends the terminal
    /// at once. It has no text if the user wanted that.
    pub(super) fn step(&mut self, terminal: &mut Terminal, limit: Option<Duration>) -> io::Result<Activity> {
        self.commands(terminal)?;
        let mut output = [0; MOST_IN_PIECE];
        let output = &mut output[..self.flow.room()];
        let activity = terminal.wait(Some(&self.socket), output, self.input.as_slices().0, limit)?;
        self.input.drain(..activity.written);
        if let Some(count @ 1..) = activity.read {
            self.output(&output[..count]);
        }
        #[cfg(unix)]
        if activity.control {
            let _ = self.socket.read(&mut [0; 256])?;
        }
        Ok(activity)
    }
}

fn cells(size: TerminalSize) -> WindowSize {
    let TerminalSize { columns, rows, cell_width, cell_height } = size;
    WindowSize { num_lines: rows, num_cols: columns, cell_width, cell_height }
}
