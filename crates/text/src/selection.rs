//! Rules for a set of selections: they stay sorted and apart, and they follow the text when it is edited.
//!
//! [`Buffer`](crate::Buffer) runs these after every change. They are plain functions on numbers and know nothing about the text itself.

use crate::{Edit, Selection};
use std::ops::Range;

impl Selection {
    /// Selects a range, with the caret at its end.
    pub(crate) fn over(range: Range<usize>) -> Self {
        Self { anchor: range.start, head: range.end }
    }

    /// The selected bytes, whichever way they were selected.
    pub(crate) fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// Selects a new range in the same direction as this selection.
    pub(crate) fn with_range(&self, range: Range<usize>) -> Self {
        if self.head < self.anchor { Self { anchor: range.end, head: range.start } } else { Self::over(range) }
    }
}

/// Sorts selections and merges those that overlap or touch, so that every place is covered at most once.
///
/// Two carets in the same place become one. A merged selection keeps the caret at the end if both parts had it there.
pub(crate) fn normalize(mut selections: Vec<Selection>) -> Vec<Selection> {
    selections.sort_by_key(|selection| selection.range().start);
    let mut apart: Vec<Selection> = Vec::with_capacity(selections.len());
    for next in selections {
        match apart.last_mut() {
            Some(last) if next.range().start <= last.range().end => {
                let whole = last.range().start..last.range().end.max(next.range().end);
                let backward = if next.head < next.anchor { next } else { *last };
                *last = backward.with_range(whole);
            }
            _ => apart.push(next),
        }
    }
    apart
}

/// Works out where selections end up after some edits. Both lists must be sorted.
///
/// A place touching the end of an edit moves behind the inserted text. But what is inserted right behind selected text becomes selected
/// only if `grows` says so, because the next letter would replace it too. A place inside replaced text keeps its distance from the
/// start of the edit, as far as the new text reaches, so reloading a whole file leaves the caret about where it was.
pub(crate) fn follow(selections: &[Selection], edits: &[Edit], grows: bool) -> Vec<Selection> {
    let mut edits = edits.iter().peekable();
    let (mut added, mut removed) = (0, 0);
    // Each call must ask for a place at or after the previous one, because passed edits are not looked at again.
    let mut new_place = |old: usize, is_end: bool| {
        let is_before = |edit: &&Edit| edit.range.end <= old && !(is_end && !grows && edit.range.start == old);
        while let Some(edit) = edits.next_if(is_before) {
            added += edit.insert.len();
            removed += edit.range.len();
        }
        let next_edit = edits.peek().filter(|edit| edit.range.contains(&old));
        let start = next_edit.map_or(old, |edit| edit.range.start);
        let kept = next_edit.map_or(0, |edit| edit.insert.floor_char_boundary(old - start));
        start + added - removed + kept
    };
    let mut moved = Vec::with_capacity(selections.len());
    for selection in selections {
        let start = new_place(selection.range().start, false);
        // At a caret, the call above has passed what is inserted there.
        let end = new_place(selection.range().end, true);
        moved.push(selection.with_range(start..end));
    }
    moved
}
