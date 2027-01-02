//! A view of differences: the old and the new lines of a text in one column, change by change, with a button for each.
//!
//! It shows what it is given and knows nothing about Git. Whoever fills it says what the buttons are called, and gets a [`Wish`] when
//! the user presses one. So the same view can show a conflict, an older version, or what an agent did.
//!
//! What it shows can be replaced at any moment. Then the same lines stay in view, and the same line stays chosen. A click counts only
//! for the content that was there when the button went down.
//!
//! Text can be marked and copied, see [`Marked`]. Where single lines can be moved, the marks also say which ones. Otherwise the buttons and
//! Space are about the change with the chosen row.

use crate::button::{button, sign_button};
use crate::compared::{Row, RowKind, go_together};
use crate::drawing::plain_line;
use crate::editor::Copied;
use crate::font::{code_font, with_keycaps};
use crate::icon::{ARROW_DOWN, ARROW_UP, icon};
use crate::keys::{
    self, Copy, MarkAbove, MarkBelow, NextChange, OpenSelected, PageAbove, PageBelow, PreviousChange, Redo, ScrollLeft,
    ScrollRight, SelectAbove, SelectAll, SelectBelow, TakeChange, Undo,
};
use crate::line::{Line, Look, column_width};
use crate::mouse::{SCROLL_INTERVAL, beyond};
use crate::text_size::{keep_place, size_wheel, sized};
use crate::theme::{Theme, theme};
use gpui::{
    App, Bounds, Canvas, ClickEvent, ClipboardItem, ContentMask, Context, CursorStyle, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Hitbox, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Render, Role, ScrollEvent, ScrollStrategy, SharedString, Stateful, Task, UniformListScrollHandle, Window,
    canvas, div, fill, point, prelude::*, px, rgb, size, uniform_list,
};
use protocol::{LineKind, TAB_COLUMNS};
use std::{collections::BTreeSet, ops::Range, rc::Rc};

/// The height of a row with letters of the normal size, which is that of a line of the editor.
const ROW: Pixels = px(22.0);

/// How many columns an arrow key scrolls sideways.
const STEP: f32 = 8.0;

/// What to show.
pub(crate) struct Content {
    /// What is compared, such as the path of a file.
    pub title: String,
    pub rows: Vec<Row>,
    /// Shown if there are no rows, and says why.
    pub instead: String,
    /// What the button of each change is called, if there is something to do with a single one.
    pub change_button: Option<&'static str>,
    /// Whether that can also be done with single lines. Then a wish names the lines, also for a whole change.
    pub by_lines: bool,
    /// What the buttons for everything at once are called.
    pub whole_buttons: Vec<&'static str>,
    /// Whose lines the removed and the added ones are, for a screen reader.
    pub sides: [&'static str; 2],
    /// Whether there is a file to open. There is none for a file that is gone.
    pub has_file: bool,
}

impl Content {
    /// Says something in words, because there are no lines to show.
    pub fn words(title: String, instead: String, whole_buttons: Vec<&'static str>) -> Self {
        let (change_button, by_lines) = (None, false);
        Self { title, rows: vec![], instead, change_button, by_lines, whole_buttons, sides: [""; 2], has_file: true }
    }
}

/// What the user wants to be done.
pub(crate) enum Wish {
    /// What the button of a change says, for the change at this position.
    Change(usize),
    /// The same for single lines: those that only the old version has, by their number in it, and those that only the new one has.
    Lines(BTreeSet<u32>, BTreeSet<u32>),
    /// What the button for everything with this name says.
    Whole(&'static str),
    /// Show the file itself, at this line of the new version.
    Open(u32),
    /// Take back the last change of the text, or make it again.
    Undo,
    Redo,
}

/// A row, and a byte of its text.
type Place = (usize, usize);

/// Text that is marked, so that it can be copied. Only the lines of one version are, and unchanged lines are in both.
#[derive(Clone, Copy)]
struct Marked {
    /// Where the mouse button went down, or the row that was chosen when Shift was first held.
    anchor: Place,
    /// How far the marks reach by now.
    head: Place,
    /// The keyboard marks whole rows, the mouse from letter to letter.
    whole_rows: bool,
    /// Whether the old lines are the marked ones, and not the new ones.
    old: bool,
}

impl Marked {
    /// The first marked place, and the one behind the last. The start of a row as the end means that the row above is marked with its
    /// line ending.
    fn range(&self) -> (Place, Place) {
        let (start, end) = (self.anchor.min(self.head), self.anchor.max(self.head));
        if self.whole_rows { ((start.0, 0), (end.0 + 1, 0)) } else { (start, end) }
    }
}

/// The left mouse button went down on the lines and is still down. Then the marks follow the mouse.
struct Drag {
    pointer: Point<Pixels>,
    /// The letters have another size since the mouse moved and the lines were scrolled. Nobody has marked what is under the mouse now.
    is_kept: bool,
    /// Scrolls while the mouse is beyond the edge, where no events come if it stays still. It ends with the drag.
    _scrolling: Task<()>,
}

/// A line as it was drawn last. Only this says where its letters are.
struct Drawn {
    index: usize,
    /// Where its code can be seen.
    area: Bounds<Pixels>,
    /// Where its first letter is. That is left of the area if the code is scrolled sideways.
    start: Pixels,
    line: Rc<Line>,
}

pub(crate) struct Differences {
    content: Rc<Content>,
    /// What was drawn when a key or a mouse button went down last.
    pressed: Option<Rc<Content>>,
    /// The row that the keyboard works on.
    chosen: usize,
    /// What a copy would take, if anything is marked.
    marked: Option<Marked>,
    drag: Option<Drag>,
    /// The lines that were painted last, from top to bottom.
    drawn: Vec<Drawn>,
    pub focus: FocusHandle,
    /// Of the sign on its tab that closes it.
    pub close_focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// The height of a row when it was drawn last.
    row: Pixels,
    /// The width of a column then.
    column: Pixels,
    /// How far the code is scrolled sideways, in columns.
    left: f32,
    /// The columns from one tab stop to the next.
    pub tab: u8,
}

impl EventEmitter<Wish> for Differences {}

impl Differences {
    pub fn new(content: Content, cx: &mut Context<Self>) -> Self {
        Self {
            content: Rc::new(content),
            pressed: None,
            chosen: 0,
            marked: None,
            drag: None,
            drawn: Vec::new(),
            focus: cx.focus_handle().tab_stop(true),
            close_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            row: sized(ROW, cx),
            column: px(8.0),
            left: 0.0,
            tab: TAB_COLUMNS,
        }
    }

