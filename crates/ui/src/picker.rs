//! A box at the top of the window: a field, and below it a list to choose from.
//!
//! It knows nothing about what it lists. Whoever opens it hears what the user does as a [`Picked`], and gives it the lines to show.

use crate::button::{floating, line_id};
use crate::document::Document;
use crate::editor::{Edited, Editor};
use crate::keys::{self, LeavePanel, OpenSelected, SelectAbove, SelectBelow};
use crate::popup::{MOST_ROWS, ROW, list_row};
use crate::theme::theme;
use crate::title_bar;
use gpui::{
    App, Context, Entity, EventEmitter, MouseButton, Render, Role, ScrollStrategy, UniformListScrollHandle, Window,
    div, prelude::*, px, rgb, uniform_list,
};
use std::ops::Range;
use text::{Edit, Group};

/// A line of the list: its name, and more about it.
#[derive(Clone, PartialEq)]
pub(crate) struct Row {
    pub label: String,
    pub detail: String,
}

/// What the user did in the box.
pub(crate) enum Picked {
    /// They changed the text of the field.
    Typed,
    /// They pressed Enter, or clicked a line, which is the chosen one now.
    Taken,
    Left,
}

pub(crate) struct Picker {
    name: &'static str,
    pub field: Entity<Editor>,
    /// Stands in the field while it is empty.
    hint: String,
    rows: Vec<Row>,
    chosen: usize,
    /// Why the list is as it is.
    news: Option<String>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<Picked> for Picker {}

impl Picker {
    /// `name` is for screen readers.
    pub fn new(name: &'static str, hint: String, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| Editor::new(Document::field(""), None, cx));
        cx.subscribe(&field, |_, field, _: &Edited, cx| field_changed(&field, cx)).detach();
        Self { name, field, hint, rows: Vec::new(), chosen: 0, news: None, scroll: UniformListScrollHandle::new() }
    }

    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).document.text()
    }

    /// Which line is chosen, unless there is none.
    pub fn chosen(&self) -> Option<usize> {
        (self.chosen < self.rows.len()).then_some(self.chosen)
    }

    /// Shows other lines. The chosen one stays chosen if `keeps_choice` is set and it is still there. Otherwise it is the first.
    pub fn show(&mut self, rows: Vec<Row>, news: Option<String>, keeps_choice: bool, cx: &mut Context<Self>) {
        let old = self.rows.get(self.chosen).filter(|_| keeps_choice);
        let chosen = old.and_then(|old| rows.iter().position(|row| row == old));
        (self.rows, self.news) = (rows, news);
        self.choose(chosen.unwrap_or(0), cx);
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        self.chosen = index.min(self.rows.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.chosen, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let drawn = self.rows[index].clone();
        let id = line_id(index, format_args!("{}/{}", drawn.detail, drawn.label));
        list_row(id, &drawn.label, &drawn.detail, index == self.chosen, cx).on_click(cx.listener(
            move |picker, _, _, cx| {
                // Another list can have come since the last drawing.
                if picker.rows.get(index) == Some(&drawn) {
                    picker.chosen = index;
                    cx.emit(Picked::Taken);
                }
            },
        ))
    }
}

fn field_changed(field: &Entity<Editor>, cx: &mut Context<Picker>) {
    let text = field.read(cx).document.text();
    if !text.contains(['\n', '\r']) {
        return cx.emit(Picked::Typed);
    }
    // A copied text can have a line ending behind it, but the field shows a single line. This edit comes here again.
    let insert = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let all = Edit { range: 0..text.len(), insert };
    field.update(cx, |field, cx| {
        let change = field.document.edit(|buffer| buffer.replace(vec![all], Group::Join).ok());
        field.changed(change.expect("the text gets no longer"), cx);
    });
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let faint = rgb(theme(cx).faint_text);
        let field = div().relative().h(px(22.0)).child(self.field.clone());
        let hint = div().absolute().top_0().left_1().text_color(faint).child(self.hint.clone());
        let is_empty = self.field.read(cx).document.len() == 0;
        let rows = cx.processor(|picker, range: Range<usize>, _, cx| {
            range.map(|index| picker.render_row(index, cx)).collect::<Vec<_>>()
        });
        let count = self.rows.len();
        let list = uniform_list("rows", count, rows).size_full().track_scroll(&self.scroll);
        let list = div().id("list").role(Role::ListBox).min_h_0().h(ROW * count.min(MOST_ROWS) as f32).child(list);
        let news = self.news.clone().map(|news| {
            div().debug_selector(|| format!("news:{news}")).flex_none().px_2().py_1().text_color(faint).child(news)
        });
        let above = title_bar::height(window) + px(8.0);
        let room = (window.viewport_size().height - above * 2.0).max(px(0.0));
        let frame = floating(cx)
            .id("picker")
            .role(Role::Dialog)
            .aria_label(self.name)
            .debug_selector(|| "picker".into())
            .occlude() // What is behind it gets no clicks.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()) // The keyboard stays in the field.
            .key_context(keys::PICKER)
            .on_action(cx.listener(|picker, _: &SelectAbove, _, cx| picker.choose(picker.chosen.saturating_sub(1), cx)))
            .on_action(cx.listener(|picker, _: &SelectBelow, _, cx| picker.choose(picker.chosen + 1, cx)))
            .on_action(cx.listener(|_, _: &OpenSelected, _, cx| cx.emit(Picked::Taken)))
            .on_action(cx.listener(|_, _: &LeavePanel, _, cx| cx.emit(Picked::Left)))
            .w(px(560.0))
            .max_w_full()
            .max_h(room)
            .flex()
            .flex_col()
            .gap_1()
            .shadow_md()
            .child(field.flex_none().when(is_empty, |field| field.child(hint)))
            .when(count > 0, |frame| frame.child(list))
            .children(news);
        div().absolute().top(above).left_0().w_full().flex().justify_center().child(frame)
    }
}
