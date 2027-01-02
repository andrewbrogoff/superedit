//! The stripe at the left edge of the window, with an icon for each panel, the panel beside it, and the place for panels below the text.

use crate::button::sign_button;
use crate::document::name_of;
use crate::font::with_keycaps;
use crate::icon::{DEBUG, FOLDER, HISTORY, Icon, PLUS, PLUS_MINUS, RESULTS, SEARCH, TERMINAL, WARNING, icon};
use crate::keys::{
    ChangesPanel, DebugPanel, FilesPanel, HistoryPanel, NewFile, ProblemsPanel, SearchPanel, TerminalPanel, TestPanel,
};
use crate::terminal_panel::NoTerminals;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    Action, App, Context, CursorStyle, Div, DragMoveEvent, Empty, FontWeight, Pixels, Stateful, Toggled, Window, div,
    prelude::*, px, rgb,
};
use std::path::Path;

const STRIPE: Pixels = px(44.0);
const ICON: Pixels = px(16.0);

/// The width of the panel until the user drags its edge.
pub(crate) const FIRST_WIDTH: Pixels = px(176.0);
const LEAST_WIDTH: Pixels = px(120.0);
/// What a wide panel leaves for the text.
const LEAST_TEXT: Pixels = px(200.0);

/// The height of the place below the text until the user drags its edge.
pub(crate) const FIRST_HEIGHT: Pixels = px(220.0);
const LEAST_HEIGHT: Pixels = px(80.0);
/// What a high panel leaves for the text and the bars.
const LEAST_ABOVE: Pixels = px(192.0);
/// What the bar that finds text leaves for the text itself.
pub(crate) const LEAST_TEXT_HEIGHT: Pixels = px(50.0);

/// What a long folder needs beside the name of its file. Less room shows a dot or two of it, which say nothing.
const LEAST_FOLDER: Pixels = px(40.0);

/// The name of a file with its folder behind it, for one line of a list. The folder is fainter. It is drawn only if a useful part
/// of it fits, or all of a short one: beside a long name it goes to a second line, which is cut off. `inside` is the path below
/// the opened folder.
pub(crate) fn name_before_folder(inside: &str, cx: &App) -> Div {
    const LINE: Pixels = px(20.0);
    let folder = Path::new(inside).parent().map_or(String::new(), |folder| folder.display().to_string());
    let name = div().debug_selector(|| format!("name of:{inside}")).min_w_0().truncate();
    // Never seen. It is as wide as the folder, up to the least width, and what holds it cannot get narrower than that. The folder
    // that is seen lies over it, so that its own width does not count.
    let least = div().max_w(LEAST_FOLDER).h_0().overflow_hidden().invisible().whitespace_nowrap();
    let shown = div().debug_selector(|| format!("folder of:{inside}")).absolute().top_0().left_0().w_full().truncate();
    let behind = div().flex_1().relative().text_color(rgb(theme(cx).faint_text));
    let behind = behind.child(least.child(with_keycaps(folder.clone()))).child(shown.child(with_keycaps(folder)));
    let line = div().flex_1().min_w_0().h(LINE).line_height(LINE).overflow_hidden().flex().flex_wrap().gap_x_2();
    line.child(name.child(with_keycaps(name_of(Some(inside)).to_owned()))).child(behind)
}

/// What the user drags to make the panel wider or narrower.
struct Edge;

/// What the user drags to make the place below the text higher or lower.
struct UpperEdge;

/// The width that a panel can have in this window. It is never less than the least, also in a very small window.
fn within_limits(width: Pixels, window: &Window) -> Pixels {
    width.min(window.viewport_size().width - STRIPE - LEAST_TEXT).max(LEAST_WIDTH)
}

fn height_within_limits(height: Pixels, window: &Window) -> Pixels {
    height.min(window.viewport_size().height - LEAST_ABOVE).max(LEAST_HEIGHT)
}

/// An icon of the stripe. It shows whether its panel is open.
fn stripe_button(
    id: &'static str,
    name: &'static str,
    shortcut: &dyn Action,
    lines: Icon,
    is_shown: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = theme(cx);
    let colour = if is_shown { theme.accent } else { theme.faint_text };
    sign_button(id, name, Some(shortcut), icon(lines, ICON, colour), is_shown, cx)
        .size(px(32.0))
        .rounded_lg()
        .aria_toggled(if is_shown { Toggled::True } else { Toggled::False })
}

impl Workspace {
    /// How wide the panel is, or `None` while it is hidden.
    pub(crate) fn panel_width(&self, window: &Window) -> Option<Pixels> {
        (self.tree.is_shown || self.changes.is_shown || self.history.is_shown)
            .then(|| within_limits(self.tree.width, window))
    }