    /// Replaces what is shown. As much of it as is still there stays where it is on the screen.
    pub fn show(&mut self, content: Content, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.content, Rc::new(content));
        let base = self.scroll.0.borrow().base_handle.clone();
        let offset = base.offset();
        let top = (-offset.y / self.row) as usize;
        let moved = find_again(&old.rows, top, &self.content.rows) as f32 - top as f32;
        base.set_offset(point(offset.x, (offset.y - self.row * moved).min(px(0.0))));
        self.chosen = find_again(&old.rows, self.chosen, &self.content.rows);
        self.marked = None; // Other text may be in its place now.
        self.end_drag();
        self.scroll_sideways(0.0, cx); // The lines may be shorter now.
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        self.chosen = index.min(self.content.rows.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.chosen, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Goes to a row without Shift, which leaves nothing marked, as in a text.
    fn go_to(&mut self, index: usize, cx: &mut Context<Self>) {
        self.marked = None;
        self.end_drag();
        self.choose(index, cx);
    }

    fn choose_above(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to(self.chosen.saturating_sub(1), cx);
    }

    fn choose_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to(self.chosen + 1, cx);
    }

    fn page_above(&mut self, _: &PageAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to(self.chosen.saturating_sub(self.page()), cx);
    }

    fn page_below(&mut self, _: &PageBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to(self.chosen + self.page(), cx);
    }

    fn mark_above(&mut self, _: &MarkAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.mark_rows_to(self.chosen.saturating_sub(1), cx);
    }

    fn mark_below(&mut self, _: &MarkBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.mark_rows_to(self.chosen + 1, cx);
    }

    /// Chooses a row, and marks all rows from where the marks began to there.
    fn mark_rows_to(&mut self, index: usize, cx: &mut Context<Self>) {
        let anchor = self.marked.map_or((self.chosen, 0), |marked| marked.anchor);
        self.end_drag();
        self.choose(index, cx);
        self.mark(anchor, (self.chosen, 0), true, cx);
    }

    /// Marks all that is shown of one version: the old one if the chosen row is an old line.
    fn mark_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let (head, old) = ((self.content.rows.len().saturating_sub(1), 0), self.is_old(self.chosen));
        self.end_drag();
        self.marked = Some(Marked { anchor: (0, 0), head, whole_rows: true, old });
        cx.notify();
    }

