//! What a program prints: a text that can be read, selected and copied, but not changed. It knows nothing about debuggers, so that
//! whatever else runs programs can use it too.
//!
//! A program can print far faster than anybody reads, and without end. So what it prints is collected, and the text on the screen
//! follows only a few times in a second. `text::Printed` keeps it plain and short.

use crate::document::Document;
use crate::editor::Editor;
use crate::problems::moved;
use crate::theme::theme;
use gpui::{Context, Entity, Focusable, MouseButton, Render, Task, Window, div, prelude::*, px, rgb};
use std::time::Duration;
use text::{Edit, Group, Printed, Selection};

/// How long new output is collected before it is shown.
const PAUSE: Duration = Duration::from_millis(60);

pub(crate) struct Printout {
    printed: Printed,
    pub editor: Entity<Editor>,
    /// Shows what was printed since the last time. `None` if nothing was.
    showing: Option<Task<()>>,
}

impl Printout {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| Editor::reader(Document::field(""), cx));
        Self { printed: Printed::default(), editor, showing: None }
    }

    /// Adds what a program has printed.
    pub fn print(&mut self, text: &str, cx: &mut Context<Self>) {
        self.printed.add(text);
        if self.showing.is_none() {
            self.showing = Some(cx.spawn(async move |printout, cx| {
                loop {
                    cx.background_executor().timer(PAUSE).await;
                    // While the user drags over the text or holds the scrollbar, it must not move away under the mouse.
                    let is_done = printout.update(cx, |printout, cx| {
                        let editor = printout.editor.read(cx);
                        let is_free = editor.drag.is_none() && editor.held_thumb.is_none();
                        if is_free {
                            printout.showing = None;
                            printout.show(cx);
                        }
                        is_free
                    });
                    if is_done.unwrap_or(true) {
                        return;
                    }
                }
            }));
        }
    }

    /// Starts with an empty text again.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let focus = self.editor.read(cx).focus.clone();
        *self = Self::new(cx);
        self.editor.update(cx, |editor, _| editor.focus = focus);
        cx.notify();
    }

    /// Shows this text from its start, and nothing else.
    pub fn show_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.clear(cx);
        self.printed.add(text);
        self.show(cx);
        self.editor.update(cx, |editor, _| editor.top = 0.0);
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let edits = self.printed.take_edits();
        self.editor.update(cx, |editor, cx| editor.follow_output(edits, cx));
    }
}

impl Render for Printout {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "printout".into())
            .size_full()
            .pt_1()
            .pl(px(18.0))
            .bg(rgb(theme(cx).background))
            // Left of the text is still the output, and not the panel. A press on the scrollbar leaves the keyboard where it is.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|printout, _, window, cx| {
                    if !window.default_prevented() {
                        window.focus(&printout.editor.focus_handle(cx), cx);
                        window.prevent_default();
                    }
                }),
            )
            .child(self.editor.clone())
    }
}

impl Editor {
    /// Shows a text that the user can only read.
    fn reader(document: Document, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_index(0).tab_stop(true);
        let mut editor = Self::new(document, None, cx);
        editor.focus = focus;
        editor.follows_end = Some(true);
        editor
    }

    /// Changes the text of a reader. If its end was in view, it still is. Otherwise the same lines are.
    fn follow_output(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) {
        // Without a drawing since the last time, nobody can have scrolled.
        if self.is_drawn() {
            self.follows_end = Some(self.shows_end());
        }
        if let Some(Edit { range, insert }) = edits.first().filter(|edit| edit.range.start == 0) {
            self.top += insert.matches('\n').count() as f64 - f64::from(self.line_of(range.end));
        }
        let follow = |place| moved(place, &edits, false);
        let selections = self.document.selections().iter();
        let selected = selections.map(|one| Selection { anchor: follow(one.anchor), head: follow(one.head) }).collect();
        let is_selected = self.document.selections().iter().any(|one| one.anchor != one.head);
        // As one step, because nobody can undo it. Many would need more and more memory.
        if let Some(change) = self.document.edit(|buffer| buffer.edit(edits, Group::Join).ok()) {
            self.found_follow(&change);
        }
        // A caret at the end stays there. But what is selected up to the end must not grow with the text.
        if is_selected {
            self.select(selected);
        }
        if self.follows_end == Some(true) {
            self.top = self.document.line_count() as f64; // The next drawing goes back as far as it must.
        }
        cx.notify();
    }
}
