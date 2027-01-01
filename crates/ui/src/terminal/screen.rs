//! What a terminal shows, made from the bytes that its programs print. alacritty_terminal does the real work: it knows what each control
//! sequence means and keeps the rows. This adds what it lacks: limits on memory, and invalid text that stays visible.
//!
//! Nothing here knows of threads or of the window. The fuzzer builds this file without the rest of the crate.

use crate::CellColour;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
pub use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
pub use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::{
    Config, Term,
    cell::{Cell, Flags},
    test::TermSize,
};
pub use alacritty_terminal::vte::ansi::CursorShape;
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, Color, CursorStyle, Handler, LineClearMode, Mode, NamedPrivateMode, PrivateMode,
    Processor, Rgb, StandardCharset, TabulationClearMode,
};
use protocol::TerminalSize;
use std::cell::RefCell;
use std::mem::{replace, take};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Cells of both screens and the history together. A full terminal takes about 25 MB.
const MOST_CELLS: usize = 1_000_000;
const MOST_HISTORY: usize = 10_000;
/// Any size within these leaves room for both screens. With a single column, a wide character would crash alacritty_terminal.
const COLUMNS: (u16, u16) = (2, 1000);
const ROWS: (u16, u16) = (1, 500);

/// Signs without a width of their own on one character, such as accents. The flag of Scotland needs seven.
const MOST_MARKS: usize = 8;
/// Bytes in a title, or in another text for the terminal itself. A longer one is left out.
const MOST_STRING: usize = 4 << 10;
/// Bytes of answers to one piece of output. No real program asks for that much at once.
const MOST_ANSWERS: usize = 64 << 10;

/// How many rows above the screen are compared to see whether a selection still has its text.
const MOST_COMPARED: i32 = 100;

/// Marks the blank cells that a tab has passed after its first one. This is the flag of italics, because superedit draws none. Whoever draws them needs another
/// mark for these cells.
const PASSED: Flags = Flags::ITALIC;

/// Each change of it lets all rows scroll again.
const COLUMN_MODE: PrivateMode = PrivateMode::Named(NamedPrivateMode::ColumnMode);

/// How long a program may keep a half-finished picture from the user.
const LONGEST_UPDATE: Duration = Duration::from_millis(150);
/// vte 0.15 ends an update before adding the byte that would bring it to 2 MiB minus one.
const MOST_IN_UPDATE: usize = (2 << 20) - 2;

const ESCAPE: u8 = 0x1b;

/// The colours by number, as programs know them: the 256, then those of the text, the background and the cursor.
pub type Colours = [u32; 259];

/// The rows that the user looks at, at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    /// How many cells each row has.
    pub columns: usize,
    /// From top to bottom. Empty cells at the end of a row are left out.
    pub rows: Vec<Vec<Run>>,
    /// It has a place even if the program hides it. If the user looks at older rows, that can be below the last one here.
    pub cursor: Cursor,
    /// How many older rows there are above the screen of the program.
    pub history: usize,
    /// How many rows the user has scrolled back.
    pub back: usize,
    /// Rows that have left the top of the screen, including rows since forgotten.
    pub scrolled: usize,
    /// The second screen has its own rows, even if they show the same letters.
    pub alternate: bool,
    /// When output has arrived since this picture, a drag has to check the rows between its ends too.
    pub revision: usize,
    /// What the program calls itself. Empty if it says nothing.
    pub title: String,
}

/// Some characters of a row that look alike. Either each of them fills one cell, or it is only one: a wide character, or one with accents.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// Where it starts.
    pub column: usize,
    /// The characters.
    pub text: String,
    /// Its only character fills two cells.
    pub is_wide: bool,
    /// How to draw it.
    pub style: Style,
}

/// How a cell looks. `cell_colours` makes the final colours of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// The colour of the character.
    pub letters: CellColour,
    /// The colour of the cell.
    pub behind: CellColour,
    /// In the bold font.
    pub bold: bool,
    /// Fainter.
    pub dim: bool,
    /// The two colours are swapped.
    pub reverse: bool,
    /// Whatever kind of line the program asked for.
    pub underline: bool,
    /// The user has selected it.
    pub selected: bool,
}

/// Where the next character goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cursor {
    /// Counted from the top.
    pub row: usize,
    /// On a wide character, its first cell.
    pub column: usize,
    /// As the program wants it.
    pub shape: CursorShape,
}