    /// The place of the letter that is nearest to the mouse, among the lines that were drawn last.
    fn place_at(&self, mouse: Point<Pixels>) -> Option<Place> {
        let first = self.drawn.first()?;
        let index = first.index as f32 + ((mouse.y - first.area.top()) / self.row).floor();
        // The title of a change is not among the lines. The line above it is the nearest one then.
        let drawn = self.drawn.iter().rfind(|drawn| drawn.index as f32 <= index).unwrap_or(first);
        // Left of the code are the numbers of the line. Letters can be hidden behind them, and nobody means those.
        Some((drawn.index, drawn.line.nearest(mouse.x.max(drawn.area.left()) - drawn.start)))
    }

    /// The left mouse button went down on a line. With Shift, the marks reach from where they began to there.
    fn press(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The lines that were drawn can be gone by now. Then the place means nothing in those that took their place.
        let Some(place) = self.place_at(event.position).filter(|_| self.is_as_pressed()) else { return };
        let anchor = match self.marked {
            _ if !event.modifiers.shift => place,
            Some(marked) => marked.anchor,
            None => (self.chosen, 0),
        };
        let scrolling = cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(SCROLL_INTERVAL).await;
                if view.update(cx, |view, cx| view.scroll_while_dragging(cx)).is_err() {
                    return; // The view was closed.
                }
            }
        });
        self.drag = Some(Drag { pointer: event.position, is_kept: false, _scrolling: scrolling });
        self.mark(anchor, place, false, cx);
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !event.dragging() {
            self.end_drag(); // The button may have been released where this window could not see it.
        }
        self.drag_to(event.position, cx);
    }

    fn mouse_released(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left {
            self.drag_to(event.position, cx); // The lines can have scrolled since the mouse moved.
            self.end_drag();
        }
    }

    /// From now on the mouse marks nothing, and nothing scrolls under it. This is for whatever takes the marks or the lines away
    /// from the mouse: its button, other content, the keyboard, and another tab, behind which the mouse is not heard.
    pub(crate) fn end_drag(&mut self) {
        self.drag = None;
    }

    /// Makes the marks reach to the mouse, if its button went down here.
    fn drag_to(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        // Without a drag, nobody asks which letter the mouse is on. And a key can have taken the marks away.
        let is_wanted = |drag: &mut Drag| !(drag.is_kept && drag.pointer == pointer);
        if let (Some(drag), Some(marked)) = (self.drag.take_if(is_wanted), self.marked)
            && let Some(place) = self.place_at(pointer)
        {
            self.drag = Some(Drag { pointer, ..drag });
            self.chosen = place.0;
            self.mark(marked.anchor, place, false, cx);
        }
    }

    /// Scrolls faster the further the mouse is beyond the edge, as a text does.
    fn scroll_while_dragging(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        let base = self.scroll.0.borrow().base_handle.clone();
        // The numbers of the lines are inside. A press on one of them is no drag beyond an edge.
        let (pointer, beyond) = (drag.pointer, beyond(drag.pointer, base.bounds()));
        drag.is_kept &= beyond == Point::default();
        if beyond.x != px(0.0) {
            self.scroll_sideways(beyond.x / self.column, cx); // This measures every line.
        }
        if beyond != Point::default() {
            // The list does not go past its end, but it would go past its start.
            base.set_offset(point(base.offset().x, (base.offset().y - beyond.y).min(px(0.0))));
            self.drag_to(pointer, cx);
        }
    }

    /// Whether a row is a line of the old version only. The note below a last line belongs to that line.
    fn is_old(&self, index: usize) -> bool {
        self.side(index) == Some(LineKind::Removed)
    }

    /// The version that alone has a row, if it has changed.
    fn side(&self, index: usize) -> Option<LineKind> {
        let rows = &self.content.rows;
        let line = if rows.get(index)?.kind == RowKind::NoNewline { index - 1 } else { index };
        match rows[line].kind {
            RowKind::Line(kind) if kind != LineKind::Context => Some(kind),
            _ => None,
        }
    }

    /// Marks from one place to another. These are the old lines if the marks begin in an old line, or else end in one, and the new
    /// lines otherwise.
    fn mark(&mut self, anchor: Place, head: Place, whole_rows: bool, cx: &mut Context<Self>) {
        let old = self.side(anchor.0).or_else(|| self.side(head.0)) == Some(LineKind::Removed);
        self.marked = Some(Marked { anchor, head, whole_rows, old });
        cx.notify();
    }

    /// The bytes of a row's text that are marked, and whether its line ending is.
    fn marked_in(&self, marked: &Marked, index: usize) -> Option<(Range<usize>, bool)> {
        let other = if marked.old { LineKind::Added } else { LineKind::Removed };
        self.between_marks(marked, index).filter(|_| self.content.rows[index].kind != RowKind::Line(other))
    }

    /// The same, whichever version the row belongs to.
    fn between_marks(&self, marked: &Marked, index: usize) -> Option<(Range<usize>, bool)> {
        let (start, end) = marked.range();
        let row = &self.content.rows[index];
        let is_marked = (start.0..=end.0).contains(&index) && matches!(row.kind, RowKind::Line(_));
        let from = if index == start.0 { start.1 } else { 0 };
        let to = if index == end.0 { end.1 } else { row.text.len() };
        // The last line of a file can be without one.
        let ends = self.content.rows.get(index + 1).is_none_or(|next| next.kind != RowKind::NoNewline);
        is_marked.then_some((from..to, index < end.0 && ends))
    }

    /// The rows that the marks are about where single lines can be moved. Of a line, any part is enough. Both versions count here, because
    /// the user has gone over both.
    fn marked_lines(&self) -> Vec<usize> {
        let Some(marked) = self.marked.filter(|_| self.content.by_lines) else { return vec![] };
        let is_marked = |index| {
            self.between_marks(&marked, index).is_some_and(|(part, with_ending)| !part.is_empty() || with_ending)
        };
        go_together(&self.content.rows, is_marked)
    }

    /// The same if some of them are in this change. Its button is about all of them then, and otherwise about the whole change.
    fn marked_with(&self, hunk: usize) -> Vec<usize> {
        let marked = self.marked_lines();
        if has_line_of(hunk, &marked, &self.content.rows) { marked } else { vec![] }
    }

    /// What to do with the marked lines, or with a whole change if none are.
    fn wish_for(&self, hunk: usize, marked: Vec<usize>) -> Wish {
        let rows = &self.content.rows;
        if !self.content.by_lines {
            return Wish::Change(hunk);
        }
        let is_wanted = |index: &usize| {
            if marked.is_empty() { rows[*index].hunk == hunk } else { marked.binary_search(index).is_ok() }
        };
        let (mut old, mut new) = (BTreeSet::new(), BTreeSet::new());
        for row in (0..rows.len()).filter(is_wanted).map(|index| &rows[index]) {
            match row.kind {
                RowKind::Line(LineKind::Removed) => old.insert(row.old),
                RowKind::Line(LineKind::Added) => new.insert(row.new),
                _ => false,
            };
        }
        Wish::Lines(old, new)
    }

    /// Copies what is marked. If nothing is, that is the chosen line, and a text takes it in as a line of its own, like one of its own.
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let marked = self.marked.filter(|marked| marked.whole_rows || marked.anchor != marked.head);
        let (place, old) = ((self.chosen, 0), self.is_old(self.chosen));
        let chosen = Marked { anchor: place, head: place, whole_rows: true, old };
        let all = marked.unwrap_or(chosen);
        let (start, end) = all.range();
        let copied = |index: usize| {
            let (part, with_ending) = self.marked_in(&all, index)?;
            Some(self.content.rows[index].copied(part, with_ending))
        };
        let mut text: String = (start.0..self.content.rows.len().min(end.0 + 1)).filter_map(copied).collect();
        if text.is_empty() {
            return; // Such as on the title of a change. What is on the clipboard stays there.
        }
        crate::write_to_clipboard(
            cx,
            match marked {
                Some(_) => ClipboardItem::new_string(text),
                None => {
                    if !text.ends_with('\n') {
                        text.push('\n'); // A line needs an ending where it is pasted.
                    }
                    let copied = Copied { pieces: vec![text.clone()], whole_lines: true };
                    ClipboardItem::new_string_with_json_metadata(text, copied)
                }
            },
        );
    }

    /// If the letters have another size now, the rows stay in their place, and the chosen one in view.
    fn follow_size(&mut self, cx: &App) {
        let row = sized(ROW, cx);
        if row == self.row {
            return;
        }
        let list = self.scroll.0.borrow().base_handle.clone();
        let chosen = self.row * self.chosen as f32 + list.offset().y;
        keep_place(&list, &self.focus, row / self.row, cx);
        if (px(0.0)..list.bounds().size.height).contains(&chosen) {
            self.scroll.scroll_to_item(self.chosen, ScrollStrategy::Nearest);
        }
        self.row = row;
        if let Some(drag) = &mut self.drag {
            drag.is_kept = true;
        }
    }

    fn page(&self) -> usize {
        ((self.scroll.0.borrow().base_handle.bounds().size.height / self.row) as usize).max(1)
    }

    fn next_change(&mut self, _: &NextChange, _: &mut Window, cx: &mut Context<Self>) {
        let is_next = |(index, row): (usize, &Row)| index > self.chosen && row.kind == RowKind::Title;
        self.go_to_change(self.content.rows.iter().enumerate().position(is_next), cx);
    }

    fn previous_change(&mut self, _: &PreviousChange, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_change(self.content.rows.iter().take(self.chosen).rposition(|row| row.kind == RowKind::Title), cx);
    }

    /// Chooses the title of a change, and brings it to the top, so that as much of the change as possible is in view.
    fn go_to_change(&mut self, title: Option<usize>, cx: &mut Context<Self>) {
        if let Some(title) = title {
            self.marked = None;
            self.end_drag();
            self.chosen = title;
            self.scroll.scroll_to_item_strict(title, ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// Goes to the change at a line of the new version, or to the nearest one.
    pub fn go_to_line(&mut self, line: u32, cx: &mut Context<Self>) {
        let rows = &self.content.rows;
        let changed = (0..rows.len()).filter(|index| self.side(*index).is_some());
        let nearest = changed.min_by_key(|index| rows[*index].new.abs_diff(line));
        let title = nearest.and_then(|index| rows[..index].iter().rposition(|row| row.kind == RowKind::Title));
        self.go_to_change(title, cx);
    }

    fn take_change(&mut self, _: &TakeChange, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return cx.propagate(); // The key is for a button in the view.
        }
        self.take_chosen(cx);
    }

    /// Does what the button of a change says: with the marked lines, or else with the chosen change.
    fn take_chosen(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.content.rows.get(self.chosen).filter(|_| self.content.change_button.is_some()) {
            cx.emit(self.wish_for(row.hunk, self.marked_lines()));
        }
    }

    fn open_selected(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return cx.propagate();
        }
        self.open_file(cx);
    }

    fn open_file(&mut self, cx: &mut Context<Self>) {
        cx.emit(Wish::Open(self.content.rows.get(self.chosen).map_or(0, |row| row.new)));
    }

    fn scroll_left(&mut self, _: &ScrollLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_sideways(-STEP, cx);
    }

    fn scroll_right(&mut self, _: &ScrollRight, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_sideways(STEP, cx);
    }

    /// Goes as far as to the end of the longest line.
    pub(crate) fn scroll_sideways(&mut self, columns: f32, cx: &mut Context<Self>) {
        // A tab goes on to the next stop.
        let stop = usize::from(self.tab);
        let after = |column, character| if character == '\t' { (column / stop + 1) * stop } else { column + 1 };
        let columns_of = |row: &Row| row.text.chars().fold(0, after);
        let widest: usize = self.content.rows.iter().map(columns_of).max().unwrap_or(0);
        self.left = (self.left + columns).min(widest as f32 - STEP).max(0.0);
        cx.notify();
    }

    fn scrolled(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.drag {
            drag.is_kept = false;
        }
        // The list scrolls up and down by itself.
        let x = event.delta.pixel_delta(self.row).x;
        if x != px(0.0) {
            self.scroll_sideways(-x / self.column, cx);
        }
    }
}

