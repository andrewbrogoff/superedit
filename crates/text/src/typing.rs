//! Typing brackets and quotes, and what the editor does by itself with them.
//!
//! The interface knows the language, so it says for each selection what a typed sign does there. How that changes the text is
//! decided here, where it can be tested with any text and any carets.

use crate::buffer::check_size;
use crate::motion::previous;
use crate::{Buffer, Change, Edit, EditError, Group, Selection};
use std::mem;

/// What a typed sign does at one selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Typed {
    /// What comes with it.
    pub companion: Companion,
    /// The line whose indentation it gets. For a closing bracket with only blanks before it, and the line of its opening one.
    pub indentation_of: Option<usize>,
}

/// What comes with a typed sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Companion {
    /// Nothing. It is typed like any letter.
    Nothing,
    /// What closes it, behind the caret or the selected text.
    Closing(&'static str),
    /// The same sign is behind the caret already, or behind the blanks there, so the caret only steps over it.
    Itself,
}

/// Typing.
impl Buffer {
    /// Types a sign at every selection. `typed` says for each of them what it does there.
    ///
    /// With something that closes it, a selection stays, and both signs go around it. If the carets only step over signs, there is no
    /// edit, and nothing to undo. The only possible error is [`EditError::TooLarge`].
    pub fn type_sign(&mut self, sign: char, typed: &[Typed], group: Group) -> Result<Change, EditError> {
        let indentation = |typed: &Typed| typed.indentation_of.map_or(0..0, |line| self.indentation(line));
        // Checked before they are copied: many carets and an indentation of megabytes could need more memory than there is.
        check_size(typed.iter().map(|typed| indentation(typed).len()).sum())?;

        let mut edits: Vec<Edit> = Vec::with_capacity(typed.len());
        let mut selections = Vec::with_capacity(typed.len());
        let (mut added, mut removed, mut done) = (0, 0, 0);
        for (selection, typed) in self.selections().iter().zip(typed) {
            let mut range = selection.range();
            if range.start < done {
                continue; // The caret before it has gone over the same sign.
            }
            let closing = if let Companion::Closing(closing) = typed.companion { closing } else { "" };
            if !closing.is_empty() && !range.is_empty() {
                edits.push(Edit { range: range.start..range.start, insert: sign.into() });
                edits.push(Edit { range: range.end..range.end, insert: closing.into() });
                added += sign.len_utf8();
                let moved = |place| place + added - removed;
                selections.push(Selection { anchor: moved(selection.anchor), head: moved(selection.head) });
                added += closing.len();
                done = range.end;
                continue;
            }
            let is_itself = typed.companion == Companion::Itself;
            let is_blank = |next: &char| is_itself && (*next == ' ' || *next == '\t');
            let blanks = self.characters_after(range.end).take_while(is_blank).count();
            let is_there = is_itself && self.characters_after(range.end + blanks).next() == Some(sign);
            let mut stepped = if is_there { blanks + sign.len_utf8() } else { 0 };
            let end_before = mem::replace(&mut done, range.end + stepped);
            if typed.indentation_of.is_some() {
                // Another caret can be in the same blanks, or have gone over a sign in this line.
                range.start = self.indentation(self.text.byte_to_line(range.start)).start.max(end_before);
                if is_there {
                    range.end += blanks;
                    stepped -= blanks;
                }
            }
            let mut insert = self.text.byte_slice(indentation(typed)).to_string();
            if !is_there {
                insert.push(sign);
            }
            let caret = range.start + added - removed + insert.len() + stepped;
            selections.push(Selection { anchor: caret, head: caret });
            insert += closing;
            if is_there && self.text.byte_slice(range.clone()) == insert.as_str() {
                continue;
            }
            added += insert.len();
            removed += range.len();
            edits.push(Edit { range, insert });
        }
        self.type_and_select(edits, selections, group)
    }

    /// Presses Backspace: like [`Buffer::delete`] with [`Motion::Left`](crate::Motion::Left), with two additions.
    ///
    /// If there are only blanks before the caret, they get shorter by up to one `unit`, so that a whole number of units is left.
    /// And `closing_behind` says for a caret how many bytes behind it go too, because they close nothing but what is deleted.
    pub fn backspace(&mut self, unit: &str, closing_behind: impl Fn(&Self, usize) -> usize, group: Group) -> Change {
        self.delete_at_carets(group, |buffer, caret| {
            let line = buffer.text.byte_to_line(caret);
            let spaces = buffer.characters_before(caret).take_while(|before| *before == ' ').count();
            let start = if spaces > 0 && caret <= buffer.indentation(line).end {
                caret - ((spaces - 1) % unit.len().max(1) + 1)
            } else {
                previous(&buffer.text, caret)
            };
            start..caret + closing_behind(buffer, caret)
        })
    }
}
