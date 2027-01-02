//! The tabs above the document, and how the parts of the window are put together.

use crate::button::{choosable, sign_button};
use crate::debug_panel::end_selecting;
use crate::document::{Conflict, Document, name_of};
use crate::editor::Editor;
use crate::font::{window_font, with_keycaps};
use crate::icon::{BACK, icon};
use crate::keys::{
    self, CloseTab, FilesPanel, GoBack, NextButton, NextTab, PreviousButton, PreviousTab, Resume, StepInto, StepOut,
    StepOver,
};
use crate::panel::LEAST_TEXT_HEIGHT;
use crate::staging::Difference;
use crate::test_signs::test_signs;
use crate::theme::{TabInFront, theme};
use crate::title_bar::resize_edges;
use crate::workspace::Workspace;
use gpui::{
    App, ClickEvent, Context, Entity, EntityId, FocusHandle, Focusable, FontWeight, KeyContext, ModifiersChangedEvent,
    Pixels, Render, Role, ScrollEvent, Stateful, Window, deferred, div, prelude::*, px, rgb,
};
use protocol::Step;
use std::mem;

/// Everything that decides which tabs can be seen, as long as the user does not scroll them.
#[derive(Default, PartialEq)]
pub(crate) struct TabsInView {
    /// The tab in front.
    front: usize,
    /// The tab that Enter would close, because the sign for that has the keyboard.
    closing: Option<usize>,
    window_width: Pixels,
    /// It takes room from the tabs.
    panel_width: Option<Pixels>,
    /// Its title may be bold, and the room between the tabs differs.
    shape: TabInFront,
    /// The title and the mark of each tab.
    labels: Vec<(String, &'static str)>,
}

/// Switching between tabs.
impl Workspace {
    /// Shows a tab, and gives it the keyboard.
    pub(crate) fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor() {
            editor.update(cx, |editor, cx| editor.let_go(cx)); // Or it would go on scrolling out of sight.
        }
        if let Some(difference) = self.difference_in_front() {
            difference.view.update(cx, |view, _| view.end_drag()); // The same, and no button is heard there.
        }
        self.active = index;
        self.focus_document(window, cx);
        self.tabs_scroll.scroll_to_item(index);
        self.git_changed(cx);
        self.look_at_compared(cx);
        cx.notify();
    }

