//! Typing a bracket, and what the editor does by itself with it.
//!
//! The interface knows the language, so it says for each selection what should come with the bracket. How that changes the text is
//! decided here, where it can be tested with any text and any carets.

use crate::buffer::check_size;
use crate::{Buffer, Change, Edit, EditError, Group};

/// What comes with a typed sign at one selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Companion {
    /// Nothing. It is typed like any letter.
    Nothing,
    /// There are only blanks before it, and it moves to the indentation of this line. For a closing bracket and the line of its
    /// opening one.
    IndentationOf(usize),
}

impl Buffer {
    /// Types a sign at every selection. `companions` says for each of them what comes with it.
    /// The only possible error is [`EditError::TooLarge`].
    pub fn type_sign(&mut self, sign: char, companions: &[Companion], group: Group) -> Result<Change, EditError> {
        let indentation = |companion: &Companion| match companion {
            Companion::Nothing => 0..0,
            Companion::IndentationOf(line) => self.indentation(*line),
        };
        // Checked before they are copied: many carets and an indentation of megabytes could need more memory than there is.
        check_size(companions.iter().map(|companion| indentation(companion).len()).sum())?;

        let mut edits: Vec<Edit> = Vec::with_capacity(companions.len());
        for (selection, companion) in self.selections().iter().zip(companions) {
            let mut range = selection.range();
            if *companion != Companion::Nothing {
                // Another caret can be in the same blanks.
                let end_before = edits.last().map_or(0, |edit| edit.range.end);
                range.start = self.indentation(self.text.byte_to_line(range.start)).start.max(end_before);
            }
            let insert = format!("{}{sign}", self.text.byte_slice(indentation(companion)));
            edits.push(Edit { range, insert });
        }
        let edits = self.check_edits(edits)?;
        Ok(self.type_over(edits, group))
    }
}
