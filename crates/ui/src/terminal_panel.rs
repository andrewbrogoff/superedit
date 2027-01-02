//! The panel with the terminals, below the text: its tabs, and starting and ending the shell in each.
//!
//! What a terminal shows comes from [`Terminal`]. Here is what the user does with it, `drawing` paints it, and `typing` and `pasting` send the
//! input. A shell starts only when the user asks for one, so after the end of the backend each tab waits for that.

mod drawing;
mod ending;
mod mouse;
mod pasting;
mod typing;

use crate::backend::Asked;
use crate::button::{button, choosable, sign_button};
use crate::document::explain;
use crate::font::{code_font, window_font};
use crate::icon::{PLUS, icon};
use crate::keys::{self, CloseTerminal, HidePanel, NewTerminal, NextTab, PreviousTab, TerminalPanel as ShowPanel};
use crate::terminal::{Colours, End, Scroll, Terminal};
use crate::theme::{terminal_colours, theme};
use crate::workspace::Workspace;
use futures::StreamExt;
use gpui::{
    Action, App, Bounds, Context, Div, FocusHandle, FontWeight, Global, MouseButton, Pixels, Role, ScrollHandle,
    Stateful, Task, Window, div, prelude::*, px, rgb,
};
use protocol::{Failure, Request, Response, TerminalAction, TerminalSize, ToBackend};
use std::path::Path;

pub(crate) use ending::Ending;

const MOST_TABS: usize = 8;

/// While the app has this, there is no way to a terminal. The program sets it, and the tests use terminals on every system.
pub struct NoTerminals;

impl Global for NoTerminals {}

/// What a tab is called until the name of its shell is known.
const UNNAMED: &str = "shell";

pub(crate) struct TerminalPanel {
    /// Then there is at least one tab.
    pub is_shown: bool,
    /// Whether to open the panel once the user trusts the folder.
    pub is_wanted: bool,
    /// The terminal in front.
    pub focus: FocusHandle,
    /// All of the panel, with its tabs and buttons.
    around: FocusHandle,
    tabs: Vec<Tab>,
    active: usize,
    scroll: ScrollHandle,
    /// What decided which tabs can be seen: the one in front, the width of the window, and all labels.
    in_view: (usize, Pixels, Vec<String>),
    /// How much fits into the panel, or did when it was last drawn. A new terminal starts with this.
    size: TerminalSize,
    /// Where the cells are, and what the mouse does there.
    grid: drawing::Grid,
    pub drag: Option<mouse::Drag>,
    /// The part of a row that the wheel has turned, but that is too little to scroll.
    unscrolled: f32,
    /// Those that the terminals know.
    colours: Option<Colours>,
    /// What an input method has not committed yet. It belongs to the keyboard, so it stays when another tab comes to the front.
    pub composing: String,
    /// The cell where that begins, or that of the cursor. An input method shows its list there.
    input_place: Bounds<Pixels>,
    /// The question to the backend what still runs, before something closes.
    pub check: Option<(Ending, Task<()>)>,
}

struct Tab {
    /// The number of the request that started its shell. After another start it has another one.
    id: u64,
    name: String,
    state: State,
    terminal: Terminal,
    /// Has the window drawn when there is a new picture.
    _drawing: Task<()>,
}

enum State {
    Starting,
    Started,
    Failed(String),
}

impl Tab {
    fn takes_input(&self) -> bool {
        matches!(self.state, State::Started) && self.terminal.end().is_none()
    }

    /// The name, and whether its shell is gone.
    fn label(&self) -> String {
        let Self { name, state, terminal, .. } = self;
        match state {
            State::Failed(_) => format!("{name} (failed)"),
            _ if terminal.end().is_some() => format!("{name} (ended)"),
            _ => name.clone(),
        }
    }

