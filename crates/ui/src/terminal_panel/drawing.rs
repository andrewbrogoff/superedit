//! Paints the picture of a terminal.
//!
//! Every character has its cell, so a program can put things below each other. A font does not promise that: only the signs in our own font for
//! code are as wide as a digit. Lines and blocks of characters must also touch those in the next cell. A font draws them for lines that are
//! closer together than ours, so they are drawn here.

use super::Tab;
use super::mouse::follow_mouse;
use crate::drawing::plain_line;
use crate::line::column_width;
use crate::terminal::{Cursor, CursorShape, Picture, Place, Run, Style, possible};
use crate::text_size::{is_settling, size_wheel, sized};
use crate::theme::{CellColour, cell_colours, theme};
use crate::workspace::Workspace;
use gpui::{
    Along, App, Axis, BorderStyle, Bounds, ContentMask, Context, ElementInputHandler, FontWeight, IntoElement,
    ParentElement, PathBuilder, Pixels, Point, Styled, TextStyleRefinement, Window, canvas, div, fill, outline, point,
    px, rgb, size,
};
use protocol::TerminalSize;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The height of a row with letters of the normal size.
pub(super) const ROW: Pixels = px(22.0);

/// The room at each side, so that the text begins below the title of the panel, and the room above it.
const MARGIN: Pixels = px(18.0);
const UPPER_MARGIN: Pixels = px(4.0);

/// How wide the scrollbar is. It stands in the margin.
const THUMB: Pixels = px(6.0);
const LEAST_THUMB: Pixels = px(24.0);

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
        let composed = composed(&self.terminals.composing, &picture);
        let cursor = picture.cursor;
        let input_column = composed.first().map_or(cursor.column, |run| run.column);
        let (is_over, takes_keys) = (tab.terminal.end().is_some(), self.terminals.takes_keys(window));
        let cells = canvas(
            move |bounds, window, cx| {
                let grid = Grid { area: bounds, cell: size(column_width(window), window.line_height()) };
                workspace.update(cx, |workspace, cx| {
                    workspace.fit_terminal(grid, cx);
                    workspace.terminals.input_place = grid.cells(cursor.row, input_column, 1);
                });
                grid
            },
            move |bounds, grid, window, cx| {
                follow_mouse(&painted, picture.clone(), window);
                if takes_keys {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, painted), cx);
                }
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    grid.paint(&picture, window, cx);
                    if !composed.is_empty() {
                        grid.paint_composed(cursor.row, &composed, window, cx);
                    } else if !is_over {
                        grid.paint_cursor(&picture, cursor, takes_keys, window, cx);
                    }
                    if let Some(thumb) = grid.thumb(&picture) {
                        window.paint_quad(fill(thumb, rgb(theme(cx).line_number)).corner_radii(THUMB / 2.0));
                    }
                });
            },
        );
        div()
            .size_full()
            .text_size(sized(px(13.0), cx))
            .line_height(sized(ROW, cx))
            .child(cells.size_full())
            .child(size_wheel(self.terminals.focus.clone()))
    }

    /// Tells the terminal in front how many whole cells there is room for.
    fn fit_terminal(&mut self, grid: Grid, cx: &App) {
        let count = |room: Pixels, each: Pixels| (room / each) as u16;
        // The notice of an ended shell can leave no room for a single row. The backend starts nothing in that.
        let size = possible(TerminalSize {
            columns: count(grid.area.size.width - MARGIN * 2.0, grid.cell.width),
            rows: count(grid.area.size.height - UPPER_MARGIN, grid.cell.height),
            cell_width: f32::from(grid.cell.width).round() as u16,
            cell_height: f32::from(grid.cell.height) as u16,
        });
        self.terminals.size = size;
        self.terminals.grid = grid;
        // Its program draws everything anew for each size, so it hears only of the last one. The window is drawn once more then.
        if !is_settling(cx) {
            self.terminals.tabs[self.terminals.active].terminal.resize(size);
        }
    }
}

/// Where the cells are.
#[derive(Clone, Copy, Default)]
pub(super) struct Grid {
    /// All that belongs to the terminal, with the room around the cells.
    pub area: Bounds<Pixels>,
    pub cell: gpui::Size<Pixels>,
}

