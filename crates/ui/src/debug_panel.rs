//! The panel for debugging: buttons to go through the program step by step, the functions that it is in on the left, what their
//! variables hold beside them, and what the program prints on the right. A program without the debugger has only its output here.
//!
//! It shows a copy of what `paused` knows, because it must not change with each of the many answers after a step.

use crate::button::{button, choosable, floating, line_id, sign_button};
use crate::editor::Editor;
use crate::find::render_field;
use crate::font::{code_font, with_keycaps};
use crate::icon::{ARROW_DOWN, ARROW_RIGHT, Icon, RESUME, STEP_INTO, STEP_OUT, STEP_OVER, icon};
use crate::keys::{
    self, CloseFolder, Copy, DebugPanel as ShowPanel, HidePanel, LeavePanel, OpenFolder, OpenSelected, Resume,
    SelectAbove, SelectBelow, StepInto, StepOut, StepOver,
};
use crate::paused::Row;
use crate::printout::Printout;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    Action, App, ClipboardItem, Context, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight, Pixels, Render,
    Role, ScrollStrategy, Stateful, UniformListScrollHandle, Window, div, prelude::*, px, rgb, transparent_black,
    uniform_list,
};
use protocol::Step;
use std::ops::Range;

/// In a window this wide, there is room for the output beside everything else.
const WIDE: Pixels = px(900.0);
/// A line of the output, and the space above it.
const LEAST_OUTPUT: Pixels = px(26.0);

pub(crate) const LINE: Pixels = px(24.0);
const INDENT: f32 = 14.0;

/// A row shows this many characters of a value. If there are more than `SHORT`, the mouse shows the rest, up to `MOST_IN_HINT`.
const MOST_IN_ROW: usize = 300;
const SHORT: usize = 40;
const MOST_IN_HINT: usize = 20_000;

pub(crate) struct DebugPanel {
    pub is_shown: bool,
    /// Of the whole panel. It has the keyboard itself only while the lists are away.
    pub focus: FocusHandle,
    pub stack: List,
    pub variables: List,
    /// Which of the lists has had the keyboard last, or the field between them.
    last_used: FocusHandle,
    pub printout: Entity<Printout>,
    /// What a narrow window shows while the program is paused, because there is no room for everything.
    prefers_output: bool,
}

pub(crate) struct List {
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
}

impl List {
    pub fn new(cx: &App) -> Self {
        Self { focus: cx.focus_handle().tab_stop(true), scroll: UniformListScrollHandle::new() }
    }
}

impl DebugPanel {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let (stack, variables) = (List::new(cx), List::new(cx));
        Self {
            is_shown: false,
            focus: cx.focus_handle(),
            last_used: stack.focus.clone(),
            stack,
            variables,
            printout: cx.new(Printout::new),
            prefers_output: false,
        }
    }
}

/// Showing it, and going through it with the keyboard.
impl Workspace {
    /// Shows the panel and gives it the keyboard, or hides it if it has that already.
    pub(crate) fn debug_panel(&mut self, _: &ShowPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug_panel.is_shown && self.debug_panel.focus.contains_focused(window, cx) {
            self.hide_debug_panel(&HidePanel, window, cx);
        } else if self.store.is_some() {
            self.show_debug_panel(window, cx);
            let printout = self.debug_panel.printout.read(cx).editor.focus_handle(cx);
            let focus = if self.paused.shown.frames.is_empty() { &printout } else { &self.debug_panel.focus };
            self.focus_panel(focus, window, cx);
        }
    }

    /// The output that is on the screen, if there is one.
    pub(crate) fn drawn_printout(&self) -> Option<&Entity<Printout>> {
        if self.output.is_some() {
            return None;
        }
        let debugger = self.debug_panel.is_shown.then_some(&self.debug_panel.printout);
        debugger.or(self.test_panel.is_shown.then(|| self.test_panel.shown_printout()))
    }

    pub(crate) fn printouts(&self) -> [&Entity<Printout>; 3] {
        [&self.debug_panel.printout, &self.test_panel.output, &self.test_panel.message]
    }

    /// Where the output of what was started last goes to. A debugged test belongs to both panels.
    pub(crate) fn current_outputs(&self) -> impl Iterator<Item = &Entity<Printout>> {
        let of_tests = self.debugger.is_testing.then_some(&self.test_panel.output);
        of_tests.into_iter().chain(self.debugger.is_in_debug_panel().then_some(&self.debug_panel.printout))
    }

