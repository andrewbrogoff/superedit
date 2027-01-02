//! The editor: a view that shows one document and changes it.
//!
//! The text itself is in a [`Document`], which writes every change to disk at once. This file connects it to the keyboard. The other
//! files add to the same [`Editor`]: `mouse` for the mouse, `input` for typed characters and input methods, `commands` for commands on code,
//! and `drawing` for painting.
//!
//! Every edit by the user ends in [`Editor::changed`]. What moves a caret ends in [`Editor::moved`], which scrolls to it. Only the mouse
//! and what selects a large part of the text do not, because there the view should stay where it is.

use crate::breakpoints::{Breakpoint, Earlier};
use crate::changed_lines::ChangedLines;
use crate::document::Document;
use crate::drawing::{self, Row, Screen};
use crate::font::code_font;
use crate::highlight::{Highlighter, Language, Syntax};
use crate::keys::{self, Delete, Move};
use crate::long_line::Widths;
use crate::mouse::Drag;
use crate::problems::Mark;
use crate::scrollbar::HeldThumb;
use crate::text_size::{size_wheel, sized};
use crate::theme::theme;
use crate::workspace::Goal;
use futures::channel::oneshot;
use gpui::{
    App, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, Global, KeyContext, Modifiers,
    ModifiersChangedEvent, MouseButton, PromptLevel, Render, Role, Subscription, Task, WeakFocusHandle, Window, div,
    prelude::*, px, rgb,
};
use protocol::{Failure, Indentation, Response};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ops::Range,
    sync::mpsc,
    time::{Duration, Instant},
};
use text::{Buffer, Change, Edit, Group, MAX_BYTES, Motion, Point, Selection};

/// Typing goes into one undo step until there is a pause this long.
const PAUSE: Duration = Duration::from_secs(1);

/// A document that has not changed for this long is read afresh for its colours, see [`Editor::parse`].
const REST: Duration = Duration::from_secs(5);

/// A view that shows one document and lets the user change it.
pub struct Editor {
    pub(crate) document: Document,
    pub(crate) highlighter: Option<Highlighter>,
    /// Whether another thread is reading the document for its colours.
    pub(crate) parsing: bool,
    /// Waits until the document can be read afresh for its colours.
    rest: Option<Task<()>>,
    pub(crate) focus: FocusHandle,
    /// Of the sign on its tab that closes it.
    pub(crate) close_focus: FocusHandle,
    /// The caret that the view and the input method follow, as an index into the buffer's selections. Escape keeps it.
    pub(crate) lead: usize,
    /// The selections after each step of extending them, with the version of the text. The first are those from before.
    pub(crate) extended: Vec<(u64, Vec<Selection>)>,
    /// `Some` while the user holds the key with which Up and Down add carets. It ends that if the editor or the window loses
    /// the keyboard, because then nobody says that the key was let go.
    adding_carets: Option<Subscription>,
    /// The kind and time of the last edit, if the next one may belong to the same undo step.
    burst: Option<(Burst, Instant)>,
    /// What an input method has written but not finished: one range for each caret. It is underlined.
    pub(crate) composing: Vec<Range<usize>>,
    /// The first line in view. Between two whole numbers, that line is partly hidden.
    ///
    /// This is not in pixels, because with millions of lines their number is too large for the precision of [`Pixels`](gpui::Pixels).
    pub(crate) top: f64,
    /// How far the text is scrolled sideways, in pixels. In a very long line, that is more than [`Pixels`](gpui::Pixels) are precise for.
    pub(crate) left: f64,
    pub(crate) widths: Widths,
    /// What the project says, as far as that is known.
    pub(crate) indentation: Indentation,
    /// Whether a line that is too long for the window is always shown in several rows. Otherwise the user chooses, see `wrap`.
    pub wraps: bool,
    /// Whether the next drawing must scroll to the lead caret.
    pub(crate) reveal: bool,
    /// Whether that caret has jumped out of view, so that it must get some lines above it.
    pub(crate) jumps: bool,
    /// What was drawn last. The mouse needs it to know what it points at.
    pub(crate) screen: Screen,
    pub(crate) drag: Option<Drag>,
    pub(crate) held_thumb: Option<HeldThumb>,
    /// The problems of this document.
    pub(crate) marks: Vec<Mark>,
    /// The places with the text that the user looks for, from top to bottom.
    pub(crate) found: Vec<Range<usize>>,
    /// The edits since the running search has copied the text, one after the other: what each took away, and the length of what it put
    /// there. `None` without a search, or if there were too many.
    pub(crate) found_since: Option<Vec<(Range<usize>, usize)>>,
    pub(crate) breakpoints: Vec<Breakpoint>,
    pub(crate) earlier: Earlier,
    /// The state of the text that the debugged program was started with, see [`Buffer::state`].
    pub(crate) started_with: Option<u64>,
    /// The first letter of the line at which the program is paused.
    pub(crate) paused_at: Option<usize>,
    /// `None` for a text that the user can change. Otherwise, whether its end stays in view when it gets longer.
    pub(crate) follows_end: Option<bool>,
    /// The newest version of the text that each tool has reported on, by the name of the tool.
    pub(crate) reported: BTreeMap<String, Option<u64>>,
    pub(crate) unchecked_types: Option<protocol::UncheckedTypes>,
    /// `None` as long as Git has not said it.
    pub(crate) changed_lines: Option<ChangedLines>,
    /// Waits for the text to be reformatted. Dropping it means that nobody wants that any more.
    pub(crate) reformatting: Option<Task<()>>,
    /// What screen readers call it, if it is a field.
    pub(crate) name: Option<&'static str>,
}