    /// Why there is no shell, and the button that starts one.
    fn why_over(&self) -> Option<(String, &'static str)> {
        if let State::Failed(reason) = &self.state {
            return Some((reason.clone(), "Retry"));
        }
        let why = match self.terminal.end()? {
            End::BackendLost => "Connection lost. Output may be incomplete.".into(),
            End::Exited { code, reason } => {
                let code = code.map(|code| format!("Ended with exit code {code}"));
                let parts: Vec<_> =
                    code.into_iter().chain(Some(reason.clone()).filter(|text| !text.is_empty())).collect();
                parts.join(". ")
            }
        };
        Some((why, "Start again"))
    }
}

impl TerminalPanel {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        cx.observe_global::<crate::theme::Current>(|workspace, cx| workspace.terminals.update_colours(cx)).detach();
        Self {
            is_shown: false,
            is_wanted: false,
            focus: cx.focus_handle().tab_stop(true),
            around: cx.focus_handle(),
            tabs: Vec::new(),
            active: 0,
            scroll: ScrollHandle::new(),
            in_view: Default::default(),
            size: TerminalSize { columns: 80, rows: 24, cell_width: 8, cell_height: 22 },
            grid: Default::default(),
            drag: None,
            unscrolled: 0.0,
            colours: None,
            composing: String::new(),
            input_place: Default::default(),
            check: None,
        }
    }

    /// Programs can ask for colours even while the panel is hidden.
    fn update_colours(&mut self, cx: &App) {
        let colours = terminal_colours(cx);
        if self.colours.replace(colours) != Some(colours) {
            self.tabs.iter().for_each(|tab| tab.terminal.set_colours(colours));
        }
    }

    /// Whether the keys go to a program.
    pub fn takes_keys(&self, window: &Window) -> bool {
        self.focus.is_focused(window) && self.would_take_keys()
    }

    /// The same once the panel has the keyboard.
    pub fn would_take_keys(&self) -> bool {
        self.is_shown && self.tabs[self.active].takes_input()
    }

    /// How many tabs there are, if the keyboard is somewhere in the panel.
    pub fn tabs_around(&self, keyboard: &FocusHandle, window: &Window) -> Option<usize> {
        self.around.contains(keyboard, window).then_some(self.tabs.len())
    }

    fn find(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }
}

/// What the user does with the panel.
impl Workspace {
    /// Shows the panel and gives it the keyboard, or hides it if it has that already.
    pub(crate) fn terminal_panel(&mut self, _: &ShowPanel, window: &mut Window, cx: &mut Context<Self>) {
        if cx.has_global::<NoTerminals>() {
            return;
        }
        if self.terminals.is_shown && self.terminals.focus.is_focused(window) {
            self.hide_terminals(window, cx);
        } else if self.terminals.tabs.is_empty() {
            self.new_terminal(&NewTerminal, window, cx);
        } else {
            self.show_terminal(self.terminals.active, window, cx);
        }
    }

    /// What a commit has printed takes their place, but only once the keyboard leaves the panel.
    pub(crate) fn are_terminals_seen(&self, window: &Window, cx: &App) -> bool {
        self.terminals.is_shown
            && (self.output.is_none()
                || self.keyboard(window, cx).is_some_and(|keyboard| self.terminals.around.contains(&keyboard, window)))
    }

    fn hide_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminals.is_shown = false;
        self.terminals.drag = None;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn show_terminal(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_place_below(window, cx);
        self.terminals.active = index;
        self.terminals.is_shown = true;
        // Nobody took its pictures while it was hidden, so the one that waits is old. Once it is taken, a new one is made, and is there when the window is drawn.
        self.terminals.tabs[index].terminal.picture();
        window.focus(&self.terminals.focus, cx);
        cx.notify();
    }

