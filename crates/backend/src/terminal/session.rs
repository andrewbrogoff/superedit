//! Job control gives each pipeline its own group. The session still includes all of them, even after
//! the shell dies. Both ends of the pipe keep a guard until the worker has finished cleaning up.

use super::process::{self, Program};
use nix::errno::Errno;
use nix::unistd::{Pid, getsid};
use rustix::process::Signal;
use std::io::{self, Error};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use rustix::process::{PidfdFlags, pidfd_open, pidfd_send_signal};

/// Proof of which starter owned this session when it was registered.
pub struct Session {
    leader: i32,
    /// The start time that belongs to this use of the leader number.
    pub start: String,
    #[cfg(target_os = "linux")]
    handle: std::os::fd::OwnedFd,
}

fn session(number: i32) -> io::Result<Option<i32>> {
    // A session outside our container can have number zero, which rustix cannot represent.
    match getsid(Some(Pid::from_raw(number))) {
        Ok(id) => Ok(Some(id.as_raw())),
        Err(Errno::ESRCH | Errno::EPERM | Errno::EACCES) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Session {
    /// Only a new session led by a child of this backend can be registered.
    pub fn record(number: u32, backend: u32) -> io::Result<Self> {
        let invalid = || Error::other("the terminal starter is gone or has changed");
        let leader = i32::try_from(number).map_err(|_| invalid())?;
        if leader <= 1 || session(leader)? != Some(leader) {
            return Err(invalid());
        }
        #[cfg(target_os = "linux")]
        let handle = pidfd_open(rustix::process::Pid::from_raw(leader).unwrap(), PidfdFlags::empty())?;
        #[cfg(target_os = "linux")]
        let starter = program(leader)?.ok_or_else(invalid)?;
        #[cfg(not(target_os = "linux"))]
        let starter = ps()?.into_iter().find(|p| p.number == leader).ok_or_else(invalid)?;
        if starter.zombie || u32::try_from(starter.parent) != Ok(backend) {
            return Err(invalid());
        }
        Ok(Self {
            leader,
            start: starter.start,
            #[cfg(target_os = "linux")]
            handle,
        })
    }

    pub(super) fn members(&self) -> io::Result<Vec<Program>> {
        inspect(std::slice::from_ref(self), &[])
    }

    // A vanished leader leaves its number reserved while any member is still there.
    fn still_ours(&self, leader: Option<&Program>) -> io::Result<bool> {
        // Losing permission is not proof that the leader is gone.
        let gone = || getsid(Some(Pid::from_raw(self.leader))) == Err(Errno::ESRCH);
        let Some(leader) = leader else { return Ok(gone()) };
        #[cfg(target_os = "linux")]
        {
            use rustix::event::{PollFd, PollFlags, Timespec, poll};
            // Newer kernels also report HUP after reaping. Always compare the start time.
            let mut watch = [PollFd::new(&self.handle, PollFlags::empty())];
            if poll(&mut watch, Some(&Timespec::default()))? != 0 {
                return Ok(gone());
            }
        }
        Ok(self.start == leader.start)
    }
}

/// Time reserved within the five seconds for the terminals of a frozen backend.
pub const SWEEP: Duration = Duration::from_secs(2);

/// End all the terminals together. Return the names of any survivors, for example a program running as another user.
/// `pause` has to take about as long as it is told, like [`std::thread::sleep`].
pub fn end_sessions(sessions: &[Session], mut pause: impl FnMut(Duration)) -> io::Result<Vec<String>> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let end = Instant::now() + SWEEP;
    let mut kill_at = end - Duration::from_millis(250);
    let mut first = true;
    let mut empty_looks = 0;
    loop {
        let now = Instant::now();
        let kills = now >= kill_at;
        let signals: &[Signal] = if kills {
            &[Signal::KILL]
        } else if first {
            &[Signal::HUP, Signal::CONT]
        } else {
            &[]
        };
        match inspect(sessions, signals) {
            Ok(jobs) => {
                empty_looks = if jobs.is_empty() { empty_looks + 1 } else { 0 };
                // A parent may have forked and disappeared between reading the list and looking it up.
                if empty_looks == 2 {
                    return Ok(Vec::new());
                }
                if empty_looks == 0 {
                    // Time spent retrying a failed scan gave the editor no chance to save. Later looks cannot move this.
                    kill_at = kill_at.min(Instant::now() + Duration::from_secs(1));
                    first = false;
                }
                // Only after a look that has sent KILL. On a Mac a look can fail slowly, right up to the end.
                if kills && Instant::now() >= end {
                    let mut left: Vec<_> = inspect(sessions, &[])?.into_iter().map(Program::display_name).collect();
                    left.sort_unstable();
                    left.dedup();
                    return Ok(left);
                }
            }
            Err(error) if now >= end => return Err(error),
            Err(_) => empty_looks = 0,
        }
        pause(Duration::from_millis(25));
    }
}

/// One process list per round. On a Mac the list also supplies the start times for this round's signals.
fn inspect(sessions: &[Session], signals: &[Signal]) -> io::Result<Vec<Program>> {
    let mut jobs = Vec::new();
    #[cfg(target_os = "linux")]
    let entries = std::fs::read_dir("/proc")?;
    #[cfg(not(target_os = "linux"))]
    let list = ps()?;
    #[cfg(not(target_os = "linux"))]
    let entries = &list;
    for entry in entries {
        #[cfg(target_os = "linux")]
        let Ok(number) = entry?.file_name().to_string_lossy().parse() else { continue };
        #[cfg(not(target_os = "linux"))]
        let number = entry.number;
        if number <= 1 {
            continue;
        }
        let Some(leader) = session(number)? else { continue };
        let Some(guard) = sessions.iter().find(|guard| guard.leader == leader) else { continue };

        // Take the handle before reading the identity. Reuse after this cannot redirect a signal.
        #[cfg(target_os = "linux")]
        let handle = if number == leader || signals.is_empty() {
            None
        } else {
            match pidfd_open(rustix::process::Pid::from_raw(number).unwrap(), PidfdFlags::empty()) {
                Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM | rustix::io::Errno::ACCESS) => continue,
                result => Some(result?),
            }
        };
        #[cfg(target_os = "linux")]
        let Some(member) = program(number)? else { continue };
        #[cfg(not(target_os = "linux"))]
        let member = entry.clone();
        #[cfg(target_os = "linux")]
        let first = program(leader)?;
        #[cfg(not(target_os = "linux"))]
        let first = list.iter().find(|p| p.number == leader).cloned();
        if member.zombie || !guard.still_ours(first.as_ref())? {
            continue;
        }
        for &signal in signals {
            if session(number)? != Some(leader) {
                break;
            }
            // A privileged job may refuse. The next look will still find it by name.
            #[cfg(target_os = "linux")]
            let _ = pidfd_send_signal(handle.as_ref().unwrap_or(&guard.handle), signal);
            #[cfg(not(target_os = "linux"))]
            let _ = rustix::process::kill_process(rustix::process::Pid::from_raw(number).unwrap(), signal);
        }
        jobs.push(member);
    }
    Ok(jobs)
}

