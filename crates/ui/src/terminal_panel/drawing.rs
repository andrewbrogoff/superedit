//! Paints the picture of a terminal.
//!
//! Every character has its cell, so a program can put things below each other. A font does not promise that: only the signs in our own font for
//! code are as wide as a digit. Lines and blocks of characters must also touch those in the next cell. A font draws them for lines that are
//! closer together than ours, so they are drawn here.

use super::Tab;
use crate::drawing::plain_line;
use crate::line::column_width;
use crate::terminal::{Cursor, CursorShape, Picture, Run, Style, possible};
use crate::theme::{cell_colours, theme};
use crate::workspace::Workspace;
use gpui::{
    App, BorderStyle, Bounds, ContentMask, Context, ElementInputHandler, FontWeight, IntoElement, PathBuilder, Pixels,
    Point, Styled, TextStyleRefinement, Window, canvas, fill, outline, point, px, rgb, size,
};
use protocol::TerminalSize;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

/// The height of a row.
pub(super) const ROW: Pixels = px(22.0);

/// The room at each side, so that the text begins below the title of the panel, and the room above it.
const MARGIN: Pixels = px(18.0);
const UPPER_MARGIN: Pixels = px(4.0);

impl Workspace {
    pub(super) fn draw_terminal(
        &self,
        tab: &Tab,
        picture: Arc<Picture>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (workspace, painted) = (cx.entity(), cx.entity());
        let focus = self.terminals.focus.clone();
        let (is_over, takes_keys) = (tab.terminal.end().is_some(), self.terminals.takes_keys(window));
        canvas(
            move |bounds, window, cx| {
                let cell = size(column_width(window), ROW);
                workspace.update(cx, |workspace, _| workspace.fit_terminal(bounds, cell));
                Grid { origin: bounds.origin + point(MARGIN, UPPER_MARGIN), cell }
            },
            move |bounds, grid, window, cx| {
                let cursor = picture.cursor.filter(|_| !is_over);
                if takes_keys {
                    let place = cursor.map_or(grid.cells(0, 0, 1), |cursor| grid.cells(cursor.row, cursor.column, 1));
                    window.handle_input(&focus, ElementInputHandler::new(place, painted), cx);
                }
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    grid.paint(&picture, window, cx);
                    if let Some(cursor) = cursor {
                        grid.paint_cursor(&picture, cursor, takes_keys, window, cx);
                    }
                });
            },
        )
        .size_full()
    }

    /// Tells the terminal in front how many whole cells there is room for.
    fn fit_terminal(&mut self, bounds: Bounds<Pixels>, cell: gpui::Size<Pixels>) {
        let count = |room: Pixels, each: Pixels| (room / each) as u16;
        // The notice of an ended shell can leave no room for a single row. The backend starts nothing in that.
        let size = possible(TerminalSize {
            columns: count(bounds.size.width - MARGIN * 2.0, cell.width),
            rows: count(bounds.size.height - UPPER_MARGIN, cell.height),
            cell_width: f32::from(cell.width).round() as u16,
            cell_height: f32::from(cell.height) as u16,
        });
        self.terminals.size = size;
        self.terminals.tabs[self.terminals.active].terminal.resize(size);
    }
}

/// Where the cells are.
struct Grid {
    origin: Point<Pixels>,
    cell: gpui::Size<Pixels>,
}

impl Grid {
    fn cells(&self, row: usize, column: usize, count: usize) -> Bounds<Pixels> {
        let corner = |row: usize, column: usize| {
            self.origin + point(self.cell.width * column as f32, self.cell.height * row as f32)
        };
        Bounds::from_corners(corner(row, column), corner(row + 1, column + count))
    }

    fn paint(&self, picture: &Picture, window: &mut Window, cx: &mut App) {
        for (row, runs) in picture.rows.iter().enumerate() {
            for run in runs {
                let behind = colours(run.style, false, cx).1;
                if behind != theme(cx).background {
                    window.paint_quad(fill(self.cells(row, run.column, width(run)), rgb(behind)));
                }
            }
        }
        for (row, runs) in picture.rows.iter().enumerate() {
            for run in runs {
                self.paint_run(row, run, None, window, cx);
            }
        }
    }