    pub(crate) fn new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.is_none() {
            return self.tell("Open a folder first. A terminal starts in it.".into(), cx);
        }
        if self.trusted != Some(true) {
            self.terminals.is_wanted = true;
            return self.ask_for_trust(window, cx);
        }
        let count = self.terminals.tabs.len();
        if count == MOST_TABS {
            return self.tell(format!("There are {MOST_TABS} terminals already. Close one first."), cx);
        }
        if let Some(tab) = self.start_terminal(UNNAMED.into(), cx) {
            self.terminals.tabs.push(tab);
            self.show_terminal(count, window, cx);
        }
    }

    /// Starts a shell for a tab, unless there is no backend. A line at the bottom of the window says that then.
    fn start_terminal(&mut self, name: String, cx: &mut Context<Self>) -> Option<Tab> {
        let (size, colours) = (self.terminals.size, terminal_colours(cx));
        let id = self.ask(Request::StartTerminal { size }, Asked::Terminal, cx)?;
        self.keep_terminal(id);
        let (terminal, mut pictures) = Terminal::new(id, size, colours, self.backend.outbox.clone()?);
        let drawing = cx.spawn(async move |workspace, cx| {
            while pictures.next().await.is_some() {
                // A hidden terminal comes here once at most, because nobody takes its picture.
                if workspace.update(cx, |_, cx| cx.notify()).is_err() {
                    return; // The window was closed.
                }
            }
        });
        Some(Tab { id, name, state: State::Starting, terminal, _drawing: drawing })
    }

    /// Starts another shell in place of the one that has ended.
    fn restart_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.trusted != Some(true) {
            return self.ask_for_trust(window, cx);
        }
        let Some(index) = self.terminals.tabs.iter().position(|tab| tab.id == id) else { return };
        if let Some(tab) = self.start_terminal(self.terminals.tabs[index].name.clone(), cx) {
            self.terminals.tabs[index] = tab;
            self.show_terminal(index, window, cx);
        }
    }

    fn remove_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.terminals.tabs.iter().position(|tab| tab.id == id) else { return };
        self.tell_terminal(id, TerminalAction::Stop);
        let has_keyboard = self.terminals.around.contains_focused(window, cx);
        self.terminals.tabs.remove(index);
        let (count, active) = (self.terminals.tabs.len(), self.terminals.active);
        let next = if index < active { active - 1 } else { active.min(count.saturating_sub(1)) };
        match (count, has_keyboard) {
            (0, true) => self.hide_terminals(window, cx),
            (_, true) => self.show_terminal(next, window, cx),
            // The user has gone on while the backend was asked. What they type now is for something else.
            _ => {
                if index == active {
                    self.terminals.drag = None;
                }
                self.terminals.active = next;
                self.terminals.is_shown &= count > 0;
                self.terminals.tabs.get(next).map(|tab| tab.terminal.picture()); // An old one, see `show_terminal`.
                cx.notify();
            }
        }
    }

    /// Goes some tabs to the right, and on from the first one after the last.
    fn turn_terminals(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show_terminal((self.terminals.active + by) % self.terminals.tabs.len(), window, cx);
    }
}

/// What the backend says, and what it is told.
impl Workspace {
    fn tell_terminal(&self, id: u64, action: TerminalAction) {
        if let Some(outbox) = &self.backend.outbox {
            outbox.push(ToBackend::Terminal { id, action });
        }
    }

    pub(crate) fn terminal_was_started(&mut self, id: u64, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        let names: Vec<_> = self.terminals.tabs.iter().map(|tab| tab.name.clone()).collect();
        let folder = &self.tree.root;
        let Some(tab) = self.terminals.find(id) else { return };
        match result {
            Ok(Response::TerminalStarted { shell, left_out }) => {
                tab.state = State::Started;
                if tab.name == UNNAMED {
                    let shell = Path::new(&shell).file_stem().unwrap_or_default().to_string_lossy();
                    let numbered = (2..).map(|number| format!("{shell} {number}"));
                    let mut free =
                        Some(shell.to_string()).into_iter().chain(numbered).filter(|name| !names.contains(name));
                    tab.name = free.next().expect("there are more numbers than tabs");
                }
                self.keep_terminal(id); // A check that began while this shell was starting does not know about it either.
                if let Some(reason) = left_out {
                    self.tell(reason, cx);
                }
            }
            Ok(_) => {}
            Err(failure) => {
                tab.state = State::Failed(format!("No shell could start in {folder}: {}", explain(failure)));
            }
        }
        cx.notify();
    }