/// A place in the rows of a [`Picture`], such as where the mouse is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Counted from the top.
    pub row: usize,
    /// The cell.
    pub column: usize,
    /// Whether it is in the right half of the cell. A selection has only the cells of which it reaches the middle.
    pub is_right: bool,
}

/// One terminal, without its programs.
pub struct Screen {
    parser: Processor,
    grid: Limited,
    /// The start of a character whose other bytes have not come yet. At most three bytes.
    unfinished: Vec<u8>,
    held: Held,
    has_changed: bool,
    revision: usize,
    has_focus: bool,
    update_ends: Option<Instant>,
}

/// The part of a control sequence that nobody else has seen yet.
enum Held {
    Nothing,
    Escape,
    String(Vec<u8>),
}

/// What the grid has to say to others.
#[derive(Clone, Default)]
struct Said(Rc<RefCell<Words>>);

#[derive(Default)]
struct Words {
    title: String,
    answers: Vec<u8>,
}

impl Said {
    fn answer(&self, text: &str) {
        let answers = &mut self.0.borrow_mut().answers;
        if answers.len() + text.len() <= MOST_ANSWERS {
            answers.extend(text.as_bytes());
        }
    }
}

impl EventListener for Said {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) => self.answer(&text),
            Event::Title(title) => self.0.borrow_mut().title = title,
            Event::ResetTitle => self.0.borrow_mut().title.clear(),
            _ => {}
        }
    }
}

/// The size that a terminal gets if the window has room for this one. The system counts its pixels in 16 bits.
pub fn possible(size: TerminalSize) -> TerminalSize {
    let columns = size.columns.clamp(COLUMNS.0, COLUMNS.1);
    let rows = size.rows.clamp(ROWS.0, ROWS.1);
    let cell_width = size.cell_width.clamp(1, u16::MAX / columns);
    let cell_height = size.cell_height.clamp(1, u16::MAX / rows);
    TerminalSize { columns, rows, cell_width, cell_height }
}

/// How many rows may be kept above the screen. alacritty_terminal reserves up to 1,000 rows more, so that it can scroll fast.
fn history(size: TerminalSize) -> usize {
    (MOST_CELLS / usize::from(size.columns) - 2 * usize::from(size.rows)).min(MOST_HISTORY)
}

fn config(history: usize) -> Config {
    Config { scrolling_history: history, ..Config::default() }
}

fn cells(size: TerminalSize) -> TermSize {
    TermSize::new(size.columns.into(), size.rows.into())
}

impl Screen {
    /// An empty one. If the size is not [`possible`], it gets the nearest that is.
    pub fn new(size: TerminalSize, colours: Colours) -> Self {
        let (size, said) = (possible(size), Said::default());
        let term = Term::new(config(history(size)), &cells(size), said.clone());
        Self {
            parser: Processor::new(),
            grid: Limited { term, said, size, colours, keeps_first: false, scrolled: 0 },
            unfinished: Vec::new(),
            held: Held::Nothing,
            has_changed: true,
            revision: 0,
            has_focus: false,
            update_ends: None,
        }
    }

    /// Takes the next piece of what the programs print.
    pub fn print(&mut self, bytes: &[u8]) {
        self.watch_selection(|screen| screen.parse(bytes));
    }

    fn parse(&mut self, bytes: &[u8]) {
        // Counting bytes keeps the picture independent of where the input was cut.
        self.revision = self.revision.wrapping_add(bytes.len());
        let text = self.decode(bytes);
        let waiting = self.parser.sync_bytes_count();
        let read = self.advance(text.as_bytes());
        // While a program updates its picture, what it prints only waits in the parser.
        if self.parser.sync_bytes_count() < waiting + read {
            self.has_changed = true;
            let is_updating = self.parser.sync_timeout().sync_timeout().is_some();
            self.update_ends = is_updating.then(|| Instant::now() + LONGEST_UPDATE);
        }
    }

    /// Until when the program may finish its picture. Then [`Self::end_update`] is due.
    pub fn update_ends(&self) -> Option<Instant> {
        self.update_ends
    }

    /// Shows what there is of the picture.
    pub fn end_update(&mut self) {
        self.revision = self.revision.wrapping_add(self.parser.sync_bytes_count());
        self.watch_selection(|screen| screen.parser.stop_sync(&mut screen.grid));
        self.update_ends = None;
        self.has_changed = true;
    }