/// Tells the workspace that the text of an editor has changed, and how.
pub(crate) struct Edited(pub Change);

impl EventEmitter<Edited> for Editor {}

/// Tells the workspace that the user has edited at the carets with a key or an input method. This comes after [`Edited`].
/// A bracket or a quote that does more than a letter, and Enter, only bring [`Edited`]: they end the name that is typed.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Typed {
    Text,
    Deletion,
}

impl EventEmitter<Typed> for Editor {}

/// Tells the workspace that the user wanted to change a text that can only be read.
pub(crate) struct Refused;

impl EventEmitter<Refused> for Editor {}

/// Where and when the user has edited a text last, in a document, field or terminal.
#[derive(Default)]
pub(crate) struct LastEdit(pub Option<(WeakFocusHandle, Instant)>);

impl Global for LastEdit {}

/// Edits that are done many times in a row.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Burst {
    Typing,
    Deleting,
}

/// What a copy leaves on the clipboard besides the text. Other programs do not see this.
#[derive(Serialize, Deserialize)]
pub(crate) struct Copied {
    /// The text of each selection.
    pub pieces: Vec<String>,
    /// Nothing was selected, so the lines of the carets were copied.
    pub whole_lines: bool,
}

impl Editor {
    /// Shows a document. Without a language, its text has no colours.
    pub fn new(document: Document, language: Option<Language>, cx: &mut Context<Self>) -> Self {
        let language = language.or_else(|| Language::of_first_line(document.path(), &document));
        let mut editor = Self {
            document,
            highlighter: language.map(Highlighter::new),
            parsing: false,
            rest: None,
            focus: cx.focus_handle(),
            close_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            lead: 0,
            extended: Vec::new(),
            adding_carets: None,
            burst: None,
            composing: Vec::new(),
            top: 0.0,
            left: 0.0,
            widths: Widths::default(),
            indentation: Indentation::default(),
            wraps: false,
            reveal: false,
            jumps: false,
            screen: Screen::default(),
            drag: None,
            held_thumb: None,
            marks: Vec::new(),
            found: Vec::new(),
            found_since: None,
            breakpoints: Vec::new(),
            earlier: Earlier::default(),
            started_with: None,
            paused_at: None,
            follows_end: None,
            reported: BTreeMap::new(),
            unchecked_types: None,
            changed_lines: None,
            reformatting: None,
            name: None,
        };
        editor.parse(false, cx);
        editor
    }