/// Where a row is in the new content. If it is gone, that is the change that comes next, or else the last one.
fn find_again(old: &[Row], index: usize, new: &[Row]) -> usize {
    // A title says nothing about its change, but the line below it does.
    let title = |rows: &[Row], index: usize| rows[..=index].iter().rposition(|row| row.kind == RowKind::Title);
    let Some(row) = old.get(index) else { return 0 };
    let is_title = row.kind == RowKind::Title;
    let line = old.get(index + usize::from(is_title)).unwrap_or(row);
    let is_same = |other: &&Row| other.kind == line.kind && other.text == line.text;
    let find = |is_there: &dyn Fn(&Row) -> bool| new.iter().position(|other| is_same(&other) && is_there(other));
    // Lines above can have come or gone. Then one of the two numbers is another one, but a line that keeps both is a better match.
    let both = find(&|other| (other.old, other.new) == (line.old, line.new));
    match both.or_else(|| find(&|other| other.old == line.old || other.new == line.new)) {
        Some(found) if is_title => title(new, found).unwrap_or(found),
        Some(found) => found,
        None => {
            let is_next = |other: &Row| other.kind == RowKind::Title && other.new >= row.new;
            let last = || title(new, new.len().checked_sub(1)?);
            new.iter().position(is_next).or_else(last).unwrap_or(0)
        }
    }
}

