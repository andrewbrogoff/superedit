//! Undoing changes back to what Git has: a single one from the text, or all of a file from the list of changed files.
//!
//! A single one is an edit like any other. The marks beside the text compare it with the last commit, and so does the view that opens
//! from there, see [`Kind::LastCommit`]. Its button edits the text, Undo takes that back, and only a save writes the file. So nobody is
//! asked. What is staged stays staged.
//!
//! For a whole file, the backend writes the file as it is staged, or else as in the last commit. That is a text which the window may
//! never have had. So it goes into the local history first, and the question says where it can be found, or that nothing keeps it.
//! The answer counts only for what was on the disk, staged and in the tab when the question was made, and if that is still kept.

use crate::document::{explain, name_of};
use crate::editor::Editor;
use crate::git::UNTRUSTED;
use crate::history::{Earlier, Kind};
use crate::keys::{HistoryPanel, UndoChanges, shortcut};
use crate::staging::{Difference, Source};
use crate::workspace::Workspace;
use gpui::{AsyncApp, Context, Entity, Task, WeakEntity, Window};
use protocol::{Failure, FileState, GitRequest, HistoryRequest, Request, Response, Stamp};

/// A single change.
impl Workspace {
    /// Shows how the text in front differs from the last commit, at the change at a line or the nearest one.
    pub(crate) fn compare_with_commit(&mut self, at: &UndoChanges, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().map(|editor| editor.read(cx)) else { return };
        let path = match (editor.document.path(), editor.document.read_only()) {
            _ if self.trusted != Some(true) => Err(UNTRUSTED.into()),
            (None, _) => Err("This text is not in a file yet, so there is no commit with it.".into()),
            (_, Some(reason)) => Err(format!("This text cannot be compared with the last commit: {reason}.")),
            (Some(path), None) => Ok(path.to_owned()),
        };
        let line = at.line.unwrap_or_else(|| editor.line_of(editor.lead().head));
        let path = match path {
            Ok(path) => path,
            Err(reason) => return self.tell(reason, cx),
        };
        if !self.difference.as_ref().is_some_and(|open| open.path == path && open.last_commit().is_some()) {
            let earlier = Earlier::new(String::new(), Kind::LastCommit, Task::ready(()));
            self.replace_difference(path, Source::History(earlier), self.git.wait_for_changes(), window, cx);
        }
        if let Some(Difference { source: Source::History(earlier), .. }) = &mut self.difference {
            (earlier.line, earlier.shown) = (Some(line), None);
        }
        self.activate(self.editors.len(), window, cx);
    }
}

impl Difference {
    fn last_commit(&self) -> Option<&Earlier> {
        let Source::History(earlier) = &self.source else { return None };
        (earlier.kind == Kind::LastCommit).then_some(earlier)
    }
}

/// Asks what the last commit has of the file in the view, if that is in front and compares with it. There can be a new commit at any
/// moment.
pub(crate) async fn ask(workspace: &WeakEntity<Workspace>, cx: &mut AsyncApp) -> Option<()> {
    let asked = workspace.update(cx, |workspace, cx| {
        let open = workspace.difference_in_front().filter(|open| open.last_commit().is_some())?;
        let (view, path) = (open.view.clone(), open.path.clone());
        Some((view, workspace.request(Request::Git(GitRequest::LastCommit { path }), cx)))
    });
    let (view, answer) = asked.ok()??;
    let text = match answer.await {
        Ok(Response::File { text, .. }) => Ok(text.into()),
        Ok(_) => return None,
        Err(failure) => Err(explain(failure)),
    };
    workspace
        .update(cx, |workspace, cx| {
            let is_failure_of_old = text.is_err() && workspace.git.is_outdated; // It is asked again anyway.
            let open = workspace.difference.as_mut().filter(|open| open.view == view && !is_failure_of_old);
            if let Some(Difference { source: Source::History(earlier), .. }) = open
                && earlier.text.as_ref() != Some(&text)
            {
                (earlier.text, earlier.shown) = (Some(text), None);
                workspace.compare_with_earlier(cx);
            }
        })
        .ok()
}

