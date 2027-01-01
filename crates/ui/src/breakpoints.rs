//! Breakpoints: the lines at which a debugged program is to stop.
//!
//! While a file has a tab, its [`Editor`] has the breakpoints and moves them along with every edit. When the tab is closed, the
//! [`Workspace`] keeps them, together with the text that they belong to. So they find their lines again if another program changes the
//! file in the meantime. `drawing` draws them on the line numbers, and `mouse` tells which number was clicked.
//!
//! A breakpoint is kept as the place of the first letter in its line. Every edit elsewhere leaves that letter alone, so the breakpoint
//! goes where the letter goes. Only if the line itself is replaced, as when a whole file is read again, are the lines compared.
//!
//! An edit can take a breakpoint away, and nothing in the text says where it was. So each undo step remembers the breakpoints from before it.

use crate::backend::Asked;
use crate::document::{Document, explain};
use crate::editor::Editor;
use crate::keys::ToggleBreakpoint;
use crate::problems::moved;
use crate::workspace::Workspace;
use gpui::{App, Context, Entity, EventEmitter, Window};
use protocol::{Failure, Request, Response, Stamp};
use similar::{Algorithm, DiffOp, DiffTag, capture_diff_slices_deadline};
use std::cell::{Cell, OnceCell};
use std::mem;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};
use text::{Buffer, Change, Edit, Point};

/// How long to look for the lines that are the same in two large texts. After that, the rest counts as changed.
const PATIENCE: Duration = Duration::from_millis(50);

const BREAKS: [char; 2] = ['\n', '\r'];

#[derive(Clone)]
pub(crate) struct Breakpoint {
    /// The first letter of its line.
    place: usize,
    /// All copies share this. So it also tells which of them are the same one.
    state: Rc<Cell<State>>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Usual,
    /// The debugger cannot stop there, as far as it knows.
    Refused,
    /// The user does not want it any more.
    Removed,
}

impl Breakpoint {
    fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.state, &other.state)
    }
}

/// The breakpoints as they were before each undo step, with the state of the text then, see [`Buffer::state`].
#[derive(Default)]
pub(crate) struct Earlier {
    steps: Vec<(u64, Vec<Breakpoint>)>,
    /// The state of the text now.
    state: u64,
}

/// Tells the workspace that the user has set or removed a breakpoint.
pub(crate) struct BreakpointsChanged;

impl EventEmitter<BreakpointsChanged> for Editor {}

/// The breakpoints of a file without a tab.
pub(crate) struct Closed {
    breakpoints: Vec<Breakpoint>,
    /// The text that they belong to.
    text: Buffer,
    /// The stamp of the file, if it holds this text.
    pub stamp: Option<Stamp>,
}

impl Closed {
    /// Takes in what the file holds now.
    fn follow(&mut self, text: &str, stamp: Option<Stamp>) {
        let old = self.text.text();
        self.stamp = stamp;
        if old != text {
            self.text = Buffer::new(text).expect("the backend sends no larger text");
            let edit = Edit { range: 0..old.len(), insert: text.into() };
            let change = Change { before: 0, after: 0, edits: vec![edit], removed: vec![old] };
            Moves::new(&change, &self.text).follow_all(&mut self.breakpoints);
        }
    }
}

impl Editor {
    /// The lines that have a breakpoint, counted from zero.
    pub fn breakpoints(&self) -> Vec<u32> {
        lines_of(&self.breakpoints, &self.document)
    }

    /// Those of them at which the debugger cannot stop, as far as it knows.
    pub fn refused_breakpoints(&self) -> Vec<u32> {
        let refused: Vec<_> =
            self.breakpoints.iter().filter(|breakpoint| breakpoint.state.get() == State::Refused).cloned().collect();
        lines_of(&refused, &self.document)
    }

