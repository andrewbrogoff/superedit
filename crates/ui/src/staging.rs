//! What changed in one file, as Git says it, in a view of differences. From there, single changes are staged or unstaged.
//!
//! The view knows nothing about Git, so this file fills it and does what its buttons say. A [`Stamp`] names the exact diff that was
//! shown. Git gets it back with each change to stage, and refuses if the file has changed since. So nothing is staged that the user
//! has not seen.
//!
//! There is one such view, with a tab behind all documents. Opening another file shows that one in it.

use crate::compared::{NO_NEWLINE, rows};
use crate::differences::{Content, Differences, Wish};
use crate::document::{explain, name_of};
use crate::git::ask_status;
use crate::workspace::{Goal, Workspace};
use gpui::{AsyncApp, Context, Entity, WeakEntity, Window, prelude::*};
use protocol::{ChangeKind, Failure, GitRequest, Hunk, HunkLine, LineKind, Request, Response, Side, Stamp};
use text::Point;

/// More lines than this are not shown. Nobody reads them, and they would need a lot of memory.
const MOST_LINES: usize = 100_000;

pub(crate) struct Difference {
    pub view: Entity<Differences>,
    pub path: String,
    pub side: Side,
    /// What the view shows: the diff, the text of the file, and what happened to the file if there is no diff.
    shown: Option<(Stamp, Option<Stamp>, Option<ChangeKind>)>,
    /// Whether a change is on its way to the other side. It takes until the view shows the result. A second press would mean something
    /// that is about to go.
    is_moving: bool,
}

impl Difference {
    /// The name on the tab.
    pub fn title(&self) -> String {
        let side = if self.side == Side::Staged { "staged" } else { "changes" };
        format!("{} ({side})", name_of(Some(&self.path)))
    }
}

impl Workspace {
    /// Whether the view of differences is in front. Its tab is the one behind all documents.
    pub(crate) fn difference_in_front(&self) -> Option<&Difference> {
        self.difference.as_ref().filter(|_| self.active == self.editors.len())
    }

    /// Shows what changed in a file on one side, and gives the view the keyboard.
    pub(crate) fn open_difference(&mut self, path: String, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if self.difference.as_ref().is_none_or(|difference| difference.path != path || difference.side != side) {
            let title = self.path_inside(&path);
            let content =
                Content {
                    title, rows: vec![], instead: "Asking Git…".into(), change_button: None, whole_button: None
                };
            let view = cx.new(|cx| Differences::new(content, cx));
            cx.subscribe_in(&view, window, Self::wished).detach();
            self.difference = Some(Difference { view, path, side, shown: None, is_moving: false });
        }
        self.activate(self.editors.len(), window, cx);
    }

    pub(crate) fn close_difference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_in_front = self.difference_in_front().is_some();
        let Some(Difference { view, .. }) = self.difference.take() else { return };
        let had_keyboard =
            [&view.read(cx).focus, &view.read(cx).close_focus].iter().any(|focus| focus.is_focused(window));
        if was_in_front {
            self.active = self.active.saturating_sub(1);
            self.git_changed(cx);
        }
        if had_keyboard {
            self.focus_document(window, cx);
        }
        cx.notify();
    }

    fn wished(&mut self, _: &Entity<Differences>, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Difference { path, side, .. }) = &self.difference else { return };
        let (path, side) = (path.clone(), *side);
        match *wish {
            Wish::Change(hunk) => self.move_hunk(hunk, cx),
            Wish::Whole => self.move_files(side, Some(path), cx),
            Wish::Open(line) => self.open_file(path, Some(Goal::Point(Point { line, utf16: 0 })), window, cx),
        }
    }

    /// Moves one change to the other side, if it is still what the view shows.
    fn move_hunk(&mut self, hunk: usize, cx: &mut Context<Self>) {
        let Some(Difference { path, side, shown: Some((diff, ..)), is_moving, .. }) = &mut self.difference else {
            return;
        };
        if std::mem::replace(is_moving, true) {
            return;
        }
        let (path, side) = (path.clone(), *side);
        let request = GitRequest::ApplyHunks { path: path.clone(), side, diff: *diff, hunks: vec![hunk] };
        let answer = self.request(Request::Git(request), cx);
        cx.spawn(async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if let Err(failure) = answer {
                    let reason = match failure {
                        Failure::Stale => "it has changed in the meantime. You see now what it is like".into(),
                        failure => explain(failure),
                    };
                    workspace.tell(format!("Nothing of {} was {}: {reason}", name_of(Some(&path)), moved(side)), cx);
                }
                workspace.git_changed(cx);
            });
        })
        .detach();
    }
}

/// What happens to the changes of a side when they are moved to the other one.
pub(crate) fn moved(side: Side) -> &'static str {
    if side == Side::Staged { "unstaged" } else { "staged" }
}

