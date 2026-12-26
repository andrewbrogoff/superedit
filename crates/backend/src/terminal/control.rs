//! Commands for terminal workers. Closing the socket cancels registration or wakes a running terminal,
//! even when neither side of its pseudo terminal has any room left.

use super::Terminal;
use protocol::{Event, Failure, Response, TerminalAction, ToUi};
use std::collections::HashMap;
use std::io::{self, Error, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

type Question = Sender<io::Result<Vec<String>>>;

/// The dispatcher keeps one sender for each start on this connection.
#[derive(Default)]
pub struct Terminals(HashMap<u64, Worker>);

struct Worker {
    wake: UnixStream,
    questions: Sender<Question>,
    registered: bool,
}

/// The worker's end of the connection.
pub struct Control {
    id: u64,
    socket: UnixStream,
    questions: Receiver<Question>,
}

impl Terminals {
    /// Reserve the number before the starter can ask to be registered.
    pub fn add(&mut self, id: u64) -> io::Result<Control> {
        // A shell may have exited without Stop. This end only writes, so a read can only see EOF or WouldBlock.
        self.0.retain(|_, worker| !matches!(worker.wake.read(&mut [0]), Ok(0)));
        if self.0.contains_key(&id) {
            return Err(Error::other("the terminal is already running"));
        }
        let (wake, socket) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (send, questions) = mpsc::channel();
        self.0.insert(id, Worker { wake, questions: send, registered: false });
        Ok(Control { id, socket, questions })
    }

    pub(crate) fn tell(&mut self, id: u64, action: TerminalAction) {
        match action {
            TerminalAction::Stop => drop(self.0.remove(&id)),
            TerminalAction::Registered => {
                if let Some(worker) = self.0.get_mut(&id)
                    && !worker.registered
                {
                    worker.registered = worker.wake.write_all(b"R").is_ok();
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
                    // A full socket already wakes the worker, which takes all the questions together.
                    let _ = worker.wake.write(b"?");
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

impl Control {
    /// Use in the registration callback of `start`, before the final trust check.
    pub fn register(&mut self, leader: u32, send: impl FnOnce(&ToUi) -> io::Result<()>) -> io::Result<()> {
        send(&ToUi::Event(Event::TerminalSession { id: self.id, leader }))?;
        self.socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut byte = [0];
        if self.socket.read(&mut byte)? == 0 || byte != *b"R" {
            return Err(Error::other("the terminal start was cancelled"));
        }
        Ok(())
    }

    /// Finish the registration even if the folder changed or the starter failed after Registered.
    pub fn run(mut self, started: io::Result<Terminal>) -> Event {
        let result = started.and_then(|mut terminal| {
            let served = self.serve(&mut terminal);
            let left = terminal.stop()?;
            served.map(|()| left)
        });
        let reason = match result {
            Ok(left) if left.is_empty() => String::new(),
            Ok(left) => format!("Still running: {}", left.join(", ")),
            Err(error) => error.to_string(),
        };
        Event::TerminalEnded { id: self.id, reason }
    }

    fn serve(&mut self, terminal: &mut Terminal) -> io::Result<()> {
        loop {
            let activity = terminal.wait(&self.socket, &mut [], &[])?;
            if activity.exit.is_some() || self.socket.read(&mut [0; 256])? == 0 {
                return Ok(());
            }
            for answer in self.questions.try_iter() {
                let _ = answer.send(terminal.programs());
            }
        }
    }
}