    /// Paints the characters, in the colours of the program or in this one.
    fn paint_run(&self, row: usize, run: &Run, colour: Option<u32>, window: &mut Window, cx: &mut App) {
        let of_letters = colour.unwrap_or_else(|| colours(run.style, false, cx).0);
        let weight = if run.style.bold { FontWeight::BOLD } else { FontWeight::NORMAL };
        let style = TextStyleRefinement { font_weight: Some(weight), ..Default::default() };
        let of_shape = colour.unwrap_or_else(|| colours(run.style, true, cx).0);
        let mut column = run.column;
        let mut paint = |part: &str| {
            let place = self.cells(row, column, 1);
            if !part.trim().is_empty() && !paint_shape(part, place, of_shape, window) {
                window.with_text_style(Some(style.clone()), |window| {
                    plain_line(part, of_letters, window).paint(place.origin, window, cx);
                });
            }
            column += part.chars().count();
        };
        // Another font may have other widths. So all but the plainest text is drawn sign by sign, each in its own cell.
        if run.text.is_ascii() {
            paint(&run.text);
        } else {
            run.text.graphemes(true).for_each(paint);
        }
        if run.style.underline {
            let place = self.cells(row, run.column, width(run));
            let line = Bounds::new(place.bottom_left() - point(px(0.0), px(4.0)), size(place.size.width, px(1.0)));
            window.paint_quad(fill(line, rgb(of_letters)));
        }
    }

    fn paint_cursor(&self, picture: &Picture, cursor: Cursor, takes_keys: bool, window: &mut Window, cx: &mut App) {
        let Cursor { row, column, shape } = cursor;
        let is_below = |run: &&Run| (run.column..run.column + width(run)).contains(&column);
        let below = picture.rows.get(row).and_then(|runs| runs.iter().find(is_below));
        let place = self.cells(row, column, below.filter(|run| run.is_wide).map_or(1, width));
        let caret = rgb(theme(cx).caret);
        let thin = px(2.0);
        match shape {
            CursorShape::Hidden => {}
            CursorShape::Beam if takes_keys => {
                window.paint_quad(fill(Bounds::new(place.origin, size(thin, place.size.height)), caret));
            }
            CursorShape::Underline if takes_keys => {
                let origin = place.bottom_left() - point(px(0.0), thin);
                window.paint_quad(fill(Bounds::new(origin, size(place.size.width, thin)), caret));
            }
            CursorShape::Block if takes_keys => {
                window.paint_quad(fill(place, caret));
                let colour = theme(cx).background;
                window.with_content_mask(Some(ContentMask { bounds: place }), |window| {
                    below.into_iter().for_each(|run| self.paint_run(row, run, Some(colour), window, cx));
                });
            }
            _ => window.paint_quad(outline(place, caret, BorderStyle::Solid)),
        }
    }
}

fn colours(style: Style, is_shape: bool, cx: &App) -> (u32, u32) {
    let Style { letters, behind, dim, reverse, .. } = style;
    cell_colours(letters, behind, dim, reverse, is_shape, cx)
}

/// The rows as plain text, for a screen reader.
pub(super) fn text_of(picture: &Picture) -> String {
    let rows = picture.rows.iter().map(|runs| runs.iter().map(|run| run.text.as_str()).collect::<String>());
    rows.collect::<Vec<_>>().join("\n").trim_end().into()
}

/// How many cells a run fills.
fn width(run: &Run) -> usize {
    run.text.chars().filter_map(UnicodeWidthChar::width).sum()
}

// The lines that go from the middle of a cell to one of its sides.
const UP: &str = "│└┘├┤┴┼╵╰╯";
const DOWN: &str = "│┌┐├┤┬┼╷╭╮";
const LEFT: &str = "─┐┘┤┬┴┼╴╮╯";
const RIGHT: &str = "─┌└├┬┴┼╶╭╰";

/// Paints a character that must touch its neighbours. Returns whether it is one.
fn paint_shape(sign: &str, cell: Bounds<Pixels>, colour: u32, window: &mut Window) -> bool {
    let Some(character) = sign.chars().next() else { return false };
    if let Some((blocks, strength)) = blocks(character) {
        let at = |x: u8, y: u8| {
            cell.origin + point(cell.size.width * (f32::from(x) / 8.0), cell.size.height * (f32::from(y) / 8.0))
        };
        for [left, top, right, bottom] in blocks {
            let place = Bounds::from_corners(at(left, top), at(right, bottom));
            window.paint_quad(fill(place, gpui::Hsla::from(rgb(colour)).opacity(strength)));
        }
        return true;
    }
    if ('\u{e0b0}'..='\u{e0b3}').contains(&character) {
        paint_arrow(character, cell, colour, window);
        return true;
    }
    let goes = [UP, DOWN, LEFT, RIGHT].map(|characters| characters.contains(character));
    if goes.contains(&true) {
        paint_lines(goes, "╭╮╰╯".contains(character), cell, colour, window);
        return true;
    }
    false
}

