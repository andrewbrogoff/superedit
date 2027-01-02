//! One line of text, ready to be painted, and the way between its bytes and places on the screen.
//!
//! GPUI's own [`ShapedLine`] does most of this, but it does not know tabs. So a line is cut at its tabs into pieces. A very long one is
//! also cut where [`long_line`](crate::long_line) says.

use crate::font::{SIGNS, after_keycap, is_blank};
use crate::theme::theme;
use gpui::{
    App, BorderStyle, Bounds, Hsla, Pixels, Point, ShapedLine, TextAlign, TextRun, TextStyle, UnderlineStyle, Window,
    font, outline, point, px, rgb,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// The columns between one tab stop and the next, if the project does not say it.
pub(crate) const TAB_COLUMNS: u8 = 4;

/// How to paint one character.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Look {
    /// As in the [`theme`](crate::theme).
    pub colour: u32,
    pub underlined: bool,
}

pub(crate) struct Line {
    text: String,
    /// The text between the tabs and cuts. There is always at least one piece, and it may be empty.
    pieces: Vec<Piece>,
}

struct Piece {
    start: usize,
    x: Pixels,
    shaped: ShapedLine,
}

impl Line {
    /// Finds the place of each character. `looks` has one entry for each byte of `text`.
    /// There are `tab` columns from one tab stop to the next.
    pub fn new(text: String, looks: &[Look], tab: u8, window: &Window) -> Self {
        Self::with_cuts(text, looks, &[], tab, window)
    }

    /// The same for a text of which it is known already where some parts start: at which byte, and how far from the left.
    pub fn with_cuts(text: String, looks: &[Look], cuts: &[(usize, Pixels)], tab: u8, window: &Window) -> Self {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let mut pieces = Vec::new();
        let measured = !cuts.is_empty();
        let cuts = if measured { cuts } else { &[(0, px(0.0))] };
        let ends = cuts.iter().skip(1).map(|cut| cut.0).chain([text.len()]);
        for (&(mut start, mut x), end) in cuts.iter().zip(ends) {
            for piece in text[start..end].split('\t') {
                // Keep the original byte offsets for hit testing, even when one sign stands for a whole piece.
                let shown = if measured { crate::long_line::shown(piece) } else { piece };
                let runs = runs(shown, &looks[start..], &style);
                let shaped = window.text_system().shape_line(shown.to_owned().into(), font_size, &runs, None);
                let width = shaped.width();
                pieces.push(Piece { start, x, shaped });
                start += piece.len() + 1;
                x = px(tab_stop(f64::from(x + width), tab, column_width(window)) as f32);
            }
        }
        Self { text, pieces }
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn width(&self) -> Pixels {
        self.x(self.len())
    }

    /// Returns where a byte is, from the start of the line. A place past the end counts as the end.
    pub fn x(&self, index: usize) -> Pixels {
        let after = self.pieces.partition_point(|piece| piece.start <= index);
        let piece = &self.pieces[after - 1];
        piece.x + piece.shaped.x_for_index(index - piece.start)
    }

    /// Returns the bytes of the visible character at a distance from the start of the line.
    ///
    /// Past the end this is the last character, and in an empty line it is an empty range.
    pub fn character_at(&self, x: Pixels) -> Range<usize> {
        let after = self.pieces.partition_point(|piece| piece.x <= x);
        let piece = &self.pieces[after.max(1) - 1];
        // Past the last character of a piece comes its tab.
        let index = piece.start + piece.shaped.index_for_x(x - piece.x).unwrap_or(piece.shaped.len());
        let mut range = 0..0;
        for (start, character) in self.text.grapheme_indices(true) {
            range = start..start + character.len();
            if index < range.end {
                break;
            }
        }
        range
    }

    /// Returns the place for a caret that is nearest to a distance from the start of the line.
    pub fn nearest(&self, x: Pixels) -> usize {
        let Range { start, end } = self.character_at(x);
        [start, end].into_iter().min_by_key(|&place| (x - self.x(place)).abs()).unwrap_or(start)
    }

    pub fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        for piece in &self.pieces {
            let origin = Point { x: origin.x + piece.x, y: origin.y };
            let line_height = window.line_height();
            piece.paint_boxes(origin, window, cx);
            // It fails if a character cannot be put into the graphics memory. The others are still painted next time.
            let _ = piece.shaped.paint(origin, line_height, TextAlign::Left, None, window, cx);
        }
    }
}

/// Where a tab ends that starts at a distance from the start of the line.
pub(crate) fn tab_stop(x: f64, tab: u8, column: Pixels) -> f64 {
    let tab = f64::from(column * f32::from(tab));
    // Half a column more, because the letters can end just before a tab stop. The tab would have no width there.
    tab * (((x + f64::from(column) * 0.5) / tab).floor() + 1.0)
}

impl Piece {
    /// Shows a box for each sign that GPUI leaves out, so that the user sees that something is there.
    fn paint_boxes(&self, origin: Point<Pixels>, window: &mut Window, cx: &App) {
        let size = self.shaped.font_size;
        let signs = || self.shaped.runs.iter().flat_map(|run| run.glyphs.iter().map(|sign| (run.font_id, sign)));
        let blank = signs().filter(|&(font, sign)| is_blank(font, sign, size, window, cx));
        let blank: Vec<_> = blank.map(|(_, sign)| sign.position.x).collect();
        if blank.is_empty() {
            return;
        }
        // GPUI starts Hebrew and Arabic at the right end.
        let mut starts: Vec<_> = signs().map(|(_, sign)| sign.position.x).collect();
        starts.sort();
        for start in blank {
            let next = starts.partition_point(|&other| other <= start);
            let end = starts.get(next).copied().unwrap_or(self.shaped.width());
            let top = (window.line_height() - size) / 2.0;
            let place = Bounds::from_corners(point(start, top), point(end, top + size)) + origin;
            // The gap at each side keeps two boxes apart.
            window.paint_quad(outline(place.inset(px(1.0)), rgb(theme(cx).faint_text), BorderStyle::Solid));
        }
    }
}

/// The width of a digit, and of every other plain character in a font for code.
pub(crate) fn column_width(window: &Window) -> Pixels {
    let style = window.text_style();
    let text_system = window.text_system();
    text_system.layout_width(text_system.resolve_font(&style.font()), style.font_size.to_pixels(window.rem_size()), '0')
}

/// Joins neighbours that look the same, which is how GPUI wants to be told.
fn runs(text: &str, looks: &[Look], style: &TextStyle) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let (mut last, mut keycap_end) = (None, 0);
    for (start, character) in text.char_indices() {
        if start >= keycap_end {
            let rest = after_keycap(&text[start..]);
            keycap_end = rest.map_or(start, |rest| text.len() - rest.len());
            let kind = (looks[start], rest.is_some());
            if last != Some(kind) {
                runs.push(run(kind.0, kind.1, style));
                last = Some(kind);
            }
        }
        if let Some(run) = runs.last_mut() {
            run.len += character.len_utf8();
        }
    }
    runs
}

fn run(look: Look, is_keycap: bool, style: &TextStyle) -> TextRun {
    let colour = Hsla::from(rgb(look.colour));
    let underline = UnderlineStyle { color: Some(colour), thickness: px(1.0), wavy: false };
    let mut run = style.to_run(0);
    run.color = colour;
    run.underline = look.underlined.then_some(underline);
    // GPUI looks for a font that has the first character of a sign, and every font has digits.
    if let Some(signs) = SIGNS.filter(|_| is_keycap) {
        run.font = font(signs);
    }
    run
}
