//! Cloning: copies a repository from a server into a folder that is empty so far.
//!
//! Nothing that comes from the server runs here. Git starts filters, such as the one of Git LFS, and hooks only if the user's own settings
//! name them, and hooks only outside of the clone. Submodules are other repositories, whose addresses the cloned one chooses. So they are
//! left out.

use crate::commit::{End, run_heard};
use crate::remote::{SSH_SETTING, with_advice, without_passwords, without_questions};
use crate::{failed, git, not_started, output};
use protocol::{Event, Failure};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// How much of a failure is said, from its end, and how many lines of the warnings. What the server prints has no limit.
const MOST_SAID: usize = 1000;
const MOST_WARNINGS: usize = 10;

/// Returns what Git has warned about, or nothing. After a failure or a stop, a part of the repository can be in the folder.
///
/// `address` must be one that [`clone_address`](protocol::clone_address) takes.
pub fn clone(address: &str, folder: &Path, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<String, Failure> {
    // Some settings of the user are only for a place or an address, such as the SSH key for their work. Git has to be in a repository to
    // find them, so there is one for a moment.
    // On a drive whose files belong to somebody else, Git takes a repository only if it is named.
    let own = folder.join(".git");
    let ask = |arguments: &[&str]| {
        let mut command = git(folder);
        command.arg("--git-dir").arg(&own).args(arguments);
        output(command, b"")
    };
    ask(&["init", "--quiet"])?;
    ask(&["config", "remote.origin.url", address])?;
    let hooks = ask(&["config", "--type=path", "--get", "core.hooksPath"]).unwrap_or_default();
    // Only the user's own settings count. At the root of the disk, Git finds none of a repository around the new folder.
    let command = git(folder.ancestors().last().unwrap_or(folder));
    let mut command = without_questions(command, || ask(&SSH_SETTING).ok());
    fs::remove_dir_all(&own).map_err(|error| failed(format!("{} cannot be removed: {error}", own.display())))?;
    // From such a path, Git would take the hooks of the cloned repository. Instead, it gets the usual one, where Git LFS puts its own.
    if !hooks.is_empty() && !Path::new(&*String::from_utf8_lossy(&hooks)).has_root() {
        command.args(["-c", &format!("core.hooksPath={}", own.join("hooks").display())]);
    }
    // The setting is a second look for a password in the address, which Git would keep and show. An old Git does not know it.
    command.args(["-c", "transfer.credentialsInUrl=die", "clone", "--progress", "--no-recurse-submodules", "--"]);
    command.arg(address).arg(folder);
    let mut last = None;
    let mut hear = |said: &str| {
        let now = progress(said).map(|(step, percent)| (step.to_owned(), percent));
        if let Some((step, percent)) = now.clone().filter(|_| now != last) {
            tell(Event::Cloning { step, percent });
            last = now;
        }
    };
    let End { status, was_stopped, said } = run_heard(command, "", stop, tell, Some(&mut hear)).map_err(not_started)?;
    let said = without_passwords(&without_progress(&said));
    match (status.success(), was_stopped) {
        (true, _) => {
            let warnings = said.lines().skip_while(|line| !line.starts_with("warning: ")).take(MOST_WARNINGS);
            let warnings = warnings.map(|line| line.trim_start_matches("warning: ").trim());
            Ok(warnings.filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" "))
        }
        (false, true) => Err(failed("Git was stopped.")),
        (false, false) => {
            Err(failed(with_advice(said[said.ceil_char_boundary(said.len().saturating_sub(MOST_SAID))..].into())))
        }
    }
}

/// The last step that Git says how far it is with, such as `Receiving objects:  45% (450/1000)`, and its percentage. The server says some
/// of them with its own words, so they are only shown. It looks at whole lines.
pub fn progress(said: &str) -> Option<(&str, u8)> {
    said.rsplit(['\r', '\n']).skip(1).find_map(|line| {
        let (step, rest) = line.strip_prefix("remote: ").unwrap_or(line).split_once(": ")?;
        let percent = rest.split_once('%')?.0.trim_start().parse().ok().filter(|percent| *percent <= 100)?;
        let is_plain = step.len() <= 40 && step.chars().all(|sign| sign.is_ascii_alphabetic() || sign == ' ');
        (is_plain && step.starts_with(|first: char| first.is_ascii_uppercase())).then_some((step, percent))
    })
}

/// Leaves out the steps that went well, and what a terminal would have written over.
fn without_progress(said: &str) -> String {
    let lines = said.lines().map(|line| line.trim_end().rsplit('\r').next().unwrap_or_default());
    let is_news = |line: &&str| {
        !line.starts_with("Cloning into ") && !line.ends_with(", done.") && progress(&format!("{line}\n")).is_none()
    };
    lines.filter(is_news).collect::<Vec<_>>().join("\n")
}
