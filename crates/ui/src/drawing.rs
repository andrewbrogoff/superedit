//! Drawing the document: line numbers, selections, text and carets.
//!
//! For each frame, GPUI first gives the size of the text area to [`Editor::lay_out`], which scrolls to the caret if needed and finds
//! the place of everything in view. That is a [`Screen`]. Then [`Editor::paint`] draws it. Lines out of view cost nothing.

use crate::editor::{Editor, clip, range_of};
use crate::highlight::Syntax;
use crate::line::{Line, Look, column_width};
use crate::long_line::{Measured, Part, Widths};
use crate::problems::Mark;
use crate::test_signs::SIGN_COLUMNS;
use crate::text_size::fixed_place;
use crate::theme::{Theme, theme};
use crate::wrap::Wrap;
use gpui::{
    App, BorderStyle, Bounds, Canvas, ContentMask, Context, CursorStyle, ElementInputHandler, Entity, Hitbox,
    HitboxBehavior, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, UnderlineStyle, Window, canvas, fill,
    outline, point, prelude::*, px, rgb, size,
};
use std::ops::Range;
use text::Buffer;

/// A line that is shown in several rows, or in the view of differences, is drawn up to this many characters.
pub(crate) const DRAWN_CHARACTERS: usize = 10_000;

/// Columns behind that many characters, which have one or two UTF-16 units each. If one of these is inside a character, the other is not.
const ENOUGH_COLUMNS: [u32; 2] = [20_000, 20_001];

/// The number of bytes that are searched for colours at once. All lines in view together can be far longer.
const ASKED_AT_ONCE: usize = 16_384;

/// Shown after a line that is not drawn to its end.
pub(crate) const CUT_OFF: &str = " … this line is too long to show in full";

/// The columns beside the line numbers: one before them and two behind.
const GUTTER_COLUMNS: usize = 3;

/// How far above the lower end of a line the wavy line under a problem starts.
const WAVE: Pixels = px(4.0);

/// How far the mark of a breakpoint reaches beyond the number of its line, and how far it stays away from the lines above and below.
const MARK_MARGIN: Pixels = px(4.0);
const MARK_GAP: Pixels = px(2.0);

pub(crate) const CARET_WIDTH: Pixels = px(2.0);

/// What was drawn last, and where.
#[derive(Default)]
pub(crate) struct Screen {
    /// The part of the window that shows text, to the right of the line numbers.
    pub area: Bounds<Pixels>,
    /// The part with the line numbers. A field has none, so there it is less than empty.
    numbers: Bounds<Pixels>,
    /// How far the lines go in between, where the signs of tests are.
    pub test_signs: Range<Pixels>,
    pub line_height: Pixels,
    column: Pixels,
    /// The version of the text that was drawn.
    version: u64,
    pub rows: Vec<Row>,
    /// How far the text is scrolled sideways, as in the [`Editor`].
    left: f64,
    /// `None` if each line has one row.
    pub wrap: Option<Wrap>,
}

/// One line of the document in view, or a part of it.
pub(crate) struct Row {
    /// Of the line.
    pub number: u32,
    pub is_first: bool,
    /// Whether the line has another row after this one.
    goes_on: bool,
    /// The offset of its first byte.
    pub start: usize,
    /// What is drawn: all of it, unless it is the last row of a very long line.
    pub line: Line,
    /// The offset after its last byte.
    end: usize,
    pub top: Pixels,
    /// How far it is from the start of the line, if that has only one row.
    left: f64,
}

impl Row {
    /// What to show behind the line if it is not drawn to its end.
    fn mark(&self) -> &'static str {
        if self.start + self.line.len() < self.end { CUT_OFF } else { "" }
    }

    /// Whether a caret at this offset is shown here. Between two rows of a line, it is at the start of the second one.
    fn has(&self, offset: usize) -> bool {
        self.start <= offset && offset <= self.end && !(self.goes_on && offset == self.end)
    }

    /// Returns the place for a caret that is nearest to a distance from the start of the row.
    pub fn nearest(&self, x: Pixels) -> usize {
        let place = self.start + self.line.nearest(x);
        if self.has(place) { place } else { self.start + self.line.character_at(x).start }
    }
}

impl Screen {
    /// The number of lines for Page Up and Page Down. It is never zero, or these keys would do nothing in a tiny window.
    pub fn page(&self) -> u32 {
        ((self.area.size.height / self.line_height) as u32).max(1)
    }