    pub(crate) fn show_debug_panel(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.clear_place_below(window, cx);
        self.debug_panel.is_shown = true;
        cx.notify();
    }

    fn hide_debug_panel(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_panel.is_shown = false;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn leave_debug_panel(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }

    /// The lists come and go with each stop, and in a narrow window the output does too. Whoever works in them must not lose the
    /// keyboard over that.
    fn keep_keyboard(&mut self, has_lists: bool, has_output: bool, window: &mut Window, cx: &mut Context<Self>) {
        let will_have_lists = self.debugger.is_active() && self.paused.shown.frames.is_empty();
        let DebugPanel { focus, stack, variables, last_used, printout, .. } = &mut self.debug_panel;
        let output = printout.read(cx).editor.focus_handle(cx);
        let field = self.expressions.field.focus_handle(cx);
        let used = [&stack.focus, &field, &variables.focus].into_iter().find(|focus| focus.is_focused(window));
        if let Some(used) = used {
            *last_used = used.clone();
        }
        let is_gone = used.is_some() && !has_lists || output.is_focused(window) && !has_output;
        if is_gone || focus.is_focused(window) {
            let next = match (has_lists, will_have_lists) {
                (true, _) => &*last_used,
                (false, true) => focus,
                (false, false) => &output,
            };
            window.focus(next, cx);
        }
    }

    fn choose_function(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_panel.stack.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        self.use_frame(index, window, cx);
    }

    fn function_above(&mut self, _: &SelectAbove, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_function(self.paused.shown.chosen_frame.saturating_sub(1), window, cx);
    }

    fn function_below(&mut self, _: &SelectBelow, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_function(self.paused.shown.chosen_frame + 1, window, cx);
    }

    fn open_function(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        self.open_paused_line(window, cx);
    }

    fn choose_variable(&mut self, index: usize, cx: &mut Context<Self>) {
        self.paused.choose_row(index);
        self.debug_panel.variables.scroll.scroll_to_item(self.paused.shown.chosen_row, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn chosen_variable(&self) -> Option<&Row> {
        self.paused.shown.rows.get(self.paused.shown.chosen_row)
    }

    fn variable_above(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_variable(self.paused.shown.chosen_row.saturating_sub(1), cx);
    }

    fn variable_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_variable(self.paused.shown.chosen_row + 1, cx);
    }

    fn turn_variable(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        self.turn_row(self.paused.shown.chosen_row, cx);
    }

    fn open_variable(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        match self.chosen_variable().and_then(|row| row.is_open) {
            Some(true) => self.variable_below(&SelectBelow, window, cx),
            Some(false) => self.turn_row(self.paused.shown.chosen_row, cx),
            None => {}
        }
    }

    /// Closes the variable, or goes to the one around it.
    fn close_variable(&mut self, _: &CloseFolder, _: &mut Window, cx: &mut Context<Self>) {
        let index = self.paused.shown.chosen_row;
        let Some(row) = self.chosen_variable() else { return };
        if row.is_open == Some(true) {
            return self.turn_row(index, cx);
        }
        let around = self.paused.shown.rows[..index].iter().rposition(|other| other.depth < row.depth);
        self.choose_variable(around.unwrap_or(index), cx);
    }

    fn copy_variable(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.chosen_variable() {
            crate::write_to_clipboard(cx, ClipboardItem::new_string(row.value.clone()));
        }
    }
}

/// Drawing it.
impl Workspace {
    pub(crate) fn render_debug_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_paused = !self.paused.shown.frames.is_empty();
        let is_wide = window.viewport_size().width >= WIDE;
        let has_lists = is_paused && (is_wide || !self.debug_panel.prefers_output);
        let has_output = is_wide || !has_lists;
        self.keep_keyboard(has_lists, has_output, window, cx);
        if !has_output {
            end_selecting(&self.debug_panel.printout, cx);
        }
        let border = rgb(theme(cx).border);
        let lists = div().flex_1().flex().when(has_lists, |lists| {
            let stack = div()
                .w(gpui::relative(if is_wide { 0.24 } else { 0.36 }))
                .min_w(px(140.0))
                .flex_none()
                .flex()
                .border_r_1();
            let stack = stack.border_color(border).child(self.render_stack(cx));
            lists.child(stack).child(self.render_looking(window, cx))
        });
        let (printout, is_searched) = self.render_printout(&self.debug_panel.printout, window, cx);
        let printout =
            if has_lists { printout.w(gpui::relative(0.36)).flex_none().border_l_1() } else { printout.flex_1() };
        let lists = lists.when(has_output, |lists| lists.child(printout.border_color(border)));
        let content = div().flex_1().flex().flex_col().child(render_notes(self.debug_notes(cx))).child(lists);
        let other = if has_lists { "Show output" } else { "Show variables" };
        let toggle = (is_paused && !is_wide).then(|| {
            button("output or variables", other, cx).on_click(cx.listener(|workspace, _, _, cx| {
                workspace.debug_panel.prefers_output ^= true;
                cx.notify();
            }))
        });
        let title = self.render_debug_title(cx).children(toggle);
        self.render_lower_panel(title, content, window, cx)
            .when(is_searched, |panel| panel.min_h_auto()) // The bar and a line of the output must fit in.
            .key_context(keys::DEBUG)
            .track_focus(&self.debug_panel.focus)
            .on_action(cx.listener(Self::hide_debug_panel))
            .on_action(cx.listener(Self::leave_debug_panel))
    }

    /// What a program has printed, below the bar that finds something in it. Returns whether that bar is there.
    pub(crate) fn render_printout(
        &self,
        printout: &Entity<Printout>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, bool) {
        let printed = div().flex_1().min_h(LEAST_OUTPUT).child(printout.clone());
        let bar = self.render_find(true, window, cx);
        let is_searched = bar.is_some();
        let printout = div().h_full().min_w_0().flex().flex_col().children(bar).child(printed);
        (printout.on_action(cx.listener(Self::leave_find)), is_searched)
    }

    fn render_debug_title(&self, cx: &mut Context<Self>) -> Div {
        let why = &self.paused.shown.why;
        let why = match why.is_empty() {
            true if !self.debugger.is_in_debug_panel() => String::new(), // Nobody knows any more what the last program did.
            true => self.debugger.doing(),
            false => why.clone(),
        };
        let why = div().debug_selector(|| format!("why:{why}")).min_w_0().truncate().child(why);
        // While tests run without the debugger, the output here is still that of the last program.
        let is_plain = self.debugger.is_plain && !self.debugger.uses_debugger();
        let name = if is_plain { "Run" } else { "Debug" };
        let title = div().debug_selector(|| format!("lower title:{name}")).child(name);
        let title = title.font_weight(FontWeight::SEMIBOLD);
        let steps = [
            self.step_button("resume", "Resume", &Resume, RESUME, Step::Continue, cx),
            self.step_button("over", "Step over", &StepOver, STEP_OVER, Step::Over, cx),
            self.step_button("into", "Step into", &StepInto, STEP_INTO, Step::Into, cx),
            self.step_button("out", "Step out", &StepOut, STEP_OUT, Step::Out, cx),
        ];
        let steps = (!is_plain).then_some(steps).into_iter().flatten();
        let buttons = div().flex_none().flex().children(steps).child(self.stop_button("stop in panel", cx));
        div().min_w_0().flex().items_center().gap_3().child(title).child(buttons).child(why)
    }

    fn step_button(
        &self,
        id: &'static str,
        name: &'static str,
        shortcut: &dyn Action,
        lines: Icon,
        step: Step,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sign = icon(lines, px(16.0), theme(cx).accent);
        sign_button(id, name, Some(shortcut), sign, false, cx)
            .size(px(24.0))
            .rounded_md()
            .when(!self.looks_paused(), |button| button.opacity(0.4))
            .on_click(cx.listener(move |workspace, _, _, cx| workspace.step(step, cx)))
    }

    /// What the user has to know about the stop.
    fn debug_notes(&self, cx: &App) -> Vec<String> {
        let mut notes = self.paused.shown.notes.clone();
        let is_other = |editor: &&Entity<Editor>| {
            let editor = editor.read(cx);
            editor.is_code() && editor.has_changed_since_start()
        };
        let changed = self.editors.iter().filter(is_other).filter_map(|editor| editor.read(cx).document.path());
        let changed: Vec<_> = changed.map(|path| self.path_inside(path)).collect();
        if !changed.is_empty() {
            notes.push(format!("Changed since the start, so lines may be wrong: {}", changed.join(", ")));
        }
        notes
    }

    fn render_stack(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let rows = cx.processor(|workspace, range: Range<usize>, window, cx| {
            range.filter_map(|index| workspace.render_function(index, window, cx)).collect()
        });
        self.render_list("stack", "Functions", &self.debug_panel.stack, self.paused.shown.frames.len(), rows)
            .role(Role::ListBox)
            .on_action(cx.listener(Self::function_above))
            .on_action(cx.listener(Self::function_below))
            .on_action(cx.listener(Self::open_function))
    }

    /// The field for an expression, and below it the answer and the variables.
    fn render_looking(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let (said, rows) = (&self.paused.said, &self.paused.shown.rows);
        let (text, colour) = match said {
            Some(Ok(news)) => ((*news).into(), theme.faint_text),
            Some(Err(reason)) => (reason.chars().take(MOST_IN_HINT).collect(), theme.error),
            None => (String::new(), theme.text),
        };
        // The answer is in the list, but a screen reader says only what has this role.
        let answer = rows.first().filter(|row| row.is_answer && said.is_none());
        let label = answer.map_or(text.clone(), |row| format!("{} = {}", row.name, row.short_value()));
        let news = div().id("expression news").debug_selector(|| format!("expression says:{text}"));
        let news = news.role(Role::Status).aria_label(label).flex_none().max_h(px(64.0)).overflow_y_scroll();
        let news = news.px_3().font(code_font()).text_size(px(12.0)).text_color(rgb(colour));
        let field = div()
            .key_context(keys::EXPRESSION)
            .on_action(cx.listener(Self::work_out))
            .on_action(cx.listener(Self::earlier_expression))
            .on_action(cx.listener(Self::later_expression))
            .flex_none()
            .flex()
            .px_2()
            .pb_1()
            .child(render_field(&self.expressions.field, window, cx).max_w_full());
        let variables = self.render_variables(cx).h_auto().min_h_0();
        let column = div().flex_1().min_w_0().h_full().flex().flex_col();
        column.child(field).child(news.when(!text.is_empty(), |news| news.pb_1().child(text))).child(variables)
    }

    fn render_variables(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let rows = cx.processor(|workspace, range: Range<usize>, window, cx| {
            range.filter_map(|index| workspace.render_variable(index, window, cx)).collect()
        });
        self.render_list("variables", "Variables", &self.debug_panel.variables, self.paused.shown.rows.len(), rows)
            .role(Role::Tree)
            .on_action(cx.listener(Self::variable_above))
            .on_action(cx.listener(Self::variable_below))
            .on_action(cx.listener(Self::turn_variable))
            .on_action(cx.listener(Self::open_variable))
            .on_action(cx.listener(Self::close_variable))
            .on_action(cx.listener(Self::copy_variable))
    }

    pub(crate) fn render_list(
        &self,
        id: &'static str,
        name: &'static str,
        list: &List,
        count: usize,
        rows: impl Fn(Range<usize>, &mut Window, &mut gpui::App) -> Vec<Stateful<Div>> + 'static,
    ) -> Stateful<Div> {
        let lines = uniform_list(id, count, rows).size_full().track_scroll(&list.scroll);
        div()
            .id(name)
            .debug_selector(|| id.into())
            .aria_label(name)
            .track_focus(&list.focus)
            .flex_1()
            .min_w_0()
            .h_full()
            .px_2()
            .pb_1()
            .font(code_font())
            .text_size(px(12.0))
            .child(lines)
    }

    fn render_function(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let theme = theme(cx);
        let frame = self.paused.shown.frames.get(index)?;
        let is_chosen = index == self.paused.shown.chosen_frame;
        let name = frame.name.clone();
        let place = frame.place.as_ref();
        let place = place.map(|(path, line)| format!("{}:{}", self.path_inside(path), line + 1)).unwrap_or_default();
        let has_keyboard = is_chosen && self.debug_panel.stack.focus.is_focused(window);
        // Without source, there is no line to go to.
        let colour = if frame.place.is_some() { theme.text } else { theme.faint_text };
        let label = format!("{name} {place}");
        let row = line(line_id(index, &label), is_chosen, has_keyboard, cx)
            .debug_selector(|| format!("{}:{name}:{place}", if is_chosen { "chosen function" } else { "function" }))
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(is_chosen)
            .gap_2()
            .child(div().flex_none().max_w(gpui::relative(0.7)).truncate().text_color(rgb(colour)).child(name))
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis_start()
                    .text_color(rgb(theme.faint_text))
                    .child(with_keycaps(place)),
            )
            .on_click(cx.listener(move |workspace, _, window, cx| {
                window.focus(&workspace.debug_panel.stack.focus, cx);
                workspace.choose_function(index, window, cx);
            }));
        Some(row)
    }

