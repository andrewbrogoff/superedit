//! Drawing only the part of a long line that is in view.
//!
//! A line can be as long as the document, and finding the place of each letter in megabytes takes seconds. So a line is cut into pieces of
//! [`PIECE`] bytes, and `drawing` lays out only those in view. A piece begins where the widths of all letters and words before it, added up,
//! lead to. So a letter has the same place whatever else is drawn.

use crate::drawing::plain_line;
use crate::line::{column_width, tab_stop};
use gpui::{Pixels, Window};
use rustc_hash::FxHashMap;
use std::hash::BuildHasher;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// How many bytes of a line are laid out at once. Most lines are shorter, so they are one piece.
const PIECE: usize = 4096;

/// So far back is looked for a plain character to cut before.
const LONGEST: usize = 1000;

/// So many bytes of joined characters are measured as a whole. In more of them, each one is, see [`Widths::width_of_many`].
const LONGEST_WORD: usize = 100;

/// Per editor. Each key comes from at most one piece, even for a grapheme with thousands of accents.
const MOST_WIDTHS: usize = 4096;

/// How wide letters are that are not plain code, and words whose letters are joined, as far as that is known.
///
/// A line can have millions of them, for which the standard library's own map would take longer than a frame.
#[derive(Default)]
pub(crate) struct Widths {
    measured: FxHashMap<Rc<str>, f64>,
    words: Vec<Rc<str>>,
}

/// Where the pieces of a line are. Distances are not in [`Pixels`], whose precision ends at some millions of them.
pub(crate) struct Measured {
    line: Range<usize>,
    /// The offset of each piece, and how far it is from the start of the line. There is at least one.
    pieces: Vec<(usize, f64)>,
    /// The columns from one tab stop to the next.
    tab: u8,
    pub width: f64,
}

/// Some neighbouring pieces of a line.
pub(crate) struct Part {
    pub bytes: Range<usize>,
    /// The last tab stop before the part, from the start of the line.
    pub left: f64,
    /// Where each piece starts, from the start of the part, and how far it is from `left`.
    pub cuts: Vec<(usize, Pixels)>,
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
        let left = x - x % f64::from(column_width(window) * f32::from(self.tab));
        let cuts = pieces.iter().map(|(at, x)| (at - start, Pixels::from(x - left))).collect();
        Part { bytes: start..behind.map_or(self.line.end, |(end, _)| *end), left, cuts }
    }
}

/// Only a single grapheme can exceed the limit. Use the same sign for measuring and drawing it.
pub(crate) fn shown(piece: &str) -> &str {
    if piece.len() > PIECE { "�" } else { piece }
}

/// Finds the end of the first piece, starting at a known grapheme boundary.
fn first_piece(text: &str) -> usize {
    if text.len() <= PIECE {
        return text.len();
    }
    let at = text.floor_char_boundary(PIECE);
    let near = text.floor_char_boundary(at.saturating_sub(LONGEST));
    // Prefer a letter so the piece is drawn left to right. Even ASCII can have a prefix that belongs to it.
    let near_bytes = &text.as_bytes()[near..at];
    let mut plain = [u8::is_ascii_alphabetic, u8::is_ascii].iter().filter_map(|kind| near_bytes.iter().rposition(kind));
    let at = plain.next().map_or(at, |plain| near + plain);
    // Two letters make a flag. Which ones belong together, only a known start tells.
    let mut cursor = GraphemeCursor::new(at, text.len(), true);
    if cursor.is_boundary(text, 0) == Ok(true) {
        at
    } else {
        // A run of combining marks can fill the line. Pass the whole grapheme once instead of looking back from every cut.
        match cursor.prev_boundary(text, 0).expect("the whole text is here") {
            Some(0) => text.graphemes(true).next().expect("the text exceeds one piece").len(),
            Some(end) => end,
            None => unreachable!("the cursor is after the start"),
        }
    }
}