    /// A field for something short.
    pub(crate) fn field(name: &'static str, text: &str, cx: &mut Context<Self>) -> Self {
        Self { name: Some(name), ..Self::new(Document::field(text), None, cx) }
    }

    /// The text and its carets.
    pub fn buffer(&self) -> &Buffer {
        &self.document
    }

    /// Returns what each byte in a part of the document is.
    pub fn syntax(&self, part: Range<usize>) -> Vec<Syntax> {
        match &self.highlighter {
            Some(highlighter) => highlighter.syntax(&self.document, part),
            None => vec![Syntax::Plain; part.len()],
        }
    }
}

/// What follows each change.
impl Editor {
    /// Must be called with every change that the user makes.
    pub(crate) fn changed(&mut self, change: Change, cx: &mut Context<Self>) {
        cx.set_global(LastEdit(Some((self.focus.downgrade(), cx.background_executor().now()))));
        self.follow(change, cx);
    }

    /// Must be called with every change of the text, whoever made it.
    pub(crate) fn follow(&mut self, change: Change, cx: &mut Context<Self>) {
        if !change.edits.is_empty() {
            if let Some(highlighter) = &mut self.highlighter {
                highlighter.follow(&change);
            }
            self.marks.retain_mut(|mark| mark.follow(&change.edits));
            self.found_follow(&change);
            self.keep_top_row();
            self.breakpoints_follow(&change);
            self.parse(false, cx);
            cx.emit(Edited(change));
        }
        self.moved(cx);
    }

    /// Must be called whenever the carets were moved, unless the view should stay where it is.
    pub(crate) fn moved(&mut self, cx: &mut Context<Self>) {
        self.composing.clear();
        self.drag = None; // Its offsets can be from before a change, and it would move the carets back to the mouse.
        self.reveal = true;
        cx.notify();
    }

    /// Takes in what the backend found when it read the file.
    ///
    /// The view stays where it is, because the user may be reading or typing elsewhere.
    pub(crate) fn file_was_read(&mut self, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        self.document.reading = false;
        if self.document.saving.is_some() {
            // This was read before the save. A text that is equal to it would seem safe, but soon the file holds another one.
            self.document.outdated = true;
            return;
        }
        let is_whole = matches!(result, Ok(Response::File { .. }));
        match result {
            Ok(Response::File { text, stamp, .. } | Response::Start { text, stamp }) => {
                if let Some(change) = self.document.file_was_read(&text, stamp, is_whole)
                    && !change.edits.is_empty()
                {
                    let reveal = self.reveal;
                    self.follow(change, cx);
                    self.reveal = reveal;
                }
            }
            Err(failure) => self.document.file_is_unreadable(failure),
            Ok(_) => {}
        }
        cx.notify();
    }

    /// Gives a document its new path and the colours that go with it.
    pub(crate) fn set_path(&mut self, path: String, cx: &mut Context<Self>) {
        let language = Language::of(&path).or_else(|| Language::of_first_line(Some(&path), &self.document));
        self.highlighter = language.map(Highlighter::new);
        self.parse(false, cx);
        self.document.set_path(path);
        cx.notify();
    }

    /// Whether the debugged program was started with another text than this one. Then its lines may be others.
    pub(crate) fn has_changed_since_start(&self) -> bool {
        self.started_with.is_some_and(|state| state != self.document.state())
    }

    /// Whether the document is in a programming language that we know.
    pub(crate) fn is_code(&self) -> bool {
        self.highlighter.as_ref().is_some_and(|known| known.language.is_code())
    }

