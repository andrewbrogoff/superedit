//! Making a commit or a repository. Like a switch to another branch, both run the user's hooks, and a hook can hang or print without end.
//! [`run`] is also for other programs that the user may stop, such as the one that downloads a package, and for a clone.
//!
//! So another thread can stop it, and only the end of what is printed is kept. Ending only Git would leave the hook running. Therefore
//! Git and its hooks are a [`Group`], and all of it is ended.

use crate::group::{Group, LAST_WORDS, LOOK_AGAIN, wait_until};
use crate::{Head, Repo, failed, git, not_started};
use protocol::{Event, Failure, Response, Stamp};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;

/// How much is kept of what Git and the hooks print. What went wrong is mostly said at the end.
const MOST_KEPT: usize = 1 << 20;

/// How much of its end is heard while Git runs. That is a few lines.
const HEARD: usize = 400;

/// Makes a repository of a folder. What Git has made before a failure stays, and making one again completes it.
pub fn init(folder: &Path, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<(), Failure> {
    let mut command = git(folder);
    command.args(["init", "--quiet"]);
    let End { status, was_stopped, said } = run(command, "", stop, tell).map_err(not_started)?;
    match (status.success(), was_stopped) {
        (true, _) => Ok(()),
        (false, true) => Err(failed("Git was stopped")),
        (false, false) => Err(failed(said)),
    }
}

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
        let End { status, was_stopped, said } = run(command, message, stop, tell).map_err(not_started)?;
        match (was_stopped, status.success()) {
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

/// How a program and all that it has started came to their end.
pub struct End {
    /// That of the first program.
    pub status: ExitStatus,
    /// Whether something still ran and had to be ended. That can also be a program that a hook has left behind, after the end of Git.
    pub was_stopped: bool,
    /// The end of what all of them have printed.
    pub said: String,
}

/// Runs Git until it and its hooks print nothing more, or until it is stopped. It can be any other program too.
pub fn run(command: Command, input: &str, stop: &AtomicBool, tell: &dyn Fn(Event)) -> io::Result<End> {
    run_heard(command, input, stop, tell, None)
}

/// With `hear`, which gets the end of what is printed again and again, it is for work that leaves nothing behind unless it succeeds.
/// Then it is over when Git itself has ended, and nobody waits for what that has left running, such as the connection that SSH keeps for the
/// next time. And if it is stopped or fails, all of it is killed at once: there is nothing to tidy up, and the backend may have to end soon.
pub(crate) fn run_heard(
    mut command: Command,
    input: &str,
    stop: &AtomicBool,
    tell: &dyn Fn(Event),
    mut hear: Option<&mut dyn FnMut(&str)>,
) -> io::Result<End> {
    command.stdin(Stdio::piped());
    let (mut group, output) = Group::start(command)?;
    let number = group.id();
    tell(Event::GroupStarted { group: number });

    // On a thread of its own, because Git reads this only after the first hook. A failed write means that Git ended early, and its exit
    // code says why.
    let (stdin, input) = (group.stdin(), input.to_owned());
    thread::spawn(move || stdin.map(|mut stdin| stdin.write_all(input.as_bytes())));
    let said = Arc::new(Mutex::new(VecDeque::new()));
    let kept = Arc::clone(&said);
    let reader = thread::spawn(move || keep_end(output, &kept));

    let counts_alone = hear.is_some();
    let is_over = |group: &mut Group| match counts_alone {
        true => !matches!(group.first_has_ended(), Ok(None)),
        false => reader.is_finished(),
    };
    while !is_over(&mut group) && !stop.load(Relaxed) {
        thread::sleep(LOOK_AGAIN);
        if let Some(hear) = &mut hear {
            let said = said.lock().expect(NEVER_POISONED);
            let end: Vec<_> = said.range(said.len().saturating_sub(HEARD)..).copied().collect();
            drop(said);
            hear(&String::from_utf8_lossy(&end));
        }
    }
    let was_stopped = !is_over(&mut group);
    if counts_alone {
        if !matches!(group.first_has_ended(), Ok(Some(status)) if status.success()) {
            group.kill();
        }
    } else if was_stopped {
        group.end();
    }
    wait_until(LAST_WORDS, || reader.is_finished());
    // Only for Git itself. What a hook has left in the background on purpose may go on, as in a terminal.
    let status = group.wait_for_first();
    tell(Event::GroupEnded { group: number });
    let said = said.lock().expect(NEVER_POISONED).make_contiguous().to_vec();
    let said = String::from_utf8_lossy(&said).trim().into();
    Ok(End { status: status?, was_stopped, said })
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