impl Grid {
    fn origin(&self) -> Point<Pixels> {
        self.area.origin + point(MARGIN, UPPER_MARGIN)
    }

    /// The nearest cell to the mouse.
    pub fn place_at(&self, pointer: Point<Pixels>) -> Place {
        let from = pointer - self.origin();
        let column = (from.x / self.cell.width).max(0.0);
        // Rounding down is meant, also at the edges.
        Place { row: (from.y / self.cell.height) as usize, column: column as usize, is_right: column.fract() >= 0.5 }
    }

    /// The part of the scrollbar that stands for the rows in view, if there are others.
    pub fn thumb(&self, picture: &Picture) -> Option<Bounds<Pixels>> {
        if picture.history == 0 || self.area.size.height <= px(0.) {
            return None;
        }
        let (rows, history) = (picture.rows.len() as f32, picture.history as f32);
        let height = self.area.size.height;
        let length = (height * (rows / (rows + history))).max(LEAST_THUMB.min(height / 2.0));
        let top = (height - length) * (1.0 - picture.back as f32 / history);
        let corner = self.area.top_right() + point(-THUMB - px(4.0), top);
        Some(Bounds::new(corner, size(THUMB, length)))
    }

    fn cells(&self, row: usize, column: usize, count: usize) -> Bounds<Pixels> {
        let corner = |row: usize, column: usize| {
            self.origin() + point(self.cell.width * column as f32, self.cell.height * row as f32)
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
                self.paint_run(row, run, None, width, window, cx);
            }
        }
    }

    /// Paints the characters, in the colours of the program or in this one.
    fn paint_run(
        &self,
        row: usize,
        run: &Run,
        colour: Option<u32>,
        measure: fn(&Run) -> usize,
        window: &mut Window,
        cx: &mut App,
    ) {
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
            let place = self.cells(row, run.column, measure(run));
            let line = Bounds::new(place.bottom_left() - point(px(0.0), px(4.0)), size(place.size.width, px(1.0)));
            window.paint_quad(fill(line, rgb(of_letters)));
        }
    }

    /// Paints what an input method composes over what is there.
    fn paint_composed(&self, row: usize, runs: &[Run], window: &mut Window, cx: &mut App) {
        for run in runs {
            window.paint_quad(fill(self.cells(row, run.column, composed_width(run)), rgb(theme(cx).background)));
            self.paint_run(row, run, None, composed_width, window, cx);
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
                    below.into_iter().for_each(|run| self.paint_run(row, run, Some(colour), width, window, cx));
                });
            }
            CursorShape::Beam | CursorShape::Underline | CursorShape::Block | CursorShape::HollowBlock => {
                window.paint_quad(outline(place, caret, BorderStyle::Solid));
            }
        }
    }
}

/// Puts what an input method composes at the cursor, sign by sign. If there is too little room, it moves to the left, and its start is cut.
fn composed(text: &str, picture: &Picture) -> Vec<Run> {
    let style = Style {
        letters: CellColour::Default,
        behind: CellColour::Default,
        bold: false,
        dim: false,
        reverse: false,
        underline: true,
        selected: false,
    };
    let runs = text.graphemes(true).map(|sign| Run { column: 0, text: sign.into(), is_wide: false, style });
    let runs: Vec<_> = runs.collect();
    let all: usize = runs.iter().map(composed_width).sum();
    let mut next = (picture.cursor.column as isize).min(picture.columns as isize - all as isize);
    let place = |run: Run| {
        let column = next;
        next += composed_width(&run) as isize;
        Some(Run { column: usize::try_from(column).ok()?, ..run })
    };
    runs.into_iter().filter_map(place).collect()
}

fn colours(style: Style, is_shape: bool, cx: &App) -> (u32, u32) {
    let Style { letters, behind, dim, reverse, selected, .. } = style;
    if selected {
        return (theme(cx).text, theme(cx).selection);
    }
    cell_colours(letters, behind, dim, reverse, is_shape, cx)
}

