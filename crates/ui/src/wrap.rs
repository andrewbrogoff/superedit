//! Showing a long line in several rows, one below the other, instead of cutting it off at the edge.
//!
//! The user chooses this with a button in the status bar, for each kind of file. An [`Editor`] with `wraps` set always does it. The document
//! knows nothing of rows: they follow from the width of the text area. So this file says where the rows of a line start, `drawing` makes a
//! [`Row`](crate::drawing::Row) of each in view, and [`Buffer::move_selections_in_rows`] lets the caret go from one to the next.
//!
//! A place in the document is a line and a part of it, such as 7.5 for the middle of the eighth line. That is so with and without rows. To
//! count all rows, all lines would have to be measured, but this way it is enough to look at those near the view.

use crate::drawing::CARET_WIDTH;
use crate::editor::Editor;
use crate::line::column_width;
use gpui::{App, Font, Global, IndentAdjustment, LineFragment, Pixels, TextSystem, Window};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use text::{Buffer, Point};
use unicode_segmentation::GraphemeCursor;

/// The file that keeps what the user chose.
pub(crate) const FILE: &str = "soft-wrap.json";

/// Of a line with more bytes, only the rows near an edit are measured again. That of a whole megabyte takes about as long as a frame.
const LONG: usize = 16_384;

/// So many rows below the last edit are measured again. In code without spaces, all rows to the end of the line would change. Instead, the
/// next one is shorter than it must be, and below it are the old ones.
const MOST_ROWS: usize = 150;

/// The text of so many old rows is measured for that. It is more, so that there is a place where the old ones can go on.
const MEASURED_ROWS: usize = 300;

/// Of two texts, so many bytes at once are compared.
const BLOCK: usize = 1024;

/// What the user chose for files with this ending. Only what was chosen is in it.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Chosen(BTreeMap<String, bool>);

impl Global for Chosen {}

impl Chosen {
    pub fn set(&mut self, ending: String, wraps: bool) {
        self.0.insert(ending, wraps);
    }
}

/// What tells the kind of a file here. It is empty for a file without an ending, and for a document without a file.
pub(crate) fn ending(path: Option<&str>) -> String {
    let ending = Path::new(path.unwrap_or_default()).extension();
    ending.map_or(String::new(), |ending| ending.to_string_lossy().to_lowercase())
}

/// Whether the lines of files with this ending are wrapped.
pub(crate) fn is_wrapped(ending: &str, cx: &App) -> bool {
    let chosen = cx.try_global::<Chosen>().and_then(|chosen| chosen.0.get(ending));
    chosen.copied().unwrap_or(matches!(ending, "md" | "markdown"))
}

/// How wide the rows are, with which letters, and where the rows start that were measured so far.
pub(crate) struct Wrap {
    width: Pixels,
    column: Pixels,
    /// The columns from one tab stop to the next.
    tab: u8,
    font: Font,
    font_size: Pixels,
    text_system: Arc<TextSystem>,
    known: RefCell<Known>,
}

#[derive(Default)]
struct Known {
    /// Of the text that was measured.
    version: u64,
    breaks: FxHashMap<u32, Rc<[usize]>>,
    /// The last three long lines that were measured, also if the text was edited since. There are three because Enter makes two lines of one,
    /// and Undo one of two.
    long: Vec<LongLine>,
}

struct LongLine {
    text: String,
    /// Counted from the start of the line.
    breaks: Vec<usize>,
}

impl Wrap {
    /// For a text area of this width, and the font that the window draws with now. There are `tab` columns from one tab stop to the next.
    pub fn new(area: Pixels, tab: u8, window: &Window, cx: &App) -> Self {
        let style = window.text_style();
        Self {
            width: area - CARET_WIDTH,
            column: column_width(window),
            tab,
            font: style.font(),
            font_size: style.font_size.to_pixels(window.rem_size()),
            text_system: cx.text_system().clone(),
            known: RefCell::default(),
        }
    }

    /// If this is the same for another one, all rows are too.
    pub fn look(&self) -> (Pixels, Pixels, u8) {
        (self.width, self.font_size, self.tab)
    }

