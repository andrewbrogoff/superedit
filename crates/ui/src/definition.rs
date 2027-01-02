//! Going to the place where a name is defined, and back.

use crate::editor::Editor;
use crate::keys::{GoBack, GoToDefinition};
use crate::popup::{Content, Popup, Spot};
use crate::problems::moved;
use crate::workspace::{Goal, Workspace};
use gpui::{App, Context, Window};
use protocol::{Failure, LanguageAsk, Location, Response};
use std::{collections::BTreeSet, path::Path};
use text::{Edit, Point};

/// One of several definitions, as a line of the list.
#[derive(Debug)]
pub(crate) struct Definition {
    /// The file, from the open folder on, and the line, such as `src/main.rs:12`.
    pub label: String,
    path: String,
    place: Point,
}

impl Workspace {
    pub(crate) fn go_to_definition(&mut self, _: &GoToDefinition, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx)) else { return };
        let Some(at) = self.place_to_ask(spot.selection.head, cx) else { return };
        let work = Some("looking for the definition".into());
        let answer = self.ask_patiently(at, LanguageAsk::Definition, work, None, cx);
        // Whoever goes on closes the small window, and does not want to be taken elsewhere. The answer can come before the next drawing does
        // that, so this looks itself.
        let task = cx.spawn_in(window, async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.popup = None;
                if let Some(answer) = answer.filter(|_| workspace.is_at(spot, window, cx)) {
                    workspace.definition_came(spot, answer, window, cx);
                }
            });
        });
        self.popup = Some(Popup::new(spot, spot.selection.head, Content::Coming { _task: task }));
    }

    fn definition_came(
        &mut self,
        spot: Spot,
        answer: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut found = match answer {
            Ok(Response::Locations(found)) => found,
            Err(failure) => return self.note_failure(spot, failure, cx),
            Ok(_) => return,
        };
        let mut seen = BTreeSet::new();
        found.retain(|one| seen.insert((one.path.clone(), one.start))); // Some servers name a place twice.
        let definition = |Location { path, start, .. }| {
            let label = format!("{}:{}", self.path_inside(&path), start.line + 1);
            Definition { label, path, place: start }
        };
        let mut found: Vec<_> = found.into_iter().map(definition).collect();
        match found.len() {
            0 => self.note(spot, "No definition was found.".into(), cx),
            1 => self.go_to(found.remove(0), window, cx),
            _ => {
                self.popup = Some(Popup::new(spot, spot.selection.head, Content::Definitions(found)));
                cx.notify();
            }
        }
    }

    pub(crate) fn go_to(&mut self, definition: Definition, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_for(definition.path, Some(Goal::Point(definition.place)), window, cx);
    }

    /// Goes to a file, and notes the way back.
    pub(crate) fn leave_for(&mut self, path: String, goal: Option<Goal>, window: &mut Window, cx: &mut Context<Self>) {
        self.way_back.extend(self.here(cx));
        self.open_file(path, goal, window, cx);
        cx.notify();
    }

    pub(crate) fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        self.search_panel.has_way_back = false;
        let here = self.here(cx);
        while let Some((path, place)) = self.way_back.pop() {
            // The definition may have been right here, or its file could not be opened.
            if here.as_ref() != Some(&(path.clone(), place)) {
                self.open_file(path, Some(Goal::Offset(place)), window, cx);
                break;
            }
        }
        cx.notify();
    }

    /// The file and the place of the caret, if the document in front has a file.
    pub(crate) fn here(&self, cx: &App) -> Option<(String, usize)> {
        let editor = self.editor()?.read(cx);
        Some((editor.document.path()?.into(), editor.lead().head))
    }

    /// Moves the places to go back to along with their text.
    pub(crate) fn keep_way_back(&mut self, editor: &Editor, edits: &[Edit]) {
        for (path, place) in &mut self.way_back {
            if editor.document.path() == Some(path) {
                *place = moved(*place, edits, true);
            }
        }
    }

    /// The path of a file from the open folder on. In another folder, it is the whole path.
    pub(crate) fn path_inside(&self, path: &str) -> String {
        Path::new(path).strip_prefix(&self.tree.root).map_or(path.into(), |inside| inside.display().to_string())
    }
}
