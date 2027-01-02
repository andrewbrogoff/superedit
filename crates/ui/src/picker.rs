//! A box at the top of the window: a field, and below it a list to choose from.
//!
//! It knows nothing about what it lists. Whoever opens it hears what the user does as a [`Picked`], and gives it the lines to show.

use crate::button::{floating, line_id};
use crate::editor::{Edited, Editor};
use crate::keys::{self, LeavePanel, OpenAside, OpenSelected, SelectAbove, SelectBelow};
use crate::popup::{MOST_ROWS, ROW, list_row};
use crate::theme::theme;
use crate::title_bar;
use gpui::{
    App, Bounds, ClickEvent, Context, Entity, EventEmitter, MouseButton, Pixels, Render, Role, ScrollStrategy,
    UniformListScrollHandle, Window, canvas, div, prelude::*, px, rgb, uniform_list,
};
use std::ops::Range;
use text::{Edit, Group};

/// A line of the list: its name, and more about it.
#[derive(Clone, Default)]
pub(crate) struct Row {
    /// What the line stands for. The chosen line stays chosen while a new list has one for the same, whatever else is new about it.
    pub key: String,
    pub label: String,
    pub detail: String,
    /// Stands below the list while the line is chosen, where it has room for more than one line.
    pub about: String,
    /// For a line that cannot be taken.
    pub is_faint: bool,
    /// For a path in `detail`: if there is too little room, its start is cut and not its end.
    pub end_counts: bool,
}

/// What the user did in the box.
pub(crate) enum Picked {
    /// They changed the text of the field.
    Typed,
    /// They pressed Enter, or clicked a line, which is the chosen one now.
    Taken,
    /// The same with Shift. Only the list of folders makes a difference there.
    Aside,
    Left,
}

/// What the next list does to the choice.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    /// The chosen line stays chosen. If it is gone, no line is, because nobody has asked for another one.
    Keeps,
    /// The text has changed, so the first line is chosen, whichever that is once the list has everything.
    Begins,
    /// The same, and the user has pressed Enter already.
    Takes,
}

pub(crate) struct Picker {
    name: &'static str,
    /// Whether it is above the rest of the window, and not a part of it.
    floats: bool,
    pub field: Entity<Editor>,
    /// Stands in the field while it is empty.
    hint: String,
    rows: Vec<Row>,
    chosen: Option<usize>,
    next: Next,
    /// Why the list is as it is.
    news: Option<String>,
    scroll: UniformListScrollHandle,
}

/// In a lower window, Home has no room for more about the chosen line. It would take that of the lines.
pub(crate) const LOW: Pixels = px(400.0);

const LINE_ENDINGS: [char; 2] = ['\n', '\r'];

impl EventEmitter<Picked> for Picker {}