    fn render_variable(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let theme = theme(cx);
        let row = self.paused.shown.rows.get(index)?;
        let Row { key, depth, name, value, is_open, is_changed, .. } = row;
        let is_chosen = index == self.paused.shown.chosen_row;
        let has_keyboard = is_chosen && self.debug_panel.variables.focus.is_focused(window);
        let sign =
            is_open.map(|is_open| icon(if is_open { ARROW_DOWN } else { ARROW_RIGHT }, px(12.0), theme.faint_text));
        let arrow = div().debug_selector(|| format!("arrow:{name}")).w(px(16.0)).flex_none().children(sign);
        let short = row.short_value();
        let (state, colour) = if *is_changed { ("changed", theme.warning) } else { ("variable", theme.text) };
        let (key, is_open) = (key.clone(), *is_open);
        let row = line(line_id(index, key.join("/")), is_chosen, has_keyboard, cx)
            .debug_selector(|| format!("{state}:{name}={value}"))
            .role(Role::TreeItem)
            .aria_label(format!("{name} {short}{}", if *is_changed { ", changed" } else { "" }))
            .aria_selected(is_chosen)
            .when_some(is_open, |row, is_open| row.aria_expanded(is_open))
            .pl(px(INDENT * *depth as f32))
            .child(arrow)
            .child(
                div()
                    .flex_none()
                    .max_w(gpui::relative(0.5))
                    .truncate()
                    .text_color(rgb(theme.faint_text))
                    .child(name.clone()),
            )
            .child(div().min_w_0().flex_1().truncate().pl_3().text_color(rgb(colour)).child(short))
            .when(value.chars().nth(SHORT).is_some() || value.contains('\n'), |row| {
                let value: String = value.chars().take(MOST_IN_HINT).collect();
                row.hoverable_tooltip(move |_, cx| cx.new(|_| Value(value.clone())).into())
            })
            .on_click(cx.listener(move |workspace, _, window, cx| {
                window.focus(&workspace.debug_panel.variables.focus, cx);
                // The list can have changed since it was drawn.
                if let Some(index) = workspace.paused.shown.rows.iter().position(|row| row.key == key) {
                    workspace.choose_variable(index, cx);
                    workspace.turn_row(index, cx);
                }
            }));
        Some(row)
    }
}