    /// No more output comes, so nothing waits for more.
    pub fn finish(&mut self) {
        if !take(&mut self.unfinished).is_empty() {
            self.print("\u{fffd}".as_bytes());
        }
        self.end_update();
    }

    /// Changes the size, if this one is [`possible`]. Long lines are wrapped anew.
    pub fn resize(&mut self, size: TerminalSize) {
        let size = possible(size);
        self.watch_selection(|screen| {
            while screen.grid.size != size {
                // alacritty_terminal splits all rows before it drops the oldest. Half the width at a time, that is never much more than fits.
                let columns = size.columns.max(screen.grid.size.columns.div_ceil(2));
                let old = replace(&mut screen.grid.size, TerminalSize { columns, ..size });
                // First, so that wider rows fit before there are any, and more narrow ones are kept.
                screen.grid.term.set_options(config(history(screen.grid.size)));
                screen.grid.term.resize(cells(screen.grid.size));
                // Then all rows scroll again.
                screen.grid.keeps_first &= (old.columns, old.rows) == (columns, size.rows);
            }
        });
        self.has_changed = true;
    }

    /// Shows older or newer rows. What is printed later does not move them, until they are forgotten.
    pub fn scroll(&mut self, by: Scroll) {
        let before = self.grid.term.grid().display_offset();
        self.grid.term.scroll_display(by);
        // Each key scrolls to the end, which mostly is in view already. A picture of nothing new would hold up the one with the answer to the key.
        self.has_changed |= self.grid.term.grid().display_offset() != before;
    }

    /// Scrolls back so many rows from the newest.
    pub fn scroll_to(&mut self, back: usize) {
        self.scroll(Scroll::Bottom);
        self.scroll(Scroll::Delta(back.try_into().unwrap_or(i32::MAX)));
    }

    /// Output ahead of a mouse event can already have moved the row the user saw into history.
    fn painted_point(&self, picture: &Picture, place: Place) -> Option<(Point, Side)> {
        let back = picture.back.saturating_add(self.grid.scrolled.wrapping_sub(picture.scrolled));
        let (point, side) = self.grid.point(place, 0);
        let row = point.line.0 as usize;
        if picture.columns != self.grid.term.columns()
            || picture.rows.len() != self.grid.term.screen_lines()
            || picture.alternate != self.mode().contains(TermMode::ALT_SCREEN)
            || back.saturating_sub(row) > self.grid.term.history_size()
        {
            return None;
        }
        // Only part of the screen may have scrolled. A status row can stay put, or a program can replace the text altogether.
        let matching = |offset: usize| {
            let line = point.line - offset;
            self.grid.shows(line, &picture.rows[row]).then_some((Point { line, ..point }, side))
        };
        let shifted = matching(back);
        // If two different rows match, either choice could copy the wrong lines in a drag.
        if back == picture.back { shifted } else { shifted.xor(matching(picture.back)) }
    }

    /// Begins or extends a selection on the picture that the user pressed.
    pub fn press(&mut self, picture: &Picture, clicks: usize, place: Place, extends: bool) {
        let Some(at) = self.painted_point(picture, place) else {
            self.grid.term.selection = None;
            self.has_changed = true;
            return;
        };
        let held = if extends { self.grid.selection() } else { None };
        if !extends || !self.extend_to(at) {
            self.select_at(clicks, at);
        }
        self.check_span(picture, place, at.0, held);
    }

    /// Moves the other end of a selection if its destination is still there.
    pub fn drag(&mut self, picture: &Picture, place: Place) {
        if let Some(at) = self.painted_point(picture, place) {
            let held = self.grid.selection();
            self.extend_to(at);
            self.check_span(picture, place, at.0, held);
        }
    }

    /// Matching endpoints can hide a changed row in between, for instance if only the top half scrolled.
    fn check_span(&mut self, picture: &Picture, place: Place, at: Point, held: Option<SelectionRange>) {
        if picture.revision == self.revision {
            return;
        }
        let Some(range) = self.grid.selection() else { return };
        let top = at.line - self.grid.point(place, 0).0.line;
        // A word or line can wrap below the picture. Only an unbroken span already held there was checked by watch_selection.
        let below = Point::new(top + picture.rows.len(), Column(0));
        if range.end.line >= below.line && !held.is_some_and(|old| old.contains(below) && old.contains(range.end)) {
            self.grid.term.selection = None;
            return;
        }
        for (row, runs) in picture.rows.iter().enumerate() {
            let line = top + row;
            if (range.start.line..=range.end.line).contains(&line) && !self.grid.shows(line, runs) {
                self.grid.term.selection = None;
                break;
            }
        }
    }

