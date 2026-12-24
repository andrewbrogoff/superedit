//! Doing a change, taking it back, and making one change out of two. Undo and redo are built from these.
//!
//! Each function is separate and has no state, so that it can be tested, and later proved, on its own.

use crate::selection::normalize;
use crate::{Change, Edit, Selection};
use ropey::Rope;
use std::{iter::Peekable, ops::Range, slice::Iter};

/// One press of undo or redo.
pub(crate) struct Step {
    /// What the step did. Its `after` version also names the text that the step led to.
    pub change: Change,
    /// The selections to bring back when the step is undone.
    pub selections_before: Vec<Selection>,
    /// The selections to bring back when the step is redone.
    pub selections_after: Vec<Selection>,
}

/// Carries out sorted edits.
pub(crate) fn apply(text: &mut Rope, edits: &[Edit]) {
    // From the last to the first, so that the offsets of the edits still to do stay right.
    for edit in edits.iter().rev() {
        let start = text.byte_to_char(edit.range.start);
        let end = text.byte_to_char(edit.range.end);
        text.remove(start..end);
        text.insert(start, &edit.insert);
    }
}

/// Makes the change that takes `change` back.
pub(crate) fn invert(change: &Change) -> Change {
    let mut edits = Vec::with_capacity(change.edits.len());
    let mut removed = Vec::with_capacity(change.edits.len());
    let (mut bytes_added, mut bytes_removed) = (0, 0);
    for (edit, old) in change.edits.iter().zip(&change.removed) {
        // The earlier edits moved this one's text.
        let start = edit.range.start + bytes_added - bytes_removed;
        edits.push(Edit { range: start..start + edit.insert.len(), insert: old.clone() });
        removed.push(edit.insert.clone());
        bytes_added += edit.insert.len();
        bytes_removed += old.len();
    }
    Change { before: change.after, after: change.before, edits, removed }
}

/// Makes one change that does the same as `first` and then `second`. `middle` is the text between the two.
///
/// `first` taken back leads from `middle` to the old text, and `second` leads from `middle` to the new text.
/// So for each place in `middle` that either of them touches, both can tell us what its text was and what it became.
pub(crate) fn join(first: &Change, second: &Change, middle: &Rope) -> Change {
    let back = invert(first);
    let touched = back.edits.iter().chain(&second.edits).map(|edit| Selection::over(edit.range.clone())).collect();

    let mut to_old = back.edits.iter().peekable();
    let mut to_new = second.edits.iter().peekable();
    let mut edits = Vec::new();
    let mut removed = Vec::new();
    let (mut old_bytes, mut middle_bytes) = (0, 0);
    for place in normalize(touched) {
        let place = place.range();
        let old = rewrite(middle, place.clone(), &mut to_old);
        let new = rewrite(middle, place.clone(), &mut to_new);
        let start = place.start + old_bytes - middle_bytes;
        old_bytes += old.len();
        middle_bytes += place.len();
        edits.push(Edit { range: start..start + old.len(), insert: new });
        removed.push(old);
    }
    Change { before: first.before, after: second.after, edits, removed }
}

/// Returns one part of `text` as it is after the edits inside that part, and takes those edits from the list.
fn rewrite(text: &Rope, part: Range<usize>, edits: &mut Peekable<Iter<Edit>>) -> String {
    let mut result = String::new();
    let mut done = part.start;
    while let Some(edit) = edits.next_if(|edit| edit.range.end <= part.end) {
        result.extend(text.byte_slice(done..edit.range.start).chunks());
        result.push_str(&edit.insert);
        done = edit.range.end;
    }
    result.extend(text.byte_slice(done..part.end).chunks());
    result
}