    /// Whether everything that can have a colour has it.
    pub(crate) fn is_coloured(&self) -> bool {
        self.highlighter.as_ref().is_none_or(|highlighter| highlighter.tree.is_some())
    }

    /// Reads the document for its colours on another thread, unless that is done or already going on.
    ///
    /// The new tree shares pieces with the old one, which saves time. But they lie all over the old one's memory, and the system does not
    /// get that back. And in broken code, it can be another tree than without the old one, with other colours. So a while after the last change,
    /// the document is read `afresh`: by a new thread, and without the old tree.
    fn parse(&mut self, afresh: bool, cx: &mut Context<Self>) {
        let Some(highlighter) = &mut self.highlighter else { return };
        if self.parsing || (highlighter.is_read() && !afresh) {
            return;
        }
        self.parsing = true;
        highlighter.newer.clear();
        let last_reader = if afresh { highlighter.reader.take() } else { None };
        let old = if afresh { None } else { highlighter.tree.clone().map(|tree| (tree, highlighter.embedded.clone())) };
        let is_used = highlighter.reader.is_some();
        let (language, version, text) = (highlighter.language, self.document.version(), self.document.text());
        // This kind of channel has its place for the tree from the start. The other kind would allocate it in the reader.
        let (sender, tree) = mpsc::sync_channel(1);
        let reader = highlighter.some_reader().clone();
        reader.run(move || {
            let _ = sender.send(language.read(&text, old));
        });
        // Another thread waits for the tree, because other work needs those that GPUI has. In tests, GPUI's scheduler does it by itself.
        // The reply is a channel from here, not the result of the task: that would be memory of the other thread, freed by this one. Its
        // area can be the next reader's.
        let (reply, parsed) = oneshot::channel();
        let executor = cx.background_executor().scheduler_executor();
        executor.spawn_dedicated(async move |_| drop(reply.send(tree.recv().ok().flatten()))).detach();
        cx.spawn(async move |editor, cx| {
            let mut trees = parsed.await.ok().flatten();
            // It fails if the editor was closed in the meantime. Then nobody needs the colours.
            let _ = editor.update(cx, |editor, cx| {
                editor.parsing = false;
                let Some(highlighter) = &mut editor.highlighter else { return };
                // Not if this thread has read a newer text in the meantime.
                let is_next = highlighter.language == language
                    && version + highlighter.newer.len() as u64 == editor.document.version();
                if let Some(trees) = trees.take_if(|_| is_next) {
                    highlighter.catch_up(trees);
                }
                let unneeded = std::mem::take(&mut highlighter.unneeded);
                last_reader.as_ref().unwrap_or(highlighter.some_reader()).run(|| drop(unneeded));
                editor.parse(false, cx);
                editor.rest = is_used.then(|| {
                    cx.spawn(async |editor, cx| {
                        cx.background_executor().timer(REST).await;
                        let _ = editor.update(cx, |editor, cx| editor.parse(true, cx));
                    })
                });
                cx.notify();
            });
            // If nobody needs the tree, its reader takes it apart.
            reader.run(|| drop(trees));
        })
        .detach();
    }
}

/// Moving and selecting.
impl Editor {
    /// The selection that the view follows.
    pub(crate) fn lead(&self) -> Selection {
        let selections = self.document.selections();
        // Carets that meet become one, so there can be fewer than before. Then it is the last one.
        selections[self.lead.min(selections.len() - 1)]
    }

    /// Selects places that are known to be in the document. This ends a composition.
    pub(crate) fn select(&mut self, selections: Vec<Selection>) {
        self.composing.clear();
        self.document.set_selections(selections).expect("the places come from the document itself");
    }

