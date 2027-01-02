//! Fetching, and what it shares with `clone.rs`: all that Git does over the network.
//!
//! Git gets its passwords and keys from what the user has set up: an SSH agent or a credential helper. If those do not have them, Git and SSH
//! would ask, and nobody would see the question. So they end at once, and the user reads what to do.
//!
//! No file of the user changes here. What a remote, a hook or a server has printed is shown and never followed.

use crate::commit::{End, run};
use crate::records::{LOCAL, Settings};
use crate::{Repo, failed, git, not_started};
use protocol::{Event, Failure, Followed, Outcome, Response};
use std::env;
use std::mem;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Ends a connection on which nothing has come for five minutes: less than one byte in a second. Git itself would wait for ever. A server
/// that is busy says so every few seconds.
const SILENCE: [&str; 4] = ["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=300"];

/// The answer if the user has stopped it before it began.
const NOT_BEGUN: Response = Response::Remote { outcome: Outcome::NotDone { was_stopped: true }, said: String::new() };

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
    /// From the remote of the current branch, or from the usual one.
    pub(crate) fn fetch(&self, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<Response, Failure> {
        let (head, listing) = (self.head()?.0, self.list_settings()?);
        let settings = Settings::read(&listing);
        let remote = head.trim_end().strip_prefix(LOCAL).and_then(|branch| settings.remote(branch));
        let remote = remote.filter(|remote| *remote != ".").map(String::from);
        let mut command = self.over_network();
        // Without a name, and without a remote, Git would do nothing and call it a success.
        command.args(["fetch", "--"]).arg(remote.map_or_else(|| self.usual_remote(), Ok)?);
        if stop.load(Relaxed) {
            return Ok(NOT_BEGUN);
        }
        let end = run(command, "", stop, tell).map_err(not_started)?;
        let done = Response::Remote { outcome: Outcome::Done, said: String::new() };
        Ok(if end.status.success() { done } else { not_done(&end) })
    }

    /// The remote that Git takes if the branch has none.
    fn usual_remote(&self) -> Result<String, Failure> {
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

    fn list_settings(&self) -> Result<String, Failure> {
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

    fn over_network(&self) -> Command {
        without_questions(git(&self.root), || self.git(&SSH_SETTING, b"").ok())
    }
}

/// Asks Git for the user's own SSH command.
pub(crate) const SSH_SETTING: [&str; 3] = ["config", "--get", "core.sshCommand"];

/// Prepares Git for the network, so that it asks nobody for anything. `setting` is the answer to [`SSH_SETTING`].
pub(crate) fn without_questions(mut command: Command, setting: impl FnOnce() -> Option<Vec<u8>>) -> Command {
    // Some of its words are looked for here.
    command.env("LANGUAGE", "en").args(SILENCE).env("GIT_ASKPASS", "").env("SSH_ASKPASS_REQUIRE", "never");
    if let Some(ssh) = ssh(setting) {
        command.env("GIT_SSH_COMMAND", ssh);
    }
    command
}

/// The user's own SSH command, which also gives up instead of asking.
fn ssh(setting: impl FnOnce() -> Option<Vec<u8>>) -> Option<String> {
    let setting = || Some(String::from_utf8(setting()?).ok()?.trim_end().to_owned());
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

fn not_done(end: &End) -> Response {
    let said = without_logins(&end.said);
    let said = if end.was_stopped { said } else { with_advice(said) };
    Response::Remote { outcome: Outcome::NotDone { was_stopped: end.was_stopped }, said }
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
