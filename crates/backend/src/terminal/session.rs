//! Job control gives each pipeline its own group. The session still includes all of them, even after
//! the shell dies. Both ends of the pipe keep a guard until the worker has finished cleaning up.

use super::process::{self, Program};
use nix::unistd::{Pid, getsid};
use rustix::process::Signal;
use std::io::{self, Error};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use rustix::process::{PidfdFlags, pidfd_open, pidfd_send_signal};
#[cfg(target_os = "linux")]
use std::os::fd::OwnedFd;

/// Proof of which starter owned this session when it was registered.
pub struct Session {
    leader: i32,
    start: String,
    #[cfg(target_os = "linux")]
    handle: OwnedFd,
}

fn session(number: i32) -> Option<i32> {
    // A session outside our container can have number zero, which rustix cannot represent.
    getsid(Some(Pid::from_raw(number))).ok().map(Pid::as_raw)
}

impl Session {
    /// Only a new session led by a child of this backend can be registered.
    pub fn record(number: u32, backend: u32) -> io::Result<Self> {
        let invalid = || Error::other("the terminal starter is gone or has changed");
        let leader = i32::try_from(number).map_err(|_| invalid())?;
        if leader <= 1 || session(leader) != Some(leader) {
            return Err(invalid());
        }
        #[cfg(target_os = "linux")]
        let handle = pidfd_open(rustix::process::Pid::from_raw(leader).unwrap(), PidfdFlags::empty())?;
        let starter = program(leader).ok_or_else(invalid)?;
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

    fn still_ours(&self) -> bool {
        // A vanished leader leaves its number reserved while any member is still there. A new
        // process at that number means the entire old session is gone.
        #[cfg(target_os = "linux")]
        let same = {
            use rustix::event::{PollFd, PollFlags, Timespec, poll};
            // A reaped leader gives HUP. An unreaped zombie gives only IN.
            let mut watch = [PollFd::new(&self.handle, PollFlags::empty())];
            poll(&mut watch, Some(&Timespec::default())) == Ok(0)
        };
        #[cfg(not(target_os = "linux"))]
        let same = true;
        (same && program(self.leader).is_some_and(|leader| leader.start == self.start))
            || getsid(Some(Pid::from_raw(self.leader))) == Err(nix::errno::Errno::ESRCH)
    }

    pub(super) fn members(&self) -> io::Result<Vec<Program>> {
        let programs = members(std::slice::from_ref(self))?;
        Ok(programs.into_iter().map(|(_, program)| program).collect())
    }

    fn signal(&self, member: &Program, signal: Signal) {
        let Some(pid) = rustix::process::Pid::from_raw(member.number) else { return };
        #[cfg(target_os = "linux")]
        let Ok(handle) = pidfd_open(pid, PidfdFlags::empty()) else { return };
        if self.still_ours()
            && program(member.number).is_some_and(|now| now.start == member.start)
            && session(member.number) == Some(self.leader)
        {
            #[cfg(target_os = "linux")]
            let _ = pidfd_send_signal(handle, signal);
            #[cfg(not(target_os = "linux"))]
            let _ = rustix::process::kill_process(pid, signal);
        }
    }
}

/// End all the terminals together. Leave room in the five seconds for the backend's other workers.
/// Return the names of any survivors, for example a program running as another user.
pub fn end_sessions(sessions: &[Session]) -> io::Result<Vec<String>> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let end = Instant::now() + Duration::from_secs(2);
    let jobs = members(sessions)?;
    if !jobs.is_empty() {
        for (guard, member) in &jobs {
            if Instant::now() >= end {
                break;
            }
            guard.signal(member, Signal::HUP);
            guard.signal(member, Signal::CONT);
        }
        thread::sleep(Duration::from_secs(1).min(end.saturating_duration_since(Instant::now())));
    }
    // A parent may have forked and disappeared between reading the list and looking it up.
    loop {
        let jobs = members(sessions)?;
        if jobs.is_empty() || Instant::now() >= end {
            return Ok(jobs.into_iter().map(|(_, member)| member.name).collect());
        }
        for (guard, member) in &jobs {
            if Instant::now() >= end {
                break;
            }
            guard.signal(member, Signal::KILL);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// One pass over the process table for all tabs, even when the leader no longer appears in it.
fn members(sessions: &[Session]) -> io::Result<Vec<(&Session, Program)>> {
    let mut jobs = Vec::new();
    let owner = |number| {
        if number <= 1 {
            return None;
        }
        let leader = session(number)?;
        sessions.iter().find(|guard| guard.leader == leader)
    };
    #[cfg(target_os = "linux")]
    for entry in std::fs::read_dir("/proc")?.flatten() {
        if let Ok(number) = entry.file_name().to_string_lossy().parse()
            && let Some(guard) = owner(number)
            && let Some(member) = program(number)
            && !member.zombie
        {
            jobs.push((guard, member));
        }
    }
    #[cfg(not(target_os = "linux"))]
    for member in ps(None)? {
        if !member.zombie
            && let Some(guard) = owner(member.number)
        {
            jobs.push((guard, member));
        }
    }
    Ok(jobs)
}

#[cfg(target_os = "linux")]
fn program(number: i32) -> Option<Program> {
    let bytes = std::fs::read(format!("/proc/{number}/stat")).ok()?;
    process::stat(&String::from_utf8_lossy(&bytes))
}

#[cfg(not(target_os = "linux"))]
fn program(number: i32) -> Option<Program> {
    ps(Some(number)).ok()?.into_iter().find(|program| program.number == number)
}

#[cfg(not(target_os = "linux"))]
fn ps(number: Option<i32>) -> io::Result<Vec<Program>> {
    use std::process::Command;
    use std::sync::mpsc;

    let (send, result) = mpsc::channel();
    thread::Builder::new().spawn(move || {
        let mut command = Command::new("/bin/ps");
        if let Some(number) = number {
            command.arg("-p").arg(number.to_string());
        } else {
            command.arg("-A");
        }
        let _ = send.send(
            command
                .env("LC_ALL", "C")
                .args(["-ww", "-o", "pid=", "-o", "ppid=", "-o", "state=", "-o", "lstart=", "-o", "ucomm="])
                .output(),
        );
    })?;
    let output = result.recv_timeout(Duration::from_millis(500)).map_err(Error::other)??;
    if !output.status.success() {
        return Err(Error::other("cannot list the programs on the terminal"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().filter_map(process::ps).collect())
}