    /// Puts the caret at a place that is far from where the user was.
    pub(crate) fn go_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.go_to_selection(caret(offset), cx);
    }

    pub(crate) fn go_to_selection(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.select(vec![selection]);
        let line = self.line_of(selection.head);
        let is_wrapped = self.screen.wrap.is_some();
        let is_shown = |row: &Row| row.number == line && (!is_wrapped || row.has(selection.head));
        if !self.screen.rows.iter().any(is_shown) {
            self.jumps = true;
        }
        self.moved(cx);
    }

    pub(crate) fn go_to_place(&mut self, place: Goal, cx: &mut Context<Self>) {
        let offset = match place {
            Goal::Point(point) | Goal::Problem(point) => self.document.offset(point),
            Goal::Found(found, twins) => found.place_in(&self.document, twins).or_else(|| {
                // In a line with other words, the old column can be inside a character.
                let start = Point { utf16: 0, ..found.start };
                self.document.offset(found.start).or_else(|| self.document.offset(start))
            }),
            Goal::Offset(offset) => self.document.point(offset).map(|_| offset),
            Goal::Shown { line, column } => Some(self.shown_place(line, column)),
        };
        self.go_to(offset.unwrap_or(self.document.len()), cx);
    }

    fn move_carets(&mut self, action: &Move, _: &mut Window, cx: &mut Context<Self>) {
        let motion = match action.motion {
            Motion::PageUp(_) => Motion::PageUp(self.screen.page()),
            Motion::PageDown(_) => Motion::PageDown(self.screen.page()),
            other => other,
        };
        self.document.move_selections(motion, action.extend, self.screen.wrap.as_ref());
        self.moved(cx);
    }

    fn select_all(&mut self, _: &keys::SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select(vec![Selection { anchor: 0, head: self.document.len() }]);
        self.selected_in_place(cx);
    }

    /// Follows up a new selection without scrolling to its end, so that the user still sees the same text.
    pub(crate) fn selected_in_place(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    fn keep_one_caret(&mut self, _: &keys::KeepOneCaret, _: &mut Window, cx: &mut Context<Self>) {
        if self.document.selections().len() == 1 {
            cx.propagate(); // The window may have something to close.
        }
        self.select(vec![self.lead()]);
        self.moved(cx);
    }

    fn add_caret_above(&mut self, _: &keys::AddCaretAbove, window: &mut Window, cx: &mut Context<Self>) {
        self.start_adding_carets(window, cx);
        let (first, last) = self.outer_lines();
        if first > 0 {
            let lowest = self.document.selections()[self.document.selections().len() - 1];
            self.add_caret(lowest, Motion::PageUp(last - first + 1), cx);
            self.lead = 0;
        }
    }

    fn add_caret_below(&mut self, _: &keys::AddCaretBelow, window: &mut Window, cx: &mut Context<Self>) {
        self.start_adding_carets(window, cx);
        let (first, last) = self.outer_lines();
        if last as usize + 1 < self.document.line_count() {
            self.add_caret(self.document.selections()[0], Motion::PageDown(last - first + 1), cx);
            self.lead = usize::MAX; // The last one, see `Editor::lead`.
        }
    }

    fn start_adding_carets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !holds_caret_key(window.modifiers(), cx) {
            return; // The list of commands has sent this, and nobody would let go of the key.
        }
        self.adding_carets = Some(cx.on_blur(&self.focus, window, |editor, _, cx| editor.stop_adding_carets(cx)));
        cx.notify();
    }

    fn stop_adding_carets(&mut self, cx: &mut Context<Self>) {
        if self.adding_carets.take().is_some() {
            cx.notify();
        }
    }

    fn modifiers_changed(&mut self, event: &ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !holds_caret_key(event.modifiers, cx) {
            self.stop_adding_carets(cx);
        }
    }

    /// The lines of the first and the last caret.
    fn outer_lines(&self) -> (u32, u32) {
        let selections = self.document.selections();
        (self.line_of(selections[0].head), self.line_of(selections[selections.len() - 1].head))
    }

    /// Adds the caret that `motion` leads to from the far end of the row of carets.
    ///
    /// Starting at the far end keeps its column. Going line by line would lose it at the first shorter line.
    fn add_caret(&mut self, from: Selection, motion: Motion, cx: &mut Context<Self>) {
        let mut selections = self.document.selections().to_vec();
        self.select(vec![Selection { anchor: from.head, head: from.head }]);
        self.document.move_selections(motion, false, None);
        selections.extend(self.document.selections());
        self.select(selections);
        self.moved(cx);
    }

    pub(crate) fn line_of(&self, offset: usize) -> u32 {
        self.document.point(offset).expect("carets are inside the document").line
    }

    /// Returns the bytes of a line with its ending.
    pub(crate) fn whole_line(&self, line: u32) -> Range<usize> {
        let start_of = |line| self.document.offset(Point { line, utf16: 0 }).unwrap_or(self.document.len());
        start_of(line)..start_of(line + 1)
    }
}

