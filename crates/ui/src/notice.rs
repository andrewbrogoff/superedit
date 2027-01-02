//! What the user has to know or decide.
//!
//! Lines at the bottom of the window say what is wrong. They stay until it is over or the user dismisses them. A [`Question`] is
//! shown above everything else. While the window is closing, that can be some time after the last key, so the first answer of a
//! question that may come late is harmless. It gets the keyboard, and maybe a key that was meant for the text.

use crate::button::{button, line_id};
use crate::commit::stop_button;
use crate::document::{Conflict, explain, name_of};
use crate::font::{code_font, window_font};
use crate::git::Job;
use crate::keys::{self, NextAnswer, NoAnswer, PreviousAnswer};
use crate::new_project::tick;
use crate::rename::files;
use crate::theme::theme;
use crate::title_bar;
use crate::tools::start_again_button;
use crate::workspace::{LONG_SAVE, Workspace};
use gpui::{
    App, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, Global, PromptButton,
    PromptResponse, Render, Role, Stateful, WeakEntity, Window, div, prelude::*, px, rgb, rgba,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The lines at the bottom.
impl Workspace {
    pub(crate) fn render_notices(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let mut lines = Vec::new();
        let mut add = |text: String, buttons: Vec<Stateful<gpui::Div>>| {
            // The buttons are beside the start of a long text, and so in sight with it.
            let line = div().debug_selector(|| format!("notice:{text}")).flex().items_start().gap_3();
            let line = line.px_3().py_1().bg(rgb(theme.notice)).border_t_1().border_color(rgb(theme.border));
            let words = div().flex_1().min_w_0().self_center().child(text.clone());
            lines.push((text, line.child(words).children(buttons)));
        };

        if self.store.is_some() && self.backend.outbox.is_none() {
            let reason = self.backend.start_error.as_ref().map_or(String::new(), |error| format!(": {error}"));
            let restart = button("restart", "Restart", cx).on_click(cx.listener(|workspace, _, window, cx| {
                workspace.restart_backend(window, cx);
            }));
            add(format!("Files cannot be opened or saved, because the backend keeps ending{reason}"), vec![restart]);
        }
        let now = cx.background_executor().now();
        for editor in &self.editors {
            let document = &editor.read(cx).document;
            let is_slow = document.saving.as_ref().is_some_and(|saving| now.duration_since(saving.since) >= LONG_SAVE);
            if is_slow && self.backend.outbox.is_some() {
                add(format!("Saving {} takes long", name_of(document.path())), vec![]);
            }
            if let Some(error) = &document.save_error {
                let text = format!("{} was not saved: {error}", name_of(document.path()));
                let (id, retried, moved) = (editor.entity_id(), editor.clone(), editor.clone());
                let retry =
                    button(("retry", id), "Retry", cx).on_click(cx.listener(move |workspace, _, window, cx| {
                        workspace.save(&retried, window, cx);
                    }));
                let save_as = button(("save as", id), "Save as", cx)
                    .on_click(cx.listener(move |workspace, _, window, cx| workspace.ask_for_path(&moved, window, cx)));
                if document.choosing_place {
                    add(
                        format!("{text}. Choose a place for it in the dialog that is open, or close the dialog."),
                        vec![],
                    );
                } else {
                    add(text, vec![retry, save_as]);
                }
            }
            if let Some(error) = document.journal_error() {
                let name = name_of(document.path());
                add(format!("A crash would lose the unsaved text of {name}: {error}"), vec![]);
            }
        }
        if let Some(editor) = self.editor() {
            let document = &editor.read(cx).document;
            if let Some(reason) = document.read_only() {
                add(format!("{} cannot be changed here: {reason}.", name_of(document.path())), vec![]);
            }
            if let Some(conflict) = document.conflict() {
                let text = match conflict {
                    Conflict::Changed(_) => format!("{}. Your text here is not saved.", document.describe(conflict)),
                    Conflict::Unreadable(failure) => {
                        format!("{}: {}", document.describe(conflict), explain(failure.clone()))
                    }
                };
                let (editor, conflict) = (editor.clone(), conflict.clone());
                let id = editor.entity_id();
                let compare = matches!(conflict, Conflict::Changed(_)).then(|| {
                    let editor = editor.clone();
                    button(("compare", id), "Compare", cx)
                        .on_click(cx.listener(move |workspace, _, window, cx| workspace.compare(&editor, window, cx)))
                });
                let choose = button(("choose", id), "Choose", cx);
                let choose = choose.on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.ask_about_conflict(&editor, conflict.clone(), window, cx);
                }));
                add(text, compare.into_iter().chain([choose]).collect());
            }
        }
        // The status bar names it at once. This is for one that takes long.
        for work in [&self.git.work, &self.git.remote].into_iter().flatten() {
            if !matches!(work.job, Job::Commit) && work.can_be_stopped(cx) {
                add(work.long_news(cx), vec![stop_button(work, cx)]);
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
            add(format!("The {} is not saved yet in {}.", self.last_change, files(renamed)), buttons);
        }
        let slow = self.slow_questions(cx);
        let count = slow.len();
        for (index, (id, tool, work)) in slow.into_iter().enumerate() {
            let neighbour = Neighbour::of(index, count, 2, 2);
            let cancel =
                button(("cancel", id), "Cancel", cx).on_click(cx.listener(move |workspace, click, window, cx| {
                    neighbour.take_keyboard(click, window, cx);
                    workspace.forget_question(id);
                    cx.notify();
                }));
            let text = format!("{tool} is still {work}");
            // There can be several, and a screen reader says only the button.
            let cancel = cancel.aria_label(format!("Cancel: {text}"));
            add(text, vec![cancel, start_again_button(tool, Some(id), cx)]);
        }
        // While it is looked up whether the folder is trusted with its repository, the line would only flash.
        if self.store.is_some() && self.trusted != Some(true) && self.asking_trust.is_none() {
            let trust = button("trust", "Trust…", cx).on_click(cx.listener(|workspace, _, window, cx| {
                workspace.ask_for_trust(window, cx);
            }));
            let text =
                "Terminals, language servers, Git, debuggers, tests and programs are off until you trust this folder.";
            add(text.into(), vec![trust]);
        }
        // Those with "Dismiss" come last and together, so that the keyboard can go from one to the next.
        let problems: Vec<_> = self.tools.problems().collect();
        let count = problems.len() + self.messages.len();
        for (index, problem) in problems.iter().cloned().enumerate() {
            let (tool, reason) = &problem;
            let text = format!("{tool}: {reason}");
            // The panel is where something is left out or the history is cleared, which makes room.
            let history = (tool == "local history" && reason.starts_with("No room")).then(|| {
                button("history without room", "Show history", cx)
                    .on_click(cx.listener(|workspace, _, window, cx| workspace.show_history(window, cx)))
            });
            let neighbour = Neighbour::of(index, count, 1, 1 + history.iter().len());
            let dismiss = dismiss_button(&text, cx).on_click(cx.listener(move |workspace, click, window, cx| {
                neighbour.take_keyboard(click, window, cx);
                workspace.dismiss_tool(problem.clone(), cx);
            }));
            add(text, history.into_iter().chain([dismiss]).collect());
        }
        for (index, message) in self.messages.iter().enumerate() {
            let dismissed = message.clone();
            let neighbour = Neighbour::of(problems.len() + index, count, 1, 1);
            let dismiss = dismiss_button(message, cx).on_click(cx.listener(move |workspace, click, window, cx| {
                neighbour.take_keyboard(click, window, cx);
                workspace.messages.retain(|message| *message != dismissed);
                cx.notify();
            }));
            add(message.clone(), vec![dismiss]);
        }
        let lines: Vec<_> = lines
            .into_iter()
            .enumerate()
            .map(|(index, (text, line))| {
                let state = window.use_keyed_state(line_id(index, text), cx, |_, cx| (cx.focus_handle(), None));
                let (around, before) = state.read(cx).clone();
                let now = around.contains_focused(window, cx).then(|| window.viewport_size());
                // Only when the keyboard comes or the window gets another size. After that, the mouse can scroll to another one.
                if now.is_some() && now != before {
                    self.notices_scroll.scroll_to_item(index);
                }
                state.update(cx, |state, _| state.1 = now);
                // A click on the text leaves the keyboard where it is.
                line.track_focus(&around).on_any_mouse_down(|_, window, _| window.prevent_default())
            })
            .collect();
        let notices = div().id("notices").debug_selector(|| "notices".into()).max_h(px(200.0));
        notices.overflow_y_scroll().track_scroll(&self.notices_scroll).children(lines)
    }
}