/// Asks again for what the view shows, if that is in front.
pub(crate) async fn ask(workspace: &WeakEntity<Workspace>, cx: &mut AsyncApp) -> Option<()> {
    let asked = workspace.update(cx, |workspace, cx| {
        let Difference { path, side, view, .. } = workspace.difference_in_front()?;
        let (path, side, view) = (path.clone(), *side, view.clone());
        let request = Request::Git(GitRequest::Diff { path: path.clone(), side });
        Some((path, side, view, workspace.request(request, cx)))
    });
    let (path, side, view, answer) = asked.ok()??;
    let (stamp, hunks) = match answer.await {
        Ok(Response::Diff { stamp, hunks }) => (stamp, Ok(hunks)),
        Err(failure) => (Stamp::of(b""), Err(failure)),
        Ok(_) => return None,
    };
    // Then only the kind of the change can say why there is nothing to see.
    if hunks.as_ref().is_ok_and(Vec::is_empty) {
        ask_status(workspace, cx).await?;
    }
    let read = Request::ReadFile { path: path.clone() };
    let file = workspace.update(cx, |workspace, cx| workspace.request(read, cx)).ok()?.await;
    let file = match file {
        Ok(Response::File { text, stamp }) => Ok((text, stamp)),
        Err(failure) => Err(failure),
        Ok(_) => return None,
    };
    let found = workspace.update(cx, |workspace, _| {
        let is_same = workspace.difference.as_ref().is_some_and(|difference| difference.view == view);
        if !is_same || hunks.is_err() && workspace.git.is_outdated {
            return None; // Another file was opened, or this is asked again anyway.
        }
        let difference = workspace.difference.as_mut()?;
        let has_hunks = hunks.as_ref().is_ok_and(|hunks| !hunks.is_empty());
        let kind = if has_hunks { None } else { workspace.git.kind_of(&path, side) };
        let shown = (stamp, file.as_ref().ok().map(|(_, stamp)| *stamp), kind);
        if hunks.is_ok() && difference.shown == Some(shown) {
            difference.is_moving = false; // Whatever was tried has changed nothing.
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
            if let Some(difference) = workspace.difference.as_mut().filter(|difference| difference.view == view) {
                // At the same moment, so that no press on a change ever comes with the stamp of another diff.
                (difference.shown, difference.is_moving) = (Some(shown), false);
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
    let words = |instead: String, whole_button| Content {
        title: title.clone(),
        rows: vec![],
        instead,
        change_button: None,
        whole_button,
    };
    let mut hunks = match hunks {
        Ok(hunks) => hunks,
        Err(failure) => return words(explain(failure), None),
    };
    let mut change_button = Some(change);
    if hunks.is_empty() {
        let instead = match (kind, &file) {
            (Some(ChangeKind::Untracked), Ok(text)) if !text.is_empty() => {
                // Git does not follow it yet, and stages it only as a whole.
                change_button = None;
                hunks.push(all_new(text));
                String::new()
            }
            (Some(ChangeKind::Untracked), Ok(_)) => "This new file is empty.".into(),
            (Some(ChangeKind::Untracked), Err(failure)) => format!("This file is new, but cannot be shown: {}", explain(failure.clone())),
            (Some(ChangeKind::Added), _) => "This new file is empty, or it is not a text.".into(),
            (Some(ChangeKind::Deleted), _) => "This file is gone. It was empty, or not a text.".into(),
            (Some(ChangeKind::Modified), _) => "This file is not a text, or only what kind of file it is has changed. So there are no lines to compare.".into(),
            (Some(ChangeKind::Conflicted), _) => "A merge left this file in conflict. Open it, choose what to keep, and then stage it.".into(),
            (None, _) if side == Side::Staged => return words("Nothing of this file is staged.".into(), None),
            (None, _) => return words("Everything in this file is staged or committed.".into(), None),
        };
        if hunks.is_empty() {
            return words(instead, Some(whole));
        }
    }
    let count: usize = hunks.iter().map(|hunk| hunk.lines.len()).sum();
    if count > MOST_LINES {
        return words(
            format!("This is too much to show: {count} lines. You can still use the button for the whole file."),
            Some(whole),
        );
    }
    // For what is staged, the file can hold newer changes. Then `rows` does without it.
    let rows = rows(&hunks, &title, file.as_deref().ok());
    Content { title, rows, instead: String::new(), change_button, whole_button: Some(whole) }
}

/// A file that Git does not know yet, as a change that adds every line.
fn all_new(text: &str) -> Hunk {
    let line = |text: &str| HunkLine { kind: LineKind::Added, text: text.into() };
    let mut lines: Vec<_> = text.split_terminator('\n').map(line).collect();
    if !text.ends_with('\n') {
        lines.push(line(NO_NEWLINE));
    }
    Hunk { old_start: 0, new_start: 0, lines }
}
