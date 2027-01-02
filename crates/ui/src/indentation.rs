//! How the file in front is indented, as the `.editorconfig` files of its project have it.
//!
//! The backend reads those, because that can take a while. The file is there at once, and the answer comes a moment later. Nothing in the text
//! changes then, only how wide a tab is drawn and what Tab and Enter do next.

use crate::differences::Differences;
use crate::editor::Editor;
use crate::workspace::Workspace;
use gpui::{Context, EntityId};
use protocol::{Indentation, Request, Response, TAB_COLUMNS};
use std::path::Path;

impl Workspace {
    /// Asks about the file that has come to the front. This runs before each drawing, so nothing else has to think of a new or renamed file.
    pub(crate) fn follow_indentation(&mut self, cx: &mut Context<Self>) {
        let front = self.front_view(cx);
        if front == self.indented {
            return;
        }
        self.indented.clone_from(&front);
        let Some((_, path)) = front else { return };
        let answer = self.request(Request::Indentation { path: path.clone() }, cx);
        cx.spawn(async move |workspace, cx| {
            // Without a backend there is no answer, and the next one is asked again.
            if let Ok(Response::Indentation(found)) = answer.await {
                let _ = workspace.update(cx, |workspace, cx| workspace.indentation_came(&path, found, cx));
            }
        })
        .detach();
    }

    /// A file and the changes in it have the same path, and each of the two has to hear the answer.
    fn front_view(&self, cx: &Context<Self>) -> Option<(EntityId, String)> {
        if let Some(open) = self.difference_in_front() {
            return Some((open.view.entity_id(), open.path.clone()));
        }
        Some((self.editor()?.entity_id(), self.front_path(cx)?))
    }

    fn indentation_came(&mut self, path: &str, found: Indentation, cx: &mut Context<Self>) {
        if let Some(index) = self.position(path, cx) {
            self.editors[index].update(cx, |editor, cx| editor.set_indentation(found, cx));
        }
        if let Some(open) = self.difference.as_ref().filter(|open| open.path == path) {
            open.view.update(cx, |view, cx| view.set_tab(found.tab.unwrap_or(TAB_COLUMNS), cx));
        }
    }

    /// The rules may be others now. Files behind the front are asked about when they come there.
    pub(crate) fn forget_indentation(&mut self, cx: &mut Context<Self>) {
        self.indented = None;
        cx.notify();
    }

    pub(crate) fn look_at_indentation(&mut self, changed: &str, cx: &mut Context<Self>) {
        if Path::new(changed).ends_with(".editorconfig") {
            self.forget_indentation(cx);
        }
    }
}

impl Editor {
    fn set_indentation(&mut self, indentation: Indentation, cx: &mut Context<Self>) {
        if self.indentation != indentation {
            // Wider tabs can push the caret out of view. If it was out of view already, the user is reading elsewhere.
            let caret = self.screen.place_of(self.lead().head);
            if caret.is_some_and(|caret| self.screen.area.contains(&caret)) {
                self.reveal = true;
            }
            self.indentation = indentation;
            cx.notify();
        }
    }

    /// How many columns there are from one tab stop to the next.
    pub(crate) fn tab_columns(&self) -> u8 {
        self.indentation.tab.unwrap_or(TAB_COLUMNS)
    }

    /// One level of indentation: what the project says, then what the lines around the caret have, then what is `usual`.
    pub(crate) fn indent_unit_or(&self, usual: &str) -> String {
        let Indentation { tabs, level, .. } = self.indentation;
        let spaces = level.map(|columns| " ".repeat(columns.into()));
        match (tabs, spaces) {
            (Some(true), _) => "\t".into(),
            (Some(false), Some(spaces)) => spaces,
            (_, spaces) => {
                let found = self.document.indent_unit(self.line_of(self.lead().head) as usize, usual);
                match found.as_str() {
                    "\t" if tabs.is_none() => found,
                    "\t" => usual.into(),
                    _ => spaces.unwrap_or(found),
                }
            }
        }
    }
}

impl Differences {
    fn set_tab(&mut self, tab: u8, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.scroll_sideways(0.0, cx); // The lines may be shorter now.
        }
    }
}
