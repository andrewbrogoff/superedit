//! The backend's side of the program, and how whatever is left at the end gets killed.
//!
//! Outside tools are asked first: they see their input close when the backend stops or dies, and most then end by themselves,
//! together with what they started. What does not is killed by whichever process is left: the interface if the backend died
//! (`connection.rs`), and the backend, as its last act, if the interface did.
//!
//! On Linux and macOS programs form groups, and a whole group can be killed at once. A program belongs to the group of the one that
//! started it, unless it leaves. So two groups hold everything: the backend's own, and that of the debugged program. debugpy and
//! lldb-dap give it a group of its own, and js-debug shares one with it. These can escape there:
//!
//! - a program in yet another group, if the tool that started it had to be killed. rust-analyzer does this with Cargo, but
//!   it ends when it is asked to, and ends Cargo first;
//! - a program that leaves on purpose to stay, such as the agent that keeps the user's SSH keys;
//! - a debugged program that its debugger puts into a session of its own, if the debugger does not end it. We take it for a
//!   stranger;
//! - in the same way, the debugged program of a backend that someone started by hand, because that has no session of its own;
//! - what a debugged program has started, if the program ends by itself. That is as in a terminal;
//! - a debugged program whose start the interface has not heard of when the backend dies, if its debugger had to be killed. For
//!   JavaScript that is only the moment in which js-debug itself starts;
//! - a tool that does not end when asked, if both our processes are killed within the same two seconds. If the user closes the
//!   window in that time, `finish_cleanup` waits. On macOS closing it ends the process before that.
//!
//! On Windows nothing can escape. There everything belongs to one "job", which the system ends together with the interface.

use protocol::{Event, ToUi, frame};
use std::io::{self, Stdin, Write};
use std::process;
use std::sync::{Arc, Mutex};

/// Sends a message to the interface.
pub type Output = Box<dyn FnMut(&ToUi) -> io::Result<()> + Send>;

/// Runs the backend until the interface goes away, then ends everything that is left of it, including this process.
///
/// `work` is [`backend::run`]. The tests add programs to it that are hard to end.
pub fn run_backend(work: impl FnOnce(Stdin, Output) -> io::Result<()>) {
    let debugged = Debugged::default();
    let watched = debugged.clone();
    let output = move |message: &ToUi| {
        watched.note(message);
        frame::write_frame(&mut io::stdout(), message)
    };
    if let Err(error) = work(io::stdin(), Box::new(output)) {
        // `eprintln` would panic if the terminal is gone too, and then nobody would clean up.
        let _ = writeln!(io::stderr(), "the backend of superedit stopped: {error}");
    }
    debugged.kill(process::id());
    // Not simply "my group": if someone started this by hand, that could hold their other programs.
    kill_group(process::id());
}

/// The group of the program that is being debugged, if there is one.
#[derive(Clone, Default)]
pub(crate) struct Debugged(Arc<Mutex<Option<u32>>>);

impl Debugged {
    /// Learns from a message on its way to the interface whether a program is being debugged.
    pub fn note(&self, message: &ToUi) {
        let group = match message {
            ToUi::Event(Event::DebugStarted { pid }) => *pid,
            // From now on the number can belong to a stranger.
            ToUi::Event(Event::DebugEnded { .. }) => None,
            _ => return,
        };
        *self.0.lock().expect(NEVER_POISONED) = group;
    }

    /// Kills the group of the debugged program, if there is one. `backend` is the number of the backend that started it.
    pub fn kill(&self, backend: u32) {
        if let Some(group) = *self.0.lock().expect(NEVER_POISONED)
            && !is_stranger(group, backend)
        {
            kill_group(group);
        }
    }
}

pub(crate) const NEVER_POISONED: &str = "no code panics while holding this lock";

/// Whether the first program of a group is known to be in another session than the backend, so that we cannot have started it.
///
/// A busy interface may not have heard yet that the debugged program has ended, and then a stranger can have its number. This makes
/// it less likely that we kill one. It does not prove that a group is ours: a stranger can be in our session, or gone while the rest
/// of its group is still there.
fn is_stranger(group: u32, backend: u32) -> bool {
    #[cfg(unix)]
    {
        use nix::unistd::{Pid, getsid};
        // In a container the session of a stranger can be 0. The `getsid` of `rustix` must not be used, because it cannot return that.
        let session = i32::try_from(group).ok().and_then(|first| getsid(Some(Pid::from_raw(first))).ok());
        // The backend is the first of its session, which therefore has the same number.
        session.is_some_and(|session| i64::from(session.as_raw()) != i64::from(backend))
    }
    #[cfg(windows)]
    {
        let _ = (group, backend);
        false
    }
}

/// Kills all programs of a group, which has the number of its first program. Does nothing if there is no such group.
///
/// On Windows it does nothing at all. There the end of the job does this work.
fn kill_group(group: u32) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        // A debugger in a container can say 1. Here that would mean every program of this user.
        // No test tries this, because it would end far more than itself if this line were wrong.
        let group = i32::try_from(group).ok().and_then(Pid::from_raw).filter(|group| !group.is_init());
        let _ = group.map(|group| kill_process_group(group, Signal::KILL));
    }
    #[cfg(windows)]
    let _ = group;
}