impl Focusable for Differences {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Differences {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_size(cx);
        self.drawn.clear(); // Each line that is painted now says anew where it is.
        let theme = theme(cx);
        let content = self.content.clone();
        let marked = self.marked_lines();
        let head = self.render_head(marked.len(), cx);
        let view = div().size_full().flex().flex_col().bg(rgb(theme.background)).child(head);
        if content.rows.is_empty() {
            let text = content.instead.clone();
            let text = div().debug_selector(|| format!("instead:{text}")).text_color(rgb(theme.faint_text)).child(text);
            return self.listen(view.child(div().flex_1().p_4().child(text)), cx);
        }
        let count = content.rows.len();
        let rows = cx.processor(move |view, range: Range<usize>, window, cx| {
            range.map(|index| view.render_row(&content, index, &marked, window, cx)).collect()
        });
        let list = div()
            .id("lines")
            .role(Role::ListBox)
            .aria_label("Differences")
            .flex_1()
            .min_h_0()
            .font(code_font())
            .text_size(sized(px(13.0), cx))
            .line_height(self.row)
            .on_scroll(cx.listener(Self::scrolled))
            .child(uniform_list("rows", count, rows).size_full().track_scroll(&self.scroll))
            .child(follow_mouse(cx.entity()))
            .relative()
            .child(size_wheel(self.focus.clone()));
        self.listen(view.child(list), cx)
    }
}

