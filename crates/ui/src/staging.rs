//! What changed in one file, as Git says it, in a view of differences. From there, single changes and lines are staged or unstaged.
//!
//! The view knows nothing about Git, so this file fills it and does what its buttons say. A [`Stamp`] names the exact diff that was
//! shown. Git gets it back with the lines to stage, and with the whole file, and refuses if the file has changed since. So the view
//! stages what it has shown, or nothing. That also holds for a picture, although the view can only say that it has changed. The one
//! exception is a new file that is too large to open: it is staged as it is by then. Staging from the list is another matter, see
//! `changes`.
//!
//! There is one view of differences, with a tab behind all documents. Opening another file shows that one in it. What it shows can also
//! come from elsewhere, see [`Source`].

use crate::compared::{rows, too_much};
use crate::differences::{Content, Differences, Wish};
use crate::document::{explain, name_of};
use crate::git::{Job, Status};
use crate::history::Earlier;
use crate::two_texts::OnDisk;
use crate::workspace::{Goal, Workspace};
use gpui::{AsyncApp, Context, Entity, WeakEntity, Window, prelude::*};
use protocol::{ChangeKind, Failure, GitRequest, Hunk, HunkLine, LineKind, Request, Response, Side, Stamp};
use std::collections::BTreeSet;
use text::Point;

pub(crate) struct Difference {
    pub view: Entity<Differences>,
    pub path: String,
    pub source: Source,
}

/// Where the two versions in the view come from, and what is known about them.
pub(crate) enum Source {
    Git(FromGit),
    /// The file on disk, and the text of its document.
    Disk(OnDisk),
    /// A version from the local history, and the text of the file's document.
    History(Earlier),
}

pub(crate) struct FromGit {
    side: Side,
    /// What the view shows: the diff, unless Git failed, the text of the file, and what happened to the file if there is no diff.
    shown: Option<(Option<Stamp>, Option<Stamp>, Option<ChangeKind>)>,
    /// The stamp of the status that Git gave just before that.
    as_of: Option<Stamp>,
    /// If the view shows what is staged: the changes from there to the file as it is now.
    newer: Vec<Hunk>,
    /// Whether a change is on its way to the other side. It takes until the view shows the result. A second press would mean something
    /// that is about to go.
    is_moving: bool,
}

impl Difference {
    /// The name on the tab.
    pub fn title(&self) -> String {
        let source = match &self.source {
            Source::Git(FromGit { side: Side::Staged, .. }) => "staged",
            Source::Git(_) => "changes",
            Source::Disk(_) => "on disk",
            Source::History(earlier) => earlier.kind(),
        };
        format!("{} ({source})", name_of(Some(&self.path)))
    }

    fn git(&self) -> Option<&FromGit> {
        if let Source::Git(git) = &self.source { Some(git) } else { None }
    }

    fn git_mut(&mut self) -> Option<&mut FromGit> {
        if let Source::Git(git) = &mut self.source { Some(git) } else { None }
    }
}

impl Workspace {
    /// Whether the view of differences is in front. Its tab is the one behind all documents.
    pub(crate) fn difference_in_front(&self) -> Option<&Difference> {
        self.difference.as_ref().filter(|_| self.active == self.editors.len())
    }

    /// Whether the view in front shows something older than the status with this stamp. It is asked about only while it is in front, and
    /// that can fail.
    pub(crate) fn shows_older_than(&self, status: Stamp) -> bool {
        let git = self.difference_in_front().and_then(Difference::git);
        git.is_some_and(|git| git.shown.is_some() && git.as_of != Some(status))
    }

    /// Shows what changed in a file on one side, and gives the view the keyboard.
    pub(crate) fn open_difference(&mut self, path: String, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let is_it = |open: &Difference| open.path == path && open.git().is_some_and(|git| git.side == side);
        if !self.difference.as_ref().is_some_and(is_it) {
            let instead = match self.git.work.as_ref().map(|work| &work.job) {
                Some(Job::Switch(_)) => "Git is still switching. The changes are shown after that.",
                Some(_) => "Git is still making the commit. The changes are shown after that.",
                None => "Asking Git…",
            };
            let git = FromGit { side, shown: None, as_of: None, newer: vec![], is_moving: false };
            self.replace_difference(path, Source::Git(git), instead, window, cx);
        }
        self.activate(self.editors.len(), window, cx);
    }

    /// Makes the view for another file or source. Until its content is there, it says `instead`.
    pub(crate) fn replace_difference(
        &mut self,
        path: String,
        source: Source,
        instead: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = Content::words(self.path_inside(&path), instead.into(), vec![]);
        let view = cx.new(|cx| Differences::new(content, cx));
        cx.subscribe_in(&view, window, Self::wished).detach();
        self.difference = Some(Difference { view, path, source });
    }