/// Editing.
impl Editor {
    /// Types a text at every caret.
    pub(crate) fn type_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.group(Burst::Typing, cx);
        let change = self.document.edit(|buffer| buffer.insert(text, group).ok());
        self.finish_edit(change, window, cx);
        cx.emit(Typed::Text);
    }

    fn delete(&mut self, action: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let group = self.group(Burst::Deleting, cx);
        let change = match action.0 {
            Motion::Left => self.backspace(group),
            motion => self.document.edit(|buffer| Some(buffer.delete(motion, group))),
        };
        let Some(change) = change else { return self.say_if_read_only(cx) };
        if change.edits.is_empty() {
            self.burst = None;
        }
        self.changed(change, cx);
        cx.emit(Typed::Deletion);
    }

    pub(crate) fn undo(&mut self, _: &keys::Undo, _: &mut Window, cx: &mut Context<Self>) {
        match self.document.edit(Buffer::undo) {
            Some(change) => self.changed(change, cx),
            None => self.say_if_read_only(cx),
        }
    }

    pub(crate) fn redo(&mut self, _: &keys::Redo, _: &mut Window, cx: &mut Context<Self>) {
        match self.document.edit(Buffer::redo) {
            Some(change) => self.changed(change, cx),
            None => self.say_if_read_only(cx),
        }
    }

    /// Must be called when the user wanted an edit and there was none. Tells them why if the text can only be read.
    pub(crate) fn say_if_read_only(&mut self, cx: &mut Context<Self>) {
        if self.document.read_only().is_some() {
            self.reveal = true; // The reason is shown at the caret.
            cx.emit(Refused);
            cx.notify();
        }
    }

    /// Keep this state in the undo history so that a test can follow its declaration to the saved copy.
    pub(crate) fn remember_state(&mut self) -> u64 {
        self.burst = None;
        self.document.state()
    }

    /// Says whether an edit belongs to the undo step of the last one: it is the same kind, and there was no pause.
    ///
    /// Typing and deleting are never joined. A letter that was typed and deleted again would leave a step that does nothing.
    pub(crate) fn group(&mut self, burst: Burst, cx: &Context<Self>) -> Group {
        let now = cx.background_executor().now();
        let last = self.burst.replace((burst, now));
        let joins = last.is_some_and(|(kind, time)| kind == burst && now.duration_since(time) < PAUSE);
        if joins { Group::Join } else { Group::New }
    }

    /// Follows up an edit that starts an undo step of its own, and that the next one does not join.
    pub(crate) fn finish_single_edit(&mut self, change: Option<Change>, window: &mut Window, cx: &mut Context<Self>) {
        self.burst = None;
        self.finish_edit(change, window, cx);
    }

    pub(crate) fn finish_edit(&mut self, change: Option<Change>, window: &mut Window, cx: &mut Context<Self>) {
        match change {
            Some(change) => self.changed(change, cx),
            None if self.document.read_only().is_some() => self.say_if_read_only(cx),
            // Every place comes from the document itself, so size is the only possible reason.
            None => {
                self.burst = None;
                let reason = "A document can have at most 8 MiB. Nothing was changed.";
                // There is only one answer, so there is no need to wait for it.
                drop(window.prompt(PromptLevel::Warning, "This text is too large", Some(reason), &["OK"], cx));
            }
        }
    }
}