    /// Begins another selection. One click selects nothing yet, two a word and three a line.
    pub fn select(&mut self, clicks: usize, place: Place) {
        self.select_at(clicks, self.grid.point(place, self.grid.term.grid().display_offset()));
    }

    fn select_at(&mut self, clicks: usize, (point, side): (Point, Side)) {
        let kind = match clicks {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.grid.term.selection = Some(Selection::new(kind, point, side));
        self.has_changed = true;
    }

    /// Makes the selection reach from where it began to this place, and returns whether there is one.
    pub fn extend_selection(&mut self, place: Place) -> bool {
        self.extend_to(self.grid.point(place, self.grid.term.grid().display_offset()))
    }

    fn extend_to(&mut self, (point, side): (Point, Side)) -> bool {
        let Some(selection) = &mut self.grid.term.selection else { return false };
        selection.update(point, side);
        self.has_changed = true;
        true
    }

    /// The selected text as it was printed, or `None` if nothing is selected.
    pub fn selected_text(&self) -> Option<String> {
        let range = self.grid.selection()?;
        Some(self.grid.text(range.start, range.end)).filter(|text| !text.is_empty())
    }

    /// alacritty_terminal moves a selection with its text, but would also keep it where another text comes, or a part is gone. Only some of the older rows are
    /// compared, because there can be very many, and no program changes them.
    fn watch_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let reached = |range: SelectionRange| range.start.max(Point::new(Line(-MOST_COMPARED), Column(0)));
        let before = self.grid.selection().map(|range| (range, self.grid.text(reached(range), range.end)));
        let (selection, is_second) = (self.grid.term.selection.clone(), self.mode().contains(TermMode::ALT_SCREEN));
        change(self);
        let Some((old, text)) = before else { return };
        // It drops one also if only the width has changed, or what is behind it in its row.
        let is_same_screen = self.mode().contains(TermMode::ALT_SCREEN) == is_second;
        if self.grid.term.selection.is_none() && is_same_screen && old.start.line >= Line(-MOST_COMPARED) {
            self.grid.term.selection = selection;
        }
        let stays = self.grid.selection().is_some_and(|new| {
            let moved = |point: Point| Point::new(point.line - (old.end.line - new.end.line), point.column);
            new.start == moved(old.start) && self.grid.text(moved(reached(old)), new.end) == text
        });
        if !stays {
            self.grid.term.selection = None;
        }
    }

    /// The colours for programs that ask. The picture has only their numbers.
    pub fn set_colours(&mut self, colours: Colours) {
        self.grid.colours = colours;
    }

