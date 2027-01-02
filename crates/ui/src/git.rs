//! What Git knows about the open folder, and when to ask for it again.
//!
//! Agents, terminals and the user change the repository at any moment. So nothing here is worked out from what the user did. Whatever
//! happens only calls [`Workspace::git_changed`], and then everything on the screen is asked again. One round of questions is under way
//! at most: if much happens at once, as in a rebase, the next round comes after it and stands for all of it. Until its answers are
//! there, the old ones stay on the screen, so nothing flickers.
//!
//! In a folder that the user does not trust, nothing is asked, because the settings of a repository can start programs.

use crate::changed_lines;
use crate::go_to::Purpose;
use crate::staging;
use crate::staging::Source;
use crate::undo;
use crate::workspace::Workspace;
use gpui::{App, AsyncApp, Context, Task, WeakEntity, Window};
use protocol::{ChangeKind, Failure, FileStatus, Followed, GitRequest, Request, Response, Side, Stamp};
use std::time::{Duration, Instant};

/// How long to wait before the next round, if something has changed since the last one began.
const PAUSE: Duration = Duration::from_millis(100);

/// Most of Git's work is over before this. Until then there is no button to stop it: it would only flicker, and a second click on "Commit"
/// could hit it.
pub(crate) const STOPPABLE: Duration = Duration::from_secs(1);

/// After this time, the user may ask themselves what Git is waiting for.
const LONG: Duration = Duration::from_secs(5);

pub(crate) const UNTRUSTED: &str = "Git is off until you trust this folder.";

#[derive(Default)]
pub(crate) struct Git {
    /// What Git said last about the folder, or why it could not. `None` until the first answer.
    pub status: Option<Result<Status, Failure>>,
    /// Whether something may have changed since the last round began.
    pub is_outdated: bool,
    /// The round that is under way, or the pause after it.
    round: Option<Task<()>>,
    /// How often the user has staged or unstaged something, and how many of these the status shows.
    moves: usize,
    moves_shown: usize,
    /// The commit or the switch that is under way. There is one at most, because the user can only stop the last one.
    pub work: Option<Work>,
    /// The same for a fetch, a pull or a push. It waits for a server, and nothing else waits for it.
    pub remote: Option<Work>,
}

/// What Git does for the user that can take long, because it runs their hooks or uses the network.
pub(crate) enum Job {
    Commit,
    /// To the branch with this name.
    Switch(String),
    Fetch,
    Pull,
    Push,
}

impl Job {
    /// For the button that stops it. The debugger has a button "Stop" too, and whoever only hears them must know which is which.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Switch(_) => "switch",
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Push => "push",
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Fetch | Self::Pull | Self::Push)
    }
}

pub(crate) struct Work {
    pub job: Job,
    started: Instant,
    /// Whether the user has stopped it. Its hook gets a moment to end.
    pub is_stopping: bool,
    /// Draws how long it takes.
    _clock: Task<()>,
}

impl Work {
    fn time(&self, cx: &App) -> Duration {
        cx.background_executor().now().duration_since(self.started)
    }

    /// Whether to show the button that stops it.
    pub fn can_be_stopped(&self, cx: &App) -> bool {
        self.time(cx) >= STOPPABLE && !self.is_stopping
    }

    /// What the status bar says.
    pub fn news(&self, cx: &App) -> String {
        let seconds = self.time(cx).as_secs();
        match &self.job {
            job if self.is_stopping => format!("Stopping the {}…", job.name()),
            Job::Commit => format!("Committing… {seconds} s"),
            Job::Switch(branch) => format!("Switching to {branch}… {seconds} s"),
            Job::Fetch => format!("Fetching… {seconds} s"),
            Job::Pull => format!("Pulling… {seconds} s"),
            Job::Push => format!("Pushing… {seconds} s"),
        }
    }

    /// The same where there is more room.
    pub fn long_news(&self, cx: &App) -> String {
        let is_long = self.time(cx) >= LONG && !self.is_stopping;
        let server = if self.job.is_remote() { "The server may be slow, a" } else { "A" };
        let hint = format!(". {server} hook may still be running, or a password is asked for in another window.");
        self.news(cx) + if is_long { &hint } else { "" }
    }
}

