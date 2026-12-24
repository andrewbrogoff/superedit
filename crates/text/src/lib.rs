//! The text being edited: positions, selections and edits.
//!
//! This crate is pure. It never touches files, windows or clocks, so every rule about text can be tested on its own.
//! The interface owns the text; the `protocol` crate borrows these types to talk about it.
//!
//! Offsets count UTF-8 bytes from the start of the document, because that is how Rust stores text.
//! [`Point`] is the other way to name a place, used when talking to language servers.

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    Join,
}

/// Why an edit or a selection was refused. The document is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// It reaches past the end of the document.
    OutOfBounds,
    /// It would cut a character in half.
    NotCharBoundary,
    /// Two edits touch the same text.
    Overlap,
    /// The document would grow beyond [`MAX_BYTES`].
    TooLarge,
}

/// A way to move the caret.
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
    /// To the start of this word or the previous one.
    WordLeft,
    /// To the end of this word or the next one.
    WordRight,
    /// To the start of the line.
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