/// All changes of a file.
impl Workspace {
    /// Asks whether to undo all changes of a file that are not staged. Before that, the local history records the file, because the
    /// question says whether the text can be found again.
    pub(crate) fn ask_to_undo(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.messages.retain(|message| !message.starts_with(&refusal(&path)) && !message.starts_with(&doubt(&path)));
        if let Some(work) = &self.git.work {
            return self.tell(format!("{}Git is still busy with the {}.", refusal(&path), work.job.name()), cx);
        }
        let acts = self.acts;
        let seen = self.request(Request::UndoFile { path: path.clone(), seen: None }, cx);
        cx.spawn_in(window, async move |workspace, cx| {
            let seen = match seen.await {
                Ok(Response::ToUndo(seen)) => seen,
                Ok(_) => return,
                Err(failure) => {
                    let _ = workspace.update(cx, |workspace, cx| workspace.was_not_undone(&path, failure, cx));
                    return;
                }
            };
            let kept = match seen.file {
                Some(stamp) => keep(&workspace, &path, stamp, cx).await,
                None => Ok(()),
            };
            if kept == Err(Failure::Stale) {
                let _ = workspace.update(cx, |workspace, cx| workspace.was_not_undone(&path, Failure::Stale, cx));
                return;
            }
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                // Whoever has gone on since would answer a question that they do not expect. Another window can end the trust.
                if workspace.acts == acts && workspace.trusted == Some(true) {
                    workspace.ask_about_undo(path, seen, kept, window, cx);
                }
            });
        })
        .detach();
    }

    fn ask_about_undo(
        &mut self,
        path: String,
        seen: FileState,
        kept: Result<(), Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = name_of(Some(&path));
        let to = if seen.is_staged { "is staged" } else { "was in the last commit" };
        let kept_stamp = seen.file.filter(|_| kept.is_ok());
        let (question, button, mut detail) = match (seen.file, kept) {
            (None, _) => (format!("Bring {name} back?"), "Bring back", format!("It comes back as it {to}.")),
            (_, Ok(())) => {
                let panel = shortcut(&HistoryPanel, cx);
                let detail = format!(
                    "The file goes back to what {to}. What is in it now stays in the panel History ({panel}) for up to 30 days."
                );
                (format!("Undo all changes in {name}?"), "Undo changes", detail)
            }
            (_, Err(failure)) => {
                let reason = explain(failure);
                let reason = reason.trim_end_matches('.');
                let detail =
                    format!("The file goes back to what {to}. What is in it now cannot be found again: {reason}.");
                (format!("Undo all changes in {name}?"), "Undo changes", detail)
            }
        };
        if !seen.is_text {
            detail += " superedit cannot open what comes back, and the panel History shows a file only while there is a text in it.";
        }
        let unsaved = self.unsaved_text(&path, cx);
        if unsaved.is_some() {
            detail +=
                " The text in its tab is not saved and goes too. Undo in the tab brings that back, until you close it.";
        }
        self.ask_user(&question, &detail, &["Cancel", button], window, cx, move |workspace, answer, _, cx| {
            if answer == 1 && workspace.unsaved_text(&path, cx) == unsaved {
                workspace.undo_file(path, seen, kept_stamp, unsaved, cx);
            } else if answer == 1 {
                workspace.was_not_undone(&path, Failure::Stale, cx);
            }
        });
    }

    /// The document of a file if it has text that is not saved, and the version of that.
    fn unsaved_text(&self, path: &str, cx: &Context<Self>) -> Option<(Entity<Editor>, u64)> {
        let editor = &self.editors[self.position(path, cx)?];
        let document = &editor.read(cx).document;
        document.is_unsaved().then(|| (editor.clone(), document.version()))
    }

    /// `kept` is the stamp of the text that the question has promised to keep. Another window can have cleared the history since.
    fn undo_file(
        &mut self,
        path: String,
        seen: FileState,
        kept: Option<Stamp>,
        unsaved: Option<(Entity<Editor>, u64)>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |workspace, cx| {
            if let Some(stamp) = kept
                && let Err(failure) = keep(&workspace, &path, stamp, cx).await
            {
                let _ = workspace.update(cx, |workspace, cx| workspace.was_not_undone(&path, failure, cx));
                return;
            }
            let request = Request::UndoFile { path: path.clone(), seen: Some(seen) };
            let Ok(answer) = workspace.update(cx, |workspace, cx| workspace.request_work(request, cx)) else { return };
            let answer = answer.await;
            let _ = workspace.update(cx, |workspace, cx| {
                match answer {
                    // A saved text follows its file by itself. Of the other one, only what the user has agreed to goes.
                    Ok(_) => {
                        if let Some((editor, _)) =
                            unsaved.filter(|then| workspace.unsaved_text(&path, cx).as_ref() == Some(then))
                        {
                            workspace.use_theirs(&editor, cx);
                        }
                    }
                    // It went wrong on the way, or the backend has ended without an answer.
                    Err(Failure::Failed(reason)) => workspace.tell(doubt(&path) + &reason, cx),
                    Err(failure) => workspace.was_not_undone(&path, failure, cx),
                }
                workspace.git_changed(cx);
            });
        })
        .detach();
    }

    fn was_not_undone(&mut self, path: &str, failure: Failure, cx: &mut Context<Self>) {
        let reason = match failure {
            Failure::Stale => "it has changed in the meantime. Look at it again first".into(),
            failure => explain(failure),
        };
        self.tell(format!("{}{reason}", refusal(path)), cx);
    }
}

fn refusal(path: &str) -> String {
    format!("Nothing of {} was undone: ", name_of(Some(path)))
}

fn doubt(path: &str) -> String {
    format!("{} may not have been undone completely: ", name_of(Some(path)))
}

/// Has the local history record the file now, and says why if it does not have the text with this stamp then.
async fn keep(workspace: &WeakEntity<Workspace>, path: &str, stamp: Stamp, cx: &mut AsyncApp) -> Result<(), Failure> {
    let recording = format!("Recording {}…", name_of(Some(path)));
    let answer = workspace.update(cx, |workspace, cx| {
        workspace.history.changing = Some(recording.clone()); // It can take a minute in a large folder.
        cx.notify();
        workspace.request(Request::History(HistoryRequest::Keep { path: path.into(), stamp }), cx)
    });
    let answer = answer.map_err(|_| Failure::Failed("the window was closed".into()))?.await;
    let _ = workspace.update(cx, |workspace, cx| {
        workspace.history.changing.take_if(|now| *now == recording);
        cx.notify();
    });
    answer.map(|_| ())
}