/// The parts of the cell that a block character fills, in eighths from its upper left corner, and how strongly.
fn blocks(character: char) -> Option<(Vec<[u8; 4]>, f32)> {
    let number = character as u8;
    let part = match character {
        '▀' => [0, 0, 8, 4],
        '▁'..='█' => [0, 0x88 - number, 8, 8],
        '▉'..='▏' => [0, 0, 0x90 - number, 8],
        '▐' => [4, 0, 8, 8],
        '░'..='▓' => return Some((vec![[0, 0, 8, 8]], f32::from(number - 0x90) / 4.0)),
        '▔' => [0, 0, 8, 1],
        '▕' => [7, 0, 8, 8],
        '▖'..='▟' => {
            let quarters =
                [("▘▙▚▛▜", [0, 0, 4, 4]), ("▛▜▝▞▟", [4, 0, 8, 4]), ("▖▙▛▞▟", [0, 4, 4, 8]), ("▗▙▚▜▟", [4, 4, 8, 8])];
            let filled = quarters.into_iter().filter(|(characters, _)| characters.contains(character));
            return Some((filled.map(|(_, quarter)| quarter).collect(), 1.0));
        }
        _ => return None,
    };
    Some((vec![part], 1.0))
}

/// The nearest whole pixel of the screen. Boxes are drawn from there, so what must meet them starts there too.
fn on_screen(place: Pixels, window: &Window) -> Pixels {
    let scale = window.scale_factor();
    (place * scale).round() / scale
}

/// The arrows between the parts of some prompts: a filled one or only its edge, to the right or to the left.
fn paint_arrow(character: char, cell: Bounds<Pixels>, colour: u32, window: &mut Window) {
    let (is_filled, is_to_the_right) = (character as u32 % 2 == 0, character < '\u{e0b2}');
    let (start, tip) = if is_to_the_right { (cell.left(), cell.right()) } else { (cell.right(), cell.left()) };
    let start = on_screen(start, window);
    let points = [point(start, cell.top()), point(tip, cell.center().y), point(start, cell.bottom())];
    let mut path = if is_filled { PathBuilder::fill() } else { PathBuilder::stroke(px(1.0)) };
    path.add_polygon(&points, is_filled);
    window.paint_path(path.build().expect("three points make a path"), rgb(colour));
}

/// Paints light lines from the middle of the cell to its upper, lower, left and right side, or a round corner between two of them.
fn paint_lines(goes: [bool; 4], is_round: bool, cell: Bounds<Pixels>, colour: u32, window: &mut Window) {
    let [up, down, left, right] = goes;
    let thick = on_screen(px(1.0), window);
    let first = (cell.center() - point(thick, thick) / 2.0).map(|start| on_screen(start, window));
    let last = first + point(thick, thick);
    if !is_round {
        let vertical = Bounds::from_corners(
            point(first.x, if up { cell.top() } else { first.y }),
            point(last.x, if down { cell.bottom() } else { last.y }),
        );
        let level = Bounds::from_corners(
            point(if left { cell.left() } else { first.x }, first.y),
            point(if right { cell.right() } else { last.x }, last.y),
        );
        for line in [vertical, level] {
            window.paint_quad(fill(line, rgb(colour)));
        }
        return;
    }
    let middle = first + point(thick / 2.0, thick / 2.0);
    let end = point(if left { cell.left() } else { cell.right() }, middle.y);
    let radius = (end.x - middle.x).abs();
    let turn = middle.y + if up { -radius } else { radius };
    let mut path = PathBuilder::stroke(thick);
    path.move_to(point(middle.x, if up { cell.top() } else { cell.bottom() }));
    path.line_to(point(middle.x, turn));
    path.curve_to(end, middle);
    window.paint_path(path.build().expect("a corner has points"), rgb(colour));
}