    /// Gives the keyboard to the document in front. If there is none, the panel beside it gets it, or else the window itself.
    /// A question keeps it as long as it is open, and so does the box for a new project.
    pub(crate) fn focus_document(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_prompt() {
            let focus = match self.editor() {
                _ if let Some(field) = self.new_project.as_ref().and_then(|new| new.fields().next()) => {
                    field.read(cx).focus.clone()
                }
                Some(editor) => editor.focus_handle(cx),
                None if let Some(difference) = self.difference_in_front() => difference.view.focus_handle(cx),
                None if let Some(field) = self.home_field(cx) => field,
                None if self.tree.is_shown => self.tree.focus.clone(),
                None if self.changes.is_shown => self.changes.focus.clone(),
                None if self.history.is_shown => self.history.focus.clone(),
                None => self.focus.clone(),
            };
            window.focus(&focus, cx);
        }
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        let after = self.active + 1;
        self.activate(if after < self.tab_count() { after } else { 0 }, window, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.active.checked_sub(1).unwrap_or(self.tab_count().saturating_sub(1));
        self.activate(before, window, cx);
    }

    pub(crate) fn tab_count(&self) -> usize {
        self.editors.len() + usize::from(self.difference.is_some())
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.close_old_picker(window, cx);
        let keyboard = self.keyboard(window, cx);
        self.close_old_popup(window, cx);
        self.forget_unwanted_questions(window, cx);
        self.tree.input.take_if(|input| keyboard.as_ref() != Some(&input.field.read(cx).focus));
        self.follow_keyboard_in_project(window, cx);
        self.note_front(cx);
        self.follow_front(window, cx);
        self.follow_indentation(cx);
        self.note_environment(cx);
        self.keep_searching(window, cx);
        self.keep_history_fresh(cx);
        let drawn = self.drawn_printout();
        self.printouts().into_iter().filter(|one| Some(*one) != drawn).for_each(|one| end_selecting(one, cx));
        let has_content = self.editor().is_some() || self.difference_in_front().is_some();
        let theme = theme(cx);
        let mut context = KeyContext::default();
        self.note_terminal_focus(window);
        let are_terminals_seen = self.are_terminals_seen(window, cx);
        if !are_terminals_seen {
            self.terminals.drag = None;
        }
        context.add(match self.new_project {
            Some(_) => keys::NEW_PROJECT,
            None if keyboard.as_ref() == Some(&self.terminals.focus) && self.terminals.would_take_keys() => {
                keys::TERMINAL
            }
            None => keys::WORKSPACE,
        });
        if self.looks_paused() && self.new_project.is_none() {
            context.add(keys::PAUSED);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.panel))
            .text_color(rgb(theme.text))
            .font(window_font(cx))
            .text_size(px(13.0))
            .key_context(context)
            // For Alt codes, see `keys.rs`. GPUI calls this first listener even if the key was stopped for shortcuts.
            .capture_key_down(cx.listener(|workspace, _, _, cx| {
                if workspace.tree.menu.take().is_some() {
                    cx.notify();
                }
                cx.propagate();
            }))
            .on_modifiers_changed(keys::end_alt_code)
            .on_modifiers_changed(cx.listener(|workspace, event: &ModifiersChangedEvent, _, _| {
                if event.modifiers.modified() {
                    workspace.presses = workspace.presses.saturating_add(1);
                }
            }))
            .capture_any_mouse_down(cx.listener(|workspace, _, _, cx| {
                workspace.presses = 0;
                workspace.user_acted(cx);
            }))
            .on_scroll(cx.listener(|workspace, event: &ScrollEvent, _, cx| {
                workspace.scrolled(cx);
                if workspace.is_home() {
                    workspace.user_acted(cx); // Whoever looks through the list does not wait for the last folder.
                }
                // One that still turns by itself is not used.
                if event.modifiers.modified() {
                    workspace.presses = 0;
                }
            }))
            .on_action(cx.listener(Self::save_active))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(|workspace, _: &keys::CopyPath, window, cx| workspace.copy_path(false, window, cx)))
            .on_action(
                cx.listener(|workspace, _: &keys::CopyRelativePath, window, cx| workspace.copy_path(true, window, cx)),
            )
            .on_action(cx.listener(Self::close_active))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(Self::files_panel))
            .on_action(cx.listener(Self::changes_panel))
            .on_action(cx.listener(Self::history_panel))
            .on_action(cx.listener(Self::problems_panel))
            .on_action(cx.listener(Self::terminal_panel))
            .on_action(cx.listener(Self::new_terminal))
            .on_action(cx.listener(Self::write_message))
            .on_action(cx.listener(Self::next_problem))
            .on_action(cx.listener(Self::previous_problem))
            .on_action(cx.listener(Self::show_problem))
            .on_action(cx.listener(Self::show_fixes))
            .on_action(cx.listener(Self::show_documentation))
            .capture_action(cx.listener(|workspace, _: &keys::Copy, _, cx| workspace.copy_documentation(cx)))
            .capture_action(
                cx.listener(|workspace, _: &keys::CopyDocumentation, _, cx| workspace.copy_documentation(cx)),
            )
            .capture_action(cx.listener(Self::cancel_slow_questions))
            .on_mouse_move(cx.listener(Self::mouse_moved))
            .on_action(cx.listener(Self::complete))
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::compare_with_commit))
            .on_action(cx.listener(Self::show_uses))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::all_commands))
            .on_action(|_: &keys::Hide, _, cx| cx.hide())
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::go_to_file))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(Self::shift_twice))
            .on_action(cx.listener(Self::choose_tools))
            .on_action(cx.listener(Self::choose_branch))
            .on_action(cx.listener(Self::pull))
            .on_action(cx.listener(Self::push))
            .on_action(cx.listener(Self::recent_folders))
            .on_action(cx.listener(Self::forget_folder))
            .on_action(cx.listener(Self::start_rename))
            .on_action(cx.listener(Self::reformat))
            .on_action(cx.listener(Self::find_text))
            .on_action(cx.listener(Self::replace_text))
            .on_action(cx.listener(Self::next_match))
            .on_action(cx.listener(Self::previous_match))
            .on_action(cx.listener(Self::search_in_files))
            .on_action(cx.listener(Self::search_panel))
            .on_action(cx.listener(|workspace, _: &keys::NextFound, window, cx| workspace.step_found(true, window, cx)))
            .on_action(
                cx.listener(|workspace, _: &keys::PreviousFound, window, cx| workspace.step_found(false, window, cx)),
            )
            .on_action(cx.listener(Self::close_find_from_text))
            .on_action(cx.listener(Self::start_debugging))
            .on_action(cx.listener(Self::run_program))
            .on_action(cx.listener(Self::stop_debugging))
            .on_action(cx.listener(Self::run_all_tests))
            .on_action(cx.listener(Self::run_test))
            .on_action(cx.listener(Self::debug_test))
            .on_action(cx.listener(Self::debug_panel))
            .on_action(cx.listener(Self::test_panel))
            .on_action(cx.listener(|workspace, _: &Resume, _, cx| workspace.step(Step::Continue, cx)))
            .on_action(cx.listener(|workspace, _: &StepOver, _, cx| workspace.step(Step::Over, cx)))
            .on_action(cx.listener(|workspace, _: &StepInto, _, cx| workspace.step(Step::Into, cx)))
            .on_action(cx.listener(|workspace, _: &StepOut, _, cx| workspace.step(Step::Out, cx)))
            .on_action(|_: &NextButton, window, cx| window.focus_next(cx))
            .on_action(|_: &PreviousButton, window, cx| window.focus_prev(cx))
            // Otherwise a click beside the document would take the keyboard away from it.
            .when(!has_content && self.panel_width(window).is_none() && self.home_field(cx).is_none(), |window| {
                window.track_focus(&self.focus)
            })
            .when(self.aside.is_focused(window), |window| window.track_focus(&self.aside))
            .children(self.render_title_bar(window, cx))
            .when(self.store.is_some(), |window| window.child(self.render_bar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_h(self.least_home(window))
                    .flex()
                    .when(self.store.is_some(), |row| row.child(self.render_stripe(window, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .overflow_hidden() // In a very low window, what does not fit must not cover the status bar.
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .children(self.render_panel(window, cx))
                                    .child(self.render_documents(window, cx)),
                            )
                            .children(
                                self.output
                                    .as_ref()
                                    .filter(|_| !are_terminals_seen)
                                    .map(|output| self.render_output(output, window, cx)),
                            )
                            .when(are_terminals_seen, |column| column.child(self.render_terminals(window, cx)))
                            .when(self.problems.is_shown && self.output.is_none(), |column| {
                                column.child(self.render_problems(window, cx))
                            })
                            .when(self.search_panel.is_shown && self.output.is_none(), |column| {
                                column.child(self.render_search_panel(window, cx))
                            })
                            .when(self.debug_panel.is_shown && self.output.is_none(), |column| {
                                column.child(self.render_debug_panel(window, cx))
                            })
                            .when(self.test_panel.is_shown && self.output.is_none(), |column| {
                                column.child(self.render_test_panel(window, cx))
                            }),
                    ),
            )
            .child(self.render_notices(window, cx))
            .child(self.render_status(cx))
            .children(self.picking.as_ref().map(|open| deferred(open.view.clone()).with_priority(2))) // Above the small window.
            .children(self.file_menu(cx))
            .children(self.render_new_project(window, cx))
            .children(resize_edges(window))
    }
}