    /// Returns where the rows of a line start, except for the first one.
    pub fn breaks(&self, buffer: &Buffer, line: u32) -> Rc<[usize]> {
        let known = &mut *self.known.borrow_mut();
        if known.version != buffer.version() {
            known.version = buffer.version();
            known.breaks.clear();
        }
        if let Some(breaks) = known.breaks.get(&line) {
            return breaks.clone();
        }
        let text = buffer.line(line as usize).unwrap_or_default();
        let breaks = if text.len() <= LONG { self.measure(&text) } else { self.measure_long(text, &mut known.long) };
        let breaks: Rc<[usize]> = if breaks.is_empty() {
            Rc::default()
        } else {
            let start = buffer.offset(Point { line, utf16: 0 }).expect("the line has a text");
            breaks.into_iter().map(|at| start + at).collect()
        };
        known.breaks.insert(line, breaks.clone());
        breaks
    }

    /// Returns how many rows a line had when it was last asked for, also if the text was edited since.
    fn rows_before(&self, line: u32) -> Option<usize> {
        self.known.borrow().breaks.get(&line).map(|breaks| breaks.len() + 1)
    }

    fn measure(&self, text: &str) -> Vec<usize> {
        let is_plain = text.bytes().all(|byte| matches!(byte, b' '..=b'~'));
        if is_plain && self.column * text.len() as f32 <= self.width {
            return Vec::new(); // Most lines are like this. A page for each of a thousand carets asks for very many.
        }
        let mut pieces = Vec::new();
        for piece in text.split('\t') {
            // As wide as it can be, because GPUI does not know tab stops.
            pieces.extend([LineFragment::element(self.column * f32::from(self.tab), 1), LineFragment::text(piece)]);
        }
        let mut wrapper = self.text_system.line_wrapper(self.font.clone(), self.font_size);
        // There was no tab before the first piece.
        let breaks = wrapper.wrap_line(&pieces[1..], self.width, IndentAdjustment::NoIndent);
        breaks.map(|found| found.ix).collect()
    }

    fn measure_long(&self, text: String, lines: &mut Vec<LongLine>) -> Vec<usize> {
        let known = lines.iter().map(|old| (in_common(old.text.as_bytes(), text.as_bytes()), old));
        let breaks = match known.max_by_key(|((before, behind), _)| *before.max(behind)) {
            Some(((before, behind), old)) => self.measure_again(&text, old, before, behind),
            None => self.measure(&text),
        };
        if lines.len() == 3 {
            lines.remove(0);
        }
        lines.push(LongLine { text, breaks: breaks.clone() });
        breaks
    }

    /// Measures what is different from an older text, which has this many bytes before and behind that in common with the new one.
    fn measure_again(&self, text: &str, old: &LongLine, before: usize, behind: usize) -> Vec<usize> {
        // The first word of the row that has changed can now fit into the one above.
        let kept = old.breaks.partition_point(|at| *at <= before).saturating_sub(1);
        let mut breaks = old.breaks[..kept].to_vec();
        let start = breaks.last().copied().unwrap_or(0);
        let unchanged = old.breaks.partition_point(|at| *at <= old.text.len() - behind);
        let below: Vec<_> = old.breaks[unchanged..].iter().map(|at| at + text.len() - old.text.len()).collect();
        let end = below.get(MEASURED_ROWS).copied().unwrap_or(text.len());
        // An edit can make other pairs of all letters that follow it in a row of flags. An old row may not begin inside such a pair.
        let is_whole = |at| GraphemeCursor::new(at, text.len(), true).is_boundary(text, 0) == Ok(true);
        for at in self.measure(&text[start..end]) {
            let at = start + at;
            let reached = below.partition_point(|old| *old <= at);
            let last = below[..reached].last().copied();
            if last == Some(at) || reached >= MOST_ROWS && breaks.last().copied() <= last && last.is_some_and(is_whole)
            {
                breaks.extend(&below[reached - 1..]); // From here on, all rows are as before.
                return breaks;
            }
            breaks.push(at);
        }
        if end == text.len() { breaks } else { self.measure(text) }
    }
}

/// Returns how many bytes two texts have in common at the start, and how many behind those at the end.
fn in_common(one: &[u8], other: &[u8]) -> (usize, usize) {
    // Whole blocks come first, because millions of single bytes would take longer than a frame.
    let blocks = one.chunks(BLOCK).zip(other.chunks(BLOCK)).take_while(|(one, other)| one == other);
    let before: usize = blocks.map(|(block, _)| block.len()).sum();
    let bytes = one[before..].iter().zip(&other[before..]).take_while(|(one, other)| one == other);
    let before = before + bytes.count();

    let (one, other) = (&one[before..], &other[before..]);
    let blocks = one.rchunks(BLOCK).zip(other.rchunks(BLOCK)).take_while(|(one, other)| one == other);
    let behind: usize = blocks.map(|(block, _)| block.len()).sum();
    let (one, other) = (&one[..one.len() - behind], &other[..other.len() - behind]);
    let bytes = one.iter().rev().zip(other.iter().rev()).take_while(|(one, other)| one == other);
    (before, behind + bytes.count())
}