#[cfg(target_os = "linux")]
fn program(number: i32) -> io::Result<Option<Program>> {
    let bytes = match std::fs::read(format!("/proc/{number}/stat")) {
        Err(error)
            if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied)
                || error.raw_os_error() == Some(nix::libc::ESRCH) =>
        {
            return Ok(None);
        }
        result => result?,
    };
    process::stat(&String::from_utf8_lossy(&bytes))
        .map(Some)
        .ok_or_else(|| Error::other("cannot read the terminal process list"))
}

impl Program {
    pub(super) fn display_name(self) -> String {
        // stat names scripts, but can also give a thread name or truncate a long file name.
        #[cfg(target_os = "linux")]
        if let Ok(path) = std::fs::read_link(format!("/proc/{}/exe", self.number))
            && let Some(name) = path.file_name()
        {
            let name = name.to_string_lossy();
            let name = name.strip_suffix(" (deleted)").unwrap_or(&name);
            if self.name == "MainThread" || name.starts_with(&self.name) {
                return name.into();
            }
        }
        self.name
    }
}

#[cfg(not(target_os = "linux"))]
fn ps() -> io::Result<Vec<Program>> {
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;

    let (send, result) = mpsc::channel();
    thread::Builder::new().spawn(move || {
        let _ = send.send(
            Command::new("/bin/ps")
                .env("LC_ALL", "C")
                .env("TZ", "UTC0")
                .args(["-A", "-ww", "-o", "pid=", "-o", "ppid=", "-o", "state=", "-o", "lstart=", "-o", "ucomm="])
                .output(),
        );
    })?;
    let output = result.recv_timeout(Duration::from_millis(500)).map_err(Error::other)??;
    let failed = || Error::other("cannot list the programs on the terminal");
    let programs: Vec<_> = String::from_utf8_lossy(&output.stdout).lines().filter_map(process::ps).collect();
    if !output.status.success() || programs.is_empty() {
        return Err(failed());
    }
    Ok(programs)
}