/// The clipboard.
///
/// Several selections are copied one per line. Pasted at as many carets, each caret gets its own piece; otherwise every caret gets them all.
/// If nothing is selected, the lines of the carets are copied, and they are pasted above the lines of the carets.
impl Editor {
    fn copy(&mut self, _: &keys::Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_places(cx);
    }

    fn cut(&mut self, _: &keys::Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.document.read_only().is_some() {
            return self.say_if_read_only(cx); // What is on the clipboard stays there.
        }
        let edits = self.copy_places(cx).into_iter().map(|range| Edit { range, insert: String::new() }).collect();
        let change = self.document.edit(|buffer| buffer.edit(edits, Group::New).ok());
        self.finish_single_edit(change, window, cx);
    }

    /// Copies what is selected, or else the lines of the carets, and returns the places it came from.
    pub(crate) fn copy_places(&mut self, cx: &mut Context<Self>) -> Vec<Range<usize>> {
        let mut places: Vec<_> = self.document.selections().iter().map(range_of).collect();
        let whole_lines = places.iter().all(Range::is_empty);
        if whole_lines {
            places = places.iter().map(|caret| self.whole_line(self.line_of(caret.start))).collect();
            places.dedup();
        }
        // With a single kind of line ending, a CR of one piece and an LF after it cannot become one line ending.
        let ending = self.document.with_line_endings("\n");
        let mut pieces = Vec::new();
        for place in &places {
            let piece = self.document.slice(place.clone()).expect("selections are inside the document");
            let mut piece = self.document.with_line_endings(&piece);
            if whole_lines && !piece.ends_with(&ending) {
                piece += &ending; // The last line of the document has no ending of its own.
            }
            pieces.push(piece);
        }
        let text = pieces.join(if whole_lines { "" } else { &ending });
        crate::write_to_clipboard(
            cx,
            ClipboardItem::new_string_with_json_metadata(text, Copied { pieces, whole_lines }),
        );
        places
    }

    fn paste(&mut self, _: &keys::Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let Some(text) = item.text() else { return };
        // Without copying the text, which can be far larger than any document. Old programs for the Mac end lines with "\r".
        let lines = || text.split_terminator('\n').flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'));
        let copied: Option<Copied> = item.metadata().and_then(|copied| serde_json::from_str(copied).ok());
        let selections = self.document.selections();
        let change = match copied {
            Some(Copied { pieces, whole_lines: true }) if selections.iter().all(|one| range_of(one).is_empty()) => {
                self.paste_lines(&text, pieces)
            }
            Some(Copied { pieces, .. }) if pieces.len() == selections.len() => self.paste_pieces(pieces),
            // Text from another program is cut into lines.
            None if selections.len() > 1 && lines().count() == selections.len() => {
                self.paste_pieces(lines().map(String::from).collect())
            }
            _ => self.document.edit(|buffer| buffer.insert(&text, Group::New).ok()),
        };
        self.finish_single_edit(change, window, cx);
    }

    /// Replaces each selection with its own piece.
    fn paste_pieces(&mut self, pieces: Vec<String>) -> Option<Change> {
        let ranges = self.document.selections().iter().map(range_of);
        let inserts = pieces.iter().map(|piece| self.document.with_line_endings(piece));
        let edits = ranges.zip(inserts).map(|(range, insert)| Edit { range, insert }).collect();
        self.document.edit(|buffer| buffer.replace(edits, Group::New).ok())
    }