    /// The line whose number is at a place.
    pub fn number_at(&self, place: Point<Pixels>) -> Option<u32> {
        let is_beside = |row: &&Row| (row.top..row.top + self.line_height).contains(&place.y);
        self.rows.iter().find(is_beside).filter(|_| self.numbers.contains(&place)).map(|row| row.number)
    }

    /// Returns the line at a height. Above and below the text it is the nearest line in view.
    pub fn row_at(&self, y: Pixels) -> Option<&Row> {
        self.rows.iter().find(|row| y < row.top + self.line_height).or(self.rows.last())
    }

    /// The left end of a row. It can be out of view.
    pub fn left_of(&self, row: &Row) -> Pixels {
        self.area.left() + Pixels::from(row.left - self.left)
    }

    /// Returns the upper end of a caret at an offset, or `None` if that is far out of view.
    pub fn place_of(&self, offset: usize) -> Option<Point<Pixels>> {
        let row = self.rows.iter().find(|row| row.has(offset))?;
        Some(point(self.left_of(row) + row.line.x(offset - row.start), row.top))
    }
}

/// What the code of some lines is, with one entry for each byte from `start` on.
///
/// Searching the code takes about as long for one line as for a whole screen of them, so it is done for many lines at once.
#[derive(Default)]
struct Code {
    start: usize,
    found: Vec<Syntax>,
}

impl Code {
    /// Returns the entries of a later part, or `None` if it has not been searched.
    fn of(&self, part: &Range<usize>) -> Option<&[Syntax]> {
        self.found.get(part.start - self.start..part.end - self.start)
    }
}

/// The element that shows the document.
pub(crate) fn text_area(editor: Entity<Editor>) -> Canvas<Vec<Hitbox>> {
    let painted = editor.clone();
    canvas(
        move |bounds, window, cx| editor.update(cx, |editor, cx| editor.lay_out(bounds, window, cx)),
        move |bounds, buttons, window, cx| {
            buttons.iter().for_each(|button| window.set_cursor_style(CursorStyle::PointingHand, button));
            painted.update(cx, |editor, cx| editor.paint(bounds, window, cx));
        },
    )
    .size_full()
}

impl Editor {
    /// Whether the text on the screen is the newest. If not, the places in [`Screen`] are not those of the text.
    pub(crate) fn is_drawn(&self) -> bool {
        self.screen.version == self.document.version()
    }

    /// Whether the last line was in view.
    pub(crate) fn shows_end(&self) -> bool {
        self.screen.rows.last().is_none_or(|row| row.number as usize + 1 == self.document.line_count())
    }

    /// Finds what is in view, and where. Returns the places beside the text for clicks: the line numbers and the marks of changed lines.
    fn lay_out(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) -> Vec<Hitbox> {
        let line_height = window.line_height();
        let column = column_width(window);
        let line_count = self.document.line_count();
        let columns = if self.document.is_field() { 0 } else { line_count.to_string().len() + GUTTER_COLUMNS };
        let signs = column * if self.has_test_signs() { SIGN_COLUMNS } else { 0 } as f32;
        let gutter = column * columns as f32 + signs;
        let area = Bounds::from_corners(point(bounds.left() + gutter, bounds.top()), bounds.bottom_right());
        let lines_in_view = f64::from(area.size.height / line_height);
        let lead = self.lead().head;
        let wrap = self.wraps.then(|| Wrap::new(area.size.width, window, cx));
        if wrap.as_ref().map(|wrap| wrap.width) != self.screen.wrap.as_ref().map(|wrap| wrap.width) {
            window.on_next_frame(|window, _| window.refresh()); // What is around the text may follow the number of rows.
        }
        self.screen.wrap = wrap;

        let has_other_size = self.screen.column > px(0.0) && column != self.screen.column;
        if has_other_size {
            self.follow_size(column, line_height, cx);
        }
        let reveal = std::mem::take(&mut self.reveal);
        if reveal {
            let row = self.row_of(lead);
            self.top = self.top.max(self.below(row, 1.0 - lines_in_view)).min(row);
            window.invalidate_character_coordinates(); // The input method's list of choices must follow the caret.
        }
        let is_smaller = area.size.height < self.screen.area.size.height || has_other_size;
        if self.follows_end.is_some() && is_smaller && self.is_drawn() && self.shows_end() {
            self.top = line_count as f64; // Otherwise the end would be out of view, as if the user had scrolled up.
        }
        self.top = self.top.min(self.below(line_count as f64, -lines_in_view)).max(0.0);

        let first = self.top as usize;
        let last = ((self.top + lines_in_view).ceil() as usize).min(line_count);
        let mut measured = Vec::new();
        for line in if self.wraps { 0..0 } else { first..last } {
            let (start, text) = (self.whole_line(line as u32).start, self.document.line(line).unwrap_or_default());
            measured.push(self.widths.measure(&text, start, window));
        }
        self.scroll_sideways(&measured, reveal, area.size.width, window);
        let view_end = self.whole_line(last.saturating_sub(1) as u32).end;
        let mut code = Code::default();
        let mut rows = Vec::new();
        // The first line can start above the view.
        let mut above = (first as f64 - self.top) * (self.breaks(first).len() + 1) as f64;
        for number in first..last {
            let part = measured
                .get(number - first)
                .map(|line| line.part(line.pieces_between(self.left..self.left + f64::from(area.size.width)), window));
            for mut row in self.lay_out_line(number as u32, part, view_end, &mut code, theme(cx), window) {
                row.top = area.top() + line_height * above as f32;
                above += 1.0;
                if above > 0.0 && row.top < area.bottom() {
                    rows.push(row);
                }
            }
        }

        let test_signs = area.left() - column - signs..area.left() - column;
        let numbers = Bounds::from_corners(bounds.origin, point(test_signs.start, bounds.bottom()));
        self.screen = Screen {
            area,
            numbers,
            test_signs,
            line_height,
            column,
            version: self.document.version(),
            rows,
            left: self.left,
            wrap: self.screen.wrap.take(),
        };
        let places = [numbers].into_iter().chain(self.places_of_marks().into_iter().map(|(_, place)| place));
        places.map(|place| window.insert_hitbox(place, HitboxBehavior::Normal)).collect()
    }

