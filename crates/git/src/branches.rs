//! The branches, and switching to one of them.
//!
//! Git itself decides what a switch may do. It refuses if that would overwrite a change, and we never tell it to go on all the same.
//! Two losses it would allow are ruled out here: of files that it ignores, and of commits that no branch has.
//!
//! A switch runs a hook of the user and maybe filters. So it can hang, and is stopped like a commit, see `commit.rs`.

use crate::commit::run;
use crate::{Repo, failed, git};
use protocol::{Branch, Event, Failure, Response, SwitchTo};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// How many of the last moves of `HEAD` say which branches were used last. Each commit is a move too.
const MOST_MOVES: &str = "--max-count=1000";

const LOCAL: &str = "refs/heads/";
const REMOTE: &str = "refs/remotes/";

impl Repo {
    pub(crate) fn branches(&self) -> Result<Response, Failure> {
        // Every field ends with a zero byte, because the path of a folder can have any other sign in it.
        let format = "--format=%(HEAD)%00%(refname)%00%(symref)%00%(upstream)%00%(worktreepath)%00";
        let listing = self.git(&["for-each-ref", "--sort=-committerdate", format, LOCAL, REMOTE], b"")?;
        let listing = String::from_utf8_lossy(&listing);
        let fields: Vec<_> = listing.split('\0').collect();
        let (listed, _) = fields.as_chunks::<5>();
        let followed: HashSet<_> = listed.iter().map(|[_, _, _, upstream, _]| *upstream).collect();
        let branch = |[head, name, leads_to, _, folder]: &[&str; 5]| {
            let is_current = head.ends_with('*'); // Before it is the end of the last line.
            let is_remote = name.starts_with(REMOTE);
            // `origin/HEAD` is only another name for a branch.
            if is_remote && (!leads_to.is_empty() || followed.contains(name)) {
                return None;
            }
            let name = name.strip_prefix(LOCAL).or(name.strip_prefix(REMOTE))?.to_owned();
            let elsewhere = (!is_current && !folder.is_empty()).then(|| self.full_path(folder.as_bytes()));
            Some(Branch { name, is_remote, is_current, elsewhere })
        };
        let mut branches: Vec<_> = listed.iter().filter_map(branch).collect();
        let used = self.last_used();
        let place = |branch: &Branch| used.get(&branch.name).copied().unwrap_or(usize::MAX);
        branches.sort_by_key(|branch| (branch.is_remote, !branch.is_current, place(branch)));
        Ok(Response::Branches(branches))
    }

    /// The names that were checked out last, each with its place in that order, the last one first.
    fn last_used(&self) -> HashMap<String, usize> {
        // With some settings of the user, Git would check each signature, or not print Unicode.
        let log = ["log", "--walk-reflogs", "--no-show-signature", "--encoding=UTF-8", "--format=%gs", MOST_MOVES];
        // Before the first commit this fails, and then there is no order.
        let moves = self.git(&log, b"").unwrap_or_default();
        let mut used = HashMap::new();
        for line in String::from_utf8_lossy(&moves).lines() {
            let names = line.strip_prefix("checkout: moving from ").and_then(|names| names.split_once(" to "));
            for name in names.into_iter().flat_map(|(from, to)| [to, from]) {
                let next = used.len();
                used.entry(name.to_owned()).or_insert(next);
            }
        }
        used
    }

    pub(crate) fn switch(&self, to: &SwitchTo, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<Response, Failure> {
        let (before, _) = self.head()?;
        if before.trim_end() == "HEAD" && !matches!(to, SwitchTo::New(_)) && self.has_commits_without_a_branch()? {
            let text = "The last commits here are on no branch, and would be hard to find after this. Make a new branch first, \
                which keeps them.";
            return Err(failed(text));
        }
        // It can have waited for a long time behind other work.
        if stop.load(Relaxed) {
            return Ok(Response::Switched { switched: false, said: String::new() });
        }
        let mut command = git(&self.root);
        // Git would explain in a terminal how its advice is turned off.
        command.args(["-c", "advice.refSyntax=false", "switch", "--quiet", "--no-overwrite-ignore"]);
        // No name can be taken for an option like this.
        match to {
            SwitchTo::Local(name) => command.args(["--no-guess", "--", name]),
            SwitchTo::Remote(name) => command.args(["--track", "--", &format!("{REMOTE}{name}")]),
            SwitchTo::New(name) => command.arg(format!("--create={name}")),
        };
        let end = run(command, "", stop, tell)?;
        // The hook after a switch can fail or hang too.
        let switched = end.has_worked || self.head().is_ok_and(|(now, _)| now != before);
        Ok(Response::Switched { switched, said: end.said })
    }

    fn has_commits_without_a_branch(&self) -> Result<bool, Failure> {
        let named = ["--not", "--branches", "--tags", "--remotes"];
        self.git(&[&["rev-list", "--max-count=1", "HEAD"], &named[..]].concat(), b"").map(|found| !found.is_empty())
    }
}
