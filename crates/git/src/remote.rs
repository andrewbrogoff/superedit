//! Fetching and pulling, and what every command needs that goes over the network. `push.rs` and `clone.rs` have the others.
//!
//! Git gets its passwords and keys from what the user has set up: an SSH agent or a credential helper. If those do not have them, Git and SSH
//! would ask, and nobody would see the question. So they end at once, and the user reads what to do.
//!
//! A pull has two halves. The first is a fetch, which can take minutes and writes none of the user's files. The second, `fast_forward`, writes
//! them and needs no network. The window asks for one after the other, so that a save only waits for the second.
//!
//! Nothing here merges, rebases or forces. What a remote, a hook or a server has printed is shown and never followed.

use crate::branches::SWITCH;
use crate::commit::{End, run};
use crate::records::{LOCAL, Settings, for_merging};
use crate::{Head, Repo, apart, failed, first_line, git, not_started};
use protocol::{Apart, Event, Failure, Followed, Outcome, Response};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::{env, fs, mem};

/// Ends a connection on which nothing has come for five minutes: less than one byte in a second. Git itself would wait for ever. A server
/// that is busy says so every few seconds.
const SILENCE: [&str; 4] = ["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=300"];

/// The answer if the user has stopped it before it began.
pub(crate) const NOT_BEGUN: Response =
    Response::Remote { outcome: Outcome::NotDone { has_begun: false, was_stopped: true }, said: String::new() };

/// The words of Git about something that only the user can change, and what they can do about it.
const ADVICE: [(&str, &str); 6] = [
    (
        "terminal prompts disabled",
        "The server wants a name and a password, and Git found none. Check the address first: some servers also answer so if there is no \
        such repository. Otherwise set up a credential helper, such as Git Credential Manager, \
        or run `gh auth login` for GitHub. Then try again.",
    ),
    (
        "Authentication failed",
        "The server did not take the name and the password that Git found. Look at what your credential helper has kept for it.",
    ),
    (
        "Host key verification failed",
        "SSH does not know this server, or it is not the one that it knows. Connect to it once in a terminal, and compare its key \
        before you agree.",
    ),
    (
        "Permission denied (",
        "The server took none of your SSH keys. If your key has a password, give it to your SSH agent first: run `ssh-add` in a \
        terminal.",
    ),
    (
        "name too long",
        "The path of a file in it is too long for this system. On Windows, take a folder with a shorter path, or allow long ones first: \
        run `git config --global core.longpaths true` in a terminal.",
    ),
    // Git goes on to say how to repair the clone. But no half of one is kept.
    (
        "Clone succeeded, but checkout failed",
        "All was downloaded, but Git could not write all files. So the folder is removed again. If a program such as Git LFS says why, \
        help that one first.",
    ),
];

impl Repo {
    /// `branch` is the current one, if this is the first half of a pull.
    pub(crate) fn fetch(
        &self,
        branch: Option<&str>,
        stop: &AtomicBool,
        tell: &dyn Fn(Event),
    ) -> Result<Response, Failure> {
        let head = branch.map_or_else(|| self.head(), |branch| self.head_on(branch))?.0;
        let listing = self.list_settings()?;
        let (current, settings) = (head.trim_end().strip_prefix(LOCAL), Settings::read(&listing));
        let remote = current.and_then(|current| settings.remote(current));
        let remote = remote.filter(|remote| branch.is_some() || *remote != ".").map(String::from);
        if let Some(branch) = branch {
            let Some((remote, there)) = settings.followed(branch) else {
                let text = format!("{branch} follows no remote branch, so there is nowhere to pull from.");
                return Err(failed(format!("{text} Push it first.")));
            };
            // Git has no name here for a branch that it does not fetch. Before the first commit, it does not list this one at all.
            if self.git(&["for-each-ref", "--format=%(upstream)", "--", &format!("{LOCAL}{branch}")], b"")? == b"\n" {
                let (remote, there) = (without_logins(remote), there.strip_prefix(LOCAL).unwrap_or(there));
                let text =
                    format!("{branch} follows {there} on {remote}, but this repository is set up not to fetch that.");
                return Err(failed(format!("{text} Pull in a terminal: git pull --ff-only")));
            }
        }
        let mut command = self.over_network();
        // Without a name, and without a remote, Git would do nothing and call it a success.
        command.args(["fetch", "--"]).arg(remote.map_or_else(|| self.usual_remote(), Ok)?);
        if stop.load(Relaxed) {
            return Ok(NOT_BEGUN);
        }
        let end = run(command, "", stop, tell).map_err(not_started)?;
        if !end.status.success() {
            return Ok(not_done(&end, false));
        }
        if branch.is_some() {
            self.check_fetched()?;
        }
        Ok(Response::Remote { outcome: Outcome::Done, said: String::new() })
    }

