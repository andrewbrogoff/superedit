//! What a user does while a journal is kept: typing, deleting, undo and redo, with one caret or several.

use journal::{Document, Journals};
use text::{Buffer, Change, Group, Motion, Selection};

/// Texts whose JSON is longer than they are, or whose characters take several bytes.
const PIECES: [&str; 8] = ["a", "word ", "\n", "\r\n", "\"\\", "é", "👨‍👩‍👧", "\0\u{2028}"];

/// The document of these tests. Only its text matters to most of them.
pub fn document(text: String) -> Document<u64> {
    Document { folder: "/project".into(), path: Some("/project/main.rs".into()), stamp: Some(7), text }
}

/// Waits until everything so far is written, because looking for journals begins with that. Without it, a test could look at a file
/// before there is one.
pub fn let_write(journals: &Journals) {
    journals.recover::<u64>("/no such project").unwrap();
}

/// Does one thing to the text, chosen by two numbers. Returns the change, unless there was nothing to do.
pub fn act(buffer: &mut Buffer, action: u8, detail: u8) -> Option<Change> {
    let detail = usize::from(detail);
    let change = match action % 8 {
        0..3 => buffer.insert(PIECES[detail % PIECES.len()], Group::Join).unwrap(),
        3 => {
            let text = buffer.text();
            let places = (0..=text.len()).step_by(1 + detail).take(5).map(|place| text.floor_char_boundary(place));
            buffer.set_selections(places.map(|place| Selection { anchor: place, head: place }).collect()).unwrap();
            buffer.insert(PIECES[detail % PIECES.len()], Group::New).unwrap()
        }
        4 => buffer.delete(Motion::WordLeft, Group::New),
        5 => buffer.delete(Motion::Right, Group::Join),
        6 => buffer.undo()?,
        _ => buffer.redo()?,
    };
    (!change.edits.is_empty()).then_some(change)
}
