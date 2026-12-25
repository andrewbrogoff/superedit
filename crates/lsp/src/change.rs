//! Where a place in an older text of a document is now.
//!
//! Some problems are about the saved text, because the tool that found them reads the disk, such as rustc for rust-analyzer. The user
//! has often typed on by then. The backend sends us only whole texts, so a [`Change`] is found by comparing two of them.

use protocol::Diagnostic;
use text::{Buffer, Point};

/// What differs between two texts of a document: everything from `start` to `old_end` became what is from `start` to `new_end`.
pub(crate) struct Change {
    start: Point,
    old_end: Point,
    new_end: Point,
}

impl Change {
    /// Returns `None` if the texts are the same.
    pub fn between(old: &str, new: &str) -> Option<Self> {
        if old == new {
            return None;
        }
        let same = |(a, b): &(char, char)| a == b;
        let start = old.chars().zip(new.chars()).take_while(same).map(|(character, _)| character.len_utf8()).sum();
        let behind = old[start..].chars().rev().zip(new[start..].chars().rev());
        let behind: usize = behind.take_while(same).map(|(character, _)| character.len_utf8()).sum();
        let point = |text: &str, offset| Buffer::new(text).ok()?.point(offset);
        Some(Self {
            start: point(old, start)?,
            old_end: point(old, old.len() - behind)?,
            new_end: point(new, new.len() - behind)?,
        })
    }

    /// Moves a problem along with its text. Returns `None` if its text was replaced.
    fn follow(&self, problem: Diagnostic) -> Option<Diagnostic> {
        if self.start <= problem.start && problem.end <= self.old_end {
            return None;
        }
        // What was typed right beside a problem does not belong to it.
        let start = if problem.start < self.start { problem.start } else { self.moved(problem.start) };
        let end = if problem.end <= self.start {
            problem.end
        } else if problem.end < self.old_end {
            self.start
        } else {
            self.moved(problem.end)
        };
        Some(Diagnostic { start, end, ..problem })
    }

    /// Where a place is that is not before the change. The server can name any place, also one that no text has.
    fn moved(&self, place: Point) -> Point {
        let Self { old_end, new_end, .. } = *self;
        if place <= old_end {
            return new_end;
        }
        let line = (place.line - old_end.line).saturating_add(new_end.line);
        let is_same_line = place.line == old_end.line;
        let utf16 =
            if is_same_line { (place.utf16 - old_end.utf16).saturating_add(new_end.utf16) } else { place.utf16 };
        Point { line, utf16 }
    }
}

/// Moves problems along with their texts through all changes, and leaves out those whose text was replaced.
pub(crate) fn follow<'a>(
    changes: impl Iterator<Item = &'a Change> + Clone,
    problems: impl IntoIterator<Item = Diagnostic>,
) -> Vec<Diagnostic> {
    let follow_all = |problem| changes.clone().try_fold(problem, |problem, change| change.follow(problem));
    problems.into_iter().filter_map(follow_all).collect()
}
