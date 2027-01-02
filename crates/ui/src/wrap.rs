//! Showing a long line in several rows, one below the other, instead of cutting it off at the edge.
//!
//! An [`Editor`] does this if its `wraps` is set. The document knows nothing of rows: they follow from the width of the text area. So this
//! file says where the rows of a line start, `drawing` makes a [`Row`](crate::drawing::Row) of each, and
//! [`Buffer::move_selections_in_rows`] lets the caret go from one to the next.
//!
//! A place in the document is a line and a part of it, such as 7.5 for the middle of the eighth line. That is so with and without rows. To
//! count all rows, all lines would have to be measured, but this way it is enough to look at those near the view.

use crate::drawing::{CARET_WIDTH, drawn_text};
use crate::editor::Editor;
use crate::line::column_width;
use gpui::{App, Font, IndentAdjustment, LineFragment, Pixels, TextSystem, Window};
use std::sync::Arc;
use text::Buffer;

/// How wide the rows are, and with which letters.
pub(crate) struct Wrap {
    pub width: Pixels,
    tab: Pixels,
    font: Font,
    font_size: Pixels,
    text_system: Arc<TextSystem>,
}

impl Wrap {
    /// For a text area of this width, and the font that the window draws with now. There are `tab` columns from one tab stop to the next.
    pub fn new(area: Pixels, tab: u8, window: &Window, cx: &App) -> Self {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let tab = column_width(window) * f32::from(tab);
        Self { width: area - CARET_WIDTH, tab, font: style.font(), font_size, text_system: cx.text_system().clone() }
    }

    /// Returns where the rows of a line start, except for the first one. What is not drawn of a very long line belongs to its last row.
    pub fn breaks(&self, buffer: &Buffer, line: u32) -> Vec<usize> {
        let (start, text) = drawn_text(buffer, line);
        let mut pieces = Vec::new();
        for piece in text.split('\t') {
            // As wide as it can be, because GPUI does not know tab stops.
            pieces.extend([LineFragment::element(self.tab, 1), LineFragment::text(piece)]);
        }
        let mut wrapper = self.text_system.line_wrapper(self.font.clone(), self.font_size);
        // There was no tab before the first piece.
        let breaks = wrapper.wrap_line(&pieces[1..], self.width, IndentAdjustment::NoIndent);
        breaks.map(|found| start + found.ix).collect()
    }
}

impl Editor {
    pub(crate) fn breaks(&self, line: usize) -> Vec<usize> {
        self.screen.wrap.as_ref().map_or(Vec::new(), |wrap| wrap.breaks(&self.document, line as u32))
    }

    /// Returns the place of the row that a caret is in.
    pub(crate) fn row_of(&self, offset: usize) -> f64 {
        let line = self.line_of(offset);
        let breaks = self.breaks(line as usize);
        let above = breaks.partition_point(|&start| start <= offset);
        f64::from(line) + above as f64 / (breaks.len() + 1) as f64
    }

    /// Returns the place that is this many rows below another one, or above it. If the lines are wrapped, it stops at the end of the text.
    pub(crate) fn below(&self, place: f64, rows: f64) -> f64 {
        if self.screen.wrap.is_none() {
            return place + rows;
        }
        let line = place as usize;
        // Each line has at least one row, so this is far enough above.
        let first = line.saturating_sub((-rows).ceil() as usize);
        let above: usize = (first..line).map(|line| self.breaks(line).len() + 1).sum();
        let in_line = (place - line as f64) * (self.breaks(line).len() + 1) as f64;
        let wanted = (above as f64 + in_line + rows).max(0.0);
        let reached = self.rows_from(first).nth(wanted as usize);
        reached.map_or(self.document.line_count() as f64, |(row, share)| row + wanted.fract() * share)
    }

    /// Counts the rows of the whole text, but no further than `most`.
    pub(crate) fn count_rows(&self, most: usize) -> usize {
        self.rows_from(0).take(most).count()
    }

    /// Returns the places of all rows from the start of a line on, and which part of its line each row is.
    fn rows_from(&self, line: usize) -> impl Iterator<Item = (f64, f64)> {
        (line..self.document.line_count()).flat_map(|line| {
            let count = self.breaks(line).len() + 1;
            (0..count).map(move |row| (line as f64 + row as f64 / count as f64, 1.0 / count as f64))
        })
    }
}
