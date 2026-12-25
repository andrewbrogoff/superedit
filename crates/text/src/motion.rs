//! Where the caret goes: by visible character, by word, by line, and to the same column of another line.
//!
//! What a user sees as one character can be several `char`s, such as an `e` with a separate accent, a family emoji, or CR LF.
//! The Unicode standard calls that a grapheme. Every motion here stops only between graphemes.

use crate::Motion;
use ropey::Rope;
use std::ops::Range;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

/// What a line can be indented with.
pub(crate) const BLANK: [char; 2] = [' ', '\t'];

/// Returns where `motion` leads from the offset `from`. `column` is the column that vertical motions aim for.
pub(crate) fn destination(text: &Rope, from: usize, motion: Motion, column: usize) -> usize {
    let line = text.byte_to_line(from);
    let last = text.len_lines() - 1;
    match motion {
        Motion::Left => previous(text, from),
        Motion::Right => next(text, from),
        Motion::WordLeft => past_word(text, from, GraphemeCursor::prev_boundary),
        Motion::WordRight => past_word(text, from, GraphemeCursor::next_boundary),
        Motion::LineStart => {
            let start = text.line_to_byte(line);
            // An accent behind the last blank makes one visible character with it.
            let first = in_column(text, line, end_of_blanks(text, line) - start);
            // A line of blanks has no letter to go to.
            if from > first || from == start && first < line_end(text, line) { first } else { start }
        }
        Motion::LineEnd => line_end(text, line),
        Motion::Start => 0,
        Motion::End => text.len_bytes(),
        Motion::Up | Motion::PageUp(_) if line == 0 => 0,
        Motion::Down | Motion::PageDown(_) if line == last => text.len_bytes(),
        Motion::Up => in_column(text, line - 1, column),
        Motion::Down => in_column(text, line + 1, column),
        Motion::PageUp(lines) => in_column(text, line.saturating_sub(lines as usize), column),
        Motion::PageDown(lines) => in_column(text, line.saturating_add(lines as usize).min(last), column),
    }
}

/// Counts the `char`s between the start of the line and `offset`.
///
/// Visible characters would be more exact, but counting them means reading the line, and a line can be 8 MiB long.
pub(crate) fn column(text: &Rope, offset: usize) -> usize {
    text.byte_to_char(offset) - text.line_to_char(text.byte_to_line(offset))
}

/// Returns the place in `line` that is `column` `char`s from its start, or the end of a shorter line.
fn in_column(text: &Rope, line: usize, column: usize) -> usize {
    let end = line_end(text, line);
    let wanted = text.line_to_char(line) + column;
    if wanted >= text.byte_to_char(end) {
        return end;
    }
    // If this is inside a visible character, going forward and back leads to its start.
    previous(text, next(text, text.char_to_byte(wanted)))
}

/// Returns the end of the blanks that a line starts with.
pub(crate) fn end_of_blanks(text: &Rope, line: usize) -> usize {
    let start = text.line_to_byte(line);
    start + text.chars_at(text.line_to_char(line)).take_while(|character| BLANK.contains(character)).count()
}

/// Returns the end of a line, before its line ending.
pub(crate) fn line_end(text: &Rope, line: usize) -> usize {
    if line + 1 == text.len_lines() {
        return text.len_bytes();
    }
    outside_crlf(text, text.line_to_byte(line + 1) - 1)
}

/// Moves a place between CR and LF to before the CR. Together they are one line ending, so a caret must not split them.
pub(crate) fn outside_crlf(text: &Rope, offset: usize) -> usize {
    let splits = offset > 0 && text.get_byte(offset - 1) == Some(b'\r') && text.get_byte(offset) == Some(b'\n');
    if splits { offset - 1 } else { offset }
}

/// What a word motion tells apart.
#[derive(PartialEq)]
enum Kind {
    Space,
    LineBreak,
    Word,
    Symbol,
}

fn kind(character: char) -> Kind {
    match character {
        '\r' | '\n' => Kind::LineBreak,
        '_' => Kind::Word,
        _ if character.is_whitespace() => Kind::Space,
        _ if character.is_alphanumeric() => Kind::Word,
        _ => Kind::Symbol,
    }
}