/// The rows as plain text, for a screen reader. Nobody needs to hear the empty cells at the end, which a selection can have.
pub(super) fn text_of(picture: &Picture) -> String {
    let rows = picture.rows.iter().map(|runs| runs.iter().map(|run| run.text.as_str()).collect::<String>());
    rows.map(|row| row.trim_end().to_string()).collect::<Vec<_>>().join("\n").trim_end().into()
}

/// An input method gives us whole signs, while the terminal assigns cells to each character a program prints.
fn composed_width(run: &Run) -> usize {
    run.text.width()
}

fn width(run: &Run) -> usize {
    run.text.chars().filter_map(UnicodeWidthChar::width).sum()
}

/// The lines and corners from U+2500 to U+257F. Each digit is the line from the middle to one side, which are up, down, left and right:
/// 0 is none, 1 light, 2 heavy and 3 double. The three diagonals have none of them.
#[rustfmt::skip]
const LINES: [u16; 128] = [
    0x0011, 0x0022, 0x1100, 0x2200, 0x0011, 0x0022, 0x1100, 0x2200, 0x0011, 0x0022, 0x1100, 0x2200, 0x0101, 0x0102, 0x0201, 0x0202,
    0x0110, 0x0120, 0x0210, 0x0220, 0x1001, 0x1002, 0x2001, 0x2002, 0x1010, 0x1020, 0x2010, 0x2020, 0x1101, 0x1102, 0x2101, 0x1201,
    0x2201, 0x2102, 0x1202, 0x2202, 0x1110, 0x1120, 0x2110, 0x1210, 0x2210, 0x2120, 0x1220, 0x2220, 0x0111, 0x0121, 0x0112, 0x0122,
    0x0211, 0x0221, 0x0212, 0x0222, 0x1011, 0x1021, 0x1012, 0x1022, 0x2011, 0x2021, 0x2012, 0x2022, 0x1111, 0x1121, 0x1112, 0x1122,
    0x2111, 0x1211, 0x2211, 0x2121, 0x2112, 0x1221, 0x1212, 0x2122, 0x1222, 0x2221, 0x2212, 0x2222, 0x0011, 0x0022, 0x1100, 0x2200,
    0x0033, 0x3300, 0x0103, 0x0301, 0x0303, 0x0130, 0x0310, 0x0330, 0x1003, 0x3001, 0x3003, 0x1030, 0x3010, 0x3030, 0x1103, 0x3301,
    0x3303, 0x1130, 0x3310, 0x3330, 0x0133, 0x0311, 0x0333, 0x1033, 0x3011, 0x3033, 0x1133, 0x3311, 0x3333, 0x0101, 0x0110, 0x1010,
    0x1001, 0x0000, 0x0000, 0x0000, 0x0010, 0x1000, 0x0001, 0x0100, 0x0020, 0x2000, 0x0002, 0x0200, 0x0012, 0x1200, 0x0021, 0x2100,
];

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
    let Some(lines) = (character as usize).checked_sub(0x2500).and_then(|index| LINES.get(index)) else { return false };
    let lines = [12, 8, 4, 0].map(|shift| lines >> shift & 0xf);
    match character {
        '╭'..='╰' => paint_round_corner(lines, cell, colour, window),
        '╱'..='╳' => paint_diagonals(character, cell, colour, window),
        _ => paint_lines(lines, dashes(character), cell, colour, window),
    }
    true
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

/// The square in the middle of a cell that a light line fills.
fn middle(cell: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
    let thick = on_screen(px(1.0), window);
    let start = (cell.center() - point(thick, thick) / 2.0).map(|start| on_screen(start, window));
    Bounds::new(start, size(thick, thick))
}

/// In how many pieces a line is, which is 1 for most.
fn dashes(character: char) -> u8 {
    match character {
        '╌'..='╏' => 2,
        '┄'..='┇' => 3,
        '┈'..='┋' => 4,
        _ => 1,
    }
}

const DOUBLE: u16 = 3;

/// Where a line has its edges, counted in light lines from the start of a light one. A double line has the room of one between its two.
fn edges(line: u16) -> &'static [[f32; 2]] {
    match line {
        0 => &[],
        1 => &[[0.0, 1.0]],
        2 => &[[-0.5, 1.5]],
        _ => &[[-1.0, 0.0], [1.0, 2.0]],
    }
}

