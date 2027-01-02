//! Which lines of a document are not as in the last commit: a thin bar between the line numbers and the text.
//!
//! Git compares the file on disk, not the text in the window. So the marks belong to one state of the text, the one that was in the file.
//! They are drawn only while the document is in that state, and never at a wrong line.
//! A click on one shows what was there before, see `undo.rs`.

use crate::editor::Editor;
use crate::theme::Theme;
use crate::workspace::Workspace;
use gpui::{AsyncApp, Bounds, Pixels, Point, WeakEntity, Window, fill, point, px, rgb, size};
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
        let request = Request::Git(GitRequest::ChangedLines { path });
        Some((editor, state, workspace.request(request, cx)))
    });
    let (editor, state, answer) = asked.ok()??;
    let answer = answer.await;
    workspace
        .update(cx, |workspace, cx| {
            editor.update(cx, |editor, cx| {
                editor.changed_lines = match answer {
                    // Another program may have written the file since it was read for the window. Then Git has seen another text than
                    // the user.
                    Ok(Response::ChangedLines { stamp, changes }) if editor.document.knows(stamp) => {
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

/// Of a mark for these lines.
pub(crate) fn colour_of(change: &LineChange, theme: &Theme) -> u32 {
    match change {
        LineChange { added: 0, .. } => theme.removed,
        LineChange { removed: 0, .. } => theme.added,
        _ => theme.modified,
    }
}

impl Editor {
    /// The changes, if the text is the one that they are about.
    pub(crate) fn current_changes(&self) -> &[LineChange] {
        let is_same = |known: &&ChangedLines| known.state == self.document.state() && !self.document.is_unsaved();
        self.changed_lines.as_ref().filter(is_same).map_or(&[], |known| &known.changes)
    }

    /// The marks in view: a bar beside the lines that are new or changed, and a sign between two lines where others are gone.
    fn marks(&self) -> Vec<(&LineChange, Bounds<Pixels>)> {
        let changes = self.current_changes();
        let rows = &self.screen.rows;
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return vec![] };
        let end = last.number + 1;
        let below = last.top + self.screen.line_height;
        let top_of = |line| rows.iter().find(|row| row.number >= line).map_or(below, |row| row.top);
        let right = self.screen.area.left() - GAP;
        let above = changes.partition_point(|change| change.start + change.added < first.number);
        // The place between two lines can be above the view, if the first one in view is wrapped.
        let is_above = |change: &LineChange| change.added == 0 && change.start == first.number && !first.is_first;
        let place = |change: &LineChange| {
            let top = top_of(change.start);
            if change.added == 0 {
                return Bounds::new(point(right - GONE, top - BAR / 2.0), size(GONE, BAR));
            }
            Bounds::from_corners(point(right - BAR, top), point(right, top_of(change.start + change.added)))
        };
        let in_view = changes[above..].iter().take_while(|change| change.start <= end);
        in_view.filter(|change| !is_above(change)).map(|change| (change, place(change))).collect()
    }

    pub(crate) fn paint_changed_lines(&self, theme: &Theme, window: &mut Window) {
        for (change, place) in self.marks() {
            window.paint_quad(fill(place, rgb(colour_of(change, theme))));
        }
    }

    /// Where a click is for each mark, and the line it is at. The marks are thin, so this is all the room between the numbers or the
    /// signs of tests and the text, and for lines that are gone half a line above and below. Their mark begins before that.
    pub(crate) fn places_of_marks(&self) -> Vec<(u32, Bounds<Pixels>)> {
        let (left, right) = (self.screen.test_signs.end, self.screen.area.left());
        let place = |(change, mark): (&LineChange, Bounds<Pixels>)| {
            let more = if change.added == 0 { (self.screen.line_height - BAR) / 2.0 } else { px(0.0) };
            let left = left.min(mark.left());
            (change.start, Bounds::from_corners(point(left, mark.top() - more), point(right, mark.bottom() + more)))
        };
        self.marks().into_iter().map(place).collect()
    }

    /// The line of the mark at a place.
    pub(crate) fn mark_at(&self, place: Point<Pixels>) -> Option<u32> {
        self.places_of_marks().into_iter().find(|(_, mark)| mark.contains(&place)).map(|(line, _)| line)
    }
}