/// The notice that gets the keyboard when one is dismissed or cancelled with it. Otherwise the text would get it, and a second Enter too.
#[derive(Clone, Copy)]
enum Neighbour {
    /// So many buttons on or back, because those of this notice go with it.
    Next(usize),
    Previous(usize),
    None,
}

impl Neighbour {
    fn of(index: usize, count: usize, next: usize, previous: usize) -> Self {
        match index {
            _ if index + 1 < count => Self::Next(next),
            0 => Self::None,
            _ => Self::Previous(previous),
        }
    }

    fn take_keyboard(self, click: &ClickEvent, window: &mut Window, cx: &mut App) {
        match (click, self) {
            (ClickEvent::Keyboard(_), Self::Next(buttons)) => (0..buttons).for_each(|_| window.focus_next(cx)),
            (ClickEvent::Keyboard(_), Self::Previous(buttons)) => (0..buttons).for_each(|_| window.focus_prev(cx)),
            _ => {}
        }
    }
}

/// Its id names the notice, see [`line_id`](crate::button::line_id).
fn dismiss_button(notice: &str, cx: &App) -> Stateful<gpui::Div> {
    button(ElementId::Name(format!("dismiss {notice}").into()), "Dismiss", cx)
}

/// A question with a few answers. GPUI's own one for Linux cannot be answered with the keyboard.
pub(crate) struct Question {
    text: String,
    detail: Option<String>,
    answers: Vec<(PromptButton, FocusHandle)>,
    /// What the user can agree to beside the answer.
    tick: Option<(&'static str, Rc<Cell<bool>>, FocusHandle)>,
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
        cx.defer(move |cx| drop(workspace.update(cx, |workspace, cx| workspace.user_acted(cx))));
        let question = cx.new(|cx| Question {
            text: text.into(),
            detail: detail.map(String::from),
            answers: answers.iter().map(|answer| (answer.clone(), cx.focus_handle())).collect(),
            tick: None,
        });
        cx.set_global(Open(question.downgrade()));
        handle.with_view(question, window, cx)
    });
}