    /// Whether the keys go to the program. If it wants to know, it is told each change.
    pub fn set_focus(&mut self, has_focus: bool) {
        if self.has_focus != has_focus && self.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.grid.said.answer(if has_focus { "\x1b[I" } else { "\x1b[O" });
        }
        self.has_focus = has_focus;
    }

    /// What the program has asked for, such as other bytes for the arrow keys.
    pub fn mode(&self) -> TermMode {
        *self.grid.term.mode()
    }

    /// What the programs want to know, such as where the cursor is. They read it like something that the user types.
    pub fn take_answers(&mut self) -> Vec<u8> {
        take(&mut self.grid.said.0.borrow_mut().answers)
    }

    /// Whether [`Self::picture`] can have something new since this was asked last.
    pub fn take_change(&mut self) -> bool {
        take(&mut self.has_changed)
    }

    /// How many rows there are, with the history.
    pub fn total_rows(&self) -> usize {
        self.grid.term.total_lines()
    }

    /// Describes the rows that the user looks at.
    pub fn picture(&self) -> Picture {
        let term = &self.grid.term;
        let (back, selection) = (term.grid().display_offset(), self.grid.selection());
        // `renderable_content` would do this too, but it crashes if half a wide character is left in the first column.
        let Point { line, column: Column(column) } = term.grid().cursor.point;
        let column = if self.grid.is_second_half(line, column) { column - 1 } else { column };
        let is_shown = self.mode().contains(TermMode::SHOW_CURSOR);
        let shape = if is_shown { term.cursor_style().shape } else { CursorShape::Hidden };
        Picture {
            columns: self.grid.size.columns.into(),
            rows: (0..self.grid.size.rows.into()).map(|row| self.grid.row(Line::from(row) - back, selection)).collect(),
            cursor: Cursor { row: line.0 as usize + back, column, shape },
            history: term.grid().history_size(),
            back,
            scrolled: self.grid.scrolled,
            alternate: self.mode().contains(TermMode::ALT_SCREEN),
            revision: self.revision,
            title: self.grid.said.0.borrow().title.clone(),
        }
    }

    /// Makes text of the bytes, with a sign for each invalid part.
    ///
    /// The parser could do this too, but vte 0.15.0 loses a character if a piece ends inside of an invalid one, and does not show all of them.
    fn decode(&mut self, bytes: &[u8]) -> String {
        let bytes = [take(&mut self.unfinished), bytes.into()].concat();
        let mut text = String::with_capacity(bytes.len());
        let mut chunks = bytes.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            text.push_str(chunk.valid());
            let invalid = chunk.invalid();
            let could_go_on = str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none());
            if could_go_on && chunks.peek().is_none() {
                self.unfinished = invalid.into();
            } else if !invalid.is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
            }
        }
        text
    }

    /// Feeds the parser at most one escape sequence at a time and returns the byte count. If vte sees the end of
    /// one update and the start of the next together, it can miss a start that shares a command with another mode.
    ///
    /// Holds back each text for the terminal itself (`ESC ]`) until all of it is there, because vte would collect it without a limit.
    /// A part of it would not do: half a command can mean something else.
    fn advance(&mut self, mut text: &[u8]) -> usize {
        let mut read = 0;
        let mut feed = |bytes: &[u8]| {
            // vte would flush before the whole piece, even if the first command still fits.
            let room = MOST_IN_UPDATE.saturating_sub(self.parser.sync_bytes_count());
            // Keep whole characters together. vte 0.15 can lose the one after a split character.
            let end = match bytes.get(..room) {
                None => bytes.len(),
                Some(prefix) => str::from_utf8(prefix).map_or_else(|error| error.valid_up_to(), str::len),
            };
            let (before, after) = bytes.split_at(end);
            self.parser.advance(&mut self.grid, before);
            self.parser.advance(&mut self.grid, after);
            read += bytes.len();
        };
        while let Some(&first) = text.first() {
            match &mut self.held {
                Held::Nothing => {
                    let end = text.iter().position(|byte| *byte == ESCAPE);
                    let (plain, rest) = text.split_at(end.unwrap_or(text.len()));
                    feed(plain);
                    text = rest;
                    if end.is_some() {
                        self.held = Held::Escape;
                    }
                }
                Held::Escape => {
                    text = &text[1..];
                    match first {
                        b']' => self.held = Held::String(Vec::new()),
                        // As in vte, these do not end the sequence: the first group does what it always does, the second does nothing.
                        0..=0x17 | 0x19 | 0x1c..=0x1f => feed(&[first]),
                        ESCAPE | 0x7f.. => {}
                        _ => {
                            feed(&[ESCAPE, first]);
                            self.held = Held::Nothing;
                        }
                    }
                }
                Held::String(string) => {
                    let end = text.iter().position(|&byte| matches!(byte, 0x07 | 0x18 | 0x1a | ESCAPE));
                    let part = &text[..end.unwrap_or(text.len())];
                    if string.len() <= MOST_STRING {
                        string.extend(part);
                    }
                    text = &text[part.len()..];
                    if end.is_some() {
                        if string.len() <= MOST_STRING {
                            feed(&[ESCAPE, b']']);
                            feed(string);
                        }
                        self.held = Held::Nothing;
                    }
                }
            }
        }
        read
    }
}

/// The screen of alacritty_terminal, but no program can fill the memory with it.
struct Limited {
    term: Term<Said>,
    said: Said,
    size: TerminalSize,
    colours: Colours,
    /// The program has only lower rows scroll, so the first one stays.
    keeps_first: bool,
    scrolled: usize,
}