    pub(crate) fn render_stripe(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = stripe_button("files", "Files", &FilesPanel, FOLDER, self.tree.is_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.files_panel(&FilesPanel, window, cx)));
        let changes = stripe_button("changes", "Changes", &ChangesPanel, PLUS_MINUS, self.changes.is_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.changes_panel(&ChangesPanel, window, cx)));
        let history = stripe_button("history", "History", &HistoryPanel, HISTORY, self.history.is_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.history_panel(&HistoryPanel, window, cx)));
        let are_problems_shown = self.problems.is_shown && self.output.is_none();
        let problems = stripe_button("problems", "Problems", &ProblemsPanel, WARNING, are_problems_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.problems_panel(&ProblemsPanel, window, cx)));
        let is_debugger_shown = self.debug_panel.is_shown && self.output.is_none();
        let debug = stripe_button("debug panel", "Debug panel", &DebugPanel, DEBUG, is_debugger_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.debug_panel(&DebugPanel, window, cx)));
        let are_tests_shown = self.test_panel.is_shown && self.output.is_none();
        let tests = stripe_button("tests panel", "Tests", &TestPanel, RESULTS, are_tests_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.test_panel(&TestPanel, window, cx)));
        let is_terminal_shown = self.are_terminals_seen(window, cx);
        let terminal = stripe_button("terminal panel", "Terminal", &TerminalPanel, TERMINAL, is_terminal_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.terminal_panel(&TerminalPanel, window, cx)));
        let is_search_shown = self.search_panel.is_shown && self.output.is_none();
        let search = stripe_button("search panel", "Search", &SearchPanel, SEARCH, is_search_shown, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.search_panel(&SearchPanel, window, cx)));
        let below = div().flex().flex_col().gap_1().child(search).child(tests).child(debug).child(problems);
        let below = below.when(!cx.has_global::<NoTerminals>(), |below| below.child(terminal));
        let stripe = div().w(STRIPE).flex_none().flex().flex_col().justify_between().items_center().py(px(6.0));
        stripe
            .border_r_1()
            .border_color(rgb(theme(cx).border))
            .child(div().flex().flex_col().gap_1().child(files).child(changes).child(history))
            .child(below)
    }

    /// The panel beside the text: the files, what has changed, or the earlier versions.
    pub(crate) fn render_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let width = self.panel_width(window)?;
        let theme = theme(cx);
        let new_file = self.tree.is_shown.then(|| {
            sign_button("new file", "New file", Some(&NewFile), icon(PLUS, ICON, theme.faint_text), false, cx)
                .size(px(24.0))
                .rounded_md()
                .on_click(cx.listener(|workspace, _, window, cx| workspace.new_entry(window, cx)))
        });
        let (title, content) = if self.tree.is_shown {
            ("Files", self.render_tree(cx))
        } else if self.changes.is_shown {
            ("Changes", self.render_changes(window, cx))
        } else {
            ("History", self.render_history(cx))
        };
        let (remote, distance) = match self.changes.is_shown {
            true => (self.render_remote_buttons(cx), self.render_distance(cx)),
            false => (None, None),
        };
        let title = div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title);
        let head = div().h(px(36.0)).flex_none().flex().items_center().pl(px(14.0)).pr(px(8.0));
        let edge = div()
            .id("edge")
            .debug_selector(|| "edge of the panel".into())
            .absolute()
            .top_0()
            .right_0()
            .h_full()
            .w(px(5.0))
            .occlude() // Or a click would give the keyboard to the tree below it.
            .cursor(CursorStyle::ResizeColumn)
            .on_drag(Edge, |_, _, _, cx| cx.new(|_| Empty))
            .on_drag_move(cx.listener(|workspace, event: &DragMoveEvent<Edge>, window, cx| {
                workspace.tree.width = within_limits(event.event.position.x - STRIPE, window);
                cx.notify();
            }));
        let commit = if self.changes.is_shown { self.render_commit(window, cx) } else { None };
        let drawn = self.changes.version();
        let panel = div()
            .debug_selector(|| "panel".into())
            .capture_any_mouse_down(cx.listener(move |workspace, _, _, _| workspace.changes.press(drawn)))
            .capture_key_down(cx.listener(move |workspace, _, _, _| workspace.changes.press(drawn)))
            .on_action(cx.listener(Self::commit))
            .relative()
            .w(width)
            // As high as there is room. Only the documents say how much they need.
            .h_0()
            .min_h_full()
            .overflow_hidden() // Or in a low window, it would be drawn over what is below it.
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(theme.border))
            .child(head.child(title).children(new_file).children(remote))
            .children(distance)
            .child(content)
            .children(commit)
            .child(edge);
        Some(panel)
    }

    /// Hides whatever is in the place below the text, because there is only one.
    pub(crate) fn clear_place_below(&mut self, window: &Window, cx: &App) {
        self.forget_seen_output(window, cx);
        self.debug_panel.is_shown = false;
        self.problems.is_shown = false;
        self.search_panel.is_shown = false;
        self.test_panel.is_shown = false;
        self.terminals.is_shown = false;
        self.terminals.drag = None;
    }

    /// Puts a panel in the place below the text, with an edge to drag.
    pub(crate) fn render_lower_panel(
        &self,
        title: impl IntoElement,
        content: impl IntoElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let edge = div()
            .id("upper edge")
            .debug_selector(|| "edge of the lower panel".into())
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(5.0))
            .occlude() // Or a click would give the keyboard to the panel.
            .cursor(CursorStyle::ResizeRow)
            .on_drag(UpperEdge, |_, _, _, cx| cx.new(|_| Empty));
        div()
            .debug_selector(|| "lower panel".into())
            .relative()
            .flex_basis(height_within_limits(self.lower_height, window))
            .min_h(LEAST_HEIGHT) // It gets lower if the bar that finds text needs the room.
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(rgb(theme(cx).border))
            .on_drag_move(cx.listener(|workspace, event: &DragMoveEvent<UpperEdge>, window, cx| {
                workspace.lower_height = height_within_limits(event.bounds.bottom() - event.event.position.y, window);
                cx.notify();
            }))
            .child(div().h(px(36.0)).flex_none().flex().items_center().gap_2().pl(px(18.0)).child(title))
            .child(content)
            .child(edge)
    }
}
