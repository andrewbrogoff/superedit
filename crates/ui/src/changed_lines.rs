//! Which lines of a document are not as in the last commit: a thin bar between the line numbers and the text.
//!
//! Git compares the file on disk, not the text in the window. So the marks belong to one state of the text, the one that was in the file.
//! They are drawn only while the document is in that state, and never at a wrong line.

use crate::editor::Editor;
use crate::theme::Theme;
use crate::workspace::Workspace;
use gpui::{AsyncApp, Bounds, Pixels, WeakEntity, Window, fill, point, px, rgb, size};
use protocol::{GitRequest, LineChange, Request, Response};

const BAR: Pixels = px(3.0);
/// Between the bar and the text.
const GAP: Pixels = px(4.0);
/// The sign where lines are gone. It is wider than the bar, because it is only as high as the bar is wide.
const GONE: Pixels = px(9.0);

pub(crate) struct ChangedLines {
    /// The [`text::Buffer::state`] of the text that was compared.
    state: u64,
    /// From top to bottom.
    changes: Vec<LineChange>,
}

/// Asks which lines of the document in front have changed. The others are asked about when they come to the front.
pub(crate) async fn ask(workspace: &WeakEntity<Workspace>, cx: &mut AsyncApp) -> Option<()> {
    let asked = workspace.update(cx, |workspace, cx| {
        let editor = workspace.editor()?.clone();
        let document = &editor.read(cx).document;
        let (path, state) = (document.path()?.to_owned(), document.state());
        if document.is_unsaved() {
            // They are out of sight, but Undo could bring them back, and by then there may be another commit.
            editor.update(cx, |editor, _| editor.changed_lines = None);
            return None;
        }
        let request = Request::Git(GitRequest::ChangedLines { path: path.clone() });
        Some((editor, path, state, workspace.request(request, cx)))
    });
    let (editor, path, state, answer) = asked.ok()??;
    let answer = answer.await;
    // Another program may have written the file since it was read for the window. Then Git has seen another text than the user.
    let file = workspace.update(cx, |workspace, cx| workspace.request(Request::ReadFile { path }, cx)).ok()?.await;
    workspace
        .update(cx, |workspace, cx| {
            editor.update(cx, |editor, cx| {
                editor.changed_lines = match (answer, file) {
                    (Ok(Response::ChangedLines(changes)), Ok(Response::File { stamp, .. }))
                        if editor.document.knows(Some(stamp)) =>
                    {
                        Some(ChangedLines { state, changes })
                    }
                    _ if workspace.git.is_outdated || editor.document.reading => return, // It is asked again anyway.
                    _ => None,
                };
                cx.notify();
            });
        })
        .ok()
}

impl Editor {
    /// Draws a bar beside the lines that are new or changed, and a sign between two lines where others are gone.
    pub(crate) fn paint_changed_lines(&self, theme: &Theme, window: &mut Window) {
        let Some(ChangedLines { state, changes }) = &self.changed_lines else { return };
        let rows = &self.screen.rows;
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return };
        if *state != self.document.state() || self.document.is_unsaved() {
            return;
        }
        let end = last.number + 1;
        let below = last.top + self.screen.line_height;
        let top_of = |line| rows.iter().find(|row| row.number >= line).map_or(below, |row| row.top);
        let right = self.screen.area.left() - GAP;
        let above = changes.partition_point(|change| change.start + change.added < first.number);
        for &LineChange { start, added, removed } in changes[above..].iter().take_while(|change| change.start <= end) {
            let top = top_of(start);
            let (place, colour) = if added == 0 {
                (Bounds::new(point(right - GONE, top - BAR / 2.0), size(GONE, BAR)), theme.removed)
            } else {
                let place = Bounds::from_corners(point(right - BAR, top), point(right, top_of(start + added)));
                (place, if removed == 0 { theme.added } else { theme.modified })
            };
            window.paint_quad(fill(place, rgb(colour)));
        }
    }
}
