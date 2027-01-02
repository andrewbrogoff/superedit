//! The text being edited: positions, selections and edits.
//!
//! This crate is pure. It never touches files, windows or clocks, so every rule about text can be tested on its own.
//! The interface owns the text; the `protocol` crate borrows these types to talk about it.
//!
//! Offsets count UTF-8 bytes from the start of the document, because that is how Rust stores text.
//! [`Point`] is the other way to name a place, used when talking to language servers.
//!
//! Start at [`Buffer`], which is an open document. It is built from three files of small functions: `selection` keeps selections
//! apart, `motion` finds where the caret goes, and `history` makes changes and takes them back. `lines` adds commands on whole lines,
//! and `typing` what comes with a typed bracket.
//!
//! Four parts stand apart: [`Printed`] makes plain text of what a program prints, [`Pattern`] finds words in any text,
//! [`split_place`] reads places such as `main.rs:12`, and [`split_arguments`] reads the arguments of a program.

mod arguments;
mod buffer;
mod history;
mod lines;
mod motion;
mod place;
mod printed;
mod search;
mod selection;
mod typing;

pub use arguments::split_arguments;
pub use buffer::Buffer;
pub use lines::{CommentSigns, LineBreak};
pub use place::{place, split_place};
pub use printed::Printed;
pub use search::{Match, Pattern, Query, Twins};
pub use typing::{Companion, Typed};

use serde::{Deserialize, Serialize};
use std::ops::Range;

/// The largest document superedit opens or lets an edit create, in bytes (8 MiB).
pub const MAX_BYTES: usize = 8 << 20;

/// A place in a document, counted the way language servers count.
///
/// In `"a😀b"`, the `b` is at column 3: the emoji takes two UTF-16 units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Point {
    /// The line, starting at zero.
    pub line: u32,
    /// The column in UTF-16 units, starting at zero.
    pub utf16: u32,
}

/// Replaces a range of the document with new text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    /// The bytes to replace, as offsets into the document before the edit. Empty to insert only.
    pub range: Range<usize>,
    /// The text to put there. Empty to delete only.
    pub insert: String,
}

/// A stretch of selected text, or a plain caret when both ends are equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Where the selection began. It stays put while the user extends the selection.
    pub anchor: usize,
    /// Where the caret is. It may be before the anchor.
    pub head: usize,
}

/// One step in a document's life, with everything needed to do it again or take it back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// The document's version before this change.
    pub before: u64,
    /// The document's version after this change.
    pub after: u64,
    /// The edits, sorted by position. All offsets are into the document before the change.
    pub edits: Vec<Edit>,
    /// The text each edit replaced, in the same order as `edits`.
    pub removed: Vec<String>,
}

/// Whether an edit starts a new undo step or belongs to the previous one.
///
/// The caller decides, so this crate needs no clock to tell a typing burst from two separate edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// One undo takes back this edit alone.
    New,
    /// One undo takes back this edit together with the one before it.
    ///
    /// Typing and deleting at the carets still start a new step if, since the last edit, a caret was moved, something was
    /// undone or redone, or the document was saved. [`Buffer::edit`] and [`Buffer::replace`] always join, because the caller
    /// names the places: an input method moves the caret within the word it is composing, and the whole word must be one step.
    Join,
}

/// Why an edit or a selection was refused. The document is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// It reaches past the end of the document, or ends before it starts.
    OutOfBounds,
    /// It would cut a character in half.
    NotCharBoundary,
    /// Two edits touch the same text.
    Overlap,
    /// The document would grow beyond [`MAX_BYTES`].
    TooLarge,
}

/// A way to move the caret. A visible character is passed in one go, however many `char`s it has.
///
/// The caret can still be inside one: an input method may put it there, or an edit may join the characters around it.
/// Collapsing a selection at such a place leaves the caret there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// One visible character back.
    Left,
    /// One visible character forward.
    Right,
    /// One line up.
    Up,
    /// One line down.
    Down,
    /// To the start of this word or the previous one. A run of symbols, such as `+=`, counts as a word.
    /// It stops at the start of the line; from there, it goes to the end of the line above.
    WordLeft,
    /// To the end of this word or the next one. A run of symbols counts as a word.
    /// It stops at the end of the line; from there, it goes to the start of the line below.
    WordRight,
    /// To the first letter of the line. From there, and from the blanks before it, to the start of the line.
    LineStart,
    /// To the end of the line.
    LineEnd,
    /// Up by this many lines.
    PageUp(u32),
    /// Down by this many lines.
    PageDown(u32),
    /// To the start of the document.
    Start,
    /// To the end of the document.
    End,
}
