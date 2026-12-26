//! Drawing only the part of a long line that is in view.
//!
//! A line can be as long as the document, and finding the place of each letter in megabytes takes seconds. So a line is cut into pieces of
//! [`PIECE`] bytes, and `drawing` lays out only those in view. A piece begins where the widths of all letters and words before it, added up,
//! lead to. So a letter has the same place whatever else is drawn.

use crate::drawing::plain_line;
use crate::line::{TAB_COLUMNS, column_width, tab_stop};
use gpui::{Pixels, Window};
use rustc_hash::FxHashMap;
use std::ops::Range;
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// How many bytes of a line are laid out at once. Most lines are shorter, so they are one piece.
const PIECE: usize = 4096;

/// So far back is looked for a place to cut. A line of nothing but flags would need all that is before.
const LONGEST: usize = 1000;

/// So many bytes of joined characters are measured as a whole. In more of them, such as a row of emoji, each visible character is.
const LONGEST_WORD: usize = 100;

/// How wide letters are that are not plain code, and words whose letters are joined, as far as that is known.
///
/// A line can have millions of them, for which the standard library's own map would take longer than a frame.
#[derive(Default)]
pub(crate) struct Widths(FxHashMap<String, f64>);

/// Where the pieces of a line are. Distances are not in [`Pixels`], whose precision ends at some millions of them.
pub(crate) struct Measured {
    line: Range<usize>,
    /// The offset of each piece, and how far it is from the start of the line. There is at least one.
    pieces: Vec<(usize, f64)>,
    pub width: f64,
}

/// Some neighbouring pieces of a line.
pub(crate) struct Part {
    pub bytes: Range<usize>,
    /// The last tab stop before the part, from the start of the line.
    pub left: f64,
    /// Where each piece starts, from the start of the part, and how far it is from `left`.
    pub cuts: Vec<(usize, Pixels)>,
    /// Whether the line has more text behind it.
    pub goes_on: bool,
}

impl Measured {
    pub fn has(&self, caret: usize) -> bool {
        self.line.contains(&caret) || caret == self.line.end
    }

    /// The pieces between two distances from the start of the line, but at least one.
    pub fn pieces_between(&self, view: Range<f64>) -> Range<usize> {
        let next = |distance: f64| self.pieces.partition_point(|(_, x)| *x <= distance);
        next(view.start) - 1..next(view.end.max(view.start))
    }

    /// The piece that a caret in this line is in.
    pub fn piece_at(&self, caret: usize) -> Range<usize> {
        let next = self.pieces.partition_point(|(start, _)| *start <= caret);
        next - 1..next
    }

    /// Finds out what to draw for some of the pieces.
    pub fn part(&self, pieces: Range<usize>, window: &Window) -> Part {
        let behind = self.pieces.get(pieces.end);
        let pieces = &self.pieces[pieces];
        let (start, x) = pieces[0];
        let left = x - x % f64::from(column_width(window) * TAB_COLUMNS);
        let cuts = pieces.iter().map(|(at, x)| (at - start, Pixels::from(x - left))).collect();
        Part { bytes: start..behind.map_or(self.line.end, |(end, _)| *end), left, cuts, goes_on: behind.is_some() }
    }
}

/// Finds a place at or before a byte where a line can be cut without a change to what is drawn.
fn cut_before(text: &str, at: usize) -> usize {
    let at = text.floor_char_boundary(at);
    let before = text.floor_char_boundary(at.saturating_sub(LONGEST));
    // A plain character is never joined with what is before it. Best is a letter: a piece that begins with an Arabic one would be drawn
    // from right to left.
    let near = &text.as_bytes()[before..at];
    let mut plain = [u8::is_ascii_alphabetic, u8::is_ascii].iter().filter_map(|kind| near.iter().rposition(kind));
    if let Some(plain) = plain.next() {
        return before + plain;
    }
    let text = &text[before..];
    let mut cursor = GraphemeCursor::new(at - before, text.len(), true);
    if cursor.is_boundary(text, 0) == Ok(true) {
        at
    } else {
        before + cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
    }
}

/// Whether others beside a character can change its width, such as the letters of an Arabic word, or the emoji that together are a family.
/// Those of European languages, Chinese, Japanese and Korean are as wide as alone, or have no width.
fn is_joined(character: char) -> bool {
    !matches!(character, ..'\u{590}' | '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7ff}' | '\u{20000}'..='\u{3ffff}')
}

impl Widths {
    /// Finds the pieces of a line that starts at an offset. This takes some milliseconds if it is as long as a document can be.
    pub fn measure(&mut self, text: &str, start: usize, window: &Window) -> Measured {
        // An empty line has a piece too.
        let cuts = (0..text.len().max(1)).step_by(PIECE).map(|at| cut_before(text, at));
        let ends = cuts.clone().skip(1).chain([text.len()]);
        let mut width = 0.0;
        let mut pieces = Vec::new();
        for (from, to) in cuts.zip(ends) {
            pieces.push((start + from, width));
            width = self.end_of(&text[from..to], width, window);
        }
        Measured { line: start..start + text.len(), pieces, width }
    }

    /// Returns where a text ends that starts at a distance from the start of its line.
    fn end_of(&mut self, text: &str, start: f64, window: &Window) -> f64 {
        let column = column_width(window);
        let width = f64::from(column);
        // Counting all of them is faster than stopping at the first other one.
        let plain = text.bytes().filter(|byte| matches!(byte, b' '..=b'~')).count();
        if plain == text.len() {
            return start + width * plain as f64;
        }
        let mut x = start;
        let mut rest = text.chars();
        while let Some(character) = rest.next() {
            x = match character {
                ' '..='~' => x + width,
                '\t' => tab_stop(x, column),
                _ => {
                    let from = text.len() - rest.as_str().len() - character.len_utf8();
                    let next = rest.as_str();
                    let behind = if is_joined(character) { next.trim_start_matches(is_joined) } else { next };
                    rest = behind.chars();
                    let word = &text[from..text.len() - behind.len()];
                    x + match word.len() {
                        ..=LONGEST_WORD => self.width_of_word(word, window),
                        _ => word.graphemes(true).map(|part| self.width_of_word(part, window)).sum(),
                    }
                }
            };
        }
        x
    }

    fn width_of_word(&mut self, word: &str, window: &Window) -> f64 {
        if let Some(width) = self.0.get(word) {
            return *width;
        }
        let width = plain_line(word, 0, window).width().into();
        self.0.insert(word.into(), width);
        width
    }
}