    /// Whatever the debugger said about them does not count any more. That goes for those too that Undo can bring back.
    fn forget_answers(&self, state: State) {
        let earlier = self.earlier.steps.iter().flat_map(|(_, breakpoints)| breakpoints);
        set_all(self.breakpoints.iter().chain(earlier), state);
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
        self.breakpoints.retain(|breakpoint| {
            let stays = breakpoint.place != place;
            if !stays {
                breakpoint.state.set(State::Removed);
            }
            stays
        });
        if self.breakpoints.len() == count {
            self.breakpoints.push(Breakpoint { place, state: Rc::new(Cell::new(State::Usual)) });
        }
        cx.emit(BreakpointsChanged);
        cx.notify();
    }

    /// The breakpoints and the ends of their lines. They stay where they are as long as no edit goes over one of these.
    pub(crate) fn places_of_breakpoints(&self) -> impl Iterator<Item = usize> {
        let places = self.breakpoints.iter().map(|breakpoint| breakpoint.place).chain(self.paused_at);
        places.flat_map(|place| {
            let line = self.whole_line(self.line_of(place));
            [line.start, place, line.end]
        })
    }

    /// Must be called after each change of the text.
    pub(crate) fn breakpoints_follow(&mut self, change: &Change) {
        let now = self.document.state();
        let before = mem::replace(&mut self.earlier.state, now);
        // Not after Undo, nor after a change that joins the last undo step: both have nothing of their own to go back to.
        if self.document.state_before() == before && !self.breakpoints.is_empty() {
            self.earlier.steps.push((before, self.breakpoints.clone()));
        }
        let moves = Moves::new(change, &self.document);
        moves.follow_all(&mut self.breakpoints);
        self.paused_at = self.paused_at.and_then(|place| moves.follow(place));
        // After Undo.
        if let Some((_, mut then)) = self.earlier.steps.pop_if(|(state, _)| *state == now) {
            // What the user has set or removed since counts, but every other one is back in its place.
            then.retain(|breakpoint| breakpoint.state.get() != State::Removed);
            self.breakpoints.retain(|breakpoint| !then.iter().any(|other| other.is_same(breakpoint)));
            self.breakpoints.splice(0..0, then);
        }
    }
}

impl Workspace {
    /// Gives a document the breakpoints that its file had without a tab.
    pub(crate) fn take_breakpoints(&mut self, document: &Document) -> Vec<Breakpoint> {
        let closed = document.path().and_then(|path| self.closed_breakpoints.remove(path));
        let Some(mut closed) = closed else { return Vec::new() };
        closed.follow(&document.text(), document.stamp());
        closed.breakpoints
    }

    /// A new document has taken the text of the file at its place. So it gets the breakpoints of that file too.
    pub(crate) fn give_breakpoints(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        editor.update(cx, |editor, _| editor.breakpoints.extend(self.take_breakpoints(&editor.document)));
        self.send_breakpoints(editor, cx);
    }