impl Differences {
    fn listen(&self, view: Div, cx: &mut Context<Self>) -> Div {
        let (at_mouse_down, at_key_down) = (self.content.clone(), self.content.clone());
        view.debug_selector(|| "differences".into())
            .capture_any_mouse_down(cx.listener(move |view, _, _, _| view.pressed = Some(at_mouse_down.clone())))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, cx| {
                    // As a click in a text does. A press on a line has just begun new marks.
                    if view.drag.is_none() && !event.modifiers.shift {
                        view.marked = None;
                        cx.notify();
                    }
                }),
            )
            .capture_key_down(cx.listener(move |view, _, _, _| view.pressed = Some(at_key_down.clone())))
            .key_context(keys::DIFFERENCES)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::choose_above))
            .on_action(cx.listener(Self::choose_below))
            .on_action(cx.listener(Self::page_above))
            .on_action(cx.listener(Self::page_below))
            .on_action(cx.listener(Self::mark_above))
            .on_action(cx.listener(Self::mark_below))
            .on_action(cx.listener(Self::mark_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::next_change))
            .on_action(cx.listener(Self::previous_change))
            .on_action(cx.listener(Self::take_change))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::scroll_left))
            .on_action(cx.listener(Self::scroll_right))
            .on_action(cx.listener(|_, _: &Undo, _, cx| cx.emit(Wish::Undo)))
            .on_action(cx.listener(|_, _: &Redo, _, cx| cx.emit(Wish::Redo)))
    }

    /// The line above everything: what is compared, and the buttons that are not about a single change. The one for the marked lines is
    /// here too, because the title of their change can be far above them.
    fn render_head(&self, marked_lines: usize, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let title = self.content.title.clone();
        let title = div()
            .debug_selector(|| format!("compared:{title}"))
            .child(with_keycaps(title))
            .flex_1()
            .min_w_0()
            .truncate();
        let sign = |lines| icon(lines, px(14.0), theme.faint_text);
        let previous = sign_button("previous", "Previous change", Some(&PreviousChange), sign(ARROW_UP), false, cx)
            .on_click(cx.listener(|view, _, window, cx| view.previous_change(&PreviousChange, window, cx)));
        let next = sign_button("next", "Next change", Some(&NextChange), sign(ARROW_DOWN), false, cx)
            .on_click(cx.listener(|view, _, window, cx| view.next_change(&NextChange, window, cx)));
        let marked = self.content.change_button.filter(|_| marked_lines > 0).map(|name| {
            keeps_marks(button("marked", name_for(name, marked_lines), cx)).on_click(cx.listener(|view, _, _, cx| {
                if view.is_as_pressed() {
                    view.take_chosen(cx);
                }
            }))
        });
        let whole = self.content.whole_buttons.iter().map(|name| {
            // The id is the name, so that the keyboard does not go on to another button which takes the place of this one.
            button(*name, *name, cx).on_click(cx.listener(|view, _, _, cx| {
                if view.is_as_pressed() {
                    cx.emit(Wish::Whole(name));
                }
            }))
        });
        let open = button("open", "Open file", cx).on_click(cx.listener(|view, _, _, cx| view.open_file(cx)));
        let head = div().h(px(36.0)).flex_none().flex().items_center().gap_2().pl(px(14.0)).pr(px(8.0));
        let head = head.border_b_1().border_color(rgb(theme.border)).text_color(rgb(theme.faint_text)).child(title);
        let head = head.when(!self.content.rows.is_empty(), |head| {
            head.children([previous, next].map(|button| button.size(px(24.0)).rounded_md()))
        });
        let open = self.content.has_file.then_some(open);
        head.child(div().flex().gap_2().text_color(rgb(theme.text)).children(marked).children(whole).children(open))
    }

    fn render_row(
        &self,
        content: &Rc<Content>,
        index: usize,
        marked_lines: &[usize],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = theme(cx);
        let row = &content.rows[index];
        let has_keyboard = index == self.chosen && self.focus.is_focused(window);
        let label = self.label(row);
        div()
            .id(index)
            .debug_selector(|| format!("{}:{label}", if has_keyboard { "keyboard" } else { "row" }))
            .role(Role::ListBoxOption)
            .aria_label(label.clone())
            .aria_selected(index == self.chosen)
            .relative()
            .w_full()
            .h(self.row)
            .flex()
            .items_center()
            .when(row.kind == RowKind::Title, |line| {
                let text = div().flex_1().min_w_0().truncate().pl(px(14.0));
                let text = text.text_color(rgb(theme.faint_text)).child(label.clone());
                let hunk = row.hunk;
                let count = if has_line_of(hunk, marked_lines, &content.rows) { marked_lines.len() } else { 0 };
                let button = content.change_button.map(|name| {
                    let button = keeps_marks(button("change", name_for(name, count), cx))
                        .py_0()
                        .text_size(sized(px(13.0), cx))
                        .line_height(sized(px(18.0), cx))
                        .tab_stop(false);
                    button.on_click(cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation(); // Or the click would also choose the line.
                        if view.is_as_pressed() {
                            cx.emit(view.wish_for(hunk, view.marked_with(hunk)));
                        }
                    }))
                });
                line.bg(rgb(theme.panel)).pr(px(8.0)).text_size(sized(px(12.0), cx)).child(text).children(button)
            })
            .when(row.kind != RowKind::Title, |line| {
                let marked = self.marked.and_then(|marked| self.marked_in(&marked, index));
                let is_taken = marked_lines.binary_search(&index).is_ok();
                let code = lines(cx.entity(), content.clone(), index, (self.left, self.tab), marked, is_taken);
                // Not on the whole list: a press on a title, on its button or below the last row begins no drag.
                line.on_mouse_down(MouseButton::Left, cx.listener(Self::press)).child(code)
            })
            // Not a border of the row itself, because that would take room from the colours behind the code.
            .when(has_keyboard, |row| {
                row.child(div().absolute().size_full().border_1().border_color(rgb(theme.accent)))
            })
            .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                window.focus(&view.focus, cx);
                if !view.is_as_pressed() {
                    return;
                }
                view.choose(index, cx);
                if event.click_count().is_multiple_of(2) {
                    view.open_file(cx);
                }
            }))
    }

    /// Whether the content is still what the user saw when they pressed something. Otherwise the click would do what they never saw.
    fn is_as_pressed(&self) -> bool {
        self.pressed.as_ref().is_some_and(|pressed| Rc::ptr_eq(pressed, &self.content))
    }

    /// What a screen reader says for a row. People count lines from one.
    fn label(&self, row: &Row) -> String {
        let [removed, added] = self.content.sides;
        match row.kind {
            RowKind::Title => {
                let count = self.content.rows.last().map_or(0, |row| row.hunk + 1);
                format!("Change {} of {count}, line {}", row.hunk + 1, row.new + 1)
            }
            RowKind::Line(LineKind::Context) => format!("line {}: {}", row.new + 1, row.text),
            RowKind::Line(LineKind::Added) => format!("{added} line {}: {}", row.new + 1, row.text),
            RowKind::Line(LineKind::Removed) => format!("{removed} line {}: {}", row.old + 1, row.text),
            RowKind::NoNewline => row.text.clone(),
        }
    }
}