    /// The letters have another size than in the last drawing. What the user looks at stays in its place, and the caret in view.
    fn follow_size(&mut self, column: Pixels, line_height: Pixels, cx: &App) {
        let caret = self.screen.place_of(self.lead().head);
        self.reveal |= caret.is_some_and(|caret| self.screen.area.contains(&caret));
        let fixed = fixed_place(&self.focus, self.screen.area.top(), cx);
        self.top += f64::from(fixed / self.screen.line_height) - f64::from(fixed / line_height);
        self.left *= f64::from(column / self.screen.column);
        self.widths = Widths::default();
        self.keep_selection();
    }

    /// Scrolls sideways to the caret if needed, but not past the end of the longest line in view.
    fn scroll_sideways(&mut self, lines: &[Measured], reveal: bool, view: Pixels, window: &Window) {
        let (view, column) = (f64::from(view), f64::from(column_width(window)));
        // One column more than the text, so that a caret at the end is in view too.
        let widest = lines.iter().map(|line| line.width).fold(0.0, f64::max) + column;
        self.left = self.left.min(widest - view).max(0.0);
        let caret = self.lead().head;
        if reveal && let Some(line) = lines.iter().find(|line| line.has(caret)) {
            let part = line.part(line.piece_at(caret), window);
            let text = self.document.slice(part.bytes.clone()).unwrap_or_default();
            let looks = vec![Look { colour: 0, underlined: false }; text.len()];
            let line = Line::with_cuts(text, &looks, &part.cuts, window);
            let x = part.left + f64::from(line.x(caret - part.bytes.start));
            self.left = self.left.max(x + column - view).min(x);
        }
    }