impl Workspace {
    /// Brings the tab in front into view, or the one that Enter would close, whenever any of this has changed.
    fn keep_tab_in_view(&mut self, window: &Window, cx: &App) {
        let labels = self.editors.iter().map(|editor| (self.title(editor, cx), mark(&editor.read(cx).document)));
        let labels = labels.chain(self.difference.iter().map(|difference| (difference.title(), "")));
        let now = TabsInView {
            front: self.active,
            closing: (0..self.tab_count()).position(|index| self.tab(index, cx).1.is_focused(window)),
            window_width: window.viewport_size().width,
            panel_width: self.panel_width(window),
            shape: theme(cx).tab_in_front,
            labels: labels.collect(),
        };
        let mut before = mem::replace(&mut self.tabs_in_view, now);
        let now = &self.tabs_in_view;
        // A tab at the end hides none of the others. If the row moved, a click could hit another tab than the one that was there.
        // The title of another tab can get longer with it, to tell two files of the same name apart.
        if now.labels.len() > before.labels.len() {
            before.labels.clone_from(&now.labels);
        }
        if before != *now {
            self.tabs_scroll.scroll_to_item(now.closing.unwrap_or(now.front));
        }
    }

    fn render_documents(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_tab_in_view(window, cx);
        let theme = theme(cx);
        let column = div().flex_1().min_w_0().h_full().flex().flex_col().bg(rgb(theme.background));
        let editor = self.editor().cloned();
        let difference = self.difference_in_front().map(|difference| difference.view.clone());
        if editor.is_some() || difference.is_some() {
            let tabs: Vec<_> = (0..self.tab_count()).map(|index| self.render_tab(index, cx)).collect();
            let row = div().id("tabs").role(Role::TabList).flex_1().min_w_0().h_full().flex();
            let bar = div().h(px(36.0)).flex_none().flex().items_center();
            let (bar, row) = match theme.tab_in_front {
                TabInFront::Rounded => (bar.px(px(6.0)), row.items_center().gap_1()),
                TabInFront::Underlined => (bar.border_b_1().border_color(rgb(theme.border)), row.items_center()),
                TabInFront::Joined => (bar.bg(rgb(theme.panel)), row.items_end()),
            };
            let bar = bar.child(row.overflow_x_scroll().track_scroll(&self.tabs_scroll).children(tabs));
            let bar = bar.when(!self.way_back.is_empty(), |bar| {
                let sign = icon(BACK, px(16.0), theme.faint_text);
                let back = sign_button("back", "Go back", Some(&GoBack), sign, false, cx).size(px(26.0)).rounded_md();
                bar.child(back.on_click(cx.listener(|workspace, _, window, cx| workspace.go_back(&GoBack, window, cx))))
            });
            let place = div().flex_1().min_h(LEAST_TEXT_HEIGHT);
            let content = match editor {
                Some(editor) => {
                    let signs = test_signs(editor.clone(), cx);
                    self.with_popup(place.pt(px(6.0)).child(editor).child(signs), cx).into_any_element()
                }
                None => place.children(difference).into_any_element(),
            };
            return column.child(bar).children(self.render_find(false, window, cx)).child(content);
        }
        if self.is_home() {
            return column.relative().child(self.render_home(cx));
        }
        let hint = match (&self.place.looking_for, self.tree.is_shown) {
            (Some(folder), _) => format!("Opening {folder}…"),
            (None, true) => "Choose a file on the left.".into(),
            (None, false) => format!("Press {} to see the files.", keys::shortcut(&FilesPanel, cx)),
        };
        let hint = div().debug_selector(|| format!("hint:{hint}")).text_color(rgb(theme.faint_text)).child(hint);
        column.items_center().justify_center().child(hint)
    }

