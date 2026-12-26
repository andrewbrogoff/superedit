//! Making a commit. Unlike anything else that Git is asked for, it runs the user's hooks, and a hook can hang or print without end.
//!
//! So another thread can stop it, and only the end of what is printed is kept. Ending only Git would leave the hook running. Therefore
//! Git gets a process group of its own or, on Windows, a job, which holds its hooks too, and all of it is ended.

use crate::{Head, Repo, failed, git, not_started};
use process_wrap::std::{ChildWrapper, CommandWrap};
use protocol::{Event, Failure, Response, Stamp};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How much is kept of what Git and the hooks print. What went wrong is mostly said at the end.
const MOST_KEPT: usize = 1 << 20;

/// How long a hook gets to end after it was asked to.
const GRACE: Duration = Duration::from_secs(2);

/// How often to look whether something has ended, or is to be stopped.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

impl Repo {
    /// Commits what is staged, if that is still what the user has seen.
    pub(crate) fn commit(
        &self,
        message: &str,
        seen: Stamp,
        stop: &AtomicBool,
        tell: &dyn Fn(Event),
    ) -> Result<Response, Failure> {
        let before = self.head()?;
        if self.stamp(&before)? != seen {
            return Err(Failure::Stale);
        }
        // It can have waited for a long time behind other work.
        if stop.load(Relaxed) {
            return Ok(Response::CommitStopped { made: Some(false), said: String::new() });
        }
        let mut command = git(&self.root);
        // Without `--cleanup`, a user setting could remove lines that start with `#`.
        command.args(["-c", "i18n.commitEncoding=UTF-8", "commit", "--cleanup=whitespace", "--file=-"]);
        let (has_worked, said) = run(command, message, stop, tell)?;
        if has_worked {
            Ok(Response::Done)
        } else if stop.load(Relaxed) {
            Ok(Response::CommitStopped { made: self.was_made(message, &before), said })
        } else {
            Err(failed(said))
        }
    }

    /// Whether a commit was made before it was stopped, because the hook after a commit can hang too. `None` if nobody can tell: an
    /// agent may have made a commit meanwhile, or switched the branch.
    fn was_made(&self, message: &str, before: &Head) -> Option<bool> {
        let now = self.head().ok()?;
        if now == *before {
            return Some(false);
        }
        let commit = self.git(&["cat-file", "commit", &now.1], b"").ok()?;
        let commit = String::from_utf8_lossy(&commit);
        let (about, its_message) = commit.split_once("\n\n")?;
        let is_next = about.contains(&format!("\nparent {}\n", before.1)) || !about.contains("\nparent ");
        // Git tidies up the spaces, and a hook can add lines at the end.
        let mut its_words = its_message.split_whitespace();
        let is_ours = message.split_whitespace().all(|word| its_words.next() == Some(word));
        (is_next && is_ours).then_some(true)
    }
}

/// Runs Git to its end, or until it is stopped. Returns whether it has worked, and the end of what it and the hooks have printed.
fn run(mut command: Command, input: &str, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<(bool, String), Failure> {
    // One pipe for both, because hooks use either, and Git itself prints "nothing to commit" as a normal answer.
    let (output, its_end) = io::pipe().map_err(failed)?;
    command.stdin(Stdio::piped()).stdout(its_end.try_clone().map_err(failed)?).stderr(its_end);
    let mut command = CommandWrap::from(command);
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    command.wrap(process_wrap::std::JobObject);
    let mut child = command.spawn().map_err(not_started)?;
    drop(command); // It still holds the pipe, which would never end.
    let group = child.id();
    tell(Event::GroupStarted { group });

    // On a thread of its own, because Git reads this only after the first hook. A failed write means that Git ended early, and its exit
    // code says why.
    let (stdin, input) = (child.stdin().take(), input.to_owned());
    thread::spawn(move || stdin.map(|mut stdin| stdin.write_all(input.as_bytes())));
    let said = Arc::new(Mutex::new(VecDeque::new()));
    let kept = Arc::clone(&said);
    let reader = thread::spawn(move || keep_end(output, &kept));

    while !reader.is_finished() && !stop.load(Relaxed) {
        thread::sleep(LOOK_AGAIN);
    }
    if !reader.is_finished() {
        end_group(&mut *child);
        // A program that has left the group can hold the pipe open for ever.
        wait_until(|| reader.is_finished());
    }
    // Only for Git itself. What a hook has left in the background on purpose may go on, as in a terminal.
    let status = child.inner_mut().wait();
    tell(Event::GroupEnded { group });
    let said = said.lock().expect(NEVER_POISONED).make_contiguous().to_vec();
    Ok((status.map_err(failed)?.success(), String::from_utf8_lossy(&said).trim().into()))
}

const NEVER_POISONED: &str = "no code panics while holding this lock";

/// Reads everything, or the hook would wait for ever at a full pipe, but keeps only the end.
fn keep_end(mut output: impl Read, kept: &Mutex<VecDeque<u8>>) {
    let mut part = vec![0; 1 << 16];
    while let Ok(count @ 1..) = output.read(&mut part) {
        let mut kept = kept.lock().expect(NEVER_POISONED);
        kept.extend(&part[..count]);
        let too_many = kept.len().saturating_sub(MOST_KEPT);
        kept.drain(..too_many);
    }
}

/// Asks Git and its hooks to end, so that they can tidy up, and kills those that do not.
#[cfg(unix)]
fn end_group(child: &mut dyn ChildWrapper) {
    use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
    let group = Pid::from_child(child.try_inner_child().expect("a program was started"));
    let _ = kill_process_group(group, Signal::TERM);
    let is_gone = wait_until(|| {
        // Until somebody asks how Git has ended, it still counts as a part of the group.
        let _ = child.inner_mut().try_wait();
        test_kill_process_group(group).is_err()
    });
    // If all are gone, the number of the group can soon belong to a stranger.
    if !is_gone {
        let _ = child.start_kill();
    }
}

/// Windows has no way to ask them.
#[cfg(windows)]
fn end_group(child: &mut dyn ChildWrapper) {
    let _ = child.start_kill();
}

/// Waits for something, but not for long. Returns whether it has happened.
fn wait_until(mut has_happened: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !has_happened() {
        if start.elapsed() > GRACE {
            return false;
        }
        thread::sleep(LOOK_AGAIN);
    }
    true
}