/// What is in one row: a whole line without its ending, or a part of it.
pub(crate) struct Shown {
    pub line: u32,
    pub is_first: bool,
    /// Whether the line has another row after this one.
    pub goes_on: bool,
    pub bytes: Range<usize>,
}

/// Returns how many whole rows are above a place. Places such as 7 and two thirds are not exact.
fn whole_rows(above: f64) -> usize {
    (above + 1e-6) as usize
}

impl Editor {
    /// Whether lines that are too long for the window are shown in several rows.
    pub(crate) fn is_wrapped(&self, cx: &App) -> bool {
        self.wraps || !self.document.is_field() && is_wrapped(&ending(self.document.path()), cx)
    }

    pub(crate) fn breaks(&self, line: usize) -> Rc<[usize]> {
        self.screen.wrap.as_ref().map_or(Rc::default(), |wrap| wrap.breaks(&self.document, line as u32))
    }

    fn rows_of(&self, line: usize) -> f64 {
        (self.breaks(line).len() + 1) as f64
    }

    /// Returns the place of the row that a caret is in.
    pub(crate) fn row_of(&self, offset: usize) -> f64 {
        let line = self.line_of(offset);
        let breaks = self.breaks(line as usize);
        let above = breaks.partition_point(|&start| start <= offset);
        f64::from(line) + above as f64 / (breaks.len() + 1) as f64
    }

    /// Returns the line of a place, which of its rows that is, and how much of this row is above the place.
    pub(crate) fn row_at(&self, place: f64) -> (usize, usize, f64) {
        let line = place as usize;
        let above = (place - line as f64) * self.rows_of(line);
        let row = whole_rows(above);
        (line, row, above - row as f64)
    }

    /// Returns the place that is this many rows below another one, or above it. If the lines are wrapped, it stops at the end of the text.
    pub(crate) fn below(&self, place: f64, rows: f64) -> f64 {
        if self.screen.wrap.is_none() {
            return place + rows;
        }
        let mut line = place as usize;
        // Counted from the start of this line.
        let mut wanted = (place - line as f64) * self.rows_of(line) + rows;
        while wanted < 0.0 && line > 0 {
            line -= 1;
            wanted += self.rows_of(line);
        }
        for line in line..self.document.line_count() {
            let rows = self.rows_of(line);
            if wanted <= rows {
                return line as f64 + wanted.max(0.0) / rows;
            }
            wanted -= rows;
        }
        self.document.line_count() as f64
    }

    /// Counts the rows of the whole text, but no further than `most`.
    pub(crate) fn count_rows(&self, most: usize) -> usize {
        self.rows_from(0).take(most).count()
    }

    /// Returns all rows from the start of a line on.
    pub(crate) fn rows_from(&self, line: usize) -> impl Iterator<Item = Shown> {
        (line..self.document.line_count()).flat_map(|number| {
            let line = number as u32;
            let edge = |utf16| self.document.offset(Point { line, utf16 }).expect("there is such a line");
            let (start, end, breaks) = (edge(0), edge(u32::MAX), self.breaks(number));
            (0..=breaks.len()).map(move |row| {
                let (is_first, goes_on) = (row == 0, row < breaks.len());
                let start = if is_first { start } else { breaks[row - 1] };
                Shown { line, is_first, goes_on, bytes: start..if goes_on { breaks[row] } else { end } }
            })
        })
    }

    /// Must be called after each change of the text. The line at the top can have more rows now, or fewer, but the same one stays there.
    pub(crate) fn keep_top_row(&mut self) {
        let line = self.top as usize;
        let before = self.screen.wrap.as_ref().and_then(|wrap| wrap.rows_before(line as u32));
        let Some(before) = before else { return };
        let (above, rows) = (self.top.fract() * before as f64, self.rows_of(line));
        let is_gone = whole_rows(above) as f64 >= rows;
        self.top = line as f64 + if is_gone { rows - 1.0 } else { above } / rows;
    }
}
