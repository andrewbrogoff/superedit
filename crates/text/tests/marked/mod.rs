//! A short way to write down a text with its carets, for the tests of whole lines and of typing.
//!
//! `|` is a caret, and `[` and `|` or `|` and `]` are around a selection.

use proptest::prelude::*;
use text::{Buffer, Selection};

/// Reads such a text.
pub fn read(marked: &str) -> Buffer {
    let mut text = String::new();
    let mut selections: Vec<Selection> = Vec::new();
    let mut anchor = None;
    for character in marked.chars() {
        let here = text.len();
        match character {
            '[' => anchor = Some(here),
            ']' => selections.last_mut().unwrap().anchor = here,
            '|' => selections.push(Selection { anchor: anchor.take().unwrap_or(here), head: here }),
            other => text.push(other),
        }
    }
    let mut buffer = Buffer::new(&text).unwrap();
    buffer.set_selections(selections).unwrap();
    buffer
}

/// Writes the text with its carets.
pub fn write(buffer: &Buffer) -> String {
    let mut marked = buffer.text();
    for Selection { anchor, head } in buffer.selections().iter().rev() {
        if anchor > head {
            marked.insert(*anchor, ']');
        }
        marked.insert(*head, '|');
        if anchor < head {
            marked.insert(*anchor, '[');
        }
    }
    marked
}

/// A document with a few carets and selections. Its lines end with `ending`, or with either of LF and CR LF.
pub fn documents() -> impl Strategy<Value = String> {
    let line =
        prop::sample::select(vec!["", "a", "  b", "\tcé", "    // d", "/// e", "/* f */", " ", "g 😀 h", "  // "]);
    let ending = prop::sample::select(vec![["\n", "\n"], ["\r\n", "\r\n"], ["\r", "\r"], ["\n", "\r\n"]]);
    let lines = prop::collection::vec((line, any::<bool>()), 1..12);
    let places = prop::collection::vec(any::<[prop::sample::Index; 2]>(), 1..5);
    (lines, ending, places, any::<bool>()).prop_map(|(lines, endings, places, only_carets)| {
        let count = lines.len();
        let ended = |(index, (line, which)): (usize, (&str, bool))| {
            [line, if index + 1 < count { endings[usize::from(which)] } else { "" }].concat()
        };
        let text: String = lines.into_iter().enumerate().map(ended).collect();
        let mut buffer = Buffer::new(&text).unwrap();
        let selections = places.into_iter().map(|ends| {
            let [anchor, head] = ends.map(|end| text.floor_char_boundary(end.index(text.len() + 1)));
            Selection { anchor: if only_carets { head } else { anchor }, head }
        });
        buffer.set_selections(selections.collect()).unwrap();
        write(&buffer)
    })
}