    pub(crate) fn terminal_has_printed(&mut self, id: u64, bytes: Vec<u8>) {
        if let Some(tab) = self.terminals.find(id) {
            tab.terminal.print(bytes);
        }
    }

    pub(crate) fn terminal_has_ended(&mut self, id: u64, end: End, cx: &mut Context<Self>) {
        if let Some(tab) = self.terminals.find(id) {
            tab.terminal.finish(end);
            cx.notify();
        }
    }

    pub(crate) fn input_was_refused(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(Tab { name, .. }) = self.terminals.find(id) {
            let message =
                format!("{name} did not get what you typed or pasted last. Its program has not read what came before.");
            self.tell(message, cx);
        }
    }

    /// All shells are gone, for this reason.
    pub(crate) fn terminals_are_gone(&mut self, end: &End) {
        for tab in &mut self.terminals.tabs {
            tab.terminal.finish(end.clone());
        }
    }
}

/// Drawing it.
impl Workspace {
    pub(crate) fn render_terminals(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let tab = &self.terminals.tabs[self.terminals.active];
        let (id, is_starting) = (tab.id, matches!(tab.state, State::Starting) && tab.terminal.end().is_none());
        let note = |text: String| {
            let said = div().debug_selector(|| format!("terminal says:{text}")).min_w_0().child(text);
            div().w_full().flex_none().flex().items_center().gap_3().px(px(18.0)).py_1().child(said)
        };
        let starting = is_starting.then(|| {
            let stop = button("stop starting", "Stop", cx)
                .on_click(cx.listener(move |workspace, _, window, cx| workspace.end(Ending::Tab(id), window, cx)));
            // It lies above the picture. If it took room from it, the shell would get another size as soon as it runs.
            note("The shell is starting…".into()).absolute().top_0().child(stop)
        });
        let over = tab.why_over().map(|(why, start)| {
            let start = button("start again", start, cx)
                .on_click(cx.listener(move |workspace, _, window, cx| workspace.restart_terminal(id, window, cx)));
            note(why).border_t_1().border_color(rgb(theme(cx).border)).child(start)
        });
        let picture = tab.terminal.picture();
        let painted = picture.clone();
        let is_back = picture.back > 0;
        let latest = is_back.then(|| {
            let latest = button("latest", "Latest", cx).on_click(
                cx.listener(|workspace, _, _, _| workspace.change_front(|screen| screen.scroll(Scroll::Bottom))),
            );
            // A press on it is none on the text below it.
            div().block_mouse_except_scroll().absolute().right(px(18.0)).bottom_2().font(window_font(cx)).child(latest)
        });
        let screen = div()
            .id("terminal")
            .debug_selector(|| "terminal".into())
            .role(Role::Terminal)
            .aria_label(format!("Terminal, {}{}", tab.name, if is_back { ", scrolled back" } else { "" }))
            .when(window.is_a11y_active(), |screen| screen.aria_value(drawing::text_of(&picture)))
            .track_focus(&self.terminals.focus)
            .on_key_down(cx.listener(Self::press_in_terminal))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event, _, cx| {
                    workspace.press_mouse_in_terminal(id, &painted, event, cx);
                }),
            )
            .on_scroll(cx.listener(Self::turn_wheel_in_terminal))
            .cursor_text()
            .relative()
            .flex_1()
            .min_h_0()
            .bg(rgb(theme(cx).background))
            .font(code_font())
            .text_size(px(13.0))
            .line_height(drawing::ROW)
            .child(self.draw_terminal(tab, picture, window, cx))
            .children(starting)
            .children(latest);
        #[cfg(target_os = "linux")]
        let screen = screen.on_mouse_down(MouseButton::Middle, cx.listener(Self::paste_selected));
        let content = div().flex_1().min_h_0().flex().flex_col().child(screen).children(over);
        let labels = self.terminals.tabs.iter().map(Tab::label).collect();
        let in_view = (self.terminals.active, window.viewport_size().width, labels);
        if self.terminals.in_view != in_view {
            self.terminals.scroll.scroll_to_item(in_view.0);
            self.terminals.in_view = in_view;
        }
        let head = self.render_terminal_tabs(window, cx);
        self.render_lower_panel(head, content, window, cx)
            .track_focus(&self.terminals.around)
            // Or a click beside the tabs would take the keyboard from the shell, and give it to nobody.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .key_context(keys::TERMINAL)
            .on_action(cx.listener(Self::copy_from_terminal))
            .on_action(cx.listener(Self::paste_from_clipboard))
            .on_action(cx.listener(|workspace, _: &HidePanel, window, cx| workspace.hide_terminals(window, cx)))
            .on_action(cx.listener(|workspace, _: &NextTab, window, cx| workspace.turn_terminals(1, window, cx)))
            .on_action(cx.listener(move |workspace, _: &CloseTerminal, window, cx| {
                workspace.end(Ending::Tab(id), window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &PreviousTab, window, cx| {
                workspace.turn_terminals(workspace.terminals.tabs.len() - 1, window, cx);
            }))
    }

    fn render_terminal_tabs(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let faint = theme(cx).faint_text;
        let title = div().flex_none().font_weight(FontWeight::SEMIBOLD).child("Terminal");
        let count = self.terminals.tabs.len();
        let tabs = (0..count).map(|index| self.render_terminal_tab(index, window, cx)).collect::<Vec<_>>();
        let tabs = div()
            .id("terminal tabs")
            .debug_selector(|| "terminal tabs".into())
            .role(Role::TabList)
            .min_w_0()
            .flex()
            .gap_1()
            .overflow_x_scroll()
            .track_scroll(&self.terminals.scroll)
            .children(tabs);
        let new =
            sign_button("new terminal", "New terminal", Some(&NewTerminal), icon(PLUS, px(16.0), faint), false, cx)
                .size(px(24.0))
                .rounded_md()
                .on_click(cx.listener(|workspace, _, window, cx| workspace.new_terminal(&NewTerminal, window, cx)));
        let folder = &self.tree.root;
        let folder = div().debug_selector(|| format!("terminal folder:{folder}")).child(folder.clone());
        // If there is little room, its start is cut, because the name of the project is at its end.
        let folder = folder.ml_auto().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis_start();
        let folder = folder.flex_shrink(1000.0).text_color(rgb(faint));
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .pr(px(18.0))
            .child(title)
            .child(tabs)
            .child(new)
            .child(folder)
    }

    fn render_terminal_tab(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = theme(cx);
        let Tab { id, name, .. } = &self.terminals.tabs[index];
        let (id, label, is_active) = (*id, self.terminals.in_view.2[index].clone(), index == self.terminals.active);
        // Otherwise the key would close something else.
        let has_key = is_active && self.terminals.around.contains_focused(window, cx);
        let key = has_key.then_some(&CloseTerminal as &dyn Action);
        let close = sign_button("close terminal", format!("Close {name}"), key, "×", false, cx)
            .px_1()
            .rounded_sm()
            .text_color(rgb(theme.faint_text))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                cx.stop_propagation(); // Or the click would show the tab first.
                workspace.end(Ending::Tab(id), window, cx);
            }));
        choosable(div().id(("terminal tab", id)), is_active, cx)
            .debug_selector(|| format!("terminal {}:{name}", if is_active { "front" } else { "behind" }))
            .role(Role::Tab)
            .aria_label(label.clone())
            .aria_selected(is_active)
            .tab_index(0)
            .h(px(26.0))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(11.0))
            .pr(px(3.0))
            .rounded_md()
            .border_1()
            .border_color(gpui::transparent_black())
            .focus(|tab| tab.border_color(rgb(theme.accent)))
            .cursor_pointer()
            .text_color(rgb(if is_active { theme.text } else { theme.faint_text }))
            .child(label)
            .child(close)
            // It shows what is chosen with the left button. Another one would only leave the keyboard on it.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_click(cx.listener(move |workspace, _, window, cx| {
                if let Some(index) = workspace.terminals.tabs.iter().position(|tab| tab.id == id) {
                    workspace.show_terminal(index, window, cx);
                }
            }))
    }
}