    /// Keeps the breakpoints of a file whose text leaves it, because the tab is closed or the text goes to another place.
    pub(crate) fn keep_breakpoints(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let document = &editor.read(cx).document;
        let Some(path) = document.path().map(String::from) else { return };
        if document.is_new {
            return self.look_at_closed(&path, cx); // This text is gone, and the file keeps its own.
        }
        let breakpoints = editor.update(cx, |editor, _| {
            editor.earlier.steps.clear(); // Undo must not bring one of them into another file.
            mem::take(&mut editor.breakpoints)
        });
        if breakpoints.is_empty() {
            return self.send_breakpoints(editor, cx); // The debugger may still have one whose line was deleted.
        }
        let closed = Closed { breakpoints, text: copy(&editor.read(cx).document), stamp: None };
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

    pub(crate) fn closed_file_was_read(
        &mut self,
        path: &str,
        result: Result<Response, Failure>,
        cx: &mut Context<Self>,
    ) {
        // If it cannot be read, it may come back, as when another program writes it anew.
        let Some(closed) = self.closed_breakpoints.get_mut(path) else { return };
        if let Ok(Response::File { text, stamp, .. }) = result {
            closed.follow(&text, Some(stamp));
            let lines = lines_of(&closed.breakpoints, &closed.text);
            // Changes that were not saved went away with the tab.
            if self.debugger.started.is_same(path, Some(stamp)) == Some(true) {
                self.send_lines(path.into(), lines, cx);
            }
        } else {
            closed.stamp = None;
        }
    }

    /// The lines of all breakpoints, by file.
    pub(crate) fn all_breakpoints(&self, cx: &App) -> Vec<(String, Vec<u32>)> {
        let mut files = Vec::new();
        for editor in &self.editors {
            let editor = editor.read(cx);
            files.extend(editor.document.path().map(|path| (path.to_owned(), editor.breakpoints())));
        }
        for (path, closed) in &self.closed_breakpoints {
            files.push((path.clone(), lines_of(&closed.breakpoints, &closed.text)));
        }
        files.retain(|(_, lines)| !lines.is_empty());
        files
    }

    /// The open document whose breakpoints the debugger has. A new one that will replace the file has others until then.
    fn editor_of_file(&self, path: &str, cx: &App) -> Option<Entity<Editor>> {
        let editor = &self.editors[self.position(path, cx)?];
        (!editor.read(cx).document.is_new).then(|| editor.clone())
    }

    /// Takes in where the debugger put the breakpoints of a file, in the order in which they were sent.
    pub(crate) fn breakpoints_were_placed(&mut self, path: &str, lines: &[Option<u32>], cx: &mut Context<Self>) {
        if let Some(editor) = self.editor_of_file(path, cx) {
            editor.update(cx, |editor, cx| {
                // The debugger counts the lines of the text that it has read. Those of a newer one may be others.
                let may_move = !editor.has_changed_since_start();
                place(&mut editor.breakpoints, lines, may_move, &editor.document);
                cx.notify();
            });
        } else if let Some(closed) = self.closed_breakpoints.get_mut(path) {
            let may_move = self.debugger.started.is_same(path, closed.stamp) == Some(true);
            place(&mut closed.breakpoints, lines, may_move, &closed.text);
        }
    }

    /// Nobody knows where the debugger has put the breakpoints of a file.
    pub(crate) fn breakpoints_failed(&mut self, path: &str, failure: Failure, cx: &mut Context<Self>) {
        self.tell(format!("The breakpoints of {} were not changed: {}", self.path_inside(path), explain(failure)), cx);
        if let Some(editor) = self.editor_of_file(path, cx) {
            editor.read(cx).forget_answers(State::Refused);
        } else if let Some(closed) = self.closed_breakpoints.get(path) {
            set_all(&closed.breakpoints, State::Refused);
        }
    }

    /// Without a program, nobody knows where it could stop.
    pub(crate) fn forget_placed_breakpoints(&mut self, cx: &mut Context<Self>) {
        for editor in &self.editors {
            editor.update(cx, |editor, cx| {
                editor.started_with = None;
                editor.forget_answers(State::Usual);
                cx.notify();
            });
        }
        for closed in self.closed_breakpoints.values() {
            set_all(&closed.breakpoints, State::Usual);
        }
    }
}

fn set_all<'a>(breakpoints: impl IntoIterator<Item = &'a Breakpoint>, state: State) {
    let wanted = breakpoints.into_iter().filter(|breakpoint| breakpoint.state.get() != State::Removed);
    wanted.for_each(|breakpoint| breakpoint.state.set(state));
}

fn place(breakpoints: &mut [Breakpoint], lines: &[Option<u32>], may_move: bool, text: &Buffer) {
    if breakpoints.len() != lines.len() {
        return; // The user has set or removed one since. The next answer counts.
    }
    for (breakpoint, line) in breakpoints.iter_mut().zip(lines) {
        breakpoint.state.set(if line.is_none() { State::Refused } else { State::Usual });
        if let Some(line) = line.filter(|line| may_move && (*line as usize) < text.line_count()) {
            breakpoint.place = first_letter(line, text);
        }
    }
}

fn copy(text: &Buffer) -> Buffer {
    Buffer::new(&text.text()).expect("it is no larger than the first one")
}

