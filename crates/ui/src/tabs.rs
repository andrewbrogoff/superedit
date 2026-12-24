//! The tabs above the document, and how the parts of the window are put together.

use crate::document::{Conflict, name_of};
use crate::editor::Editor;
use crate::keys::{self, NextButton, NextTab, PreviousButton, PreviousTab, SwitchFocus};
use crate::notice::button;
use crate::theme;
use crate::title_bar::resize_edges;
use crate::workspace::Workspace;
use gpui::{App, ClickEvent, Context, Entity, Focusable, Render, Role, Stateful, Window, div, prelude::*, px, rgb};
use std::path::Path;

/// Switching between tabs.
impl Workspace {
    /// Shows a tab. If there are none, the keyboard goes to the tree.
    pub(crate) fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor() {
            editor.update(cx, |editor, _| editor.drag = None); // Or it would go on scrolling out of sight.
        }
        self.active = index;
        self.focus_document(window, cx);
        self.tabs_scroll.scroll_to_item(index);
        cx.notify();
    }

    /// Gives the keyboard to the document in front, or to the tree if there is none. A question keeps it as long as it is open.
    pub(crate) fn focus_document(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_prompt() {
            let focus = self.editor().map_or(self.tree.focus.clone(), |editor| editor.focus_handle(cx));
            window.focus(&focus, cx);
        }
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        let after = self.active + 1;
        self.activate(if after < self.editors.len() { after } else { 0 }, window, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.active.checked_sub(1).unwrap_or(self.editors.len().saturating_sub(1));
        self.activate(before, window, cx);
    }

    /// Moves the keyboard from the document to the tree, or back.
    fn switch_focus(&mut self, _: &SwitchFocus, window: &mut Window, cx: &mut Context<Self>) {
        match self.editor() {
            Some(editor) if !editor.focus_handle(cx).is_focused(window) => {
                let focus = editor.focus_handle(cx);
                window.focus(&focus, cx);
            }
            _ => window.focus(&self.tree.focus, cx),
        }
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_open = self.store.is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::PANEL))
            .text_color(rgb(theme::TEXT))
            .text_size(px(13.0))
            .key_context(keys::WORKSPACE)
            .on_action(cx.listener(Self::save_active))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::close_active))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(Self::switch_focus))
            .on_action(|_: &NextButton, window, cx| window.focus_next(cx))
            .on_action(|_: &PreviousButton, window, cx| window.focus_prev(cx))
            // There is no tree yet that could have the keyboard.
            .when(!is_open, |window| window.track_focus(&self.tree.focus))
            .children(self.render_title_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(is_open, |row| row.child(self.render_tree(cx)))
                    .child(self.render_documents(is_open, cx)),
            )
            .child(self.render_notices(cx))
            .children(resize_edges(window))
    }
}

impl Workspace {
    fn render_documents(&self, is_open: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let column = div().flex_1().min_w_0().h_full().flex().flex_col().bg(rgb(theme::BACKGROUND));
        if let Some(editor) = self.editor() {
            let tabs = self.editors.iter().enumerate();
            let tabs: Vec<_> = tabs.map(|(index, editor)| self.render_tab(index, editor, cx)).collect();
            let bar = div().id("tabs").role(Role::TabList).flex().flex_none().overflow_x_scroll();
            let bar = bar.track_scroll(&self.tabs_scroll).bg(rgb(theme::PANEL)).children(tabs);
            return column.child(bar).child(div().flex_1().min_h_0().child(editor.clone()));
        }
        let hint = if is_open { "Choose a file on the left." } else { "Open a folder to see its files." };
        let open = button("Open folder").on_click(cx.listener(|workspace, _, window, cx| {
            workspace.choose_folder(window, cx);
        }));
        let hint = div().text_color(rgb(theme::FAINT_TEXT)).child(hint);
        column.items_center().justify_center().gap_3().child(hint).when(!is_open, |column| column.child(open))
    }

    fn render_tab(&self, index: usize, editor: &Entity<Editor>, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let title = self.title(editor, cx);
        let document = &editor.read(cx).document;
        let mark = match document.conflict() {
            Some(Conflict::Changed(_)) if document.is_new => "name taken",
            Some(Conflict::Changed(_)) => "changed on disk",
            Some(Conflict::Unreadable(_)) => "not on disk",
            None if document.is_unsaved() => "●",
            None => "",
        };
        let is_active = index == self.active;
        let (tab, closing) = (editor.clone(), editor.clone());
        let close = div()
            .id("close")
            .debug_selector(|| format!("close:{title}"))
            .role(Role::Button)
            .aria_label("Close")
            .px_1()
            .rounded_sm()
            .text_color(rgb(theme::FAINT_TEXT))
            .hover(|close| close.bg(rgb(theme::BUTTON)))
            .child("×")
            .on_click(cx.listener(move |workspace, _, window, cx| {
                cx.stop_propagation(); // Or the click would show the tab first.
                workspace.close_tab(&closing, window, cx);
            }));
        div()
            .id(("tab", editor.entity_id()))
            .debug_selector(|| format!("tab:{title}"))
            .role(Role::Tab)
            .aria_label(format!("{title} {mark}"))
            .aria_selected(is_active)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(32.0))
            .px_3()
            .border_r_1()
            .border_color(rgb(theme::BORDER))
            .cursor_pointer()
            .text_color(rgb(if is_active { theme::TEXT } else { theme::FAINT_TEXT }))
            .when(is_active, |tab| tab.bg(rgb(theme::BACKGROUND)))
            .child(
                div()
                    .debug_selector(|| format!("{}:{title}", if is_active { "front" } else { "behind" }))
                    .child(title.clone()),
            )
            .when(!mark.is_empty(), |tab| tab.child(div().debug_selector(|| format!("{mark}:{title}")).child(mark)))
            .child(close)
            .on_click(cx.listener(move |workspace, _, window, cx| {
                if let Some(index) = workspace.editors.iter().position(|editor| *editor == tab) {
                    workspace.activate(index, window, cx);
                }
            }))
            .on_aux_click(cx.listener({
                let editor = editor.clone();
                move |workspace, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        workspace.close_tab(&editor, window, cx);
                    }
                }
            }))
    }

    /// The file's name, with its folders if another tab has the same name.
    fn title(&self, editor: &Entity<Editor>, cx: &App) -> String {
        let path = editor.read(cx).document.path();
        let name = name_of(path);
        let same_name = |other: &&Entity<Editor>| name_of(other.read(cx).document.path()) == name;
        match path {
            Some(path) if self.editors.iter().filter(same_name).count() > 1 => {
                Path::new(path).strip_prefix(&self.tree.root).map_or(path.into(), |inside| inside.display().to_string())
            }
            _ => name.into(),
        }
    }
}