/// The question that was asked last. It is gone once it has an answer.
struct Open(WeakEntity<Question>);

impl Global for Open {}

fn open_question(cx: &App) -> Option<Entity<Question>> {
    cx.try_global::<Open>()?.0.upgrade()
}

/// Takes the open question away without an answer, when the folder goes that it is about.
pub(crate) fn withdraw_question(cx: &mut App) {
    if let Some(question) = open_question(cx) {
        question.update(cx, |_, cx| cx.emit(PromptResponse(usize::MAX)));
    }
}

/// Gives the question that was just asked a box that can have a tick.
pub(crate) fn add_tick(label: &'static str, is_on: Rc<Cell<bool>>, cx: &mut App) {
    if let Some(question) = open_question(cx) {
        question.update(cx, |question, cx| question.tick = Some((label, is_on, cx.focus_handle())));
    }
}

impl Question {
    fn next(&mut self, _: &NextAnswer, window: &mut Window, cx: &mut Context<Self>) {
        self.move_focus(true, window, cx);
    }

    fn previous(&mut self, _: &PreviousAnswer, window: &mut Window, cx: &mut Context<Self>) {
        self.move_focus(false, window, cx);
    }

    fn move_focus(&mut self, is_forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The box is above the answers, and so between the last one and the first.
        let stops = self.answers.iter().map(|(_, focus)| focus).chain(self.tick.iter().map(|(.., focus)| focus));
        let stops: Vec<_> = stops.collect();
        let focused = stops.iter().position(|focus| focus.is_focused(window)).unwrap_or(0);
        let by = if is_forward { 1 } else { stops.len() - 1 };
        window.focus(stops[(focused + by) % stops.len()], cx);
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
            let answer = button(index, answer.label().clone(), cx).track_focus(focus);
            // The name of a program in it can be wider than the window.
            answer.max_w_full().truncate().on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(index))))
        });
        let answers = div().flex().flex_wrap().justify_end().gap_2().pt_2().children(answers.collect::<Vec<_>>());
        let detail = self.detail.clone().map(|detail| {
            let (words, code) = detail.split_once("\n\n").unwrap_or((&detail, ""));
            // In the font of the code, `l`, `1` and the quotes cannot be mistaken for each other.
            let code = (!code.is_empty())
                .then(|| div().pt_2().font(code_font()).text_color(rgb(theme.text)).child(code.to_owned()));
            div()
                .text_color(rgb(theme.faint_text))
                .child(words.to_owned())
                .children(code)
                .debug_selector(|| format!("detail:{detail}"))
        });
        let tick = self.tick.as_ref().map(|(label, is_on, focus)| {
            let flipped = is_on.clone();
            tick(label, is_on.get(), cx).track_focus(focus).on_click(cx.listener(move |_, _, _, cx| {
                flipped.set(!flipped.get());
                cx.notify();
            }))
        });
        // They can have a very long path or name, and the answers below them must stay in the window.
        let words = div()
            .id("words")
            .debug_selector(|| "words".into())
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .child(div().text_size(px(15.0)).child(self.text.clone()))
            .children(detail);
        let question = div()
            .id("question")
            .debug_selector(|| format!("question:{}", self.text))
            .role(Role::AlertDialog)
            .aria_label(self.text.clone())
            .when_some(self.detail.clone(), |question, detail| question.aria_description(detail))
            .w(px(460.0))
            .max_w_full()
            .max_h_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.panel))
            .child(words)
            .children(tick)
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
