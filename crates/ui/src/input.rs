//! Typed characters, dead keys and input methods.
//!
//! The system does not send characters as keys. It asks the editor to put a text somewhere, through [`EntityInputHandler`].
//! With an input method, as used for Chinese or Japanese, or with a dead key such as `´`, there is first a *composition*: a
//! text that is already in the document, but underlined, and that is replaced until the user has made a choice.
//!
//! The system counts in UTF-16 units from the start of the document.
//!
//! Adapted from `examples/input.rs` of GPUI 0.3.0, which has one line of text and one caret.
//! Copyright 2022 - 2025 Zed Industries, Inc., Apache License 2.0; see `LICENSE-APACHE` in this crate.

use crate::editor::{Editor, Typed, range_of};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, point, size};
use std::ops::Range;
use text::{Buffer, Edit, Group, Selection};

impl Editor {
    /// Returns `None` for a range that is not in the document.
    fn bytes(&self, units: Range<usize>) -> Option<Range<usize>> {
        let bytes = self.document.utf16_to_offset(units.start)?..self.document.utf16_to_offset(units.end)?;
        (bytes.start <= bytes.end).then_some(bytes)
    }

    fn units(&self, bytes: Range<usize>) -> Option<Range<usize>> {
        Some(self.document.offset_to_utf16(bytes.start)?..self.document.offset_to_utf16(bytes.end)?)
    }

    /// Returns where the system wants its text: usually over the last state of the composition, or else at the carets.
    ///
    /// A Mac names a place when the user holds a key and picks an accent: the letter that was already typed.
    fn places(&self, named: Option<Range<usize>>) -> Vec<Range<usize>> {
        match named {
            Some(range) if !self.composing.contains(&range) => vec![range],
            _ if self.composing.is_empty() => self.document.selections().iter().map(range_of).collect(),
            _ => self.composing.clone(),
        }
    }

    /// Replaces some places with the same text, and returns where it is now.
    ///
    /// All of a composition is one undo step. If a part of it is refused, nothing of it stays.
    fn write(
        &mut self,
        places: Vec<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Range<usize>> {
        let group = if self.composing.is_empty() { Group::New } else { Group::Join };
        let edits = places.iter().map(|range| Edit { range: range.clone(), insert: text.into() }).collect();
        let change = self.document.edit(|buffer| buffer.replace(edits, group).ok());
        let mut written = Vec::new();
        if change.is_some() {
            let mut removed = 0;
            for place in places {
                let start = place.start - removed + written.len() * text.len();
                written.push(start..start + text.len());
                removed += place.len();
            }
        } else {
            self.cancel_composition(cx);
        }
        self.finish_single_edit(change, window, cx);
        written
    }

    /// Takes back everything that the composition wrote, also if it replaced a selection.
    fn cancel_composition(&mut self, cx: &mut Context<Self>) {
        if !self.composing.is_empty()
            && let Some(change) = self.document.edit(Buffer::cancel)
        {
            self.changed(change, cx);
        }
    }
}

impl EntityInputHandler for Editor {
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = &text.replace('\0', ""); // See `Buffer::with_line_endings`.
        let named = range.and_then(|units| self.bytes(units));
        if text.is_empty() && named.as_ref().is_none_or(|range| range.is_empty() || self.composing.contains(range)) {
            self.cancel_composition(cx);
        } else if self.composing.is_empty() && named.is_none() {
            self.type_sign(text, window, cx);
        } else {
            self.write(self.places(named), text, window, cx);
            cx.emit(if text.is_empty() { Typed::Deletion } else { Typed::Text });
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = &text.replace('\0', "");
        if text.is_empty() {
            return self.replace_text_in_range(range, text, window, cx); // There is nothing to mark.
        }
        let named = range.and_then(|units| self.bytes(units));
        let written = self.write(self.places(named), text, window, cx);
        let byte = |unit| units_to_bytes(text, unit);
        let selected = selected.map_or(text.len()..text.len(), |units| byte(units.start)..byte(units.end));
        let selections = written
            .iter()
            .map(|range| Selection { anchor: range.start + selected.start, head: range.start + selected.end });
        self.select(selections.collect());
        self.composing = written;
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let lead = self.lead.min(self.composing.len().saturating_sub(1));
        self.units(self.composing.get(lead)?.clone())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let lead = self.lead();
        Some(UTF16Selection { range: self.units(range_of(&lead))?, reversed: lead.head < lead.anchor })
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        self.document.slice(self.bytes(range)?)
    }

    /// Tells the input method where to show its list of choices. Right after an edit, that is where the text was drawn last.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.bytes(range)?;
        let start = self.screen.place_of(range.start)?;
        let end = self.screen.place_of(range.end).filter(|end| end.y == start.y).unwrap_or(start);
        Some(Bounds::new(point(start.x, start.y), size(end.x - start.x, self.screen.line_height)))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        if !self.is_drawn() {
            return None;
        }
        self.document.offset_to_utf16(self.offset_at(point))
    }
}

/// Turns a count of UTF-16 units in `text` into bytes. Past the end it is the end.
fn units_to_bytes(text: &str, units: usize) -> usize {
    let mut passed = 0;
    for (index, character) in text.char_indices() {
        if passed >= units {
            return index;
        }
        passed += character.len_utf16();
    }
    text.len()
}