impl Limited {
    /// How many signs the character has that the next one without a width would join.
    fn marks(&self) -> usize {
        let grid = self.term.grid();
        let mut point = grid.cursor.point;
        if !grid.cursor.input_needs_wrap {
            point.column.0 = point.column.0.saturating_sub(1);
        }
        if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) {
            point.column.0 = point.column.0.saturating_sub(1);
        }
        grid[point].zerowidth().map_or(0, <[char]>::len)
    }

    fn colour(&self, colour: Color) -> CellColour {
        let number = match colour {
            Color::Spec(colour) => return CellColour::Exact(value(colour)),
            Color::Indexed(number) => number.into(),
            Color::Named(name) => name as usize,
        };
        match (self.term.colors()[number], u8::try_from(number)) {
            (Some(changed), _) => CellColour::Exact(value(changed)),
            (None, Ok(number)) => CellColour::Numbered(number),
            (None, Err(_)) => CellColour::Default,
        }
    }

    /// Whether the wide character in the cell before fills this one too.
    fn is_second_half(&self, line: Line, column: usize) -> bool {
        let row = &self.term.grid()[line][..];
        let has = |column: Option<usize>, flag| {
            column.and_then(|column| row.get(column)).is_some_and(|cell| cell.flags.contains(flag))
        };
        has(column.checked_sub(1), Flags::WIDE_CHAR) && has(Some(column), Flags::WIDE_CHAR_SPACER)
    }

    /// Where a place of the picture is among all rows.
    fn point(&self, place: Place, back: usize) -> (Point, Side) {
        let row = place.row.min(self.term.screen_lines() - 1);
        let column = Column(place.column.min(self.term.columns() - 1));
        let side = if place.is_right || place.column > column.0 { Side::Right } else { Side::Left };
        (Point::new(Line::from(row) - back, column), side)
    }

    fn selection(&self) -> Option<SelectionRange> {
        self.term.selection.as_ref()?.to_range(&self.term)
    }

    /// What can be seen from one cell to another, as the program has printed it: with its tabs, without what only fills up a row, and in one
    /// line if only the width of the screen has cut it.
    ///
    /// `Term::selection_to_string` crashes at a wide character that did not fit into the first row.
    fn text(&self, start: Point, end: Point) -> String {
        let (mut text, mut in_tab) = (String::new(), false);
        for line in (start.line.0..=end.line.0).map(Line) {
            let cells = &self.term.grid()[line][..];
            let goes_on = cells[cells.len() - 1].flags.contains(Flags::WRAPLINE);
            let is_passed = |cell: &Cell| cell.c == '\t' && cell.flags.contains(PASSED);
            let is_filling = |cell: &Cell| (cell.c == ' ' || is_passed(cell)) && cell.zerowidth().is_none();
            let used = if goes_on {
                cells.len()
            } else {
                cells.iter().rposition(|cell| !is_filling(cell)).map_or(0, |last| last + 1)
            };
            let mut column = if line == start.line { start.column.0 } else { 0 };
            column -= usize::from(self.is_second_half(line, column));
            let stop = if line == end.line { used.min(end.column.0 + 1) } else { used };
            while column < stop {
                let cell = &cells[column];
                column += 1;
                if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue; // The wide character is in the next row.
                }
                let (character, marks) = self.sign(line, column - 1);
                if !in_tab || !is_passed(cell) {
                    in_tab = cell.c == '\t' && !is_passed(cell);
                    text.push(if in_tab { '\t' } else { character });
                }
                text.extend(marks);
                column += usize::from(self.is_second_half(line, column));
            }
            if !goes_on && line < end.line {
                text.push('\n');
                in_tab = false;
            }
        }
        text
    }

    /// What can be seen in a cell: a character, and the signs without a width of their own on it.
    fn sign(&self, line: Line, column: usize) -> (char, &[char]) {
        let cell = &self.term.grid()[line][Column(column)];
        // If a program deletes one half of a wide character, the other half stays there.
        let is_half = cell.flags.contains(Flags::WIDE_CHAR) && !self.is_second_half(line, column + 1);
        if cell.flags.contains(Flags::HIDDEN) || is_half {
            return (' ', &[]);
        }
        (if cell.c == '\t' { ' ' } else { cell.c }, cell.zerowidth().unwrap_or_default())
    }

    /// Rows of the screen may move up here. So that older rows stay in view, alacritty_terminal then scrolls back by as many, but also where the first row
    /// stays and none becomes an older one.
    fn push_up(&mut self, keeps_first: bool, change: impl FnOnce(&mut Term<Said>)) {
        let back = self.term.grid().display_offset();
        // Give one operation room to show how many rows moved, even at the history limit.
        let before = self.term.history_size();
        let primary = !self.term.mode().contains(TermMode::ALT_SCREEN);
        if primary {
            let room = before + self.term.screen_lines();
            self.term.grid_mut().update_history(room);
        }
        change(&mut self.term);
        self.scrolled = self.scrolled.wrapping_add(self.term.history_size().saturating_sub(before));
        if primary {
            self.term.grid_mut().update_history(history(self.size));
        }
        let now = self.term.grid().display_offset();
        if keeps_first && now != back {
            self.term.scroll_display(Scroll::Delta(back as i32 - now as i32));
        }
    }

    /// Rows of the screen may move down here. alacritty_terminal would move the selection with them, also where it is in the older rows,
    /// which stay.
    fn push_down(&mut self, change: impl FnOnce(&mut Term<Said>)) {
        let is_older = self.selection().is_some_and(|range| range.start.line < Line(0));
        let selection = self.term.selection.take_if(|_| is_older);
        change(&mut self.term);
        if is_older {
            self.term.selection = selection;
        }
    }

    fn shows(&self, line: Line, seen: &[Run]) -> bool {
        // A change to the highlight can split a run or make trailing spaces visible.
        let text = |runs: &[Run]| runs.iter().map(|run| run.text.as_str()).collect::<String>();
        text(&self.row(line, None)).trim_end_matches(' ') == text(seen).trim_end_matches(' ')
    }

    fn row(&self, line: Line, selection: Option<SelectionRange>) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        // The column after the last run, if a character there can join it.
        let mut next = None;
        let cells = &self.term.grid()[line][..];
        for (column, cell) in cells.iter().enumerate() {
            if self.is_second_half(line, column) {
                continue;
            }
            let is_wide = self.is_second_half(line, column + 1);
            let is_selected = |column| selection.is_some_and(|range| range.contains(Point::new(line, Column(column))));
            let style = Style {
                letters: self.colour(cell.fg),
                behind: self.colour(cell.bg),
                bold: cell.flags.contains(Flags::BOLD),
                dim: cell.flags.contains(Flags::DIM),
                reverse: cell.flags.contains(Flags::INVERSE),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                selected: is_selected(column) || is_wide && is_selected(column + 1),
            };
            let (character, marks) = self.sign(line, column);
            let is_alone = is_wide || !marks.is_empty();
            match runs.last_mut() {
                Some(run) if next == Some(column) && !is_alone && run.style == style => run.text.push(character),
                _ => runs.push(Run { column, text: character.into(), is_wide, style }),
            }
            runs.last_mut().expect("it was pushed right now").text.extend(marks);
            next = (!is_alone).then_some(column + 1);
        }
        let is_empty =
            |style: Style| style.behind == CellColour::Default && !style.reverse && !style.underline && !style.selected;
        while let Some(run) = runs.last_mut().filter(|run| is_empty(run.style)) {
            run.text.truncate(run.text.trim_end_matches(' ').len());
            if !run.text.is_empty() {
                break;
            }
            runs.pop();
        }
        runs
    }
}

