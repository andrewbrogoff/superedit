//! Starts a backend and connects the interface to it. Three threads serve each backend:
//!
//! - one writes the interface's messages to the backend's input;
//! - one reads the backend's messages. If the interface is slow, it waits, and so does the backend: nothing piles up;
//! - one guards the backend and cleans up after it. `cleanup.rs` explains what there is to clean up.

use crate::cleanup::Debugged;
use futures::channel::mpsc::{Sender, channel};
use futures::{SinkExt, executor::block_on};
use process_wrap::std::{ChildWrapper, CommandWrap};
use protocol::{Outbox, ToUi, frame};
use std::env;
use std::io::{self, Read, Write};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};
use ui::Link;

/// How many messages may wait for a slow interface.
const WAITING_MESSAGES: usize = 16;

/// How long a backend may take to end after it was asked to. It gives its own threads three seconds.
const PATIENCE: Duration = Duration::from_secs(4);

/// How long the tools of a dead backend get to end by themselves. They get no time on Windows, because there they hold the pipe open,
/// and the interface would not see that the backend is dead.
const GRACE: Duration = Duration::from_secs(if cfg!(windows) { 0 } else { 2 });

/// How often the guard looks for what nothing can wake it for.
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// Held for reading by each guard that is cleaning up.
static CLEANUP: RwLock<()> = RwLock::new(());

/// Waits until nothing is left of the backends that have ended. Call this before the interface ends, or nobody would finish the work.
///
/// A backend that still runs is not waited for. It cleans up by itself once the interface is gone.
pub fn finish_cleanup() {
    drop(CLEANUP.write());
}

/// Starts a backend. It ends when the link is dropped or its outbox is closed, and nothing that it started is left then.
///
/// When it ends for any reason, [`Link::receive`] ends at once. The cleaning up goes on behind the scenes, so a new backend can be
/// started right away.
pub fn connect() -> io::Result<Link> {
    let mut backend = start_backend()?;
    let input = backend.stdin().take().expect("the input is a pipe");
    let output = backend.stdout().take().expect("the output is a pipe");
    let outbox = Arc::new(Outbox::new());
    let (send, receive) = channel(WAITING_MESSAGES);
    let debugged = Debugged::default();
    let (reader_is_alive, reader_ended) = mpsc::channel();
    let guard =
        Guard { backend, reader_ended, outbox: Arc::clone(&outbox), send: send.clone(), debugged: debugged.clone() };

    let messages = Arc::clone(&outbox);
    thread::spawn(move || write_messages(input, &messages));
    thread::spawn(move || {
        read_messages(output, send, &debugged);
        drop(reader_is_alive);
    });
    thread::spawn(move || guard.run());
    Ok(Link { outbox, receive })
}

/// Starts this same program a second time.
///
/// Its error output is ours. It says something there only when it crashes, and a user who wants to know why starts superedit
/// in a terminal.
fn start_backend() -> io::Result<Box<dyn ChildWrapper>> {
    let mut backend = CommandWrap::with_new(env::current_exe()?, |command| {
        command.arg("--backend").stdin(Stdio::piped()).stdout(Stdio::piped());
    });
    // A session is a group that is also cut off from us. A Git hook cannot ask a question in our terminal, where nobody would
    // see it. And if we die while a debugger is frozen, the system does not end the whole group before the backend has cleaned up.
    #[cfg(unix)]
    backend.wrap(process_wrap::std::ProcessSession);
    // Without the flag, a console window would open for the backend, and for each tool it starts. `KillOnDrop` makes the system
    // end the job when this process ends.
    #[cfg(windows)]
    {
        use process_wrap::std::{CreationFlags, JobObject, KillOnDrop};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        backend.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(KillOnDrop).wrap(JobObject);
    }
    backend.spawn()
}

/// Writes until the outbox is closed. Then the backend's input closes too, which asks it to end.
fn write_messages(mut input: impl Write, outbox: &Outbox) {
    while let Some(message) = outbox.next() {
        // This fails if the backend has died. The guard notices that and closes the outbox.
        let _ = frame::write_frame(&mut input, &message);
    }
}

/// Passes on messages until the backend ends or says something that cannot be understood.
fn read_messages(mut output: impl Read, mut send: Sender<ToUi>, debugged: &Debugged) {
    while let Ok(Some(message)) = frame::read_frame(&mut output) {
        debugged.note(&message);
        // This fails once the link is dropped. Reading goes on, so that the backend can finish its work.
        let _ = block_on(send.send(message));
    }
}

/// Stays with a backend until nothing of it is left.
struct Guard {
    backend: Box<dyn ChildWrapper>,
    /// Never brings anything. It is disconnected when the reading thread has ended.
    reader_ended: Receiver<()>,
    outbox: Arc<Outbox>,
    /// Shows whether the interface has dropped its link.
    send: Sender<ToUi>,
    debugged: Debugged,
}

impl Guard {
    fn run(mut self) {
        self.wait_for_end(|guard| guard.outbox.is_closed() || guard.send.is_closed());
        let _cleaning = CLEANUP.read();
        self.outbox.close();
        // The interface sees the end of the messages only when nobody can send more.
        self.send.disconnect();

        let asked = Instant::now();
        if self.wait_for_end(|_| PATIENCE.checked_sub(asked.elapsed()).is_none()) {
            thread::sleep(GRACE);
        }
        self.debugged.kill();
        // This ends the whole group or job. It fails if that is empty, which is what we want.
        let _ = self.backend.start_kill();
        // Only now, because until then no other program can get the number of the dead backend, which is also that of its group.
        let _ = self.backend.wait();
    }

    /// Returns true when the backend has ended, or false when `give_up` says so.
    fn wait_for_end(&mut self, give_up: impl Fn(&Self) -> bool) -> bool {
        loop {
            match self.reader_ended.recv_timeout(LOOK_AGAIN) {
                Err(RecvTimeoutError::Timeout) if self.is_dead_on_windows() => return true,
                Err(RecvTimeoutError::Timeout) if give_up(self) => return false,
                Err(RecvTimeoutError::Timeout) => {}
                _ => return true,
            }
        }
    }

    /// On Windows, tools inherit the backend's output, so it can stay open after the backend has died. Elsewhere it cannot, and
    /// looking would free the backend's number.
    fn is_dead_on_windows(&mut self) -> bool {
        // The inner one is the backend alone, without the other programs in its job.
        cfg!(windows) && matches!(self.backend.inner_mut().try_wait(), Ok(Some(_)))
    }
}