#[derive(PartialEq)]
pub(crate) struct Status {
    /// Its name. If no branch is checked out, it is the start of the commit's.
    pub branch: String,
    /// The remote branch that it follows, and how far it is from that.
    pub follows: Option<Followed>,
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

    /// What a view says until Git has told it the changes.
    pub fn wait_for_changes(&self) -> &'static str {
        match &self.work {
            Some(Work { job: Job::Switch(_), .. }) => "Git is still switching. The changes are shown after that.",
            Some(_) => "Git is still making the commit. The changes are shown after that.",
            None => "Asking Git…",
        }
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
    /// Must be called when Git begins with it.
    pub(crate) fn work_begins(&mut self, job: Job, cx: &mut Context<Self>) {
        self.output = None;
        self.commit.made = None;
        self.stop_closing(); // Or the window would close when a text is saved, and stop the work.
        let clock = cx.spawn(async move |workspace, cx| {
            while workspace.update(cx, |_, cx| cx.notify()).is_ok() {
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        });
        let started = cx.background_executor().now();
        let place = if job.is_remote() { &mut self.git.remote } else { &mut self.git.work };
        *place = Some(Work { job, started, is_stopping: false, _clock: clock });
    }

    /// Stops the commit or the switch, or what Git does over the network.
    pub(crate) fn stop_git(&mut self, is_remote: bool, cx: &mut Context<Self>) {
        let (work, request) = match is_remote {
            true => (&mut self.git.remote, Request::StopRemote),
            false => (&mut self.git.work, Request::StopGit),
        };
        work.iter_mut().for_each(|work| work.is_stopping = true);
        // The answer to the work itself says how it went.
        drop(self.request(request, cx));
        cx.notify();
    }

    /// Nothing that Git or the local history has said stays on the screen. A commit or a push that is under way still says how it ends.
    pub(crate) fn forget_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Without the round, the answers that are still to come change nothing.
        self.git = Git { work: self.git.work.take(), remote: self.git.remote.take(), ..Git::default() };
        self.git.work.iter_mut().for_each(|work| work.is_stopping = true);
        self.changes.arrange(&Err(Failure::Untrusted));
        for editor in &self.editors {
            editor.update(cx, |editor, _| editor.changed_lines = None);
        }
        if !self.difference.as_ref().is_some_and(|open| matches!(open.source, Source::Disk(_))) {
            self.close_difference(window, cx);
        }
        // A branch or a tool that is chosen now could not be used.
        if self.picking.as_ref().is_some_and(|open| {
            matches!(open.purpose, Purpose::Branch | Purpose::NewBranch | Purpose::Tools(_) | Purpose::Tests)
        }) {
            self.close_picker(window, cx);
        }
    }

    /// Must be called whenever an answer of Git may be another one than before. That may be wrong or too often, and costs little.
    pub(crate) fn git_changed(&mut self, cx: &mut Context<Self>) {
        self.git.is_outdated = true;
        if self.git.round.is_some() || !self.may_ask_git() {
            return;
        }
        self.git.round = Some(cx.spawn(async move |workspace, cx| {
            // It ends when nothing is left to ask, or when the window was closed.
            while let Ok(true) = workspace.update(cx, |workspace, _| workspace.start_round()) {
                // The status is asked first and shown last. A commit is checked against the status that is shown, and so the view of
                // differences never shows something older. If something is staged in between, the commit is refused.
                let Some(status) = ask_status(&workspace, cx).await else { break };
                staging::ask(&workspace, &status.1, cx).await;
                show_status(&workspace, status, cx);
                changed_lines::ask(&workspace, cx).await;
                undo::ask(&workspace, cx).await;
                if let Ok(true) = workspace.update(cx, |workspace, _| workspace.git.is_outdated) {
                    cx.background_executor().timer(PAUSE).await;
                }
            }
        }));
    }

    fn start_round(&mut self) -> bool {
        let is_next = self.git.is_outdated && self.may_ask_git();
        self.git.is_outdated &= !is_next;
        self.git.round.take_if(|_| !is_next);
        is_next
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
        Ok(Response::Status { branch, follows, files, stamp }) => Ok(Status { branch, follows, files, stamp }),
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