impl Row {
    fn short_value(&self) -> String {
        self.value.chars().take(MOST_IN_ROW).map(|sign| if sign.is_control() { ' ' } else { sign }).collect()
    }
}

/// Must be called for each output that is not drawn. It then does not see that the mouse button is released.
pub(crate) fn end_selecting(printout: &Entity<Printout>, cx: &mut App) {
    printout.read(cx).editor.clone().update(cx, |editor, cx| editor.let_go(cx));
}

/// Each note gets a line of its own. An error can be long.
pub(crate) fn render_notes(notes: Vec<String>) -> Stateful<Div> {
    div()
        .id("notes")
        .debug_selector(|| "notes".into())
        .flex_none()
        // Three notes, and one of them can take two rows.
        .max_h(px(100.0))
        .overflow_y_scroll()
        .px(px(18.0))
        .children(notes.into_iter().map(note))
}

pub(crate) fn note(note: String) -> Div {
    div().debug_selector(|| format!("note:{note}")).pb_1().child(note)
}

/// What the lines of all these lists have in common.
pub(crate) fn line(id: ElementId, is_chosen: bool, has_keyboard: bool, cx: &gpui::App) -> Stateful<Div> {
    choosable(div().id(id), is_chosen, cx)
        .w_full()
        .h(LINE)
        .px_1()
        .flex()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .when(has_keyboard, |row| row.border_color(rgb(theme(cx).accent)))
}

/// A whole value, at the mouse. The mouse can go into it to scroll.
struct Value(String);

impl Render for Value {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size();
        floating(cx)
            .id("value")
            .debug_selector(|| "whole value".into())
            .font(code_font())
            .text_size(px(12.0))
            .max_w(px(640.0).min(room.width))
            .max_h(room.height / 2.0)
            .overflow_y_scroll()
            .child(self.0.clone())
    }
}