/// Whether a character is as wide beside others as alone: the letters of our own font, and those of Chinese, Japanese and Korean.
///
/// All others belong to the character before them. They can be joined with it, such as the letters of Arabic, accents, or the emoji that
/// together are a family. Or their font sets them closer together, such as Greek. If Chinese were measured in words too, a line of 4 MB
/// would take seconds, because almost all of its words are different.
fn stands_alone(character: char) -> bool {
    matches!(character, ..'\u{180}' | '\u{400}'..'\u{460}' | '\u{2e80}'..'\u{3099}' | '\u{309b}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}'
        | '\u{20000}'..='\u{3ffff}')
}

impl Widths {
    /// Finds the pieces of a line that starts at an offset. This takes some milliseconds if it is as long as a document can be.
    pub fn measure(&mut self, text: &str, start: usize, tab: u8, window: &Window) -> Measured {
        let mut pieces = Vec::new();
        let (mut last, mut width) = (0, 0.0);
        loop {
            pieces.push((start + last, width));
            let cut = last + first_piece(&text[last..]);
            width = self.end_of(shown(&text[last..cut]), width, tab, window);
            if cut == text.len() {
                break;
            }
            assert_ne!(cut, last, "each piece must advance by at least one grapheme");
            last = cut;
        }
        Measured { line: start..start + text.len(), pieces, tab, width }
    }

    /// Returns where a text ends that starts at a distance from the start of its line.
    fn end_of(&mut self, text: &str, start: f64, tab: u8, window: &Window) -> f64 {
        let column = column_width(window);
        let width = f64::from(column);
        // Counting all of them is faster than stopping at the first other one.
        let plain = text.bytes().filter(|byte| matches!(byte, b' '..=b'~')).count();
        if plain == text.len() {
            return start + width * plain as f64;
        }
        let is_joined = |character: char| !stands_alone(character);
        let mut x = start;
        let mut rest = text.chars();
        while let Some(character) = rest.next() {
            let next = rest.as_str();
            x = match character {
                '\t' => tab_stop(x, tab, column),
                ' '..='~' if !next.starts_with(is_joined) => x + width,
                _ => {
                    let from = text.len() - next.len() - character.len_utf8();
                    let behind = next.trim_start_matches(is_joined);
                    rest = behind.chars();
                    // The last letter can be narrower because of what follows, such as the T in "T.".
                    let follower = &behind[..behind.chars().next().map_or(0, char::len_utf8)];
                    let end = text.len() - behind.len();
                    if follower == "\t" || (behind.len() == next.len() && stands_alone(character)) {
                        x + self.width_of(&text[from..end], window)
                    } else {
                        x + self.width_of(&text[from..end + follower.len()], window) - self.width_of(follower, window)
                    }
                }
            };
        }
        x
    }

    fn width_of(&mut self, word: &str, window: &Window) -> f64 {
        match word.len() {
            ..=LONGEST_WORD => self.width_of_word(word, window),
            _ => self.width_of_many(word, window),
        }
    }

    /// Adds up how much wider each visible character makes the two before it. The shape of a letter depends on its neighbours, but hardly
    /// on others. There are far fewer such groups than long words, so a line without any space stays quick.
    fn width_of_many(&mut self, word: &str, window: &Window) -> f64 {
        let places: Vec<_> = word.grapheme_indices(true).map(|(place, _)| place).chain([word.len()]).collect();
        let mut width = |from: usize, to: usize| self.width_of_word(&word[places[from]..places[to]], window);
        let added = |to: usize| width(to.saturating_sub(3), to) - width(to.saturating_sub(3), to - 1);
        (1..places.len()).map(added).sum()
    }

    fn width_of_word(&mut self, word: &str, window: &Window) -> f64 {
        if let Some(width) = self.measured.get(word) {
            return *width;
        }
        let width = plain_line(word, 0, window).width().into();
        if self.words.len() == MOST_WIDTHS {
            // Evicting in order would miss every time on a line repeating 4,097 different words.
            let slot = self.measured.hasher().hash_one(word) as usize % MOST_WIDTHS;
            self.measured.remove(&self.words.swap_remove(slot));
        }
        let word = Rc::<str>::from(word);
        self.words.push(word.clone());
        self.measured.insert(word, width);
        width
    }
}
