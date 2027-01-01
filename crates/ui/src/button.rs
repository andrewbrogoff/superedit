//! Buttons. All are made here, so that each has a name for screen readers, is reached with Tab, shows when the keyboard is on it, and
//! leaves the keyboard where it is when it is clicked.
//!
//! GPUI knows by the `id` of a button whether it is still the same one in the next frame. So it must not depend on what can change
//! while the button stays, such as the text on it. Otherwise the button would lose the keyboard.

use crate::font::window_font;
use crate::keys;
use crate::theme::theme;
use gpui::{
    Action, AnyView, App, ClickEvent, Context, Div, ElementId, MouseDownEvent, Render, Role, SharedString, Stateful,
    Window, div, prelude::*, px, rgb, transparent_black,
};
use std::fmt::Display;

/// A button with a text on it.
pub(crate) fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let theme = theme(cx);
    let label = label.into();
    bare_button(id, label.clone(), cx)
        .px_3()
        .py_1()
        .rounded_md()
        .border_color(rgb(theme.button))
        .bg(rgb(theme.button))
        .hover(|button| button.bg(rgb(theme.chosen)))
        .child(label)
}

/// The id for a line of a list that can change while the user clicks. GPUI takes a press and a release for a click if both hit the same
/// id. So it says what the line shows, and not only where it is. Otherwise the click would do something to a line that nobody chose.
pub(crate) fn line_id(index: usize, shows: impl Display) -> ElementId {
    ElementId::Name(format!("{index} {shows}").into())
}

/// What the first press of a double click hit. Until the second one, another line can come under the mouse, and nobody chose that one.
#[derive(Default)]
pub(crate) struct DoubleClick(String);

impl DoubleClick {
    /// Must be called when the button goes down on a line. `line` says what it shows.
    pub fn press(&mut self, line: &str, event: &MouseDownEvent) {
        // The system counts on, so the third of some quick clicks begins a second double click.
        if !event.click_count.is_multiple_of(2) {
            self.0 = line.into();
        }
    }

    /// Whether a click on a line is the second one there.
    pub fn is_over(&self, line: &str, event: &ClickEvent) -> bool {
        event.click_count().is_multiple_of(2) && self.0 == line
    }
}

/// Gives something its background: one colour if it is chosen, else another one under the mouse. That one says what a click would
/// choose. On what is chosen already it would only hide that.
pub(crate) fn choosable(element: Stateful<Div>, is_chosen: bool, cx: &App) -> Stateful<Div> {
    let theme = theme(cx);
    if is_chosen { element.bg(rgb(theme.chosen)) } else { element.hover(|element| element.bg(rgb(theme.hover))) }
}

/// A button with only a sign on it. If the mouse rests there, its name appears, with the shortcut that does the same.
pub(crate) fn sign_button(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    shortcut: Option<&dyn Action>,
    sign: impl IntoElement,
    is_chosen: bool,
    cx: &App,
) -> Stateful<Div> {
    let name = name.into();
    let hint = match shortcut {
        Some(action) => format!("{name} ({})", keys::shortcut(action, cx)),
        None => name.to_string(),
    };
    quiet_sign_button(id, name, sign, is_chosen, cx).tooltip(move |_, cx| tooltip(hint.clone(), cx))
}

/// The same while something is open below it, which its name would cover.
pub(crate) fn quiet_sign_button(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    sign: impl IntoElement,
    is_chosen: bool,
    cx: &App,
) -> Stateful<Div> {
    choosable(bare_button(id, name.into(), cx), is_chosen, cx)
        .flex()
        .items_center()
        .justify_center()
        .border_color(transparent_black())
        .child(sign)
}

fn bare_button(id: impl Into<ElementId>, name: SharedString, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| format!("button:{name}"))
        .role(Role::Button)
        .aria_label(name)
        .tab_index(0)
        .flex_none()
        .border_1()
        .focus(|button| button.border_color(rgb(theme(cx).accent)))
        .cursor_pointer()
        .on_any_mouse_down(|_, window, _| window.prevent_default())
}

/// What floats above the rest of the window, such as a tooltip.
pub(crate) fn floating(cx: &App) -> Div {
    let theme = theme(cx);
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.panel))
        .text_color(rgb(theme.text))
        .font(window_font(cx))
        .text_size(px(13.0))
}

/// What appears when the mouse rests somewhere.
pub(crate) fn tooltip(text: String, cx: &mut App) -> AnyView {
    cx.new(|_| Tooltip(text)).into()
}

struct Tooltip(String);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        floating(cx).debug_selector(|| format!("tooltip:{}", self.0)).child(self.0.clone())
    }
}
