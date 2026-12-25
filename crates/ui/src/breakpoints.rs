//! Breakpoints: the lines at which a debugged program is to stop.
//!
//! While a file has a tab, its [`Editor`] has the breakpoints and moves them along with every edit. When the tab is closed, the
//! [`Workspace`] keeps them, together with the text that they belong to. So they find their lines again if another program changes the
//! file in the meantime. `drawing` draws them on the line numbers, and `mouse` tells which number was clicked.
//!
//! A breakpoint is kept as the place of the first letter in its line. Every edit elsewhere leaves that letter alone, so the breakpoint
//! goes where the letter goes. Only if the line itself is replaced, as when a whole file is read again, are the lines compared.

use crate::backend::Asked;
use crate::document::Document;
use crate::editor::Editor;
use crate::keys::ToggleBreakpoint;
use crate::problems::moved;
use crate::workspace::Workspace;
use gpui::{Context, Entity, Window};
use protocol::{Failure, Request, Response};
use similar::{Algorithm, DiffOp, DiffTag, capture_diff_slices_deadline};
use std::cell::OnceCell;
use std::path::Path;
use std::time::{Duration, Instant};
use text::{Buffer, Change, Edit, Point};

/// How long to look for the lines that are the same in two large texts. After that, the rest counts as changed.
const PATIENCE: Duration = Duration::from_millis(50);

/// The breakpoints of a file without a tab.
pub(crate) struct Closed {
    /// The first letter of each line.
    places: Vec<usize>,
    /// The text that they belong to.
    text: String,
}

impl Closed {
    /// Takes in what the file holds now.
    fn follow(&mut self, text: &Buffer) {
        let new = text.text();
        if self.text != new {
            let edit = Edit { range: 0..self.text.len(), insert: new.clone() };
            let change = Change { before: 0, after: 0, edits: vec![edit], removed: vec![self.text.clone()] };
            Moves::new(&change, text).follow_all(&mut self.places);
            self.text = new;
        }
    }
}

impl Editor {
    /// The lines that have a breakpoint, counted from zero.
    pub fn breakpoints(&self) -> Vec<u32> {
        self.breakpoints.iter().map(|place| line_of(*place, &self.document)).collect()
    }

    pub(crate) fn toggle_breakpoint_here(&mut self, _: &ToggleBreakpoint, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_breakpoint(self.line_of(self.lead().head), cx);
    }

    pub(crate) fn toggle_breakpoint(&mut self, line: u32, cx: &mut Context<Self>) {
        if self.document.is_field() {
            return;
        }
        let place = first_letter(line, &self.document);
        let count = self.breakpoints.len();
        self.breakpoints.retain(|other| *other != place);
        if self.breakpoints.len() == count {
            self.breakpoints.push(place);
        }
        cx.notify();
    }
}

impl Workspace {
    /// Gives a document the breakpoints that its file had without a tab.
    pub(crate) fn take_breakpoints(&mut self, document: &Document) -> Vec<usize> {
        let closed = document.path().and_then(|path| self.closed_breakpoints.remove(path));
        let Some(mut closed) = closed else { return Vec::new() };
        closed.follow(document);
        closed.places
    }

    /// Keeps the breakpoints of a document whose tab is closed.
    pub(crate) fn keep_breakpoints(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Editor { document, breakpoints, .. } = editor.read(cx);
        let Some(path) = document.path().filter(|_| !breakpoints.is_empty()).map(String::from) else { return };
        let closed = Closed { places: breakpoints.clone(), text: document.text() };
        self.closed_breakpoints.insert(path.clone(), closed);
        self.look_at_closed(&path, cx); // Its text may not be the one in the file.
    }

    /// Reads the files without a tab again that have breakpoints and are at a path, or below it.
    pub(crate) fn look_at_closed(&mut self, path: &str, cx: &mut Context<Self>) {
        let files: Vec<_> =
            self.closed_breakpoints.keys().filter(|file| Path::new(file).starts_with(path)).cloned().collect();
        for path in files {
            self.ask(Request::ReadFile { path: path.clone() }, Asked::Closed { path }, cx);
        }
    }

    pub(crate) fn closed_file_was_read(&mut self, path: &str, result: Result<Response, Failure>) {
        // If it cannot be read, it may come back, as when another program writes it anew.
        if let (Some(closed), Ok(Response::File { text, .. })) = (self.closed_breakpoints.get_mut(path), result) {
            closed.follow(&Buffer::new(&text).expect("the backend refuses larger files"));
        }
    }
}

