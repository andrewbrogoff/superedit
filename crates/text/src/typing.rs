//! Typing brackets and quotes, and what the editor does by itself with them.
//!
//! The interface knows the language, so it says for each selection what should come with the typed sign. How that changes the text is
//! decided here, where it can be tested with any text and any carets.
//!
//! A closing sign that came by itself must not be in the way of a user who types it. So typing it again only steps over it. That
//! holds as long as the caret stays between the two signs, and never for a sign that somebody else has put there: whoever comes back
//! later and types a bracket wants one more. [`Buffer`] remembers these signs in `pairs`.

use crate::buffer::check_size;
use crate::motion::previous;
use crate::selection::follow;
use crate::{Buffer, Change, Edit, EditError, Group, Selection};

/// What comes with a typed sign at one selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Companion {
    /// Nothing. It is typed like any letter.
    Nothing,
    /// What closes it, behind the caret or the selected text. Each character of it is one byte.
    Closing(&'static str),
    /// There are only blanks before it, and it moves to the indentation of this line. For a closing bracket and the line of its
    /// opening one.
    IndentationOf(usize),
}

/// Typing.
impl Buffer {
    /// Types a sign at every selection. `companions` says for each of them what comes with it.
    ///
    /// With something that closes it, a selection stays, and both signs go around it. In front of the same sign that came by itself,
    /// a caret only steps over that one. The only possible error is [`EditError::TooLarge`].
    pub fn type_sign(&mut self, sign: char, companions: &[Companion], group: Group) -> Result<Change, EditError> {
        let indentation = |companion: &Companion| match companion {
            Companion::IndentationOf(line) => self.indentation(*line),
            _ => 0..0,
        };
        // Checked before they are copied: many carets and an indentation of megabytes could need more memory than there is.
        check_size(companions.iter().map(|companion| indentation(companion).len()).sum())?;

        let mut edits: Vec<Edit> = Vec::with_capacity(companions.len());
        let mut selections = Vec::with_capacity(companions.len());
        let mut pairs = Vec::new();
        let (mut added, mut removed) = (0, 0);
        for (selection, companion) in self.selections().iter().zip(companions) {
            let mut range = selection.range();
            let mut behind = "";
            match companion {
                _ if range.is_empty() && self.is_before_own(sign, range.start) => range.end += sign.len_utf8(),
                Companion::Closing(closing) if range.is_empty() => behind = closing,
                Companion::Closing(closing) => {
                    edits.push(Edit { range: range.start..range.start, insert: sign.into() });
                    edits.push(Edit { range: range.end..range.end, insert: (*closing).into() });
                    added += sign.len_utf8();
                    let moved = |place| place + added - removed;
                    selections.push(Selection { anchor: moved(selection.anchor), head: moved(selection.head) });
                    added += closing.len();
                    continue;
                }
                Companion::IndentationOf(_) => {
                    // Another caret can be in the same blanks.
                    let end_before = edits.last().map_or(0, |edit| edit.range.end);
                    range.start = self.indentation(self.text.byte_to_line(range.start)).start.max(end_before);
                }
                Companion::Nothing => {}
            }
            let insert = format!("{}{sign}{behind}", self.text.byte_slice(indentation(companion)));
            added += insert.len();
            let caret = range.start + added - removed - behind.len();
            selections.push(Selection { anchor: caret, head: caret });
            pairs.extend((0..behind.len()).map(|index| (caret + index, caret - sign.len_utf8())));
            removed += range.len();
            edits.push(Edit { range, insert });
        }
        let change = self.type_and_select(edits, selections, group)?;
        self.pairs.extend(pairs);
        Ok(change)
    }

    /// Presses Backspace: like [`Buffer::delete`] with [`Motion::Left`](crate::Motion::Left), but between two signs that belong together, both go.
    ///
    /// They do if the second one came by itself, or if `is_empty_pair` says so for the place between them.
    pub fn backspace(&mut self, is_empty_pair: impl Fn(&Self, usize) -> bool, group: Group) -> Change {
        self.delete_at_carets(group, |buffer, caret| {
            // Three quotes in a row can have come at once.
            let own = (caret..)
                .take_while(|closing| buffer.pairs.get(closing).is_some_and(|opening| opening + 1 == caret))
                .count();
            let behind = if own == 0 && is_empty_pair(buffer, caret) { 1 } else { own };
            previous(&buffer.text, caret)..caret + behind
        })
    }
}

/// The closing signs that came by themselves.
impl Buffer {
    /// Whether this sign is right behind the caret and came by itself. Behind a `\\`, a sign closes nothing.
    fn is_before_own(&self, sign: char, caret: usize) -> bool {
        self.pairs.contains_key(&caret)
            && self.characters_after(caret).next() == Some(sign)
            && self.characters_before(caret).take_while(|before| *before == '\\').count() % 2 == 0
    }

    /// Lets them follow an edit. If it replaces one of the two signs, they are no longer a pair.
    pub(crate) fn move_pairs(&mut self, edits: &[Edit]) {
        let is_kept = |place: &usize| {
            let next = edits.partition_point(|edit| edit.range.end <= *place);
            edits.get(next).is_none_or(|edit| *place < edit.range.start)
        };
        self.pairs.retain(|closing, opening| is_kept(closing) && is_kept(opening));
        let mut places: Vec<_> = self.pairs.iter().flat_map(|(closing, opening)| [*closing, *opening]).collect();
        places.sort_unstable();
        let moved = follow(&places.iter().map(|place| Selection::over(*place..*place)).collect::<Vec<_>>(), edits);
        let moved = |old: &usize| moved[places.partition_point(|place| place < old)].head;
        self.pairs = self.pairs.iter().map(|(closing, opening)| (moved(closing), moved(opening))).collect();
    }

    /// Forgets those that no caret is in front of any more.
    pub(crate) fn keep_pairs_with_carets(&mut self) {
        let mut pairs = std::mem::take(&mut self.pairs);
        pairs.retain(|closing, opening| {
            let next = self.selections().partition_point(|one| one.head <= *opening);
            self.selections().get(next).is_some_and(|one| one.head <= *closing)
        });
        self.pairs = pairs;
    }
}
