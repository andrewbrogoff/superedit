//! What the user has to know or decide.
//!
//! Lines at the bottom of the window say what is wrong. They stay until it is over or the user dismisses them. A [`Question`] is
//! shown above everything else. While the window is closing, that can be some time after the last key, so the first answer of a
//! question that may come late is harmless. It gets the keyboard, and maybe a key that was meant for the text.

use crate::button::button;
use crate::document::{Conflict, name_of};
use crate::editor::Editor;
use crate::font::window_font;
use crate::keys::{self, NextAnswer, NoAnswer, PreviousAnswer};
use crate::rename::files;
use crate::theme::theme;
use crate::title_bar;
use crate::workspace::{LONG_SAVE, Workspace};
use gpui::{
    App, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, PromptButton, PromptResponse, Render, Role,
    Stateful, WeakEntity, Window, div, prelude::*, px, rgb, rgba,
};
use std::cell::RefCell;

/// The lines at the bottom.
impl Workspace {
    pub(crate) fn render_notices(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let mut lines = Vec::new();
        let mut add = |text: String, buttons: Vec<Stateful<gpui::Div>>| {
            let line = div().debug_selector(|| format!("notice:{text}")).flex().items_center().gap_3();
            let line = line.px_3().py_1().bg(rgb(theme.notice)).border_t_1().border_color(rgb(theme.border));
            lines.push(line.child(div().flex_1().min_w_0().child(text)).children(buttons));
        };

        if self.store.is_some() && self.backend.outbox.is_none() {
            let reason = self.backend.start_error.as_ref().map_or(String::new(), |error| format!(": {error}"));
            let restart = button("restart", "Restart", cx).on_click(cx.listener(|workspace, _, window, cx| {
                workspace.restart_backend(window, cx);
            }));
            add(format!("Files cannot be opened or saved, because the backend keeps ending{reason}"), vec![restart]);
        }
        let now = cx.background_executor().now();
        let is_slow = |editor: &&Entity<Editor>| {
            let saving = editor.read(cx).document.saving.as_ref();
            saving.is_some_and(|saving| now.duration_since(saving.since) >= LONG_SAVE)
        };
        let slow = self.editors.iter().filter(|_| self.backend.outbox.is_some()).filter(is_slow).collect::<Vec<_>>();
        match slow[..] {
            [] => {}
            [editor] => add(format!("Saving {} takes long", name_of(editor.read(cx).document.path())), vec![]),
            _ => add(format!("Saving {} takes long", files(slow.len())), vec![]),
        }
        for editor in &self.editors {
            let document = &editor.read(cx).document;
            if let Some(error) = &document.save_error {
                let text = format!("{} was not saved: {error}", name_of(document.path()));
                let (id, retried, moved) = (editor.entity_id(), editor.clone(), editor.clone());
                let retry =
                    button(("retry", id), "Retry", cx).on_click(cx.listener(move |workspace, _, window, cx| {
                        workspace.save(&retried, window, cx);
                    }));
                let save_as = button(("save as", id), "Save as", cx)
                    .on_click(cx.listener(move |workspace, _, window, cx| workspace.ask_for_path(&moved, window, cx)));
                add(text, vec![retry, save_as]);
            }
            if let Some(error) = document.journal_error() {
                let name = name_of(document.path());
                add(format!("A crash would lose the unsaved text of {name}: {error}"), vec![]);
            }
        }
        if let Some(editor) = self.editor() {
            let document = &editor.read(cx).document;
            if let Some(conflict) = document.conflict() {
                let text = match conflict {
                    Conflict::Changed(_) => format!("{}. Your text here is not saved.", document.describe(conflict)),
                    Conflict::Unreadable(reason) => format!("{}: {reason}", document.describe(conflict)),
                };
                let (editor, conflict) = (editor.clone(), conflict.clone());
                let choose = button("choose", "Choose", cx).on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.ask_about_conflict(&editor, conflict.clone(), window, cx);
                }));
                add(text, vec![choose]);
            }
        }
        let renamed = self.unsaved_after_rename(cx).len();
        if renamed > 0 {
            let save = button("save renamed", "Save all", cx)
                .on_click(cx.listener(|workspace, _, window, cx| workspace.save_renamed(window, cx)));
            // Only the last rename is undone. An earlier one can still be unsaved in more files, and a saved file can be undone too.
            let undo = button("undo renamed", format!("Undo in {}", files(self.last_rename.len())), cx)
                .on_click(cx.listener(|workspace, _, window, cx| workspace.undo_rename(window, cx)));
            let buttons = if self.last_rename.is_empty() { vec![save] } else { vec![undo, save] };
            add(format!("The rename is not saved yet in {}.", files(renamed)), buttons);
        }
        for problem in self.tools.problems() {
            let (tool, reason) = &problem;
            let (id, text) = (format!("dismiss {tool}"), format!("{tool}: {reason}"));
            let dismiss = button(ElementId::Name(id.into()), "Dismiss", cx)
                .on_click(cx.listener(move |workspace, _, _, cx| workspace.dismiss_tool(problem.clone(), cx)));
            add(text, vec![dismiss]);
        }
        if self.store.is_some() && self.trusted != Some(true) {
            let trust = button("trust", "Trust…", cx).on_click(cx.listener(|workspace, _, window, cx| {
                workspace.ask_for_trust(window, cx);
            }));
            let text = "Language servers, Git and debuggers are off until you trust this folder.";
            add(text.into(), vec![trust]);
        }
        for (index, message) in self.messages.iter().enumerate() {
            let dismiss =
                button(("dismiss", index), "Dismiss", cx).on_click(cx.listener(move |workspace, _, _, cx| {
                    workspace.messages.remove(index);
                    cx.notify();
                }));
            add(message.clone(), vec![dismiss]);
        }
        div().id("notices").flex_none().max_h(px(200.0)).overflow_y_scroll().children(lines)
    }
}

