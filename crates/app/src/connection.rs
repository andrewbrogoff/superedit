//! Starts a backend and connects the interface to it. Three threads serve each backend:
//!
//! - one writes the interface's messages to the backend's input;
//! - one reads the backend's messages. If the interface is slow, it waits, and so does the backend: nothing piles up;
//! - one guards the backend and cleans up after it. `cleanup.rs` explains what there is to clean up.

use crate::cleanup::{Groups, NEVER_POISONED};
#[cfg(target_os = "linux")]
use crate::startup::MEMORY_SETTING;
use futures::channel::mpsc::{Sender, channel};
use futures::{SinkExt, executor::block_on};
use process_wrap::std::{ChildWrapper, CommandWrap};
use protocol::{Event, Outbox, TerminalAction, ToBackend, ToUi, frame};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, mem};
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

/// The outbox of each backend, and the thread that guards it.
static GUARDS: Mutex<Vec<(Arc<Outbox>, JoinHandle<()>)>> = Mutex::new(Vec::new());

/// Ends every backend, and waits until all that is left of them has been killed. Call this last, because nobody cleans up after a
/// dead backend once the interface has ended.
pub fn finish_cleanup() {
    let guards = mem::take(&mut *GUARDS.lock().expect(NEVER_POISONED));
    for (outbox, guard) in guards {
        // The window can leave a task behind that never drops its link. Without this, we would wait for that for ever.
        outbox.close();
        // It fails only if the guard has panicked. The others still have work to do.
        let _ = guard.join();
    }
}

/// Starts a backend. It ends when the link is dropped or its outbox is closed, and nothing that it started is left then.
///
/// When it ends for any reason, [`Link::receive`] ends at once. The cleaning up goes on behind the scenes, so a new backend can be
/// started right away.
pub fn connect() -> io::Result<Link> {
    connect_for(false)
}

pub(crate) fn connect_for(agent: bool) -> io::Result<Link> {
    let mut backend = start_backend(agent)?;
    let number = backend.id();
    let input = backend.stdin().take().expect("the input is a pipe");
    let output = backend.stdout().take().expect("the output is a pipe");
    let outbox = Arc::new(Outbox::new());
    let (send, receive) = channel(WAITING_MESSAGES);
    let groups = Groups::default();
    let (reader_is_alive, reader_ended) = mpsc::channel();
    let guard =
        Guard { backend, reader_ended, outbox: Arc::clone(&outbox), send: send.clone(), groups: groups.clone() };

    // The system can refuse a thread. `thread::spawn` would end the interface then.
    // The guard is first, because it cleans up if one of the others is refused: it sees that `receive` is gone. If the guard itself
    // is refused, the backend loses its input, and ends by itself.
    let guard = thread::Builder::new().spawn(move || guard.run())?;
    let mut guards = GUARDS.lock().expect(NEVER_POISONED);
    guards.retain(|(_, guard)| !guard.is_finished()); // Each folder that the window leaves has had a backend.
    guards.push((Arc::clone(&outbox), guard));
    drop(guards);
    let messages = Arc::clone(&outbox);
    thread::Builder::new().spawn(move || write_messages(input, &messages))?;
    let replies = Arc::clone(&outbox);
    thread::Builder::new().spawn(move || {
        read_messages(output, send, &groups, number, &replies);
        drop(reader_is_alive);
    })?;
    Ok(Link { outbox, receive })
}