    /// Returns the rows of a line, which have no place yet: one with this part of it, or all of them if lines are wrapped.
    fn lay_out_line(
        &self,
        number: u32,
        part: Option<Part>,
        view_end: usize,
        code: &mut Code,
        theme: &Theme,
        window: &Window,
    ) -> Vec<Row> {
        let (start, text) = match &part {
            Some(part) => (part.bytes.start, self.document.slice(part.bytes.clone()).unwrap_or_default()),
            None => drawn_text(&self.document, number),
        };
        let drawn = start..start + text.len();
        if code.of(&drawn).is_none() {
            let part = start..view_end.min(start.saturating_add(ASKED_AT_ONCE)).max(drawn.end);
            *code = Code { start, found: self.syntax(part) };
        }
        let code = code.of(&drawn).unwrap_or_default().iter();
        let look = |&syntax: &Syntax| Look { colour: theme.code(syntax), underlined: false };
        let mut looks: Vec<_> = code.map(look).collect();
        for range in &self.composing {
            for look in &mut looks[clip(range, drawn.clone())] {
                look.underlined = true;
            }
        }
        if let Some(Part { bytes, left, cuts }) = part {
            let line = Line::with_cuts(text, &looks, &cuts, window);
            return vec![Row {
                number,
                is_first: true,
                goes_on: false,
                start,
                line,
                end: bytes.end,
                top: px(0.0),
                left,
            }];
        }
        let end = self.document.offset(text::Point { line: number, utf16: u32::MAX }).unwrap_or(start);
        let mut rows = Vec::new();
        let mut row_start = start;
        let breaks = self.breaks(number as usize).into_iter().map(|at| (at, at, true));
        for (row_end, drawn_end, goes_on) in breaks.chain([(end, drawn.end, false)]) {
            let part = row_start - start..drawn_end - start;
            let line = Line::new(text[part.clone()].into(), &looks[part], window);
            let is_first = row_start == start;
            rows.push(Row { number, is_first, goes_on, start: row_start, line, end: row_end, top: px(0.0), left: 0.0 });
            row_start = row_end;
        }
        rows
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.follows_end.is_none() {
            let input = ElementInputHandler::new(self.screen.area, cx.entity());
            window.handle_input(&self.focus, input, cx);
        }
        self.listen_for_mouse(window, cx);

        let theme = theme(cx);
        if !self.document.is_field() {
            self.paint_line_numbers(bounds, theme, window, cx);
            self.paint_changed_lines(theme, window);
        }
        window.with_content_mask(Some(ContentMask { bounds: self.screen.area }), |window| {
            for found in in_view(&self.found, Range::clone, &self.screen.rows) {
                self.paint_behind(found, theme.found, window);
            }
            for selected in in_view(self.document.selections(), range_of, &self.screen.rows) {
                self.paint_behind(&range_of(selected), theme.selection, window);
            }
            for row in &self.screen.rows {
                let origin = point(self.screen.left_of(row), row.top);
                row.line.paint(origin, window, cx);
                let end = point(origin.x + row.line.width(), row.top);
                plain_line(row.mark(), theme.line_number, window).paint(end, window, cx);
            }
            self.paint_marks(theme, window);
            if self.focus.is_focused(window) {
                self.paint_brackets(theme, window);
                self.paint_carets(theme, window);
            }
        });
    }