    /// A pull goes on to the commit that the remote has now, and not to an older one that is still here. Git calls a fetch a success also without
    /// that branch. The commit is only compared, because another Git can write the same file at any time.
    fn check_fetched(&self) -> Result<(), Failure> {
        let listing = fs::read(self.git_folder()?.join("FETCH_HEAD")).map_err(failed)?;
        let listing = String::from_utf8_lossy(&listing);
        let fetched: Vec<_> = for_merging(&listing).collect();
        if fetched.is_empty() {
            return Err(failed(
                "The branch that this one follows is not on the remote any more, or this repository is set up not to fetch it.",
            ));
        }
        if fetched != [first_line(&self.git(&["rev-parse", "--verify", "@{upstream}"], b"")?)?] {
            return Err(failed(
                "The commit that was fetched is not the one that this branch follows now. Another Git may have fetched at the same time, \
                or the branch follows several. Nothing was pulled.",
            ));
        }
        Ok(())
    }

    /// The last commit, if this branch is checked out. The window has asked about it, and another one can have come since.
    pub(crate) fn head_on(&self, branch: &str) -> Result<Head, Failure> {
        let head = self.head()?;
        match head.0.trim_end().strip_prefix(LOCAL) {
            Some(current) if current == branch => Ok(head),
            Some(_) => Err(Failure::Stale),
            None => Err(failed(
                "No branch is checked out, as on a tag or during a rebase. Finish what has begun, or switch to a branch. Then try again.",
            )),
        }
    }

    /// Goes on to the last commit of the branch that this one follows. Git refuses if a file would be lost.
    pub(crate) fn fast_forward(
        &self,
        branch: &str,
        stop: &AtomicBool,
        tell: &dyn Fn(Event),
    ) -> Result<Response, Failure> {
        let before = self.head_on(branch)?;
        let mut command = in_english(git(&self.root));
        if before.1 == self.empty_folder()? {
            // Before the first commit, `merge` would replace files that Git ignores, whatever it is told.
            command.args(SWITCH).args(["--no-track", &format!("--create={branch}"), "@{upstream}"]);
        } else {
            let count = self.git(&["rev-list", "--count", "--left-right", "HEAD...@{upstream}", "--"], b"")?;
            let count = String::from_utf8_lossy(&count);
            let outcome = match apart(count.trim_end()).ok_or_else(|| failed(&count))? {
                Apart { behind: 0, .. } => Some(Outcome::NothingNew),
                apart @ Apart { ahead: 1.., .. } => Some(Outcome::Apart(apart)),
                _ => None,
            };
            if let Some(outcome) = outcome {
                return Ok(Response::Remote { outcome, said: String::new() });
            }
            // These can be set for one branch, and would undo what is said here.
            command.args(["-c", &format!("branch.{branch}.mergeOptions="), "merge", "--quiet", "--ff-only"]);
            // As for a switch: Git puts nothing away, and replaces nothing that it ignores.
            command.args(["--no-autostash", "--no-overwrite-ignore", "@{upstream}"]);
        }
        if stop.load(Relaxed) {
            return Ok(NOT_BEGUN);
        }
        let (has_moved, end) = self.move_head(command, |now| now != before, stop, tell)?;
        if has_moved {
            return Ok(Response::Remote { outcome: Outcome::Done, said: without_logins(&end.said) });
        }
        Ok(not_done(&end, end.was_stopped || !has_refused(&end)))
    }

    /// The remote that Git takes if the branch has none.
    pub(crate) fn usual_remote(&self) -> Result<String, Failure> {
        let remotes = self.git(&["remote"], b"")?;
        let remotes = String::from_utf8_lossy(&remotes);
        match remotes.lines().collect::<Vec<_>>()[..] {
            [] => Err(failed(
                "This repository has no remote yet. Add one in a terminal first: git remote add origin ADDRESS",
            )),
            [only] => Ok(only.into()),
            ref several if several.contains(&"origin") => Ok("origin".into()),
            _ => Err(failed(
                "There are several remotes, and none is called origin. Nobody has said which one this branch belongs to.",
            )),
        }
    }

    pub(crate) fn list_settings(&self) -> Result<String, Failure> {
        self.git(&["config", "--null", "--list"], b"").map(|listing| String::from_utf8_lossy(&listing).into_owned())
    }

    /// The remote branch that this one follows although Git never fetches it, as in a clone of a single branch. Git's status is silent then.
    pub(crate) fn follows_unseen(&self, branch: &str) -> Result<Option<Followed>, Failure> {
        let listing = self.list_settings()?;
        let name = |(remote, there): (&str, &str)| {
            format!("{}/{}", without_logins(remote), there.strip_prefix(LOCAL).unwrap_or(there))
        };
        Ok(Settings::read(&listing).followed(branch).map(name).map(|name| Followed { name, apart: None }))
    }

    /// Git for a command that needs the network, and that asks nobody for anything.
    pub(crate) fn over_network(&self) -> Command {
        without_questions(git(&self.root), || self.git(&SSH_SETTING, b"").ok())
    }
}

/// Asks Git for the user's own SSH command.
pub(crate) const SSH_SETTING: [&str; 3] = ["config", "--get", "core.sshCommand"];