/// A question with a few answers. GPUI's own one for Linux cannot be answered with the keyboard.
pub(crate) struct Question {
    text: String,
    detail: Option<String>,
    answers: Vec<(PromptButton, FocusHandle)>,
}

/// Makes every question of the window look and work like [`Question`]. Each also ends the wait for a file, see [`Workspace::open_file`].
pub(crate) fn show_questions(workspace: WeakEntity<Workspace>, cx: &mut App) {
    let keyboard = RefCell::new(None);
    cx.set_prompt_builder(move |_, text, detail, answers, handle, window, cx| {
        // GPUI gives the keyboard back to what has it now. If that is a question which this one replaces, it will be gone by then.
        if window.has_active_prompt() {
            keyboard.borrow().iter().for_each(|before| window.focus(before, cx));
        } else {
            keyboard.replace(window.focused(cx));
        }
        let workspace = workspace.clone();
        // Not at once, because most questions come from the workspace itself, which is busy until then.
        cx.defer(move |cx| drop(workspace.update(cx, |workspace, _| workspace.user_acted())));
        let question = cx.new(|cx| Question {
            text: text.into(),
            detail: detail.map(String::from),
            answers: answers.iter().map(|answer| (answer.clone(), cx.focus_handle())).collect(),
        });
        handle.with_view(question, window, cx)
    });
}

impl Question {
    fn next(&mut self, _: &NextAnswer, window: &mut Window, cx: &mut Context<Self>) {
        self.move_focus(1, window, cx);
    }

    fn previous(&mut self, _: &PreviousAnswer, window: &mut Window, cx: &mut Context<Self>) {
        self.move_focus(self.answers.len() - 1, window, cx);
    }

    fn move_focus(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.answers.iter().position(|(_, focus)| focus.is_focused(window)).unwrap_or(0);
        window.focus(&self.answers[(focused + by) % self.answers.len()].1, cx);
        cx.notify();
    }

    fn give_no_answer(&mut self, _: &NoAnswer, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PromptResponse(usize::MAX)); // No answer has this position.
    }
}

impl EventEmitter<PromptResponse> for Question {}

impl Focusable for Question {
    /// The keyboard starts at the first answer.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.answers[0].1.clone()
    }
}

impl Render for Question {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = title_bar::height(window);
        let theme = theme(cx);
        let answers = self.answers.iter().enumerate().map(|(index, (answer, focus))| {
            button(index, answer.label().clone(), cx).track_focus(focus).on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(PromptResponse(index));
            }))
        });
        let answers = div().flex().flex_wrap().justify_end().gap_2().pt_2().children(answers.collect::<Vec<_>>());
        let detail = self.detail.clone().map(|detail| {
            div().debug_selector(|| format!("detail:{detail}")).text_color(rgb(theme.faint_text)).child(detail)
        });
        let question = div()
            .id("question")
            .debug_selector(|| format!("question:{}", self.text))
            .role(Role::AlertDialog)
            .aria_label(self.text.clone())
            .w(px(460.0))
            .max_w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.panel))
            .child(div().text_size(px(15.0)).child(self.text.clone()))
            .children(detail)
            .child(answers);
        div()
            .absolute()
            .top(row) // The window can still be moved and closed.
            .h(window.viewport_size().height - row)
            .w_full()
            .occlude() // Nothing behind the question can be clicked.
            .key_context(keys::QUESTION)
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::previous))
            .on_action(cx.listener(Self::give_no_answer))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000080))
            .text_color(rgb(theme.text))
            .font(window_font(cx))
            .text_size(px(13.0))
            .child(question)
    }
}