/// Starts this same program a second time.
///
/// Its error output is ours. It says something there only when it crashes, and a user who wants to know why starts superedit
/// in a terminal.
fn start_backend(agent: bool) -> io::Result<Box<dyn ChildWrapper>> {
    let mut backend = CommandWrap::with_new(program()?, |command| {
        command.arg("--backend").stdin(Stdio::piped()).stdout(Stdio::piped());
        // An agent host can be working in a different copy from the one given on the command line.
        if agent {
            for name in backend::GIT_OVERRIDES {
                command.env_remove(name);
            }
        }
        // The command line in lists of programs.
        #[cfg(target_os = "linux")]
        std::os::unix::process::CommandExt::arg0(command, "superedit");
        // That is for the window. The user's tools and terminals get their variables from the backend.
        #[cfg(target_os = "linux")]
        if env::var(MEMORY_SETTING.0).is_ok_and(|value| value == MEMORY_SETTING.1) {
            command.env_remove(MEMORY_SETTING.0);
        }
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

/// The file of this program. On Linux an update can delete or replace the file of a running program. This still leads to the old one.
fn program() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") { Ok("/proc/self/exe".into()) } else { env::current_exe() }
}

/// Starts this program once more, with a window of its own for the folder. It goes on when this one ends.
pub fn new_window(folder: &Path) -> io::Result<()> {
    let mut window = Command::new(program()?);
    window.arg(folder).stdin(Stdio::null());
    #[cfg(target_os = "linux")]
    std::os::unix::process::CommandExt::arg0(&mut window, "superedit");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut window, 0); // Ctrl+C in the terminal is for the first window.
    let mut window = window.spawn()?;
    // Otherwise the system keeps what is left of it until this window closes too.
    thread::Builder::new().spawn(move || window.wait()).map(drop)
}

/// Writes until the outbox is closed. Then the backend's input closes too, which asks it to end.
fn write_messages(mut input: impl Write, outbox: &Outbox) {
    while let Some(message) = outbox.next() {
        // This fails if the backend has died. The guard notices that and closes the outbox.
        let _ = frame::write_frame(&mut input, &message);
    }
}

/// Passes on messages until the backend ends or says something that cannot be understood.
fn read_messages(mut output: impl Read, mut send: Sender<ToUi>, groups: &Groups, backend: u32, replies: &Outbox) {
    while let Ok(Some(message)) = frame::read_frame(&mut output) {
        let recorded = groups.note(&message, backend);
        if let ToUi::Event(Event::TerminalSession { id, .. }) = message {
            let action = if recorded.is_ok() { TerminalAction::Registered } else { TerminalAction::Stop };
            replies.push(ToBackend::Terminal { id, action });
        }
        if recorded.is_err() {
            continue;
        }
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
    groups: Groups,
}

impl Guard {
    fn run(mut self) {
        while !self.ends_soon() && !self.was_let_go() {}
        let was_let_go = self.was_let_go();
        self.outbox.close();
        // The interface sees the end of the messages only when nobody can send more.
        self.send.disconnect();

        if was_let_go {
            // The backend was asked to end, and ends everything else before itself. So there is nothing more to wait for then.
            let asked = Instant::now();
            while asked.elapsed() < PATIENCE && !self.ends_soon() {
                // A frozen backend must leave time for a whole sweep within the same wait.
                #[cfg(unix)]
                if asked.elapsed() + backend::terminal::SWEEP >= PATIENCE {
                    self.groups.end_terminals();
                }
            }
            self.groups.kill(self.backend.id());
        } else {
            // The debugged program and a commit must go in any case. Soon their numbers could belong to strangers.
            let start = Instant::now();
            self.groups.kill(self.backend.id());
            thread::sleep(GRACE.saturating_sub(start.elapsed()));
        }
        // This ends the whole group or job. It fails if that is empty, which is what we want.
        let _ = self.backend.start_kill();
        // Only now, because until then no other program can get the number of the dead backend, which is also that of its group.
        // On a thread of its own, because a backend that is stuck on a network disk may never end.
        // If the system refuses the thread, only that number stays taken. `thread::spawn` would end the interface then.
        let _ = thread::Builder::new().spawn(move || self.backend.wait());
    }

    /// Whether the interface has asked the backend to end.
    fn was_let_go(&self) -> bool {
        self.outbox.is_closed() || self.send.is_closed()
    }

    /// Waits a moment. Returns true, perhaps earlier, if the backend has ended or cannot be understood any more.
    fn ends_soon(&mut self) -> bool {
        match self.reader_ended.recv_timeout(LOOK_AGAIN) {
            Err(RecvTimeoutError::Timeout) => self.is_dead(),
            _ => true,
        }
    }

    /// Asks the system. The reading thread does not notice the end while the interface takes no messages, and on Windows also not
    /// while a tool holds on to the backend's output.
    fn is_dead(&mut self) -> bool {
        // Unlike `try_wait`, this does not free the backend's number.
        #[cfg(unix)]
        let end = {
            use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
            let backend = Pid::from_child(self.backend.try_inner_child().expect("a program was started"));
            let look_only = [WaitIdOptions::EXITED, WaitIdOptions::NOHANG, WaitIdOptions::NOWAIT];
            // macOS also reports a program that was only stopped, though we ask for its end.
            let status = waitid(WaitId::Pid(backend), look_only.into_iter().collect());
            status.map(|status| status.filter(|status| !status.stopped()))
        };
        // The inner one is the backend alone, without the other programs in its job.
        #[cfg(windows)]
        let end = self.backend.inner_mut().try_wait();
        matches!(end, Ok(Some(_)))
    }
}
