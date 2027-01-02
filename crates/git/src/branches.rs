//! The branches, and switching to one of them.
//!
//! Git itself decides what a switch may do. It refuses if that would overwrite a change, and we never tell it to go on all the same.
//! Two losses it would allow are ruled out here: of files that it ignores, and of commits that no branch has.
//!
//! A switch runs a hook of the user and maybe filters. So it can hang, and is stopped like a commit, see `commit.rs`.

use crate::commit::{End, run};
use crate::records::{LOCAL, ListedBranch, REMOTE, last_used, listed_branches};
use crate::{Head, Repo, failed, git, not_started};
use protocol::{Branch, Event, Failure, Response, SwitchTo};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// How many of the last moves of `HEAD` say which branches were used last. Each commit is a move too.
const MOST_MOVES: &str = "--max-count=1000";

/// What every switch gets. Git would explain in a terminal how its advice is turned off. And in submodules it would overwrite what it ignores
/// all the same, and what nobody has added.
pub(crate) const SWITCH: [&str; 6] =
    ["-c", "advice.refSyntax=false", "switch", "--quiet", "--no-overwrite-ignore", "--no-recurse-submodules"];

impl Repo {
    pub(crate) fn branches(&self) -> Result<Response, Failure> {
        // Every field ends with a zero byte, because the path of a folder can have any other sign in it.
        let format =
            "--format=%(HEAD)%00%(refname)%00%(symref)%00%(upstream)%00%(upstream:remoteref)%00%(worktreepath)%00";
        let listing = self.git(&["for-each-ref", "--sort=-committerdate", format, LOCAL, REMOTE], b"")?;
        let listing = String::from_utf8_lossy(&listing);
        let branch = |listed: ListedBranch| {
            let ListedBranch { name, is_remote, is_current, folder } = listed;
            let elsewhere = (!is_current && !folder.is_empty()).then(|| self.full_path(folder.as_bytes()));
            Branch { name: name.to_owned(), is_remote, is_current, elsewhere }
        };
        let mut branches: Vec<_> = listed_branches(&listing).into_iter().map(branch).collect();
        // With some settings of the user, Git would check each signature, or not print Unicode.
        let log = ["log", "--walk-reflogs", "--no-show-signature", "--encoding=UTF-8", "--format=%gs", MOST_MOVES];
        // Before the first commit this fails, and then there is no order.
        let moves = self.git(&log, b"").unwrap_or_default();
        let moves = String::from_utf8_lossy(&moves);
        let used = last_used(&moves);
        let place = |branch: &Branch| used.get(&*branch.name).copied().unwrap_or(usize::MAX);
        branches.sort_by_key(|branch| (branch.is_remote, !branch.is_current, place(branch)));
        Ok(Response::Branches(branches))
    }

    pub(crate) fn switch(&self, to: &SwitchTo, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<Response, Failure> {
        let (before, _) = self.head()?;
        // Git would take it for the branch before this one.
        if *to == SwitchTo::Local("-".into()) {
            return Err(failed("Git cannot switch to a branch with the name -. Rename it in a terminal."));
        }
        let is_left = before.trim_end() == "HEAD" && !matches!(to, SwitchTo::New(_)) && !self.is_busy()?;
        if is_left && self.has_commits_without_a_branch()? {
            let text = "The last commits here are on no branch, and would be hard to find after this. Make a new branch first, \
                which keeps them.";
            return Err(failed(text));
        }
        // It can have waited for a long time behind other work.
        if stop.load(Relaxed) {
            return Ok(Response::Switched { switched: false, has_begun: false, said: String::new() });
        }
        let mut command = git(&self.root);
        command.args(SWITCH);
        // No name can be taken for an option like this.
        match to {
            SwitchTo::Local(name) => command.args(["--no-guess", "--", name]),
            SwitchTo::Remote(name) => command.args(["--track", "--", &format!("{REMOTE}{name}")]),
            SwitchTo::New(name) => command.arg(format!("--create={name}")),
        };
        let (switched, end) = self.move_head(command, |(now, _)| now != before, stop, tell)?;
        // Without a switch, 1 says that Git has refused before it touched a file. With any other number it can have been on the way.
        let has_begun = switched || end.was_stopped || end.status.code() != Some(1);
        Ok(Response::Switched { switched, has_begun, said: end.said })
    }

    /// Runs a command that writes the files of another commit and then moves `HEAD` to it. Also says whether `HEAD` has moved.
    pub(crate) fn move_head(
        &self,
        command: Command,
        has_moved: impl Fn(Head) -> bool,
        stop: &AtomicBool,
        tell: &dyn Fn(Event),
    ) -> Result<(bool, End), Failure> {
        // One that is there already belongs to another Git, such as a commit that waits for its message.
        #[cfg(windows)]
        let lock = self.git_folder().ok().map(|folder| folder.join("index.lock")).filter(|lock| !lock.exists());
        let end = run(command, "", stop, tell).map_err(not_started)?;
        // The hook after it can fail or hang too.
        let has_moved = end.status.success() || self.head().is_ok_and(has_moved);
        // Windows cannot ask Git to end, so it leaves its lock behind, and every later Git would refuse.
        #[cfg(windows)]
        if end.was_stopped
            && !has_moved
            && let Some(lock) = lock
        {
            let _ = std::fs::remove_file(lock);
        }
        Ok((has_moved, end))
    }

    /// Whether a rebase or the like is not finished. Git then refuses every switch, also to a new branch, and says what helps.
    fn is_busy(&self) -> Result<bool, Failure> {
        let folder = self.git_folder()?;
        // `sequencer` is there between the commits if several are picked or taken back.
        let marks = ["rebase-merge", "rebase-apply", "sequencer", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"];
        Ok(marks.iter().any(|mark| folder.join(mark).exists()))
    }

    fn has_commits_without_a_branch(&self) -> Result<bool, Failure> {
        let named = ["--not", "--branches", "--tags", "--remotes"];
        self.git(&[&["rev-list", "--max-count=1", "HEAD"], &named[..]].concat(), b"").map(|found| !found.is_empty())
    }
}