    /// Closes the view. If it was in front, the document that it compared comes next, or else the last one.
    pub(crate) fn close_difference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_in_front = self.difference_in_front().is_some();
        let compared = self.compared_in_front(cx);
        let Some(Difference { view, .. }) = self.difference.take() else { return };
        let had_keyboard =
            [&view.read(cx).focus, &view.read(cx).close_focus].iter().any(|focus| focus.is_focused(window));
        if was_in_front {
            let compared = self.editors.iter().position(|editor| Some(editor) == compared.as_ref());
            self.active = compared.unwrap_or(self.active.saturating_sub(1));
            self.git_changed(cx);
        }
        if had_keyboard {
            self.focus_document(window, cx);
        }
        cx.notify();
    }

    fn wished(&mut self, _: &Entity<Differences>, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Difference { path, source, .. }) = &self.difference else { return };
        let path = path.clone();
        let FromGit { side, shown, newer, .. } = match source {
            Source::Git(git) => git,
            Source::Disk(_) => return self.wished_of_disk(path, wish, window, cx),
            Source::History(_) => return self.wished_of_earlier(path, wish, window, cx),
        };
        let side = *side;
        let shows_conflict = shown.is_some_and(|(.., kind)| kind == Some(ChangeKind::Conflicted));
        match *wish {
            Wish::Lines(ref old, ref new) => self.move_seen(Some((old.clone(), new.clone())), cx),
            // The view shows no lines of it, and there may be a question to ask.
            Wish::Whole(_) if shows_conflict => self.move_files(side, Some(path), window, cx),
            Wish::Whole(_) => self.move_seen(None, cx),
            Wish::Open(line) => {
                let line = follow(line, newer);
                self.open_file(path, Some(Goal::Point(Point { line, utf16: 0 })), window, cx);
            }
            // What was staged is unstaged on the other side. And this view goes by lines.
            Wish::Undo | Wish::Redo | Wish::Change(_) => {}
        }
    }

    /// Moves some old and new lines to the other side, or the whole file, if the view still shows what there is.
    fn move_seen(&mut self, lines: Option<(BTreeSet<u32>, BTreeSet<u32>)>, cx: &mut Context<Self>) {
        let Some(Difference { path, source: Source::Git(git), .. }) = &mut self.difference else { return };
        let FromGit { side, shown: Some((Some(diff), ..)), is_moving, .. } = git else { return };
        if std::mem::replace(is_moving, true) {
            return;
        }
        let (path, side, diff) = (path.clone(), *side, *diff);
        let request = match lines {
            Some((old, new)) => GitRequest::ApplyLines { path: path.clone(), side, diff, old, new },
            None => GitRequest::ApplyFile { path: path.clone(), side, diff },
        };
        self.git.move_begins();
        let answer = self.request(Request::Git(request), cx);
        cx.spawn(async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if let Err(failure) = answer {
                    let reason = match failure {
                        Failure::Stale => "it has changed in the meantime. Look at it again first".into(),
                        failure => explain(failure),
                    };
                    workspace.tell(format!("Nothing of {} was {}: {reason}", name_of(Some(&path)), moved(side)), cx);
                }
                workspace.git_changed(cx);
            });
        })
        .detach();
        cx.notify();
    }
}

/// Where a line is after some changes. If it is gone, that is the line which took its place.
fn follow(line: u32, changes: &[Hunk]) -> u32 {
    let (mut old, mut new) = (0, 0);
    for change in changes.iter().take_while(|change| change.old_start <= line) {
        (old, new) = (change.old_start, change.new_start);
        for HunkLine { kind, .. } in &change.lines {
            if old == line && *kind != LineKind::Added {
                return new;
            }
            old += u32::from(*kind != LineKind::Added);
            new += u32::from(*kind != LineKind::Removed);
        }
    }
    line - old + new
}

/// What happens to the changes of a side when they are moved to the other one.
pub(crate) fn moved(side: Side) -> &'static str {
    if side == Side::Staged { "unstaged" } else { "staged" }
}

