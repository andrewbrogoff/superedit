//! Wait for terminal traffic, worker commands and program exit together. Exit and end of output can come
//! in either order. Keep the leader unreaped until the owner has finished with the session number.

use super::{READY, Session, WindowSize, end_sessions, wait_until_ready};
use alacritty_terminal::tty::{self, ToWinsize};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{Pid, WaitId, WaitIdOptions, WaitIdStatus, waitid};
use rustix::termios::tcsetwinsize;
use std::collections::HashMap;
use std::io::{self, Error, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

/// The settings of a shell can start another one in its place, for example bash can start fish. That is still a shell without work.
const SHELLS: [&str; 14] =
    ["ash", "bash", "csh", "dash", "elvish", "fish", "ksh", "mksh", "nu", "pwsh", "sh", "tcsh", "xonsh", "zsh"];

/// A nonblocking pseudo terminal. Drop after both exit and end of output, or to abandon the session.
pub struct Terminal {
    device: Option<tty::Pty>,
    session: Option<Session>,
    shell: Option<String>,
    prompt: Option<HashMap<i32, String>>,
    exit: Option<OwnedFd>,
    remaining: PollFlags,
}

/// One wakeup can report several things at once.
#[derive(Default)]
pub struct Activity {
    /// The worker's control socket has data or has closed.
    pub control: bool,
    /// Number of bytes written. Keep the rest for the next call.
    pub written: usize,
    /// Number of output bytes, or None if no read completed. Zero means the output has ended.
    pub read: Option<usize>,
    /// Reported once, even if output is still waiting.
    pub exit: Option<WaitIdStatus>,
}

impl Terminal {
    pub(super) fn open(options: &tty::Options, size: WindowSize, shell: Option<String>) -> io::Result<Self> {
        check_size(size)?;
        let device = tty::new(options, size, 0)?;
        let leader = Pid::from_child(device.child());
        let mut terminal = Self {
            device: Some(device),
            session: None,
            prompt: shell.is_none().then(HashMap::new),
            shell,
            exit: None,
            remaining: PollFlags::IN.union(PollFlags::OUT),
        };
        terminal.exit = Some(watch(leader)?);
        Ok(terminal)
    }

    fn device(&self) -> &tty::Pty {
        self.device.as_ref().expect("only taken on drop")
    }

    pub(super) fn ready(&mut self) -> io::Result<()> {
        wait_until_ready(self.device().file())?;
        self.session = Some(Session::record(self.leader(), std::process::id())?);
        Ok(())
    }

    /// Programs to name before closing. A shell replaced by exec keeps its process number and start time.
    pub fn programs(&self) -> io::Result<Vec<String>> {
        let Some(session) = &self.session else { return Ok(Vec::new()) };
        let mut names = Vec::new();
        for member in session.members()? {
            if member.number as u32 == self.leader() {
                let is_shell = |shell: &String| *shell == member.name || SHELLS.contains(&&*member.name);
                if self.shell.as_ref().is_some_and(is_shell) {
                    continue;
                }
            } else if self.prompt.as_ref().is_none_or(|prompt| prompt.get(&member.number) == Some(&member.start)) {
                continue;
            }
            names.push(member.display_name());
        }
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    /// Call this before a key of the user goes to the program. What runs by the first one belongs to the prompt.
    pub fn before_a_key(&mut self) {
        if self.prompt.is_none()
            && let Some(session) = &self.session
        {
            // Without a list, a helper is named too. A later list would take the user's own programs for helpers.
            let members = session.members().unwrap_or_default();
            self.prompt = Some(members.into_iter().map(|p| (p.number, p.start)).collect());
        }
    }

    /// End all jobs before reporting that the terminal ended. Keep the device for any last output.
    /// A job can only save something and go if its output is read meanwhile. So `pause` gets the terminal and the time to spend on that.
    pub fn stop(&mut self, mut pause: impl FnMut(&mut Self, Duration)) -> io::Result<Vec<String>> {
        let session = self.session.take();
        let left = end_sessions(session.as_slice(), |time| pause(self, time));
        if left.is_err() {
            self.session = session;
        }
        left
    }

    /// Whether the end of the output was read. Then there will be no more.
    pub fn is_drained(&self) -> bool {
        self.remaining.is_empty()
    }

    pub(super) fn go(&self) -> io::Result<()> {
        self.device().file().write_all(&[READY])?;
        // Do not accept keys until the child has restored the terminal modes.
        wait_until_ready(self.device().file())
    }

    /// The session number is also the process number of the starter and then of the program.
    pub fn leader(&self) -> u32 {
        self.device().child().id()
    }

    /// Change the size and have the kernel tell the foreground program.
    pub fn resize(&self, size: WindowSize) -> io::Result<()> {
        check_size(size)?;
        // Alacritty's on_resize exits the entire backend if the ioctl fails. It can fail once the program has gone, and then nobody
        // needs the size.
        let _ = tcsetwinsize(self.device().file(), size.to_winsize());
        Ok(())
    }

    /// Wait for work, but no longer than `limit`. A command comes before all input and output, because it can be Stop. An empty output buffer pauses reads without blocking input or control.
    /// Without a limit, stop calling after both a zero read and an exit. A hangup alone does not mean the buffer is empty.
    pub fn wait(
        &mut self,
        control: Option<&UnixStream>,
        output: &mut [u8],
        input: &[u8],
        limit: Option<Duration>,
    ) -> io::Result<Activity> {
        let mut interest = self.remaining;
        if output.is_empty() {
            interest.remove(PollFlags::IN);
        }
        if input.is_empty() {
            interest.remove(PollFlags::OUT);
        }
        let (control, exited, mut events) = self.poll(control, interest, limit)?;
        let mut activity = Activity { control, ..Activity::default() };
        if exited {
            self.exit = None;
            // What it has not read was not meant for the jobs it leaves behind.
            self.remaining.remove(PollFlags::OUT);
            events.remove(PollFlags::OUT);
            activity.exit = status(Pid::from_child(self.device().child()))?;
        }
        if control {
            return Ok(activity);
        }
        if events.intersects(PollFlags::HUP.union(PollFlags::ERR)) {
            // Nobody takes input any more, and only a read tells whether output is left.
            self.remaining.remove(PollFlags::OUT);
            events = interest.intersection(PollFlags::IN);
        }
        if events.contains(PollFlags::IN) {
            activity.read = match rustix::io::read(self.device().file(), output) {
                Ok(count) => Some(count),
                #[cfg(target_os = "linux")]
                Err(Errno::IO) => Some(0),
                Err(Errno::AGAIN | Errno::INTR) => None,
                Err(error) => return Err(error.into()),
            };
            if activity.read == Some(0) {
                self.remaining = PollFlags::empty();
                return Ok(activity);
            }
        }
        if events.contains(PollFlags::OUT) {
            match rustix::io::write(self.device().file(), input) {
                Ok(count) => activity.written = count,
                Err(Errno::AGAIN | Errno::INTR) => (),
                Err(Errno::IO) => self.remaining.remove(PollFlags::OUT),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(activity)
    }

    fn poll(
        &self,
        control: Option<&UnixStream>,
        interest: PollFlags,
        limit: Option<Duration>,
    ) -> io::Result<(bool, bool, PollFlags)> {
        let end = limit.map(|limit| Instant::now() + limit);
        // Even with no interest, a hung-up descriptor would wake us on every call.
        let mut descriptors = Vec::with_capacity(3);
        if let Some(control) = control {
            descriptors.push(PollFd::new(control, PollFlags::IN));
        }
        if let Some(exit) = &self.exit {
            descriptors.push(PollFd::new(exit, PollFlags::IN));
        }
        if !interest.is_empty() {
            descriptors.push(PollFd::new(self.device().file(), interest));
        }
        // The end of any program of ours interrupts this. Then only the rest of the time is left.
        retry_on_intr(|| {
            let rest = end.and_then(|end| Timespec::try_from(end.saturating_duration_since(Instant::now())).ok());
            poll(&mut descriptors, rest.as_ref())
        })?;
        let mut last =
            |is_there: bool| if is_there { descriptors.pop().unwrap().revents() } else { PollFlags::empty() };
        let (events, exit, control) = (last(!interest.is_empty()), last(self.exit.is_some()), last(control.is_some()));
        Ok((!control.is_empty(), !exit.is_empty(), events))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // The library sends HUP and waits for the child, which may still be running.
        let device = self.device.take();
        let session = self.session.take();
        thread::spawn(move || {
            let _ = end_sessions(session.as_slice(), thread::sleep);
            #[cfg(target_os = "macos")]
            if let Some(device) = &device {
                // macOS may hold the last close of the slave until the master takes the pending output.
                // A detached job might keep writing, so only take what fits in the terminal's queue.
                for _ in 0..128 {
                    if !matches!(rustix::io::read(device.file(), &mut [0; 8192]), Ok(1..)) {
                        break;
                    }
                }
            }
            drop(device);
        });
    }
}

/// The library multiplies in u16 to get pixel dimensions.
fn check_size(size: WindowSize) -> io::Result<()> {
    for (cells, pixels) in [(size.num_cols, size.cell_width), (size.num_lines, size.cell_height)] {
        if matches!(cells.checked_mul(pixels), None | Some(0)) {
            return Err(Error::other("the terminal size is out of range"));
        }
    }
    Ok(())
}

fn status(leader: Pid) -> io::Result<Option<WaitIdStatus>> {
    Ok(retry_on_intr(|| waitid(WaitId::Pid(leader), WaitIdOptions::EXITED.union(WaitIdOptions::NOWAIT)))?)
}

#[cfg(target_os = "linux")]
fn watch(leader: Pid) -> io::Result<OwnedFd> {
    use rustix::process::{PidfdFlags, pidfd_open};
    Ok(pidfd_open(leader, PidfdFlags::empty())?)
}

#[cfg(not(target_os = "linux"))]
fn watch(leader: Pid) -> io::Result<OwnedFd> {
    // macOS has no pidfd. Closing the other end wakes poll even if the shell has left jobs on the terminal.
    let (reader, writer) = UnixStream::pair()?;
    thread::spawn(move || {
        // macOS also reports a program that was only stopped, again and again, though we ask for its end.
        while status(leader).is_ok_and(|status| status.is_some_and(|status| status.stopped())) {
            thread::sleep(Duration::from_millis(100));
        }
        drop(writer);
    });
    Ok(reader.into())
}
