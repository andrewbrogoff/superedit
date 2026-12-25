//! What a program prints, as plain text of a limited size.
//!
//! Programs also print orders to a terminal, such as "red from here on" or "back to the start of the line". They come as control
//! characters and escape codes, which would be noise in a text. This leaves them out, and follows only the two that progress bars need:
//! going back to the start of the line, and going back by one character.
//!
//! Printed text comes in pieces that may end anywhere, also inside a code. And a program can print without end, so the oldest lines go
//! first when there are too many.

use crate::Edit;

/// At most this much is kept, in bytes.
const MOST: usize = 1 << 20;
/// This much is left when there was too much. With less room to spare, the whole text would have to be moved more often.
const KEPT: usize = MOST / 4 * 3;
/// The first line, once something is missing before it.
const LEFT_OUT: &str = "… Earlier output was left out.\n";

/// The output of one program. It starts empty.
#[derive(Default)]
pub struct Printed {
    text: String,
    /// Where the last line starts.
    line: usize,
    /// Whether the next character is the first of the last line again. Windows ends its lines with `\r\n`, so this waits for it.
    goes_back: bool,
    reading: Reading,
    told: Told,
}

/// What the last characters were a part of.
#[derive(Clone, Copy, Default)]
enum Reading {
    #[default]
    Text,
    /// An escape character. The next one says what kind of code it is.
    Escape,
    /// `\e[31m`: ends with a letter or a sign like it.
    Code,
    /// `\e]0;title\x07`: a text for the terminal itself. If its end is missing, it ends with the line.
    Message,
}

/// The text that [`Printed::take_edits`] has told last. Of that, `cut..same` is still there. If something is missing before it,
/// [`LEFT_OUT`] is in its place. What follows is new.
#[derive(Default)]
struct Told {
    length: usize,
    is_cut: bool,
    cut: usize,
    same: usize,
}

impl Told {
    /// Where the part that is still there starts in the text of now.
    fn start(&self) -> usize {
        if self.is_cut { LEFT_OUT.len() } else { 0 }
    }
}

impl Printed {
    /// Takes in the next piece.
    pub fn add(&mut self, piece: &str) {
        for character in piece.chars() {
            self.read(character);
        }
        if self.text.len() > MOST {
            self.leave_out();
        }
    }

    /// The text. All lines end with `\n`, and tabs are the only other control characters.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The edits that turn the text at the last call into the one of now. The first call starts from an empty one.
    pub fn take_edits(&mut self) -> Vec<Edit> {
        let Told { length, cut, same, .. } = self.told;
        let start = self.told.start();
        let mut edits = vec![
            Edit { range: 0..cut, insert: self.text[..start].into() },
            Edit { range: same..length, insert: self.text[start + same - cut..].into() },
        ];
        edits.retain(|edit| !edit.range.is_empty() || !edit.insert.is_empty());
        self.told = Told { length: self.text.len(), is_cut: false, cut: 0, same: self.text.len() };
        edits
    }

    fn read(&mut self, character: char) {
        self.reading = match (self.reading, character) {
            (_, '\n') => {
                self.text.push('\n');
                self.line = self.text.len();
                self.goes_back = false;
                Reading::Text
            }
            (_, '\u{1b}') => Reading::Escape,
            (Reading::Message, '\u{7}') => Reading::Text,
            (Reading::Message, _) => Reading::Message,
            (Reading::Escape, '[') => Reading::Code,
            (Reading::Escape, ']' | 'P' | 'X' | '^' | '_') => Reading::Message,
            (Reading::Escape, ' '..='/') => Reading::Escape, // `\e(B` has one more character.
            (Reading::Escape, '0'..='~') | (Reading::Code, '@'..='~') => Reading::Text,
            (Reading::Code, ' '..='?') => Reading::Code,
            (_, '\r') => {
                self.goes_back = true;
                Reading::Text
            }
            (_, '\u{8}') => {
                if !self.goes_back && self.line < self.text.len() {
                    self.text.pop();
                    self.shorten(self.text.len());
                }
                Reading::Text
            }
            (reading, control) if control.is_control() && control != '\t' => reading,
            (_, printed) => {
                if std::mem::take(&mut self.goes_back) {
                    self.shorten(self.line);
                }
                self.text.push(printed);
                Reading::Text
            }
        };
    }

    /// Drops the end of the last line.
    fn shorten(&mut self, length: usize) {
        self.text.truncate(length);
        self.told.same = self.told.same.min(self.told.cut + length - self.told.start());
    }

    /// Drops the oldest lines.
    fn leave_out(&mut self) {
        let least = self.text.ceil_char_boundary(self.text.len() - KEPT);
        // A line that is far too long is cut in the middle.
        let line_end = self.text[least..].find('\n').filter(|length| *length < KEPT / 2);
        let end = least + line_end.map_or(0, |line| line + 1);
        self.told.cut = self.told.same.min(self.told.cut + end - self.told.start());
        self.told.is_cut = true;
        self.text.replace_range(..end, LEFT_OUT);
        self.line = self.line.saturating_sub(end) + LEFT_OUT.len();
    }
}
