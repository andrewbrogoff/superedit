//! Where a name is used, as the language server knows it. That is not the same as a search: another thing with this name is left out.
//!
//! The lines are shown in the Search panel, in the place of what was searched there. So the keys, the rows and their limits are the same.

use crate::document::explain;
use crate::editor::Editor;
use crate::keys::ShowUses;
use crate::popup::Spot;
use crate::problems::moved;
use crate::search::State;
use crate::workspace::Workspace;
use gpui::{Context, Entity, WeakEntity, Window};
use protocol::{Failure, LanguageAsk, Response, asked_server};
use std::path::Path;
use text::Edit;

/// More of a name is not shown.
const LONGEST_NAME: usize = 100;

/// What the Search panel shows if it shows uses.
pub(crate) struct Uses {
    pub name: String,
    /// The server that was asked.
    pub tool: &'static str,
    /// Why the list may lack some.
    pub warning: Option<String>,
    /// Where it was asked about, to ask again. The place moves with its text.
    editor: WeakEntity<Editor>,
    place: usize,
}

impl Workspace {
    /// Looks for the uses of the name at the caret. Afterwards the list has the keyboard, unless the user has gone on.
    pub(crate) fn show_uses(&mut self, _: &ShowUses, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx)) else { return };
        let Some(editor) = self.editor().cloned() else { return };
        if let Err(reason) = self.look_for_uses(&editor, spot.selection.head, Some(spot), window, cx) {
            self.note(spot, reason, cx);
        }
    }

    /// Asks about the same place once more.
    pub(crate) fn show_uses_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((editor, place)) = self.place_of_uses() else { return };
        if let Err(reason) = self.look_for_uses(&editor, place, None, window, cx) {
            self.search_panel.state = State::Failed(reason);
            cx.notify();
        }
    }

    /// Where the uses on the screen were asked about, if that document is still open.
    pub(crate) fn place_of_uses(&self) -> Option<(Entity<Editor>, usize)> {
        let uses = self.search_panel.uses.as_ref()?;
        let editor = uses.editor.upgrade().filter(|editor| self.editors.contains(editor))?;
        Some((editor, uses.place))
    }

    pub(crate) fn keep_place_of_uses(&mut self, editor: &Entity<Editor>, edits: &[Edit]) {
        if let Some(uses) = self.search_panel.uses.as_mut().filter(|uses| uses.editor == *editor) {
            uses.place = moved(uses.place, edits, true);
        }
    }

    /// Fails at once with the reason if nobody can be asked. The panel stays as it was then.
    fn look_for_uses(
        &mut self,
        editor: &Entity<Editor>,
        place: usize,
        spot: Option<Spot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let name = editor.read(cx).name_at(place);
        let name = editor.read(cx).document.slice(name).expect("the name is in the document");
        if name.is_empty() {
            return Err("There is no name here.".into());
        }
        let name: String = name.chars().take(LONGEST_NAME).collect();
        let at = self.place_in(editor, place, cx).ok_or_else(|| self.why_not_asked(editor, cx))?;
        let tool = asked_server(&at.path, &LanguageAsk::Uses).ok_or("No language server knows this kind of file.")?;
        self.clear_place_below(window, cx);
        self.end_search(cx);
        let uses = Uses { name: name.clone(), tool, warning: None, editor: editor.downgrade(), place };
        self.search_panel.begin_uses(uses);
        let work = Some(format!("looking for the uses of {name}"));
        let answer = self.ask_patiently(at, LanguageAsk::Uses, work, None, cx);
        // Another search or other uses take the place of this task, and that cancels the question.
        self.search_panel.task = cx.spawn_in(window, async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.uses_came(answer, cx);
                let panel = &workspace.search_panel;
                if panel.is_shown && panel.has_rows() && spot.is_some_and(|spot| workspace.is_waiting(spot, window, cx))
                {
                    window.focus(&panel.list.focus, cx);
                }
            });
        });
        Ok(())
    }

    /// Without an answer, the user has cancelled the question.
    fn uses_came(&mut self, answer: Option<Result<Response, Failure>>, cx: &mut Context<Self>) {
        cx.notify();
        let (mut files, left_out, more, warning) = match answer {
            Some(Ok(Response::Uses { files, left_out, more, warning })) => (files, left_out, more, warning),
            Some(Err(failure)) => {
                let reason = format!("The uses are not known: {}", explain(failure));
                return self.search_panel.state = State::Failed(reason);
            }
            _ => return self.search_panel.state = State::Idle,
        };
        // Those in a library come last.
        files.sort_by_key(|file| !Path::new(&file.path).starts_with(&self.tree.root));
        for file in files {
            self.add_found(&file.path, file.lines, cx);
        }
        let panel = &mut self.search_panel;
        panel.chosen = usize::from(panel.has_rows()); // The first row is that of a file, and the user came for a line.
        let tool = panel.uses.as_mut().map(|uses| {
            uses.warning = warning;
            uses.tool
        });
        panel.state = State::Done { left_out, unread: 0, more: more || panel.is_full };
        // The server has read these from the disk, because it does not get their unsaved text.
        for editor in self.editors.clone() {
            let document = &editor.read(cx).document;
            let is_known = document.path().and_then(|path| asked_server(path, &LanguageAsk::Uses)) == tool;
            if document.is_unsaved() && !is_known {
                self.search_saw_edit(&editor, cx);
            }
        }
    }
}
