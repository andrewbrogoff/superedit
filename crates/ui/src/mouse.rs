//! The mouse: clicking, selecting by dragging, and scrolling.

use crate::drawing::Row;
use crate::editor::{Editor, caret, range_of};
use crate::keys::{GoToDefinition, UndoChanges};
use gpui::{
    Bounds, Context, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Task, Window,
    point, px,
};
use std::{ops::Range, time::Duration};
use text::{Motion, Selection};

/// How often the text scrolls while the mouse is held beyond the edge.
pub(crate) const SCROLL_INTERVAL: Duration = Duration::from_millis(30);

/// The left button is down, and a selection follows the mouse.
pub(crate) struct Drag {
    /// The other selections. They stay as they are.
    others: Vec<Selection>,
    /// What the first click selected. The selection never gets smaller than this.
    origin: Range<usize>,
    /// One click selects by character, two by word, and more by line.
    clicks: usize,
    pointer: Point<Pixels>,
    /// The letters have another size since the mouse or its wheel moved. Nobody has selected what is under the mouse now.
    is_kept: bool,
    /// Scrolls while the mouse is beyond the edge, where no events come if it stays still. It ends with the drag.
    _scrolling: Task<()>,
}

impl Editor {
    pub(crate) fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_drawn() {
            return self.click(event, window, cx);
        }
        // The text was edited since the last drawing. GPUI draws first if a key is pressed, but not if the mouse is.
        // GPUI cannot draw while it calls a mouse listener. This runs right after it, and before the next event.
        let (editor, event) = (cx.entity(), event.clone());
        window.defer(cx, move |window, cx| {
            window.draw(cx).clear(cx);
            editor.update(cx, |editor, cx| {
                // Its tab may have been left at the same moment. Then it was not drawn.
                if editor.is_drawn() {
                    editor.click(&event, window, cx);
                }
            });
        });
    }

    fn click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen.scrollbar.has(event.position) {
            return self.press_scrollbar(event.position, window, cx);
        }
        // Before the numbers, because the mark of lines that are gone reaches into their room.
        if let Some(line) = self.mark_at(event.position) {
            let focus = self.focus.clone();
            return window.defer(cx, move |window, cx| {
                focus.dispatch_action(&UndoChanges { line: Some(line) }, window, cx);
            });
        }
        if let Some(line) = self.screen.number_at(event.position) {
            return self.toggle_breakpoint(line, cx);
        }
        self.start_drag(event, cx);
        if event.modifiers == Modifiers::secondary_key(cx) && self.follows_end.is_none() {
            self.drag = None;
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| focus.dispatch_action(&GoToDefinition, window, cx));
        }
    }

    fn start_drag(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let lead = self.lead();
        let mut others = Vec::new();
        let mut origin = self.unit_at(event.position, event.click_count);
        if event.modifiers.alt {
            // Also with Shift, because many Linux desktops use Alt+click to move the window.
            others.extend(self.document.selections());
        } else if event.modifiers.shift {
            others.extend(self.document.selections().iter().filter(|selection| **selection != lead));
            origin = lead.anchor..lead.anchor;
        }
        let scrolling = cx.spawn(async move |editor, cx| {
            loop {
                cx.background_executor().timer(SCROLL_INTERVAL).await;
                if editor.update(cx, |editor, cx| editor.scroll_while_dragging(cx)).is_err() {
                    return; // The editor was closed.
                }
            }
        });
        let (clicks, pointer) = (event.click_count, event.position);
        self.drag = Some(Drag { others, origin, clicks, pointer, is_kept: false, _scrolling: scrolling });
        self.drag_to(event.position, cx);
    }

    pub(crate) fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !event.dragging() {
            self.let_go(cx); // The button may have been released where this window could not see it.
        }
        self.drag_thumb(event.position, cx);
        self.drag_to(event.position, cx);
    }

    pub(crate) fn mouse_released(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self.drag_to(event.position, cx); // The text can have scrolled since the mouse moved.
        self.let_go(cx);
    }

    /// Ends what the mouse does while its button is down.
    pub(crate) fn let_go(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        if self.held_thumb.take().is_some() {
            cx.notify(); // Its place and length are those of the text again.
        }
    }

    /// Makes the selection reach to the mouse.
    fn drag_to(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let is_wanted = |drag: &mut Drag| !(drag.is_kept && drag.pointer == pointer);
        let Some(mut drag) = self.drag.take_if(is_wanted) else { return };
        (drag.pointer, drag.is_kept) = (pointer, false);
        let unit = self.unit_at(pointer, drag.clicks);
        let selection = if unit.start < drag.origin.start {
            Selection { anchor: drag.origin.end, head: unit.start }
        } else {
            Selection { anchor: drag.origin.start, head: unit.end.max(drag.origin.end) }
        };
        let mut selections = drag.others.clone();
        selections.push(selection);
        self.select(selections);
        cx.notify();
        // Selections that touch have become one, so this looks for the one that the mouse is in.
        let reached = |other: &Selection| range_of(other).end >= selection.head;
        self.lead = self.document.selections().iter().position(reached).unwrap_or(0);
        self.drag = Some(drag);
    }

    /// Must be called when the letters get another size, before the text is measured with it. Beyond the edge, it goes on scrolling.
    pub(crate) fn keep_selection(&mut self) {
        if let Some(drag) = &mut self.drag {
            drag.is_kept |= beyond(drag.pointer, self.screen.area) == Point::default();
        }
    }

    /// Scrolls faster the further the mouse is beyond the edge. But if only the edge has moved, because the letters and the numbers of the
    /// lines have another size, the user has not gone there.
    fn scroll_while_dragging(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_ref().filter(|drag| !drag.is_kept) else { return };
        let (pointer, beyond) = (drag.pointer, beyond(drag.pointer, self.screen.area));
        if beyond != Point::default() {
            self.scroll_by(beyond.x, beyond.y);
            self.drag_to(pointer, cx);
        }
    }

    pub(crate) fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(self.screen.line_height);
        // Some systems turn the wheel sideways themselves while Shift is held.
        let sideways = event.modifiers.shift && delta.x == px(0.0);
        let (x, y) = if sideways { (delta.y, delta.x) } else { (delta.x, delta.y) };
        self.scroll_by(-x, -y);
        cx.notify();
    }

    /// Scrolls by a distance. The next drawing makes sure that it does not go past the end of the text.
    fn scroll_by(&mut self, x: Pixels, y: Pixels) {
        if let Some(drag) = &mut self.drag {
            drag.is_kept = false;
        }
        self.left += f64::from(x);
        self.top = self.below(self.top, f64::from(y / self.screen.line_height));
    }

    /// Returns what a click selects: a place between two characters, a word or a line.
    fn unit_at(&mut self, pointer: Point<Pixels>, clicks: usize) -> Range<usize> {
        let place = self.offset_at(pointer);
        let Some(row) = self.screen.row_at(pointer.y) else { return place..place };
        match clicks {
            1 => place..place,
            2 => {
                let character = row.line.character_at(pointer.x - self.screen.left_of(row));
                if character.is_empty() { place..place } else { self.word_at(row.start + character.start) }
            }
            _ => self.whole_line(row.number),
        }
    }

    /// Returns the place for a caret that is nearest to the mouse.
    pub(crate) fn offset_at(&self, pointer: Point<Pixels>) -> usize {
        let nearest = |row: &Row| row.nearest(pointer.x - self.screen.left_of(row));
        self.screen.row_at(pointer.y).map_or(0, nearest)
    }

    /// Returns the word around a character. Between two words this is the next one.
    fn word_at(&mut self, character: usize) -> Range<usize> {
        let before = self.document.selections().to_vec();
        self.select(vec![caret(character)]);
        self.document.move_selections(Motion::WordRight, false, None);
        self.document.move_selections(Motion::WordLeft, true, None);
        let word = range_of(&self.document.selections()[0]);
        self.select(before);
        word
    }
}

/// How far the mouse is beyond the edges of an area, to the right and downwards. That is how far to scroll while it stays there.
pub(crate) fn beyond(pointer: Point<Pixels>, area: Bounds<Pixels>) -> Point<Pixels> {
    let beyond = |place: Pixels, start: Pixels, end: Pixels| (place - end).max(px(0.0)) + (place - start).min(px(0.0));
    point(beyond(pointer.x, area.left(), area.right()), beyond(pointer.y, area.top(), area.bottom()))
}