/// Finds where places are after a change. Each is the first letter of a line, and so is where it goes.
pub(crate) struct Moves<'a> {
    change: &'a Change,
    /// The text after the change.
    text: &'a Buffer,
    /// Needed only for a place that was replaced.
    compared: OnceCell<Compared>,
}

impl<'a> Moves<'a> {
    pub fn new(change: &'a Change, text: &'a Buffer) -> Self {
        Self { change, text, compared: OnceCell::new() }
    }

    /// Moves all places, and drops those whose line is gone.
    pub fn follow_all(&self, places: &mut Vec<usize>) {
        *places = places.iter().filter_map(|place| self.follow(*place)).collect();
    }

    /// Returns `None` if the line is gone.
    pub fn follow(&self, place: usize) -> Option<usize> {
        let edits = &self.change.edits;
        let line = line_of(moved(place, edits, true), self.text);
        // Another program may have swapped `line1` and `line2`. The smallest edit that does it leaves the first letters alone.
        let changes_lines = |(edit, removed): (&Edit, &String)| {
            let is_behind =
                edit.range.start > place && line_of(moved(edit.range.start, edits, false), self.text) == line;
            is_behind && [removed, &edit.insert].iter().any(|text| text.contains(['\n', '\r']))
        };
        let is_replaced = edits.iter().any(|edit| edit.range.contains(&place));
        let line = if is_replaced || edits.iter().zip(&self.change.removed).any(changes_lines) {
            self.compared.get_or_init(|| self.compare()).follow(place)?
        } else {
            line
        };
        Some(first_letter(line, self.text))
    }

    /// Compares all lines from the first edit to the last. A line can go in one edit and come back in another, as when the line below
    /// is moved over it.
    fn compare(&self) -> Compared {
        let slice = |range| self.text.slice(range).expect("what lies between the edits is still there");
        let first = self.change.edits[0].range.start;
        let first_line = line_of(first, self.text);
        let start = offset_of(first_line, 0, self.text);

        let mut old = slice(start..first);
        let (mut old_end, mut new_end) = (first, first);
        for (edit, removed) in self.change.edits.iter().zip(&self.change.removed) {
            let between = new_end..new_end + edit.range.start - old_end;
            new_end = between.end + edit.insert.len();
            old_end = edit.range.end;
            old += &slice(between);
            old += removed;
        }
        let end = offset_of(line_of(new_end, self.text), u32::MAX, self.text).max(new_end);
        old += &slice(new_end..end);

        let [old_lines, new_lines] = [&old, &slice(start..end)].map(|text| lines(text));
        let deadline = Some(Instant::now() + PATIENCE);
        let steps = capture_diff_slices_deadline(Algorithm::Myers, &old_lines, &new_lines, deadline);
        Compared { start, first_line, old, old_lines, new_lines, steps }
    }
}

/// The lines that were changed, before and after it. The blanks at both ends of a line do not count.
struct Compared {
    /// Where the first of them starts.
    start: usize,
    first_line: u32,
    old: String,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
    steps: Vec<DiffOp>,
}

impl Compared {
    /// Returns the line where an old place is now.
    fn follow(&self, place: usize) -> Option<u32> {
        let index = lines(&self.old[..place - self.start]).len() - 1;
        let step = self.steps.iter().find(|step| step.old_range().contains(&index))?;
        let same_place = step.new_range().start + index - step.old_range().start;
        // It may have been moved, made a comment, or joined with another one.
        let text = &self.old_lines[index];
        let changed = self.steps.iter().filter(|step| step.tag() != DiffTag::Equal).flat_map(DiffOp::new_range);
        let with_text = changed.filter(|line| !text.is_empty() && self.new_lines[*line].contains(text));
        let found = if step.tag() == DiffTag::Equal {
            Some(same_place)
        } else {
            with_text.min_by_key(|line| line.abs_diff(same_place))
        };
        // Otherwise it was changed itself, if there is still a line in its place.
        let line = found.or(Some(same_place).filter(|line| step.new_range().contains(line)))?;
        Some(self.first_line + line as u32)
    }
}

fn lines(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n").split(['\n', '\r']).map(|line| line.trim().into()).collect()
}

pub(crate) fn line_of(place: usize, text: &Buffer) -> u32 {
    text.point(place).expect("breakpoints are in the document").line
}

fn offset_of(line: u32, utf16: u32, text: &Buffer) -> usize {
    text.offset(Point { line, utf16 }).expect("the line exists")
}

/// The place of the first letter in a line, or the end of an empty one.
pub(crate) fn first_letter(line: u32, text: &Buffer) -> usize {
    let found = text.line(line as usize).expect("the line exists");
    offset_of(line, 0, text) + found.len() - found.trim_start().len()
}
