//! What Git knows about the open folder, and when to ask for it again.
//!
//! Agents, terminals and the user change the repository at any moment. So nothing here is worked out from what the user did. Whatever
//! happens only calls [`Workspace::git_changed`], and then everything on the screen is asked again. One round of questions is under way
//! at most: if much happens at once, as in a rebase, the next round comes after it and stands for all of it. Until its answers are
//! there, the old ones stay on the screen, so nothing flickers.
//!
//! In a folder that the user does not trust, nothing is asked, because the settings of a repository can start programs.

use crate::changed_lines;
use crate::staging;
use crate::workspace::Workspace;
use gpui::{AsyncApp, Context, WeakEntity};
use protocol::{ChangeKind, Failure, FileStatus, GitRequest, Request, Response, Side, Stamp};
use std::time::Duration;

/// How long to wait before the next round, if something has changed since the last one began.
const PAUSE: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(crate) struct Git {
    /// What Git said last about the folder, or why it could not. `None` until the first answer.
    pub status: Option<Result<Status, Failure>>,
    /// Whether something may have changed since the last round began.
    pub is_outdated: bool,
    /// Whether a round is under way, or the pause after it.
    is_asking: bool,
    /// How often the user has staged or unstaged something, and how many of these the status shows.
    moves: usize,
    moves_shown: usize,
}

#[derive(PartialEq)]
pub(crate) struct Status {
    /// Its name. If no branch is checked out, it is the start of the commit's.
    pub branch: String,
    pub files: Vec<FileStatus>,
    /// Names what a commit would take, and where. A commit is only made of what this stands for.
    pub stamp: Stamp,
}

impl Git {
    /// Must be called before Git is asked to stage or unstage something.
    pub fn move_begins(&mut self) {
        self.moves += 1;
    }

    /// Whether something is being staged or unstaged. It takes until the list shows the result.
    pub fn is_moving(&self) -> bool {
        self.moves != self.moves_shown
    }

    /// How a file changed on one side, if it did.
    pub fn kind_of(&self, path: &str, side: Side) -> Option<ChangeKind> {
        self.status.as_ref()?.as_ref().ok()?.kind_of(path, side)
    }
}

impl Status {
    pub fn kind_of(&self, path: &str, side: Side) -> Option<ChangeKind> {
        // A file that Git was told to forget is in the list twice: gone on one side, and new on the other.
        self.files.iter().filter(|file| file.path == path).find_map(|file| kind_on(file, side))
    }
}

/// How a file changed on one side, if it did.
pub(crate) fn kind_on(file: &FileStatus, side: Side) -> Option<ChangeKind> {
    if side == Side::Staged { file.staged } else { file.unstaged }
}

impl Workspace {
    /// Must be called whenever an answer of Git may be another one than before. That may be wrong or too often, and costs little.
    pub(crate) fn git_changed(&mut self, cx: &mut Context<Self>) {
        self.git.is_outdated = true;
        if self.git.is_asking || !self.may_ask_git() {
            return;
        }
        self.git.is_asking = true;
        cx.spawn(async move |workspace, cx| {
            // It ends when nothing is left to ask, or when the window was closed.
            while let Ok(true) = workspace.update(cx, |workspace, _| workspace.start_round()) {
                // The status is asked first and shown last. A commit is checked against the status that is shown, and so the view of
                // differences never shows something older. If something is staged in between, the commit is refused.
                let Some(status) = ask_status(&workspace, cx).await else { break };
                staging::ask(&workspace, &status.1, cx).await;
                show_status(&workspace, status, cx);
                changed_lines::ask(&workspace, cx).await;
                if let Ok(true) = workspace.update(cx, |workspace, _| workspace.git.is_outdated) {
                    cx.background_executor().timer(PAUSE).await;
                }
            }
        })
        .detach();
    }

    fn start_round(&mut self) -> bool {
        self.git.is_asking = self.git.is_outdated && self.may_ask_git();
        self.git.is_outdated &= !self.git.is_asking;
        self.git.is_asking
    }

    /// Without a backend there is nobody to ask. A new one is asked everything anyway.
    fn may_ask_git(&self) -> bool {
        self.trusted == Some(true) && self.backend.outbox.is_some()
    }
}

/// Asks which files have changed, and on which branch. The number says how many moves this answer knows of: Git does one thing after
/// the other, so those that were asked before it.
async fn ask_status(workspace: &WeakEntity<Workspace>, cx: &mut AsyncApp) -> Option<(usize, Result<Status, Failure>)> {
    let request = Request::Git(GitRequest::Status);
    let asked = workspace.update(cx, |workspace, cx| (workspace.git.moves, workspace.request(request, cx)));
    let (moves, answer) = asked.ok()?;
    let status = match answer.await {
        Ok(Response::Status { branch, files, stamp }) => Ok(Status { branch, files, stamp }),
        Ok(_) => return None,
        Err(failure) => Err(failure),
    };
    Some((moves, status))
}

fn show_status(
    workspace: &WeakEntity<Workspace>,
    (moves, status): (usize, Result<Status, Failure>),
    cx: &mut AsyncApp,
) {
    let _ = workspace.update(cx, |workspace, cx| {
        if status.is_err() && workspace.git.is_outdated {
            return; // It is asked again anyway, such as after the end of the backend.
        }
        workspace.git.moves_shown = moves;
        if workspace.git.status.as_ref() != Some(&status) {
            workspace.changes.arrange(&status);
            workspace.git.status = Some(status);
        }
        cx.notify();
    });
}