    /// Follows the mouse everywhere, because a drag can leave the editor and end elsewhere.
    fn listen_for_mouse(&self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.entity();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() {
                editor.update(cx, |editor, cx| editor.mouse_moved(event, cx));
            }
        });
        let editor = cx.entity();
        window.on_mouse_event(move |event: &MouseUpEvent, _, _, cx| {
            if event.button == MouseButton::Left {
                editor.update(cx, |editor, cx| editor.mouse_released(event, cx));
            }
        });
    }

    /// Draws the line numbers, and a background for the line of the caret and for the one at which the program is paused.
    fn paint_line_numbers(&self, bounds: Bounds<Pixels>, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.line_of(self.lead().head);
        let paused = self.paused_line();
        for (number, colour) in [(Some(current), theme.caret_line), (paused, theme.paused_line)] {
            for row in self.screen.rows.iter().filter(|row| Some(row.number) == number) {
                let whole_width = size(bounds.size.width, self.screen.line_height);
                window.paint_quad(fill(Bounds::new(point(bounds.left(), row.top), whole_width), rgb(colour)));
            }
        }
        let right = self.screen.test_signs.start - column_width(window);
        let (breakpoints, refused) = (self.breakpoints(), self.refused_breakpoints());
        for row in self.screen.rows.iter().filter(|row| row.is_first) {
            let has_breakpoint = breakpoints.contains(&row.number);
            let is_refused = refused.contains(&row.number);
            let colour = match row.number {
                _ if is_refused => theme.error,
                _ if has_breakpoint => theme.background,
                number if number == current || Some(number) == paused => theme.text,
                _ => theme.line_number,
            };
            let number = plain_line(&(row.number + 1).to_string(), colour, window);
            let place = point(right - number.width(), row.top);
            if has_breakpoint {
                let start = place + point(-MARK_MARGIN, MARK_GAP);
                let end = point(right + MARK_MARGIN, row.top + self.screen.line_height - MARK_GAP);
                let place = Bounds::from_corners(start, end);
                let mark = if is_refused {
                    outline(place, rgb(theme.error), BorderStyle::Solid)
                } else {
                    fill(place, rgb(theme.error))
                };
                window.paint_quad(mark.corner_radii(MARK_MARGIN));
            }
            number.paint(place, window, cx);
        }
    }

    /// Gives a part of the text a background.
    fn paint_behind(&self, place: &Range<usize>, colour: u32, window: &mut Window) {
        for row in &self.screen.rows {
            let part = clip(place, row.start..row.start + row.line.len());
            let left = row.line.x(part.start);
            let mut right = row.line.x(part.end);
            if place.contains(&row.end) && !row.goes_on {
                right += column_width(window); // Shows that the line ending is selected too.
            }
            if left == right {
                continue;
            }
            let origin = point(self.screen.left_of(row) + left, row.top);
            let bounds = Bounds::new(origin, size(right - left, self.screen.line_height));
            window.paint_quad(fill(bounds, rgb(colour)));
        }
    }

    /// Draws a box around the bracket beside the caret and the one that belongs to it.
    fn paint_brackets(&self, theme: &Theme, window: &mut Window) {
        let known = self.highlighter.as_ref();
        let pair = known.and_then(|known| known.brackets_at(&self.document, self.lead().head));
        for bracket in pair.into_iter().flatten() {
            let Some(row) = self.screen.rows.iter().find(|row| row.has(bracket)) else { continue };
            let [left, right] = [bracket, bracket + 1].map(|place| row.line.x(place - row.start));
            let origin = point(self.screen.left_of(row) + left, row.top);
            let bounds = Bounds::new(origin, size(right - left, self.screen.line_height));
            window.paint_quad(outline(bounds, rgb(theme.line_number), BorderStyle::Solid));
        }
    }

    /// The problems in view, each with its place in one line.
    pub(crate) fn marks_in_view(&self, window: &Window) -> Vec<(&Mark, Bounds<Pixels>)> {
        let mut places = Vec::new();
        for mark in &self.marks {
            for row in &self.screen.rows {
                if mark.range.start > row.end || mark.range.end < row.start {
                    continue;
                }
                let part = clip(&mark.range, row.start..row.start + row.line.len());
                let left = row.line.x(part.start);
                let mut width = row.line.x(part.end) - left;
                if mark.range.is_empty() {
                    width = column_width(window); // Such as where something is missing.
                }
                let origin = point(self.screen.left_of(row) + left, row.top);
                places.push((mark, Bounds::new(origin, size(width, self.screen.line_height))));
            }
        }
        places
    }

    /// Draws a wavy line under each problem.
    fn paint_marks(&self, theme: &Theme, window: &mut Window) {
        for (mark, place) in self.marks_in_view(window) {
            let color = Some(rgb(theme.severity(mark.found.severity)).into());
            let style = UnderlineStyle { thickness: px(1.0), color, wavy: true };
            window.paint_underline(point(place.left(), place.bottom() - WAVE), place.size.width, &style);
        }
    }

    fn paint_carets(&self, theme: &Theme, window: &mut Window) {
        for selection in in_view(self.document.selections(), range_of, &self.screen.rows) {
            if let Some(place) = self.screen.place_of(selection.head) {
                let caret = Bounds::new(place, size(CARET_WIDTH, self.screen.line_height));
                window.paint_quad(fill(caret, rgb(theme.caret)));
            }
        }
    }
}

/// Of places from top to bottom, those that are in view.
fn in_view<'places, T>(places: &'places [T], range: impl Fn(&T) -> Range<usize>, rows: &[Row]) -> &'places [T] {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return &[] };
    let start = places.partition_point(|place| range(place).end < first.start);
    let end = places.partition_point(|place| range(place).start <= last.end);
    &places[start..end]
}

/// Returns where a line starts, and what is drawn of it: all, unless it is very long.
pub(crate) fn drawn_text(buffer: &Buffer, line: u32) -> (usize, String) {
    let offset_of = |utf16| buffer.offset(text::Point { line, utf16 });
    let start = offset_of(0).unwrap_or(buffer.len());
    // A line can be as long as the document, so only its beginning is copied.
    let limit = ENOUGH_COLUMNS.into_iter().find_map(offset_of).unwrap_or(start);
    let mut text = buffer.slice(start..limit).unwrap_or_default();
    if let Some((drawn, _)) = text.char_indices().nth(DRAWN_CHARACTERS) {
        text.truncate(drawn);
    }
    (start, text)
}

/// A short text in one colour, such as a line number.
pub(crate) fn plain_line(text: &str, colour: u32, window: &Window) -> Line {
    Line::new(text.into(), &vec![Look { colour, underlined: false }; text.len()], window)
}