fn value(Rgb { r, g, b }: Rgb) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

macro_rules! pass_on {
    ($($name:ident($($argument:ident: $kind:ty),*)),*) => {
        $(fn $name(&mut self, $($argument: $kind),*) { Handler::$name(&mut self.term, $($argument),*) })*
    };
}

/// What the parser finds goes to the `Term`, except for the methods here. Those that are missing do nothing, on purpose: links would need
/// a limit, a program must not get at the clipboard, and the rest has no effect in `Term` or is switched off there.
impl Handler for Limited {
    fn input(&mut self, character: char) {
        use unicode_width::UnicodeWidthChar;
        if character.width() != Some(0) || self.marks() < MOST_MARKS {
            let cursor = &self.term.grid().cursor;
            if cursor.input_needs_wrap || cursor.point.column == self.term.last_column() {
                self.push_up(self.keeps_first, |term| term.input(character));
            } else {
                self.term.input(character);
            }
        }
    }

    fn dynamic_color_sequence(&mut self, prefix: String, number: usize, end: &str) {
        let colour = self.term.colors()[number].map_or(self.colours[number], value);
        let [_, red, green, blue] = colour.to_be_bytes().map(|part| u32::from(part) * 0x101);
        self.said.answer(&format!("\x1b]{prefix};rgb:{red:04x}/{green:04x}/{blue:04x}{end}"));
    }

