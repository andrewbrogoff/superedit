//! Renaming something everywhere it is used.
//!
//! The language server says what would have to change, and in which text. The answer can take half a minute, and the user can go on
//! meanwhile. But if any text of the project is another one by then, nothing at all is changed. So everything is checked first, and
//! then all texts change in one go, while nothing else can happen.
//!
//! Nothing is written to disk here. Files without a tab get one, with unsaved text that knows which file it was made for. So the
//! user can look at everything first, and saving is the normal save, which never overwrites the work of another program.

use crate::completion::{is_in_name, last_name};
use crate::document::{edit_of, explain, name_of};
use crate::editor::Editor;
use crate::keys::{Rename, Undo};
use crate::popup::{Content, Popup};
use crate::workspace::Workspace;
use gpui::{App, AsyncWindowContext, Context, Entity, EntityId, Focusable, WeakEntity, Window, prelude::*};
use protocol::{Base, Failure, FileEdits, LanguageAsk, Request, Response, Stamp, TextEdit};
use std::{cmp::Ordering, collections::HashMap, ops::Range};
use text::{Buffer, Edit, Group, Selection};

/// Every open document, with the version of its text. One that is closed meanwhile is kept here, so that it can still be compared.
pub(crate) type OpenTexts = Vec<(Entity<Editor>, u64)>;

/// The text and the stamp of each file without a tab, by its path.
type ReadFiles = HashMap<String, (String, Stamp)>;

/// What the last rename did to one document.
pub(crate) struct LastRename {
    id: EntityId,
    /// [`Buffer::state`] after it.
    state: u64,
    /// Whether an earlier rename was still to be saved. If so, it is again when this one is undone.
    was_renamed: bool,
}