impl Picker {
    /// `name` is for screen readers.
    pub fn new(name: &'static str, hint: String, floats: bool, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = Editor::field(name, "", cx);
            field.focus = field.focus.tab_stop(!floats);
            field
        });
        cx.subscribe(&field, |picker, _, _: &Edited, cx| picker.field_changed(cx)).detach();
        let scroll = UniformListScrollHandle::new();
        Self { name, floats, field, hint, rows: Vec::new(), chosen: None, next: Next::Begins, news: None, scroll }
    }

    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).document.text()
    }

    /// Puts a text into the field, and the caret behind it. It must be a single line.
    pub fn fill(&mut self, text: String, cx: &mut Context<Self>) {
        let all = Edit { range: 0..self.field.read(cx).document.len(), insert: text };
        self.field.update(cx, |field, cx| {
            let change = field.document.edit(|buffer| buffer.replace(vec![all], Group::Join).ok());
            field.changed(change.expect("a name is not too large"), cx);
        });
    }

    /// Which line the user takes. If that is not known before the next list, and `one_comes` is set, they take the first line of that one.
    /// A line that they have chosen is taken at once, also if they typed on before that and it does not fit any more: it is what they see.
    pub fn take(&mut self, one_comes: bool) -> Option<usize> {
        let is_known = self.next == Next::Keeps && !self.rows.is_empty();
        self.next = if one_comes && !is_known { Next::Takes } else { Next::Keeps };
        self.chosen.filter(|_| self.next == Next::Keeps)
    }

    /// Shows other lines, and returns whether the user has pressed Enter before they were there. `more_come` says that the best line can
    /// still be missing.
    pub fn show(&mut self, rows: Vec<Row>, news: Option<String>, more_come: bool, cx: &mut Context<Self>) -> bool {
        let chosen = if self.next == Next::Keeps && !self.rows.is_empty() {
            self.chosen.and_then(|old| rows.iter().position(|row| row.key == self.rows[old].key))
        } else {
            (!rows.is_empty()).then_some(0)
        };
        (self.rows, self.news) = (rows, news);
        self.choose(chosen, cx);
        let takes = self.next == Next::Takes;
        if !takes && !more_come {
            self.next = Next::Keeps;
        }
        takes
    }

    /// Chooses the line at this place, or the last one. The list has just lost the line that was there.
    pub fn choose_near(&mut self, index: usize, cx: &mut Context<Self>) {
        self.choose(self.rows.len().checked_sub(1).map(|last| index.min(last)), cx);
    }

    /// The user goes to another line.
    fn go(&mut self, to: impl FnOnce(usize) -> usize, cx: &mut Context<Self>) {
        if let Some(last) = self.rows.len().checked_sub(1) {
            self.next = Next::Keeps;
            self.choose(Some(self.chosen.map_or(0, to).min(last)), cx);
        }
    }

    fn choose(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.chosen = index;
        if let Some(index) = index {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn field_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        if !text.contains(LINE_ENDINGS) {
            self.next = Next::Begins;
            return cx.emit(Picked::Typed);
        }
        // A copied text can have a line ending behind it, but the field shows a single line. This edit comes here again.
        let insert = text.split(LINE_ENDINGS).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ");
        self.fill(insert, cx);
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let drawn = self.rows[index].clone();
        let id = line_id(index, format_args!("{}/{}", drawn.detail, drawn.label));
        let row = list_row(id, &drawn.label, &drawn.detail, drawn.end_counts, self.chosen == Some(index), cx);
        let row = row.when(drawn.is_faint, |row| row.aria_description(drawn.about.clone()));
        row.when(drawn.is_faint, |row| row.text_color(rgb(theme(cx).faint_text))).on_click(cx.listener(
            move |picker, click: &ClickEvent, _, cx| {
                // Another list can have come since the last drawing.
                if picker.rows.get(index).is_some_and(|row| row.key == drawn.key) {
                    picker.next = Next::Keeps;
                    picker.choose(Some(index), cx);
                    cx.emit(if click.modifiers().shift { Picked::Aside } else { Picked::Taken });
                }
            },
        ))
    }

    /// Keeps the chosen line in sight when the list gets lower. This must be a child before the list, so that it is laid out first.
    fn follow_height(&self) -> impl IntoElement + use<> {
        let (scroll, chosen) = (self.scroll.clone(), self.chosen);
        let follow = move |bounds: Bounds<Pixels>, _: &mut Window, _: &mut App| {
            let before = scroll.0.borrow().last_item_size.map(|size| size.item.height);
            if let Some(chosen) = chosen.filter(|_| before.is_some_and(|before| before != bounds.size.height)) {
                scroll.scroll_to_item(chosen, ScrollStrategy::Nearest);
            }
        };
        canvas(follow, |_, _, _, _| {}).absolute().size_full()
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let faint = rgb(theme(cx).faint_text);
        let field = div().relative().h(px(22.0)).child(self.field.clone());
        let hint = div().debug_selector(|| format!("hint:{}", self.hint));
        let hint = hint.absolute().top_0().left_1().text_color(faint).child(self.hint.clone());
        let is_empty = self.field.read(cx).document.len() == 0;
        let rows = cx.processor(|picker, range: Range<usize>, _, cx| {
            range.map(|index| picker.render_row(index, cx)).collect::<Vec<_>>()
        });
        let count = self.rows.len();
        let list = uniform_list("rows", count, rows).size_full().track_scroll(&self.scroll);
        let most = if self.floats { count.min(MOST_ROWS) } else { count };
        let list = div()
            .id("list")
            .role(Role::ListBox)
            .min_h_0()
            .h(ROW * most as f32)
            .relative()
            .child(self.follow_height())
            .child(list);
        let has_room = self.floats || window.viewport_size().height >= LOW;
        let chosen = self.chosen.filter(|_| has_room);
        let about = || chosen.map(|chosen| self.rows[chosen].about.clone()).filter(|about| !about.is_empty());
        let above = title_bar::height(window) + px(8.0);
        let room = (window.viewport_size().height - above * 2.0).max(px(0.0));
        let most_said = if self.floats { room / 2.0 } else { px(100.0) }; // `least_home` counts on this.
        let news = self.news.clone().or_else(about).map(|news| {
            let line = div().id("news").role(Role::Status).aria_label(news.clone()).flex_none().px_2().py_1();
            let line = line.debug_selector(|| format!("news:{news}")).text_color(faint);
            line.max_h(most_said).overflow_hidden().child(news) // In a small window, a long one would leave no room for the list.
        });
        let frame = floating(cx)
            .id("picker")
            .role(if self.floats { Role::Dialog } else { Role::Group })
            .aria_label(self.name)
            .debug_selector(|| "picker".into())
            .when(self.floats, |frame| frame.occlude()) // What is behind it gets no clicks.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()) // The keyboard stays in the field.
            .key_context(keys::PICKER)
            .on_action(cx.listener(|picker, _: &SelectAbove, _, cx| picker.go(|chosen| chosen.saturating_sub(1), cx)))
            .on_action(cx.listener(|picker, _: &SelectBelow, _, cx| picker.go(|chosen| chosen + 1, cx)))
            .on_action(cx.listener(|_, _: &OpenSelected, _, cx| cx.emit(Picked::Taken)))
            .on_action(cx.listener(|_, _: &OpenAside, _, cx| cx.emit(Picked::Aside)))
            .on_action(cx.listener(|_, _: &LeavePanel, _, cx| cx.emit(Picked::Left)))
            .w(px(560.0))
            .max_w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(field.flex_none().when(is_empty, |field| field.child(hint)))
            .when(!self.rows.is_empty(), |frame| frame.child(list))
            .children(news);
        if !self.floats {
            return frame.min_h_0().into_any_element();
        }
        let frame = frame.max_h(room).shadow_md();
        div().absolute().top(above).left_0().w_full().flex().justify_center().child(frame).into_any_element()
    }
}
