//! Drawing the document: line numbers, selections, text and carets.
//!
//! For each frame, GPUI first gives the size of the text area to [`Editor::lay_out`], which scrolls to the caret if needed and finds
//! the place of everything in view. That is a [`Screen`]. Then [`Editor::paint`] draws it. Lines out of view cost nothing.

use crate::editor::{Editor, clip, range_of};
use crate::highlight::Syntax;
use crate::line::{Line, Look, column_width};
use crate::long_line::{Measured, Part, Widths};
use crate::problems::Mark;
use crate::scrollbar::{STRIP, Scrollbar};
use crate::test_signs::SIGN_COLUMNS;
use crate::text_size::fixed_place;
use crate::theme::{Theme, theme};
use crate::wrap::{Shown, Wrap};
use gpui::{
    App, BorderStyle, Bounds, Canvas, ContentMask, Context, CursorStyle, ElementInputHandler, Entity, Hitbox,
    HitboxBehavior, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, UnderlineStyle, Window, canvas, fill,
    outline, point, prelude::*, px, rgb, size,
};
use protocol::TAB_COLUMNS;
use std::ops::Range;

/// The number of bytes that are searched for colours at once. All lines in view together can be far longer.
const ASKED_AT_ONCE: usize = 16_384;

/// A place out of view that the caret jumps to is shown below this many other lines, so that what follows it can be read too.
const LINES_ABOVE: f64 = 6.0;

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
    /// At the right of the text. It is empty in a field, and where the whole text is in view.
    pub scrollbar: Scrollbar,
    /// How far the text is scrolled, as in the [`Editor`].
    top: f64,
    left: f64,
    /// What [`Editor::follow_look`] kept in its place the last time, and the version of the text then.
    kept: Option<(usize, u64)>,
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
    pub line: Line,
    /// The offset after its last byte.
    end: usize,
    pub top: Pixels,
    /// How far it is from the start of the line, if that has only one row.
    left: f64,
}

impl Row {
    /// Whether a caret at this offset is shown here. Between two rows of a line, it is at the start of the second one.
    pub fn has(&self, offset: usize) -> bool {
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
        self.place_of_start(offset..offset).map(|(place, _)| place)
    }