/// Goes past any spaces and then one word, or one run of symbols such as `+=`, in the direction of `search`.
///
/// It stops at the edge of a line. From there, it goes past the line break and no further.
fn past_word(text: &Rope, from: usize, search: Search) -> usize {
    // One cursor for the whole way: a new one would count a long row of flags from its start again at each of them.
    let mut cursor = cursor_at(text, from);
    let mut at = from;
    let mut passing = Kind::Space;
    loop {
        let beyond = boundary(text, &mut cursor, search);
        if beyond == at {
            return at;
        }
        let kind = kind(text.char(text.byte_to_char(at.min(beyond))));
        if kind == Kind::LineBreak {
            return if at == from { beyond } else { at };
        }
        if passing != Kind::Space && passing != kind {
            return at;
        }
        passing = kind;
        at = beyond;
    }
}

/// Returns the word that touches `from`, or an empty range if none does.
pub(crate) fn word(text: &Rope, from: usize) -> Range<usize> {
    // A word can be megabytes long, such as data in one line. So this passes plain letters without asking for visible characters:
    // two ASCII characters are never one, except for CR LF.
    let is_plain = |pair: &(u8, u8)| (pair.0.is_ascii_alphanumeric() || pair.0 == b'_') && pair.1.is_ascii();
    let mut start = from;
    loop {
        let bytes = || text.bytes_at(start).reversed();
        start -= bytes().zip(bytes().skip(1)).take_while(is_plain).count();
        let beyond = previous(text, start);
        if beyond == start || !starts_like_a_word(text, beyond) {
            break;
        }
        start = beyond;
    }
    let mut end = from;
    loop {
        let bytes = || text.bytes_at(end);
        end += bytes().zip(bytes().skip(1)).take_while(is_plain).count();
        if !starts_like_a_word(text, end) {
            break;
        }
        end = next(text, end);
    }
    start..end
}

/// Whether a place is a whole word, if its text is one elsewhere. This looks only at what is beside it.
pub(crate) fn is_whole_word(text: &Rope, place: &Range<usize>) -> bool {
    let before = previous(text, place.start);
    let goes_on_before = before < place.start && starts_like_a_word(text, before);
    // An accent may follow, which belongs to the last letter.
    let ends_here = next(text, previous(text, place.end)) == place.end;
    !goes_on_before && ends_here && !starts_like_a_word(text, place.end)
}

fn starts_like_a_word(text: &Rope, at: usize) -> bool {
    at < text.len_bytes() && kind(text.char(text.byte_to_char(at))) == Kind::Word
}

/// Returns the end of the visible character after `from`, or `from` itself at the end of the text.
fn next(text: &Rope, from: usize) -> usize {
    boundary(text, &mut cursor_at(text, from), GraphemeCursor::next_boundary)
}

/// Returns the start of the visible character before `from`, or `from` itself at the start of the text.
pub(crate) fn previous(text: &Rope, from: usize) -> usize {
    boundary(text, &mut cursor_at(text, from), GraphemeCursor::prev_boundary)
}

fn cursor_at(text: &Rope, from: usize) -> GraphemeCursor {
    GraphemeCursor::new(from, text.len_bytes(), true)
}

type Search = fn(&mut GraphemeCursor, &str, usize) -> Result<Option<usize>, GraphemeIncomplete>;

/// Runs one search of the Unicode library, which asks for the pieces of text it needs one at a time.
fn boundary(text: &Rope, cursor: &mut GraphemeCursor, search: Search) -> usize {
    let from = cursor.cur_cursor();
    let (mut piece, mut start, _, _) = text.chunk_at_byte(from);
    loop {
        let wanted = match search(cursor, piece, start) {
            Ok(found) => return found.unwrap_or(from),
            Err(GraphemeIncomplete::NextChunk) => start + piece.len(),
            Err(GraphemeIncomplete::PrevChunk) => start - 1,
            Err(GraphemeIncomplete::PreContext(end)) => {
                let (context, context_start, _, _) = text.chunk_at_byte(end - 1);
                cursor.provide_context(context, context_start);
                continue;
            }
            Err(GraphemeIncomplete::InvalidOffset) => unreachable!("the piece always holds the cursor"),
        };
        (piece, start, _, _) = text.chunk_at_byte(wanted);
    }
}
