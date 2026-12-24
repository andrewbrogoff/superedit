//! The backend's side of the program, and how whatever is left at the end gets killed.
//!
//! Outside tools are asked first: they see their input close when the backend stops or dies, and most then end by themselves,
//! together with what they started. What does not is killed by whichever process is left: the interface if the backend died
//! (`connection.rs`), and the backend, as its last act, if the interface did.
//!
//! On Linux and macOS programs form groups, and a whole group can be killed at once. A program belongs to the group of the one that
//! started it, unless it leaves. So two groups hold everything: the backend's own, and that of the debugged program, because
//! debuggers give it a group of its own. Three things can escape there:
//!
//! - a program in yet another group, if the tool that started it had to be killed. rust-analyzer does this with Cargo, but
//!   it ends when it is asked to, and ends Cargo first;
//! - a program that leaves on purpose to stay, such as the agent that keeps the user's SSH keys;
//! - a tool that does not end when asked, if both our processes are killed within the same two seconds. If the user closes the
//!   window in that time, `finish_cleanup` waits. On macOS closing it ends the process before that.
//!
//! On Windows nothing can escape. There everything belongs to one "job", which the system ends together with the interface.

use protocol::{Event, ToUi, frame};
use std::io::{self, Stdin, Write};
use std::process::{self, Command, Stdio};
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
    debugged.kill();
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
            // A debugger in a container can say 1. Here that would mean every program of this user, and 0 would mean our own group.
            // No test tries these, because it would end far more than itself if this line were wrong.
            ToUi::Event(Event::DebugStarted { pid }) => pid.filter(|pid| !matches!(pid, 0 | 1)),
            // From now on the number can belong to a stranger.
            ToUi::Event(Event::DebugEnded { .. }) => None,
            _ => return,
        };
        *self.0.lock().expect(NEVER_POISONED) = group;
    }

    pub fn kill(&self) {
        if let Some(group) = *self.0.lock().expect(NEVER_POISONED) {
            kill_group(group);
        }
    }
}

const NEVER_POISONED: &str = "no code panics while holding this lock";

/// Kills all programs of a group, which has the number of its first program. Does nothing if there is no such group.
///
/// The standard library can only end programs it started itself.
fn kill_group(group: u32) {
    if cfg!(unix) {
        // Without the "--", some versions of `kill` take a group for an option.
        let _ = Command::new("kill").args(["-s", "KILL", "--", &format!("-{group}")]).stderr(Stdio::null()).status();
    }
}
