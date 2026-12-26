//! Making a commit. Unlike anything else that Git is asked for, it runs the user's hooks, and a hook can hang or print without end.
//!
//! So another thread can stop it, and only the end of what is printed is kept. Ending only Git would leave the hook running. Therefore
//! Git gets a process group of its own or, on Windows, a job, which holds its hooks too, and all of it is ended.
//! On Linux and macOS, a program that a hook has set free on purpose, such as with `setsid`, is not in the group and goes on.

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

/// How long a hook gets to end after it was asked to. In that time, a manager of hooks brings back the changes that it has put away.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(5);

/// How long to wait for the end of the output once the group is gone. A program that has left the group can hold it open for ever.
const LAST_WORDS: Duration = Duration::from_secs(1);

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
        const NOT_STARTED: Response = Response::CommitStopped { made: Some(false), said: String::new() };
        // It can have waited for a long time behind other work.
        if stop.load(Relaxed) {
            return Ok(NOT_STARTED);
        }
        let before = self.head()?;
        if self.stamp(&before)? != seen {
            return Err(Failure::Stale);
        }
        // On a slow disk, these checks take long too.
        if stop.load(Relaxed) {
            return Ok(NOT_STARTED);
        }
        let mut command = git(&self.root);
        // Without `--cleanup`, a user setting could remove lines that start with `#`.
        command.args(["-c", "i18n.commitEncoding=UTF-8", "commit", "--cleanup=whitespace", "--file=-"]);
        let End { has_worked, was_stopped, said } = run(command, message, stop, tell)?;
        match (was_stopped, has_worked) {
            (false, true) => Ok(Response::Done),
            (false, false) => Err(failed(said)),
            // Git was done, and something that a hook has left running was stopped.
            (true, true) => Ok(Response::CommitStopped { made: Some(true), said }),
            (true, false) => Ok(Response::CommitStopped { made: self.was_made(message, &before), said }),
        }
    }

    /// Whether there is a new commit, because the hook after a commit can hang too. `None` if nobody can tell whether it is ours: an agent
    /// may have made one meanwhile, or switched the branch.
    fn was_made(&self, message: &str, before: &Head) -> Option<bool> {
        let now = self.head().ok()?;
        if now == *before {
            return Some(false);
        }
        let commit = self.git(&["cat-file", "commit", &now.1], b"").ok()?;
        let commit = String::from_utf8_lossy(&commit);
        let (about, its_message) = commit.split_once("\n\n")?;
        // `tree`, then a `parent` for each commit that it follows. A merge has several, and the first is what the branch was at.
        let parent = match about.lines().nth(1)?.strip_prefix("parent ") {
            Some(parent) => parent.into(),
            None => self.empty_folder().ok()?,
        };
        let is_next = (&now.0, &parent) == (&before.0, &before.1);
        // Git tidies up the spaces, and a hook can add lines at the end.
        let mut its_words = its_message.split_whitespace();
        let is_ours = message.split_whitespace().all(|word| its_words.next() == Some(word));
        // A commit of ours takes all that is staged. An agent can commit only some files, with the same message.
        let has_all = self.staged(&now.1, &["--raw"]).ok()?.is_empty();
        (is_next && is_ours && has_all).then_some(true)
    }
}

/// How Git and its hooks came to their end.
struct End {
    has_worked: bool,
    /// Whether something still ran and had to be ended. That can also be a program that a hook has left behind, after the end of Git.
    was_stopped: bool,
    /// The end of what all of them have printed.
    said: String,
}

/// Runs Git until it and its hooks print nothing more, or until it is stopped.
fn run(mut command: Command, input: &str, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<End, Failure> {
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
    let was_stopped = !reader.is_finished();
    if was_stopped {
        end_group(&mut *child);
        wait_until(LAST_WORDS, || reader.is_finished());
    }
    // Only for Git itself. What a hook has left in the background on purpose may go on, as in a terminal.
    let status = child.inner_mut().wait();
    tell(Event::GroupEnded { group });
    let said = said.lock().expect(NEVER_POISONED).make_contiguous().to_vec();
    let said = String::from_utf8_lossy(&said).trim().into();
    Ok(End { has_worked: status.map_err(failed)?.success(), was_stopped, said })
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
///
/// With the signal of Ctrl+C, because managers of hooks know that one: pre-commit and lint-staged put away what is not staged while the
/// hooks run, and bring it back after this signal, but not after `TERM`. What a shell has started with `&` ignores it and gets killed.
#[cfg(unix)]
fn end_group(child: &mut dyn ChildWrapper) {
    use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
    let group = Pid::from_child(child.try_inner_child().expect("a program was started"));
    let _ = kill_process_group(group, Signal::INT);
    let is_gone = wait_until(GRACE, || {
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

/// Waits for something, but not for longer than `limit`. Returns whether it has happened.
fn wait_until(limit: Duration, mut has_happened: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !has_happened() {
        if start.elapsed() > limit {
            return false;
        }
        thread::sleep(LOOK_AGAIN);
    }
    true
}