    /// Inserts copied lines above the lines of the carets. The carets stay where they are in their own lines.
    fn paste_lines(&mut self, text: &str, mut pieces: Vec<String>) -> Option<Change> {
        let start_of_line = |caret: &Selection| self.whole_line(self.line_of(caret.head)).start;
        let mut starts: Vec<_> = self.document.selections().iter().map(start_of_line).collect();
        starts.dedup();
        if pieces.len() != starts.len() {
            // Checked before the text is copied for each place, which could need more memory than there is.
            if self.document.with_line_endings(text).len().saturating_mul(starts.len()) > MAX_BYTES {
                return None;
            }
            pieces = vec![text.into(); starts.len()];
        }
        let inserts = pieces.iter().map(|piece| self.document.with_line_endings(piece));
        let edits =
            starts.into_iter().zip(inserts).map(|(start, insert)| Edit { range: start..start, insert }).collect();
        self.document.edit(|buffer| buffer.edit(edits, Group::New).ok())
    }
}

/// The selected bytes, whichever way they were selected.
pub(crate) fn range_of(selection: &Selection) -> Range<usize> {
    selection.anchor.min(selection.head)..selection.anchor.max(selection.head)
}

/// Returns the bytes of `range` that are inside `part`, counted from the start of `part`.
pub(crate) fn clip(range: &Range<usize>, part: Range<usize>) -> Range<usize> {
    range.start.clamp(part.start, part.end) - part.start..range.end.clamp(part.start, part.end) - part.start
}

pub(crate) fn caret(offset: usize) -> Selection {
    Selection { anchor: offset, head: offset }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Whether the key is held with which Up and Down add carets, see `keys.rs`.
fn holds_caret_key(held: Modifiers, cx: &App) -> bool {
    if cx.platform_info().is_mac() { held.alt } else { held.control }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut context = KeyContext::default();
        context.add(if self.follows_end.is_some() { keys::PRINTOUT } else { keys::EDITOR });
        if self.adding_carets.is_some() {
            context.add(keys::ADDING_CARETS);
        }
        // A field belongs to a panel. What a program prints is none.
        let is_field = self.name.is_some();
        let sized = |length, cx: &App| if is_field { length } else { sized(length, cx) };
        let role = if self.wraps { Role::MultilineTextInput } else { Role::TextInput };
        div()
            .id("text")
            .debug_selector(|| "text".into())
            .when_some(self.name, |field, name| {
                let field = field.role(role).aria_label(name);
                let reason = self.document.read_only().map(str::to_owned);
                let field = field.when_some(reason, |field, reason| field.aria_description(reason));
                field.when(window.is_a11y_active(), |field| field.aria_value(self.document.text()))
            })
            .size_full()
            .overflow_hidden() // The first line can be partly scrolled out, and would then cover the tabs.
            .bg(rgb(theme(cx).background))
            .font(code_font())
            .text_size(sized(px(13.0), cx))
            .line_height(sized(px(22.0), cx))
            .cursor(CursorStyle::IBeam)
            .key_context(context)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::move_carets))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::keep_one_caret))
            .on_action(cx.listener(Self::add_caret_above))
            .on_action(cx.listener(Self::add_caret_below))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::unindent))
            .on_action(cx.listener(Self::start_line_below))
            .on_action(cx.listener(Self::duplicate))
            .on_action(cx.listener(Self::delete_lines))
            .on_action(cx.listener(Self::move_lines_up))
            .on_action(cx.listener(Self::move_lines_down))
            .on_action(cx.listener(Self::comment_lines))
            .on_action(cx.listener(Self::add_occurrence))
            .on_action(cx.listener(Self::drop_occurrence))
            .on_action(cx.listener(Self::extend_selection))
            .on_action(cx.listener(Self::shrink_selection))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::toggle_breakpoint_here))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::scroll))
            .relative()
            .child(drawing::text_area(cx.entity()))
            .when(!is_field, |text| text.child(size_wheel(self.focus.clone())))
    }
}