fn lines_of(breakpoints: &[Breakpoint], text: &Buffer) -> Vec<u32> {
    breakpoints.iter().map(|breakpoint| line_of(breakpoint.place, text)).collect()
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

    /// Moves all breakpoints, and drops those whose line is gone.
    pub fn follow_all(&self, breakpoints: &mut Vec<Breakpoint>) {
        breakpoints.retain_mut(|breakpoint| match self.follow(breakpoint.place) {
            Some(place) => {
                breakpoint.place = place;
                true
            }
            None => false,
        });
    }

    /// Returns `None` if the line is gone.
    pub fn follow(&self, place: usize) -> Option<usize> {
        let edits = &self.change.edits;
        if self.is_deleted(place) {
            return None;
        }
        let line = line_of(moved(place, edits, true), self.text);
        // Another program may have swapped `line1` and `line2`. The smallest edit that does it leaves the first letters alone.
        let changes_lines = |(edit, removed): (&Edit, &String)| {
            // This comes first, because it is quick. With a caret in each of 10,000 lines, the rest takes long.
            let has_break = [removed, &edit.insert].iter().any(|text| text.contains(BREAKS));
            has_break && edit.range.start >= place && line_of(moved(edit.range.start, edits, false), self.text) == line
        };
        let replaced = edits.iter().zip(&self.change.removed).find(|(edit, _)| edit.range.contains(&place));
        let line = if replaced.is_some() || edits.iter().zip(&self.change.removed).any(changes_lines) {
            // An edit inside the line leaves the line where it is, also if it replaces the first letter.
            let stays = |(edit, removed): (&Edit, &String)| !edit.insert.contains(BREAKS) && !removed.contains(BREAKS);
            self.compared.get_or_init(|| self.compare()).follow(place, replaced.is_none_or(stays).then_some(line))?
        } else {
            line
        };
        Some(first_letter(line, self.text))
    }

    /// Whether the user has deleted the whole line of a place. If another one with the same text is left, that is not the same line.
    fn is_deleted(&self, place: usize) -> bool {
        let edits = &self.change.edits;
        let mut all = edits.iter().zip(&self.change.removed);
        let Some((edit, removed)) = all.find(|(edit, _)| edit.range.contains(&place)) else { return false };
        if edits.iter().any(|edit| !edit.insert.is_empty()) {
            return false; // It may have been moved.
        }
        let (before, after) = removed.split_at(place - edit.range.start);
        let (breaks_before, breaks_after) = (before.contains(BREAKS), after.contains(BREAKS));
        let start = moved(edit.range.start, edits, false);
        let line = line_of(start, self.text);
        let is_at_start = offset_of(line, 0, self.text) == start;
        let is_at_end = offset_of(line, u32::MAX, self.text) == start;
        // A line break was deleted, and nothing of the line is left: before and after the place, the edit reaches another line or the
        // end of what is now this one.
        (breaks_before || breaks_after) && (breaks_before || is_at_start) && (breaks_after || is_at_end)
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
        let old = Buffer::new(&old).expect("it is a part of the old text");
        Compared { start, first_line, old, old_lines, new_lines, steps }
    }
}

/// The lines that were changed, before and after it. The blanks at both ends of a line do not count.
struct Compared {
    /// Where the first of them starts.
    start: usize,
    first_line: u32,
    old: Buffer,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
    steps: Vec<DiffOp>,
}

impl Compared {
    /// Returns the line where an old place is now. `kept` is the line where the edits have left its letter, unless they replaced it.
    fn follow(&self, place: usize, kept: Option<u32>) -> Option<u32> {
        let index = line_of(place - self.start, &self.old) as usize;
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
        // Otherwise it was changed itself, as when a formatter makes several lines of it, or it is gone.
        let kept = kept.map(|line| (line - self.first_line) as usize);
        let same_place = Some(same_place).filter(|line| step.new_range().contains(line));
        Some(self.first_line + found.or(kept).or(same_place)? as u32)
    }
}

fn lines(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n").split(BREAKS).map(|line| line.trim().into()).collect()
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