    fn render_tab(&self, index: usize, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let theme = theme(cx);
        let (id, close_focus) = self.tab(index, cx);
        let (title, mark) = &self.tabs_in_view.labels[index];
        let is_active = index == self.active;
        let close = sign_button("close", "Close", Some(&CloseTab), "×", false, cx)
            .track_focus(&close_focus)
            .debug_selector(|| format!("close:{title}"))
            .px_1()
            .rounded_sm()
            .text_color(rgb(theme.faint_text))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                cx.stop_propagation(); // Or the click would show the tab first.
                workspace.close_tab_with(id, window, cx);
            }));
        let shape = div().id(("tab", id));
        let shape = match theme.tab_in_front {
            TabInFront::Joined => shape.h(px(31.0)).rounded_t_lg(),
            _ => shape.h(px(26.0)).rounded_md(),
        };
        let shape = match theme.tab_in_front {
            TabInFront::Underlined if is_active => {
                // A border would push the title up.
                let line = div().absolute().bottom_0().left_0().w_full().h(px(1.0)).bg(rgb(theme.text));
                shape.font_weight(FontWeight::SEMIBOLD).child(line)
            }
            TabInFront::Joined if is_active => shape.bg(rgb(theme.background)),
            _ => choosable(shape, is_active, cx),
        };
        shape
            .debug_selector(|| format!("tab:{title}"))
            .role(Role::Tab)
            .aria_label(format!("{title} {mark}"))
            .aria_selected(is_active)
            .flex()
            .flex_none()
            .max_w_full()
            .items_center()
            .gap_2()
            .pl(px(12.0))
            .pr(px(4.0))
            .cursor_pointer()
            .text_color(rgb(if is_active { theme.text } else { theme.faint_text }))
            .child(
                div()
                    .debug_selector(|| format!("{}:{title}", if is_active { "front" } else { "behind" }))
                    .max_w(px(240.0))
                    .truncate()
                    .child(with_keycaps(title.clone())),
            )
            .when(!mark.is_empty(), |tab| {
                let part = div().debug_selector(|| format!("{mark}:{title}")).child(*mark);
                tab.child(match *mark {
                    UNSAVED => part.flex_none().text_size(px(8.0)),
                    // A line at the bottom of the window says the same. So these words make room before the name does, except for
                    // their first letters.
                    _ => part.min_w(px(24.0)).truncate().flex_shrink(1000.0),
                })
            })
            .child(close)
            .on_click(cx.listener(move |workspace, _, window, cx| {
                if let Some(index) = (0..workspace.tab_count()).find(|index| workspace.tab(*index, cx).0 == id) {
                    workspace.activate(index, window, cx);
                }
            }))
            .on_aux_click(cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    workspace.close_tab_with(id, window, cx);
                }
            }))
    }

    /// What names a tab, and what has the keyboard while Enter would close it. The view of differences comes after all documents.
    fn tab(&self, index: usize, cx: &App) -> (EntityId, FocusHandle) {
        let of_editor = |editor: &Entity<Editor>| (editor.entity_id(), editor.read(cx).close_focus.clone());
        let of_view =
            |difference: &Difference| (difference.view.entity_id(), difference.view.read(cx).close_focus.clone());
        let editor = self.editors.get(index).map(of_editor);
        editor.or_else(|| self.difference.as_ref().map(of_view)).expect("only tabs that are there are asked for")
    }

    fn close_tab_with(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        match self.find(id) {
            Some(editor) => self.close_tab(&editor, window, cx),
            None => self.close_difference(window, cx),
        }
    }

    /// The file's name, with its folders if another tab has the same name.
    fn title(&self, editor: &Entity<Editor>, cx: &App) -> String {
        let path = editor.read(cx).document.path();
        let name = name_of(path);
        let same_name = |other: &&Entity<Editor>| name_of(other.read(cx).document.path()) == name;
        match path {
            Some(path) if self.editors.iter().filter(same_name).count() > 1 => self.path_inside(path),
            _ => name.into(),
        }
    }
}

const UNSAVED: &str = "●";

/// What a tab says about its document besides the name.
fn mark(document: &Document) -> &'static str {
    match document.conflict() {
        Some(Conflict::Changed(_)) if document.is_new => "name taken",
        Some(Conflict::Changed(_)) => "changed on disk",
        Some(Conflict::Unreadable(_)) => "not on disk",
        None if document.is_unsaved() => UNSAVED,
        None => "",
    }
}
