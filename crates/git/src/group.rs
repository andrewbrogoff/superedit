//! A program that runs other programs, such as Git with the hooks of a commit, or a test runner. Ending only the first one would leave the
//! others running. So it gets a process group of its own or, on Windows, a job. That holds all of them, and all are ended together.
//!
//! On Linux and macOS, a program that one of them has set free on purpose, such as with `setsid`, is not in the group and goes on.

#[cfg(windows)]
mod windows;

use process_wrap::std::{ChildWrapper, CommandWrap};
use std::io::{self, PipeReader};
use std::process::{ChildStdin, Command, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};

/// How long a group gets to end after it was asked to. In that time, a manager of hooks brings back the changes that it has put away, and
/// tests tidy up.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(5);

/// How long to wait for the end of the output once the group is gone. A program that has left the group can hold it open for ever.
/// On Windows, also how long to wait until a killed group is gone.
pub const LAST_WORDS: Duration = Duration::from_secs(1);

/// How often to look whether something has ended, or is to be stopped.
pub const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// The first program, and all that it has started.
pub struct Group(Box<dyn ChildWrapper>, #[cfg(windows)] win32job::Job);

impl Group {
    /// Starts the first program. The other value gives what all of them print. It is one pipe for both streams, because hooks use either,
    /// and Git itself prints "nothing to commit" as a normal answer.
    pub fn start(mut command: Command) -> io::Result<(Self, PipeReader)> {
        let (output, its_end) = io::pipe()?;
        command.stdout(its_end.try_clone()?).stderr(its_end);
        Ok((Self::spawn(command)?, output))
    }

    /// The same for a command that says itself where the output goes. It ends here, or a pipe that it still holds would never end.
    pub fn spawn(command: Command) -> io::Result<Self> {
        let mut command = CommandWrap::from(command);
        #[cfg(unix)]
        {
            command.wrap(process_wrap::std::ProcessGroup::leader());
            Ok(Self(command.spawn()?))
        }
        #[cfg(windows)]
        windows::start(&mut command)
    }

    /// Its number, which is that of the first program.
    pub fn id(&self) -> u32 {
        self.0.id()
    }

    /// The input of the first program, if the command asked for a pipe. There is only one, so the second call gives nothing.
    pub fn stdin(&mut self) -> Option<ChildStdin> {
        self.0.stdin().take()
    }

    /// How the first program has ended, or `None` while it runs.
    pub fn first_has_ended(&mut self) -> io::Result<Option<ExitStatus>> {
        self.0.inner_mut().try_wait()
    }

    /// Waits until the first program has ended. What it has left in the background may go on, as in a terminal.
    pub fn wait_for_first(&mut self) -> io::Result<ExitStatus> {
        self.0.inner_mut().wait()
    }

    /// Asks all of them to end, so that they can tidy up, and kills those that do not.
    ///
    /// With the signal of Ctrl+C, because managers of hooks know that one: pre-commit and lint-staged put away what is not staged while the
    /// hooks run, and bring it back after this signal, but not after `TERM`. What a shell has started with `&` ignores it and gets killed.
    /// Windows has no way to ask them.
    pub fn end(&mut self) {
        // If all are gone, the number of the group can soon belong to a stranger.
        #[cfg(unix)]
        if self.ends_when_asked() {
            return;
        }
        self.kill();
    }

    #[cfg(unix)]
    fn ends_when_asked(&mut self) -> bool {
        use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
        let group = Pid::from_child(self.0.try_inner_child().expect("a program was started"));
        let _ = kill_process_group(group, Signal::INT);
        wait_until(GRACE, || {
            // Until somebody asks how the first one has ended, it still counts as a part of the group.
            let _ = self.first_has_ended();
            test_kill_process_group(group).is_err()
        })
    }

    /// Ends all of them at once.
    pub fn kill(&mut self) {
        #[cfg(windows)]
        let members = windows::members(&self.1);
        // It fails if none is left.
        let _ = self.0.start_kill();
        // On Linux and macOS, the first one stays in the list of programs until somebody asks how it has ended.
        let _ = self.wait_for_first();
        #[cfg(windows)]
        windows::wait_for_exit(self, &members);
    }
}

/// Waits for something, but not for longer than `limit`. Returns whether it has happened.
pub fn wait_until(limit: Duration, mut has_happened: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !has_happened() {
        if start.elapsed() > limit {
            return false;
        }
        thread::sleep(LOOK_AGAIN);
    }
    true
}