/// The box for the new name.
impl Workspace {
    pub(crate) fn start_rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor() {
            editor.update(cx, Editor::say_if_read_only);
        }
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx) && self.can_ask(cx)) else { return };
        if self.renaming.is_some() || self.tree.moving.is_some() {
            return self.note(spot, "The last rename is still going on.".into(), cx);
        }
        let Some(editor) = self.editor() else { return };
        let name = editor.read(cx).name_at(spot.selection.head);
        if name.is_empty() {
            return self.note(spot, "There is no name here.".into(), cx);
        }
        let old = editor.read(cx).document.slice(name.clone()).expect("the name is in the document");
        let field = cx.new(|cx| Editor::field("New name", &old, cx));
        field.update(cx, |field, _| field.select(vec![Selection { anchor: 0, head: old.len() }]));
        window.focus(&field.focus_handle(cx), cx);
        self.popup = Some(Popup::new(spot, name.start, Content::NewName { old, field }));
        cx.notify();
    }

    /// The user has confirmed the name in the box.
    pub(crate) fn name_was_given(
        &mut self,
        old: String,
        field: &Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_document(window, cx);
        // A name that was copied from elsewhere can have a line ending behind it.
        let name = field.read(cx).document.text().split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name == old {
            return;
        }
        let before = self.open_texts(cx);
        let Some(caret) = self.editor().map(|editor| editor.read(cx).lead().head) else { return };
        let Some(at) = self.place_to_ask(caret, cx) else { return };
        let (ask, work) = (LanguageAsk::Rename { name: name.clone() }, format!("looking for the uses of {old}"));
        let answer = self.ask_patiently(at, ask, Some(work), None, cx);
        self.renaming = Some(format!("Renaming {old}"));
        cx.spawn_in(window, async move |workspace, cx| {
            let result = match answer.await {
                Some(Ok(Response::Rename { files, warning })) => {
                    let question = format!("Rename {old} to {name} anyway?");
                    let warning = warning.map(|warning| (question, warning));
                    change_files(&workspace, files, "rename", warning, before, cx).await
                }
                Some(Err(failure)) => Err(failure),
                Some(Ok(_)) | None => Ok(()),
            };
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.change_ended(result, &format!("{old} was not renamed, and nothing was changed"), cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// A rename or a fix is over. `failed` is what to say if it has failed.
    pub(crate) fn change_ended(&mut self, result: Result<(), Failure>, failed: &str, cx: &mut Context<Self>) {
        self.renaming = None;
        self.closed_while_renaming.clear();
        if let Err(failure) = result {
            let reason = Some(explain(failure)).filter(|reason| !self.tools.is_told(reason));
            let reason = reason.map_or(".".into(), |reason| format!(": {reason}"));
            self.tell(format!("{failed}{reason}"), cx);
        }
        cx.notify();
    }

    pub(crate) fn open_texts(&self, cx: &App) -> OpenTexts {
        self.editors.iter().map(|editor| (editor.clone(), editor.read(cx).document.version())).collect()
    }

    /// Whether any text that the server could know is another one than `before`. Opening a tab changes no text, and closing one does
    /// only if the text was not saved.
    fn is_any_text_new(&self, before: &OpenTexts, cx: &App) -> bool {
        let is_new = |editor: &Entity<Editor>, version| {
            let document = &editor.read(cx).document;
            let is_lost = document.is_unsaved() && !self.editors.contains(editor);
            document.path().is_some() && (document.version() != version || is_lost)
        };
        let is_opened_since = |editor: &&Entity<Editor>| before.iter().all(|(known, _)| known != *editor);
        before.iter().any(|(editor, version)| is_new(editor, *version))
            || self
                .editors
                .iter()
                .chain(&self.closed_while_renaming)
                .filter(is_opened_since)
                .any(|editor| is_new(editor, 0))
    }
}

/// Makes all the edits, or none if something is not as it was when the question was asked. `warning` is a question for the user, and
/// what they should know before they answer it. `what` changes them: a rename or a fix.
pub(crate) async fn change_files(
    workspace: &WeakEntity<Workspace>,
    files: Vec<FileEdits>,
    what: &'static str,
    warning: Option<(String, String)>,
    before: OpenTexts,
    cx: &mut AsyncWindowContext,
) -> Result<(), Failure> {
    let closed = |_| Failure::Failed("the window was closed".into());
    if let Some((question, detail)) = warning {
        let answers = &["Cancel", "Rename"];
        let asked = workspace
            .update_in(cx, |workspace, window, cx| workspace.show_question(&question, &detail, answers, window, cx))
            .map_err(closed)?;
        let Some(answer) = asked else { return Ok(()) };
        // It fails if another question has taken its place. Then the user has not decided anything.
        if answer.await != Ok(1) {
            return Ok(());
        }
    }
    let mut read = ReadFiles::new();
    for file in &files {
        let Base::Disk(expected) = file.base else { continue };
        let request = Request::ReadFile { path: file.path.clone() };
        let answer = workspace.update(cx, |workspace, cx| workspace.request(request, cx)).map_err(closed)?;
        match answer.await? {
            Response::File { text, stamp, .. } if stamp == expected => read.insert(file.path.clone(), (text, stamp)),
            Response::Start { .. } => return Err(Failure::TooLarge),
            _ => return Err(Failure::Stale),
        };
    }
    workspace
        .update_in(cx, |workspace, window, cx| workspace.make_edits(files, what, read, &before, window, cx))
        .map_err(closed)?
}

impl Editor {
    /// The name that a caret is in or beside. It can be empty.
    pub(crate) fn name_at(&self, caret: usize) -> Range<usize> {
        let line = self.whole_line(self.line_of(caret));
        let part = |range| self.document.slice(range).expect("the caret is in its line");
        let (before, after) = (part(line.start..caret), part(caret..line.end));
        let behind = after.trim_start_matches(is_in_name);
        caret - last_name(&before).len()..caret + after.len() - behind.len()
    }

    /// Makes edits as one step for Undo, and does not scroll to the caret, because the user may have scrolled away from it.
    pub(crate) fn edit_in_place(&mut self, edits: Vec<Edit>, window: &mut Window, cx: &mut Context<Self>) {
        let reveal = self.reveal;
        let change = self.document.edit(|buffer| buffer.edit(edits, Group::New).ok());
        self.finish_single_edit(change, window, cx);
        self.reveal = reveal;
    }
}

/// Changing the texts.
impl Workspace {
    fn make_edits(
        &mut self,
        files: Vec<FileEdits>,
        what: &'static str,
        mut read: ReadFiles,
        before: &OpenTexts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Failure> {
        if self.has_left() {
            return Ok(());
        }
        // Also if the document is not named, because its new text may use the name too.
        if self.is_any_text_new(before, cx) {
            return Err(Failure::Stale);
        }
        // Everything that can go wrong does so here, before the first change.
        let mut checked = Vec::new();
        for FileEdits { path, base, edits } in files {
            let open = self.position(&path, cx).map(|index| self.editors[index].clone());
            let edits = match (&open, base, read.get(&path)) {
                (Some(editor), ..) if let Some(reason) = editor.read(cx).document.read_only() => {
                    let name = name_of(Some(&path));
                    return Err(Failure::Failed(format!("{name} cannot be changed here: {reason}")));
                }
                // The same tab as before. One that was closed and opened again can have another text with the same version.
                (Some(editor), Base::Version(version), _) if before.contains(&(editor.clone(), version)) => {
                    check(&editor.read(cx).document.text(), edits)?.0
                }
                (None, Base::Disk(_), Some((text, _))) => check(text, edits)?.0,
                _ => return Err(Failure::Stale),
            };
            // Also none if they would put in what is there already. Undo would then take back something else.
            if !edits.is_empty() {
                checked.push((path, open, edits));
            }
        }

        // The user sees that this text is not saved, and the key undoes it. What a rename has changed before still counts.
        if what == "fix"
            && let [(_, Some(editor), edits)] = &checked[..]
            && self.editor() == Some(editor)
        {
            editor.clone().update(cx, |editor, cx| editor.edit_in_place(edits.clone(), window, cx));
            self.sync_now(cx);
            return Ok(());
        }
        self.last_change = what;
        self.renamed = self.unsaved_after_rename(cx).iter().map(Entity::entity_id).collect();
        self.last_rename.clear();
        for (path, open, edits) in checked {
            let editor = match (open, read.remove(&path)) {
                (Some(editor), _) => editor,
                (None, Some((text, stamp))) => self.add_file(path, &text, stamp, true, window, cx),
                (None, None) => unreachable!("a file without a tab was read"),
            };
            editor.update(cx, |editor, cx| editor.edit_in_place(edits, window, cx));
            let id = editor.entity_id();
            let was_renamed = self.renamed.contains(&id);
            if !was_renamed {
                self.renamed.push(id);
            }
            self.last_rename.push(LastRename { id, state: editor.read(cx).document.state(), was_renamed });
        }
        if self.editor().is_some_and(|editor| self.renamed == [editor.entity_id()]) {
            self.renamed.clear(); // The user sees that this text is not saved.
        }
        self.sync_now(cx);
        Ok(())
    }

    /// The documents that a rename changed and that are still to be saved.
    pub(crate) fn unsaved_after_rename(&self, cx: &App) -> Vec<Entity<Editor>> {
        let open = self.renamed.iter().filter_map(|id| self.find(*id));
        open.filter(|editor| editor.read(cx).document.is_unsaved()).collect()
    }

    pub(crate) fn save_renamed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for editor in self.unsaved_after_rename(cx) {
            self.save(&editor, window, cx);
        }
    }

    /// Takes the last rename back, also in files that were saved since. A text that was changed since stays as it is.
    pub(crate) fn undo_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut kept = 0;
        for LastRename { id, state, was_renamed } in std::mem::take(&mut self.last_rename) {
            // The number rises with each edit, and falls again with Undo.
            let found = self.find(id).map(|editor| (editor.read(cx).document.state().cmp(&state), editor));
            match found {
                Some((Ordering::Equal, editor)) => {
                    editor.update(cx, |editor, cx| {
                        let reveal = editor.reveal;
                        editor.undo(&Undo, window, cx);
                        editor.reveal = reveal;
                    });
                    self.renamed.retain(|other| *other != id);
                    if was_renamed {
                        self.renamed.push(id);
                    }
                }
                Some((Ordering::Less, _)) => {} // The user has undone it already.
                _ => kept += 1,
            }
        }
        if kept > 0 {
            self.tell(
                format!("Nothing was undone in {}: changed or closed since the {}", files(kept), self.last_change),
                cx,
            );
        }
    }
}

pub(crate) fn files(count: usize) -> String {
    if count == 1 { "1 file".into() } else { format!("{count} files") }
}

/// Makes some edits in a copy of the text, and returns them in our own form if that worked, with the new text. If nothing changes,
/// there are no edits.
pub(crate) fn check(text: &str, edits: Vec<TextEdit>) -> Result<(Vec<Edit>, String), Failure> {
    let mut copy = Buffer::new(text).map_err(|_| Failure::TooLarge)?;
    // A server does not always look which line endings the file has.
    let fitted = |edit: Edit| Edit { insert: copy.with_line_endings(&edit.insert), ..edit };
    let edits: Option<Vec<_>> = edits.into_iter().map(|edit| edit_of(&copy, edit).map(fitted)).collect();
    let edits = edits.ok_or(Failure::Stale)?;
    let change = copy.edit(edits, Group::New).map_err(|error| match error {
        text::EditError::TooLarge => Failure::TooLarge,
        _ => Failure::Stale,
    })?;
    let new = copy.text();
    Ok((if new == text { vec![] } else { change.edits }, new))
}