    fn text_area_size_pixels(&mut self) {
        let TerminalSize { columns, rows, cell_width, cell_height } = self.size;
        self.said.answer(&format!("\x1b[4;{};{}t", rows * cell_height, columns * cell_width));
    }

    fn delete_chars(&mut self, count: usize) {
        // alacritty_terminal 0.26.0 also clears what stands before the cursor, if it is to delete more than the rest of the row.
        let rest = self.term.columns() - self.term.grid().cursor.point.column.0;
        self.term.delete_chars(count.min(rest));
    }

    fn reset_state(&mut self) {
        self.term.reset_state();
        self.keeps_first = false;
        // `Term` forgets the title, but tells nobody.
        self.said.0.borrow_mut().title.clear();
    }

    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        self.term.set_scrolling_region(top, bottom);
        if top < bottom.unwrap_or(self.term.screen_lines()) {
            self.keeps_first = top > 1;
        }
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.term.set_private_mode(mode);
        self.keeps_first &= mode != COLUMN_MODE;
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.term.unset_private_mode(mode);
        self.keeps_first &= mode != COLUMN_MODE;
    }

    /// alacritty_terminal leaves the sign of a tab only in its first cell. If the width changes, nobody could tell the others from blanks that were printed.
    fn put_tab(&mut self, count: u16) {
        let Point { line, column: Column(first) } = self.term.grid().cursor.point;
        self.push_up(self.keeps_first, |term| term.put_tab(count));
        let Column(end) = self.term.grid().cursor.point.column;
        let row = &mut self.term.grid_mut()[line];
        if row[Column(first)].c == '\t' {
            row[Column(first)].flags.remove(PASSED);
            for column in (first + 1..end).map(Column) {
                if !matches!(row[column].c, ' ' | '\t') {
                    break;
                }
                row[column].c = '\t';
                row[column].flags.insert(PASSED);
            }
        }
    }

    fn linefeed(&mut self) {
        self.push_up(self.keeps_first, |term| term.linefeed());
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        self.push_up(false, |term| term.clear_screen(mode));
    }

    fn scroll_up(&mut self, rows: usize) {
        self.push_up(self.keeps_first, |term| term.scroll_up(rows));
    }

    fn delete_lines(&mut self, rows: usize) {
        let is_first = self.term.grid().cursor.point.line == Line(0);
        self.push_up(!is_first, |term| term.delete_lines(rows));
    }

    fn reverse_index(&mut self) {
        self.push_down(|term| term.reverse_index());
    }

    fn scroll_down(&mut self, rows: usize) {
        self.push_down(|term| term.scroll_down(rows));
    }

    fn insert_blank_lines(&mut self, rows: usize) {
        self.push_down(|term| term.insert_blank_lines(rows));
    }

    pass_on! {
        set_title(title: Option<String>), push_title(), pop_title(),
        set_cursor_style(style: Option<CursorStyle>), set_cursor_shape(shape: CursorShape),
        goto(line: i32, column: usize), goto_line(line: i32), goto_col(column: usize),
        move_up(rows: usize), move_down(rows: usize), move_forward(columns: usize), move_backward(columns: usize),
        move_down_and_cr(rows: usize), move_up_and_cr(rows: usize), save_cursor_position(), restore_cursor_position(),
        move_forward_tabs(count: u16), move_backward_tabs(count: u16),
        set_horizontal_tabstop(), clear_tabs(mode: TabulationClearMode),
        backspace(), carriage_return(), newline(), bell(), substitute(),
        insert_blank(count: usize),
        erase_chars(count: usize), clear_line(mode: LineClearMode),
        terminal_attribute(attribute: Attr), set_color(number: usize, colour: Rgb), reset_color(number: usize),
        set_active_charset(index: CharsetIndex), configure_charset(index: CharsetIndex, charset: StandardCharset),
        set_mode(mode: Mode), unset_mode(mode: Mode), report_mode(mode: Mode),
        report_private_mode(mode: PrivateMode),
        set_keypad_application_mode(), unset_keypad_application_mode(), decaln(),
        identify_terminal(intermediate: Option<char>), device_status(number: usize), text_area_size_chars()
    }
}