/// Asks again for what the view shows, if that is in front. `status` was asked just before, and is not on the screen yet.
pub(crate) async fn ask(
    workspace: &WeakEntity<Workspace>,
    status: &Result<Status, Failure>,
    cx: &mut AsyncApp,
) -> Option<()> {
    let asked = workspace.update(cx, |workspace, cx| {
        let difference = workspace.difference_in_front()?;
        let (path, side, view) = (difference.path.clone(), difference.git()?.side, difference.view.clone());
        let request = Request::Git(GitRequest::Diff { path: path.clone(), side });
        Some((path, side, view, workspace.request(request, cx)))
    });
    let (path, side, view, answer) = asked.ok()??;
    let (stamp, mut hunks) = match answer.await {
        Ok(Response::Diff { stamp, hunks }) => (Some(stamp), Ok(hunks)),
        Err(failure) => (None, Err(failure)),
        Ok(_) => return None,
    };
    let as_of = status.as_ref().ok().map(|status| status.stamp);
    let mut kind = None;
    if hunks.as_ref().is_ok_and(Vec::is_empty) {
        // Then only the kind of the change can say why there is nothing to see.
        match status {
            Ok(status) => kind = status.kind_of(&path, side),
            Err(failure) => hunks = Err(failure.clone()),
        }
    }
    let mut newer = Vec::new();
    if side == Side::Staged {
        let request = Request::Git(GitRequest::Diff { path: path.clone(), side: Side::Unstaged });
        let answer = workspace.update(cx, |workspace, cx| workspace.request(request, cx)).ok()?.await;
        // Without an answer, the line numbers are those of what is staged.
        if let Ok(Response::Diff { hunks, .. }) = answer {
            newer = hunks;
        }
    }
    let read = Request::ReadFile { path: path.clone() };
    let file = workspace.update(cx, |workspace, cx| workspace.request(read, cx)).ok()?.await;
    let file = match file {
        Ok(Response::File { text, stamp, .. }) => Ok((text, stamp)),
        Ok(Response::Start { .. }) => Err(Failure::TooLarge),
        Err(failure) => Err(failure),
        Ok(_) => return None,
    };
    let found = workspace.update(cx, |workspace, _| {
        let is_same = workspace.difference.as_ref().is_some_and(|difference| difference.view == view);
        if !is_same || hunks.is_err() && workspace.git.is_outdated {
            return None; // Another file was opened, or this is asked again anyway.
        }
        let difference = workspace.difference.as_mut()?.git_mut()?;
        difference.newer = newer;
        let shown = (stamp, file.as_ref().ok().map(|(_, stamp)| *stamp), kind);
        if hunks.is_ok() && difference.shown == Some(shown) {
            (difference.as_of, difference.is_moving) = (as_of, false); // Whatever was tried has changed nothing.
            return None;
        }
        Some((shown, workspace.path_inside(&path)))
    });
    let (shown, title) = found.ok()??;
    let (_, _, kind) = shown;
    let file = file.map(|(text, _)| text);
    let content = cx.background_spawn(async move { content(title, side, hunks, file, kind) }).await;
    workspace
        .update(cx, |workspace, cx| {
            let difference = workspace.difference.as_mut().filter(|difference| difference.view == view);
            if let Some(difference) = difference.and_then(Difference::git_mut) {
                // At the same moment, so that no press on a change ever comes with the stamp of another diff.
                (difference.shown, difference.as_of, difference.is_moving) = (Some(shown), as_of, false);
                view.update(cx, |view, cx| view.show(content, cx));
            }
        })
        .ok()
}

/// Says in rows or in words what Git and the file say.
fn content(
    title: String,
    side: Side,
    hunks: Result<Vec<Hunk>, Failure>,
    file: Result<String, Failure>,
    kind: Option<ChangeKind>,
) -> Content {
    let (change, whole) = if side == Side::Staged { ("Unstage", "Unstage file") } else { ("Stage", "Stage file") };
    let words = |instead: String, whole_buttons| Content::words(title.clone(), instead, whole_buttons);
    let hunks = match hunks {
        Ok(hunks) => hunks,
        Err(failure) => return words(explain(failure), vec![]),
    };
    if hunks.is_empty() {
        let instead = match (kind, &file) {
            (Some(ChangeKind::Untracked), Err(failure)) => format!("This file is new, but cannot be shown: {}", explain(failure.clone())),
            (Some(ChangeKind::Untracked | ChangeKind::Added), _) => "This new file is empty, or it is not a text.".into(),
            (Some(ChangeKind::Deleted), _) => "This file is gone. It was empty, or not a text.".into(),
            (Some(ChangeKind::Modified), _) => "This file is not a text, or only what kind of file it is has changed. So there are no lines to compare.".into(),
            (Some(ChangeKind::Conflicted), _) => "A merge left this file in conflict. Open it, choose what to keep, and then stage it.".into(),
            (None, _) if side == Side::Staged => return words("Nothing of this file is staged.".into(), vec![]),
            (None, _) => return words("Everything in this file is staged or committed.".into(), vec![]),
        };
        return words(instead, vec![whole]);
    }
    // For what is staged, the file can hold newer changes. Then `rows` does without it.
    let rows = rows(&hunks, &title, file.as_deref().ok());
    let sides = ["old", "new"];
    let (change_button, whole_buttons) = (Some(change), vec![whole]);
    Content { title, rows, instead: too_much(), change_button, by_lines: true, whole_buttons, sides, has_file: true }
}
