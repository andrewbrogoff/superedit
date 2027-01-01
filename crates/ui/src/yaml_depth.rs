//! Finds YAML whose lists and tables are too deep inside of each other for its grammar.
//!
//! The grammar notes each open level in a place of fixed size, and ends the whole program if there are more than 253. A single line with
//! 254 times `- ` is enough. So `highlight.rs` asks here first. This can count too many levels, but never too few.

/// Two levels can begin in the same column: a table, and a list that is the value of a key in it. We count them as one.
const MOST: usize = 120;

/// The grammar counts columns in 16 bits. Behind this one it starts again below zero, and takes deep levels for new ones.
const FURTHEST: usize = i16::MAX as usize;

pub fn is_too_deep(text: impl Iterator<Item = u8>) -> bool {
    // The columns where the open levels begin.
    let mut open = Vec::new();
    // Where the current piece of the line begins: behind the indentation, or behind the sign before it, as the `b` in `- a: b`.
    let mut piece = None;
    let (mut column, mut before) = (0, b' ');
    let mut is_comment = false;
    for byte in text {
        // A comment ends no level, wherever it begins.
        is_comment = !b"\r\n\0".contains(&byte) && (is_comment || byte == b'#' && piece.is_none());
        if is_comment {
            before = byte;
            continue;
        }
        let is_blank = b" \t\r\n\0".contains(&byte);
        if !is_blank && piece.is_none() {
            piece = Some(column);
            while open.pop_if(|last| *last > column).is_some() {}
        }
        // With a blank behind it, each of these signs begins a level. In a text it does not, but that is rare and does no harm.
        if is_blank
            && b"-?:".contains(&before)
            && let Some(start) = piece.take()
            && open.last() != Some(&start)
        {
            open.push(start);
            if open.len() > MOST {
                return true;
            }
        }
        before = byte;
        match byte {
            b'\r' | b'\n' => (column, piece) = (0, None),
            0x80..=0xBF => {} // The rest of a character.
            _ if column == FURTHEST => return true,
            _ => column += 1,
        }
    }
    false
}