    /// Returns the same for the start of a range, and how wide its part in that row is.
    pub fn place_of_start(&self, range: Range<usize>) -> Option<(Point<Pixels>, Pixels)> {
        let row = self.rows.iter().find(|row| row.has(range.start))?;
        let [start, end] = [range.start, range.end.min(row.end)].map(|offset| row.line.x(offset - row.start));
        Some((point(self.left_of(row) + start, row.top), end - start))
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
pub(crate) fn text_area(editor: Entity<Editor>) -> Canvas<(Vec<Hitbox>, Hitbox)> {
    let painted = editor.clone();
    canvas(
        move |bounds, window, cx| editor.update(cx, |editor, cx| editor.lay_out(bounds, window, cx)),
        move |bounds, (buttons, scrollbar), window, cx| {
            buttons.iter().for_each(|button| window.set_cursor_style(CursorStyle::PointingHand, button));
            window.set_cursor_style(CursorStyle::Arrow, &scrollbar);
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
        let is_end = |row: &Row| row.number as usize + 1 == self.document.line_count() && !row.goes_on;
        self.screen.rows.last().is_none_or(is_end)
    }

    /// Finds what is in view, and where. Returns the places beside the text for clicks, which are the line numbers and the marks of changed
    /// lines, and that of the scrollbar, which a field does not have.
    fn lay_out(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) -> (Vec<Hitbox>, Hitbox) {
        let line_height = window.line_height();
        let column = column_width(window);
        let line_count = self.document.line_count();
        let columns = if self.document.is_field() { 0 } else { line_count.to_string().len() + GUTTER_COLUMNS };
        let signs = column * if self.has_test_signs() { SIGN_COLUMNS } else { 0 } as f32;
        let gutter = column * columns as f32 + signs;
        // There is always room for the scrollbar, or wrapped lines would change when it comes.
        let strip = if self.name.is_some() { px(0.0) } else { STRIP };
        let end = bounds.bottom_right() - point(strip, px(0.0));
        let area = Bounds::from_corners(point(bounds.left() + gutter, bounds.top()), end);
        let lines_in_view = f64::from(area.size.height / line_height);
        let lead = self.lead().head;
        let wrap = self.is_wrapped(cx).then(|| Wrap::new(area.size.width, self.tab_columns(), window, cx));
        let has_other_rows = wrap.as_ref().map(Wrap::look) != self.screen.wrap.as_ref().map(Wrap::look);
        if has_other_rows {
            window.on_next_frame(|window, _| window.refresh()); // What is around the text may follow the number of rows.
        }
        let has_other_size = self.screen.column > px(0.0) && column != self.screen.column;
        if has_other_size || has_other_rows {
            self.follow_look(wrap, column, line_height, cx);
        }
        let reveal = std::mem::take(&mut self.reveal);
        let jumps = std::mem::take(&mut self.jumps);
        if reveal {
            let row = self.row_of(lead);
            if jumps {
                self.top = self.below(row, -LINES_ABOVE);
            }
            self.top = self.top.max(self.below(row, 1.0 - lines_in_view)).min(row);
            window.invalidate_character_coordinates(); // The input method's list of choices must follow the caret.
        }
        let is_smaller = area.size.height < self.screen.area.size.height || has_other_size;
        if self.follows_end.is_some() && is_smaller && self.is_drawn() && self.shows_end() {
            self.top = line_count as f64; // Otherwise the end would be out of view, as if the user had scrolled up.
        }
        let most = self.below(line_count as f64, -lines_in_view);
        self.top = self.top.min(most).max(0.0);

        // The first row can start above the view.
        let (first, rows_above, hidden) = self.row_at(self.top);
        let rows_in_view = (hidden + lines_in_view).ceil() as usize;
        let shown: Vec<_> = self.rows_from(first).skip(rows_above).take(rows_in_view).collect();
        let mut measured = Vec::new();
        for row in &shown {
            let text = self.document.slice(row.bytes.clone()).unwrap_or_default();
            measured.push(self.widths.measure(&text, row.bytes.start, self.tab_columns(), window));
        }
        self.scroll_sideways(&measured, reveal, area.size.width, window);
        let view = self.left..self.left + f64::from(area.size.width);
        let view_end = shown.last().map_or(0, |row| row.bytes.end);
        let mut code = Code::default();
        let mut rows = Vec::new();
        for (index, (row, measured)) in shown.iter().zip(&measured).enumerate() {
            let top = area.top() + line_height * (index as f64 - hidden) as f32;
            let part = measured.part(measured.pieces_between(view.clone()), window);
            rows.push(self.lay_out_row(row, part, top, view_end, &mut code, theme(cx), window));
        }

        let count = line_count as f64;
        let scrollbar = Scrollbar {
            strip: Bounds::new(area.top_right(), size(strip, area.size.height)),
            above: self.top / count,
            shown: (self.below(self.top, lines_in_view) - self.top) / count,
            most: most / count,
        };
        let on_scrollbar = if scrollbar.thumb().is_some() { scrollbar.strip } else { Bounds::default() };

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
            scrollbar,
            top: self.top,
            left: self.left,
            kept: self.screen.kept,
            wrap: self.screen.wrap.take(),
        };
        let places = [numbers].into_iter().chain(self.places_of_marks().into_iter().map(|(_, place)| place));
        let mut hitbox = |place| window.insert_hitbox(place, HitboxBehavior::Normal);
        (places.map(&mut hitbox).collect(), hitbox(on_scrollbar))
    }

    /// The letters have another size than in the last drawing, or the lines other rows. What the user looks at stays in its place, and the
    /// caret in view.
    fn follow_look(&mut self, wrap: Option<Wrap>, column: Pixels, line_height: Pixels, cx: &App) {
        let old = (self.screen.column, self.screen.line_height);
        if old.0 == px(0.0) {
            self.screen.wrap = wrap;
            return; // Nobody has seen it yet.
        }
        let caret = self.screen.place_of(self.lead().head);
        // Unless the user has just scrolled away from it.
        self.reveal |= self.top == self.screen.top && caret.is_some_and(|caret| self.screen.area.contains(&caret));
        let mut fixed = px(0.0);
        if old.0 != column {
            fixed = fixed_place(&self.focus, self.screen.area.top(), cx);
            self.left *= f64::from(column / old.0);
            self.widths = Widths::default();
        }
        let mut place = self.below(self.top, f64::from(fixed / old.1));
        let (line, row, hidden) = self.row_at(place);
        let row = self.rows_from(line).nth(row).map(|row| row.bytes);
        self.screen.wrap = wrap;
        if let Some(row) = row {
            // The start of this row can be before what was kept the last time. To keep that instead would scroll up a little each time.
            let version = self.document.version();
            let kept = self.screen.kept.filter(|(kept, then)| *then == version && row.contains(kept));
            let (start, _) = *self.screen.kept.insert(kept.unwrap_or((row.start, version)));
            place = self.below(self.row_of(start), hidden);
        }
        self.top = self.below(place, -f64::from(fixed / line_height));
        self.keep_selection();
    }

    /// Scrolls sideways to the caret if needed, but not past the end of the longest line in view.
    fn scroll_sideways(&mut self, lines: &[Measured], reveal: bool, view: Pixels, window: &Window) {
        if self.screen.wrap.is_some() {
            self.left = 0.0;
            return;
        }
        let (view, column) = (f64::from(view), f64::from(column_width(window)));
        // One column more than the text, so that a caret at the end is in view too.
        let widest = lines.iter().map(|line| line.width).fold(0.0, f64::max) + column;
        self.left = self.left.min(widest - view).max(0.0);
        let caret = self.lead().head;
        if reveal && let Some(line) = lines.iter().find(|line| line.has(caret)) {
            let part = line.part(line.piece_at(caret), window);
            let text = self.document.slice(part.bytes.clone()).unwrap_or_default();
            let looks = vec![Look { colour: 0, underlined: false }; text.len()];
            let line = Line::with_cuts(text, &looks, &part.cuts, self.tab_columns(), window);
            let x = part.left + f64::from(line.x(caret - part.bytes.start));
            self.left = self.left.max(x + column - view).min(x);
        }
    }

    /// Finds the place of each character in this part of a row, and its colour.
    #[expect(clippy::too_many_arguments, reason = "they are what is known of the view")]
    fn lay_out_row(
        &self,
        row: &Shown,
        part: Part,
        top: Pixels,
        view_end: usize,
        code: &mut Code,
        theme: &Theme,
        window: &Window,
    ) -> Row {
        let Part { bytes: Range { start, end }, left, cuts } = part;
        if code.of(&(start..end)).is_none() {
            let part = start..view_end.min(start.saturating_add(ASKED_AT_ONCE)).max(end);
            *code = Code { start, found: self.syntax(part) };
        }
        let code = code.of(&(start..end)).unwrap_or_default().iter();
        let look = |&syntax: &Syntax| Look { colour: theme.code(syntax), underlined: false };
        let mut looks: Vec<_> = code.map(look).collect();
        for range in &self.composing {
            for look in &mut looks[clip(range, start..end)] {
                look.underlined = true;
            }
        }
        let line = Line::with_cuts(
            self.document.slice(start..end).unwrap_or_default(),
            &looks,
            &cuts,
            self.tab_columns(),
            window,
        );
        Row { number: row.line, is_first: row.is_first, goes_on: row.goes_on, start, line, end, top, left }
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
        self.paint_scrollbar(theme, window);
        window.with_content_mask(Some(ContentMask { bounds: self.screen.area }), |window| {
            for found in in_view(&self.found, Range::clone, &self.screen.rows) {
                self.paint_behind(found, theme.found, window);
            }
            for selected in in_view(self.document.selections(), range_of, &self.screen.rows) {
                self.paint_behind(&range_of(selected), theme.selection, window);
            }
            for row in &self.screen.rows {
                row.line.paint(point(self.screen.left_of(row), row.top), window, cx);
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
                let is_elsewhere = mark.range.start > row.end || mark.range.end < row.start;
                // Where one row ends, the next one starts. Something missing there is shown only once.
                if is_elsewhere || mark.range.is_empty() && !row.has(mark.range.start) {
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

/// A short text in one colour, such as a line number.
pub(crate) fn plain_line(text: &str, colour: u32, window: &Window) -> Line {
    Line::new(text.into(), &vec![Look { colour, underlined: false }; text.len()], TAB_COLUMNS, window)
}