/// Where a line that comes from a side of the cell ends in the middle, counted as in [`edges`]. A smaller number is further from that side.
///
/// `beside` are the lines that cross there. If this is one of the two of a double line, the first of them is the one that it meets first.
/// In `╔`, the inner line to the right stops early, at the inner line that goes down. The outer one goes on to the corner.
fn end_of(is_double: bool, beside: [u16; 2], goes_on: bool) -> f32 {
    let stops_early = if is_double { beside[0] == DOUBLE } else { beside == [DOUBLE; 2] && !goes_on };
    match beside.into_iter().max() {
        _ if stops_early => 1.0,
        Some(DOUBLE) => -1.0,
        Some(2) => -0.5,
        _ => 0.0,
    }
}

/// Paints lines from the sides of the cell to its middle, so that they meet there and in the next cell.
fn paint_lines([up, down, left, right]: [u16; 4], dashes: u8, cell: Bounds<Pixels>, colour: u32, window: &mut Window) {
    let middle = middle(cell, window);
    let scale = window.scale_factor();
    // Whole pixels of the screen from the middle, which is on one. If the places were rounded themselves, some lines would be thicker than others.
    let whole = |lines: f32| px((scale.round() * lines + 0.5).floor() / scale);
    for (axis, sides, beside) in
        [(Axis::Horizontal, [left, right], [up, down]), (Axis::Vertical, [up, down], [left, right])]
    {
        let [start, centre, end] = [cell.origin, middle.origin, cell.bottom_right()].map(|place| place.along(axis));
        let mut paint = |from: Pixels, to: Pixels, edges: [f32; 2]| {
            let [near, far] = edges.map(|edge| middle.origin.along(axis.invert()) + whole(edge));
            let corner = |along, across| point(across, across).apply_along(axis, |_| along);
            window.paint_quad(fill(Bounds::from_corners(corner(from, near), corner(to, far)), rgb(colour)));
        };
        if dashes > 1 {
            let at = |dash: u8, part: f32| start + (end - start) * ((f32::from(dash) + part) / f32::from(dashes));
            for edges in edges(sides[0]) {
                (0..dashes).for_each(|dash| paint(at(dash, 0.2), at(dash, 0.8), *edges));
            }
            continue;
        }
        for (side, line) in sides.into_iter().enumerate() {
            for (number, edges) in edges(line).iter().enumerate() {
                let inner = end_of(line == DOUBLE, [beside[number], beside[1 - number]], sides[1 - side] > 0);
                match side {
                    0 => paint(start, centre + whole(1.0 - inner), *edges),
                    _ => paint(centre + whole(inner), end, *edges),
                }
            }
        }
    }
}

fn paint_round_corner([up, _, left, _]: [u16; 4], cell: Bounds<Pixels>, colour: u32, window: &mut Window) {
    let middle = middle(cell, window);
    let (thick, middle) = (middle.size.width, middle.center());
    let end = point(if left > 0 { cell.left() } else { cell.right() }, middle.y);
    let radius = (end.x - middle.x).abs();
    let turn = middle.y + if up > 0 { -radius } else { radius };
    let mut path = PathBuilder::stroke(thick);
    path.move_to(point(middle.x, if up > 0 { cell.top() } else { cell.bottom() }));
    path.line_to(point(middle.x, turn));
    path.curve_to(end, middle);
    window.paint_path(path.build().expect("a corner has points"), rgb(colour));
}

fn paint_diagonals(character: char, cell: Bounds<Pixels>, colour: u32, window: &mut Window) {
    let ends = [(cell.bottom_left(), cell.top_right(), '╲'), (cell.origin, cell.bottom_right(), '╱')];
    for (start, end, _) in ends.into_iter().filter(|(.., other)| character != *other) {
        let mut path = PathBuilder::stroke(px(1.0));
        path.move_to(start);
        path.line_to(end);
        window.paint_path(path.build().expect("a line has points"), rgb(colour));
    }
}