/// Prepares Git for the network, so that it asks nobody for anything. `setting` is the answer to [`SSH_SETTING`].
pub(crate) fn without_questions(command: Command, setting: impl FnOnce() -> Option<Vec<u8>>) -> Command {
    let mut command = in_english(command);
    command.args(SILENCE).env("GIT_ASKPASS", "").env("SSH_ASKPASS_REQUIRE", "never");
    if let Some(ssh) = ssh(setting) {
        command.env("GIT_SSH_COMMAND", ssh);
    }
    command
}

/// The user's own SSH command, which also gives up instead of asking.
fn ssh(setting: impl FnOnce() -> Option<Vec<u8>>) -> Option<String> {
    let setting = || first_line(&setting()?).ok();
    // This one is a program and not a command, so a space belongs to its path.
    let program = || Some(format!("'{}'", env::var("GIT_SSH").ok()?.replace('\'', r"'\''")));
    let command = env::var("GIT_SSH_COMMAND").ok().or_else(setting).or_else(program).unwrap_or("ssh".into());
    ssh_that_never_asks(&command)
}

/// Adds the option with which SSH gives up instead of asking. Without it, SSH would ask on the terminal that superedit was started from.
/// `None` if the command runs a program of the user's own, whose options nobody knows.
pub fn ssh_that_never_asks(command: &str) -> Option<String> {
    let mut start = command.len() - command.trim_start().len();
    // A command can begin with variables, such as `SSH_AUTH_SOCK=… ssh`.
    let (program, rest) = loop {
        let (word, rest) = first_word(&command[start..]);
        let is_name = |name: &str| name.chars().all(|sign| sign.is_ascii_alphanumeric() || sign == '_');
        if !word.split_once('=').is_some_and(|(name, _)| is_name(name)) || rest.is_empty() {
            break (word, rest);
        }
        start = command.len() - rest.trim_start().len();
    };
    let name = program.trim_matches(['"', '\'']).rsplit(['/', '\\']).next()?.to_lowercase();
    let option = match name.trim_end_matches(".exe") {
        "ssh" => "-o BatchMode=yes",
        "plink" => "-batch",
        _ => return None,
    };
    // First of all, because SSH takes the first value of an option.
    Some(format!("{} {option}{rest}", &command[..command.len() - rest.len()]))
}

/// Cuts after the first word of a command. A space in quotes or behind a backslash does not end it.
fn first_word(command: &str) -> (&str, &str) {
    let (mut quote, mut is_plain) = (None, false);
    let is_end = |sign: char| {
        if mem::take(&mut is_plain) {
            return false;
        }
        match quote {
            Some(open) if sign == open => quote = None,
            // Between single quotes it is a sign like any other.
            None | Some('"') if sign == '\\' => is_plain = true,
            None if ['"', '\''].contains(&sign) => quote = Some(sign),
            _ => return quote.is_none() && sign.is_whitespace(),
        }
        false
    };
    command.split_at(command.find(is_end).unwrap_or(command.len()))
}

/// Whether Git has ended a pull before it touched a file. The exit code alone does not tell that: it is 1 too if the disk is full halfway.
/// Filters and hooks print as well, but only after that. So Git's own words come first, or it is not certain.
fn has_refused(end: &End) -> bool {
    let first = end.said.lines().next().unwrap_or_default();
    match end.status.code() {
        // The names of the files that would be lost stand between these two lines. Or another Git is at work.
        Some(1) if first.starts_with("error: ") => {
            first.ends_with(':') && end.said.ends_with("\nAborting") || first.ends_with("index.lock': File exists.")
        }
        Some(128) => {
            ["fatal: You have not concluded your ", "error: Merging is not possible because ", "fatal: Commit "]
                .iter()
                .any(|words| first.starts_with(words))
        }
        _ => false,
    }
}

/// For a command whose words are looked at here.
fn in_english(mut command: Command) -> Command {
    command.env("LANGUAGE", "en");
    command
}

pub(crate) fn not_done(end: &End, has_begun: bool) -> Response {
    let said = without_logins(&end.said);
    let said = if end.was_stopped { said } else { with_advice(said) };
    Response::Remote { outcome: Outcome::NotDone { has_begun, was_stopped: end.was_stopped }, said }
}

pub(crate) fn with_advice(said: String) -> String {
    let advice = ADVICE.iter().find(|(words, _)| said.contains(words));
    advice.map_or(said.clone(), |(_, advice)| format!("{advice}\n\n{said}"))
}

/// Takes the name and the password out of each address, such as `https://name:password@host/`. Git does this in most of its messages, but hooks
/// and helpers can print addresses too.
///
/// CodeQL goes by names: it would take what comes out of a function with "password" in its name for one.
pub fn without_logins(text: &str) -> String {
    let mut parts = text.split("://");
    let mut clean = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        // A password can have a quote in it.
        let is_end = |sign: char| sign.is_whitespace() || ['/', '?', '#'].contains(&sign);
        let host = &part[..part.find(is_end).unwrap_or(part.len())];
        clean += "://";
        clean += &part[host.rfind('@').map_or(0, |at| at + 1)..];
    }
    clean
}