/// Whether some of the marked lines are in a change. They are in the order of the rows, and so are the changes.
fn has_line_of(hunk: usize, marked: &[usize], rows: &[Row]) -> bool {
    marked.binary_search_by_key(&hunk, |index| rows[*index].hunk).is_ok()
}

/// What a button is called that does something with so many marked lines, or with a whole change if there are none.
fn name_for(name: &'static str, marked_lines: usize) -> SharedString {
    match marked_lines {
        0 => name.into(),
        1 => format!("{name} 1 line").into(),
        count => format!("{name} {count} lines").into(),
    }
}

/// A press anywhere else in the view takes the marks away, but this button is about them.
fn keeps_marks(button: Stateful<Div>) -> Stateful<Div> {
    button.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Hears the mouse wherever it is, because it can be beside the lines or outside of the window while it marks.
fn follow_mouse(view: Entity<Differences>) -> Canvas<()> {
    let paint = move |_, (), window: &mut Window, _: &mut App| {
        let moved = view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() {
                moved.update(cx, |view, cx| view.mouse_moved(event, cx));
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() {
                view.update(cx, |view, cx| view.mouse_released(event, cx));
            }
        });
    };
    canvas(|_, _, _| (), paint)
}

/// Draws one line: its two numbers, a sign for what happened to it, and the code with what is marked of it. It tells the view where
/// the letters are, for the mouse. A bar at the edge says that the button would take the line, because that is not only what is marked.
fn lines(
    view: Entity<Differences>,
    content: Rc<Content>,
    index: usize,
    (left, tab): (f32, u8),
    marked: Option<(Range<usize>, bool)>,
    is_taken: bool,
) -> Canvas<Hitbox> {
    // The numbers of the last row are the largest.
    let largest = content.rows.last().map_or(0, |row| row.old.max(row.new) + 1);
    let digits = largest.to_string().len() as f32;
    // Only the code is text to mark, so only there is the pointer the one for text.
    let code = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
        let left = bounds.left() + column_width(window) * (2.0 * digits + 5.0);
        window.insert_hitbox(
            Bounds::from_corners(point(left, bounds.top()), bounds.bottom_right()),
            HitboxBehavior::Normal,
        )
    };
    let paint = move |bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, cx: &mut App| {
        let theme = theme(cx);
        let row = &content.rows[index];
        let column = column_width(window);
        let (sign, colours) = match row.kind {
            RowKind::Line(LineKind::Added) => ("+", Some((theme.added, theme.added_line, theme.added_word))),
            RowKind::Line(LineKind::Removed) => ("-", Some((theme.removed, theme.removed_line, theme.removed_word))),
            _ => ("", None),
        };
        let is_line = |other| matches!(row.kind, RowKind::Line(kind) if kind != other);
        let numbers = [(is_line(LineKind::Added), row.old), (is_line(LineKind::Removed), row.new)];
        for (index, (_, number)) in numbers.into_iter().enumerate().filter(|(_, (is_there, _))| *is_there) {
            let number = plain_line(&(number + 1).to_string(), theme.line_number, window);
            let right = bounds.left() + column * ((digits + 1.0) * (index as f32 + 1.0));
            number.paint(point(right - number.width(), bounds.top()), window, cx);
        }
        if is_taken {
            window.paint_quad(fill(Bounds::new(bounds.origin, size(px(3.0), bounds.size.height)), rgb(theme.accent)));
        }
        let area = hitbox.bounds;
        let coloured = Bounds::from_corners(point(area.left() - column * 2.0, bounds.top()), bounds.bottom_right());
        if let Some((colour, line, _)) = colours {
            window.paint_quad(fill(coloured, rgb(line)));
            plain_line(sign, colour, window).paint(coloured.origin + point(column / 2.0, px(0.0)), window, cx);
        }
        let origin = area.origin - point(column * left, px(0.0));
        let line = Rc::new(Line::new(row.text.clone(), &looks(row, theme), tab, window));
        window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
            let mut paint_behind = |from: Pixels, to: Pixels, colour: u32| {
                let place = Bounds::new(origin + point(from, px(0.0)), size(to - from, area.size.height));
                window.paint_quad(fill(place, rgb(colour)));
            };
            if let Some((_, _, word)) = colours.filter(|_| !row.words.is_empty()) {
                paint_behind(line.x(row.words.start), line.x(row.words.end), word);
            }
            if let Some((part, with_ending)) = &marked {
                // One column more shows that the line ending is marked too, as in a text.
                let ending = if *with_ending { column } else { px(0.0) };
                paint_behind(line.x(part.start), line.x(part.end) + ending, theme.selection);
            }
            line.paint(origin, window, cx);
        });
        window.set_cursor_style(CursorStyle::IBeam, &hitbox);
        view.update(cx, |view, _| {
            view.column = column;
            view.drawn.push(Drawn { index, area, start: origin.x, line });
        });
    };
    canvas(code, paint).absolute().size_full()
}

fn looks(row: &Row, theme: &Theme) -> Vec<Look> {
    let colour = |syntax: &_| if row.kind == RowKind::NoNewline { theme.faint_text } else { theme.code(*syntax) };
    row.code.iter().map(|syntax| Look { colour: colour(syntax), underlined: false }).collect()
}
