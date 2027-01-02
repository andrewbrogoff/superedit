//! What another program said, as plain text in the place below the text, such as the error of a hook that stopped a commit.
//!
//! It is shown instead of the problems until the user closes it. It never takes the keyboard by itself, because it can come at any
//! moment. The panel knows nothing about who wants to show something.

use crate::button::{button, sign_button};
use crate::font::code_font;
use crate::keys::{self, HidePanel, LeavePanel, SelectAbove, SelectBelow};
use crate::text_size::{keep_place, size_wheel, sized};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    App, ClipboardItem, Context, Div, FocusHandle, FontWeight, Pixels, Role, ScrollHandle, Window, div, point,
    prelude::*, px, rgb,
};
use std::cell::Cell;

/// No more of the text is shown, because all of it is laid out at once. What went wrong is mostly said at the end.
const MOST_CHARACTERS: usize = 20_000;

/// The height of a line of letters of the normal size.
const LINE: Pixels = px(20.0);

pub(crate) struct Output {
    title: String,
    text: String,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The height of a line when it was drawn last.
    line: Cell<Pixels>,
}

impl Workspace {
    pub(crate) fn show_output(&mut self, title: impl Into<String>, text: &str, cx: &mut Context<Self>) {
        // Some programs move the cursor, ring the bell or use colours.
        let is_shown = |character: &char| !character.is_control() || ['\n', '\t'].contains(character);
        let mut text: String = text.chars().filter(is_shown).collect();
        if let Some((start, _)) = text.char_indices().rev().nth(MOST_CHARACTERS - 1).filter(|(start, _)| *start > 0) {
            text = format!("… only the end is shown\n{}", &text[start..]);
        }
        let focus = cx.focus_handle().tab_stop(true);
        self.output = Some(Output {
            title: title.into(),
            text,
            focus,
            scroll: ScrollHandle::new(),
            line: Cell::new(sized(LINE, cx)),
        });
        cx.notify();
    }

    fn hide_output(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.output = None;
        self.focus_document(window, cx);
        cx.notify();
    }

    /// Must be called before another panel takes this place. What waits behind a terminal has not been seen yet, so it stays.
    pub(crate) fn forget_seen_output(&mut self, window: &Window, cx: &App) {
        if !self.are_terminals_seen(window, cx) {
            self.output = None;
        }
    }

    /// Gives the keyboard to a panel, or to the output if that still stands in front of it.
    pub(crate) fn focus_panel(&self, panel: &FocusHandle, window: &mut Window, cx: &mut App) {
        window.focus(self.output.as_ref().map_or(panel, |output| &output.focus), cx);
    }

    fn scroll_output(&mut self, lines: f32, cx: &mut Context<Self>) {
        let Some(Output { scroll, line, .. }) = &self.output else { return };
        let y = (scroll.offset().y + line.get() * lines).min(px(0.0)).max(-scroll.max_offset().y);
        scroll.set_offset(point(px(0.0), y));
        cx.notify();
    }

    pub(crate) fn render_output(&self, output: &Output, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let Output { title, text, focus, scroll, line } = output;
        let height = sized(LINE, cx);
        if line.get() != height {
            keep_place(scroll, focus, height / line.replace(height), cx);
        }
        let copied = text.clone();
        let copy = button("copy output", "Copy", cx)
            .on_click(move |_, _, cx| crate::write_to_clipboard(cx, ClipboardItem::new_string(copied.clone())));
        let close = sign_button("close output", "Close", Some(&HidePanel), "×", false, cx)
            .size(px(24.0))
            .rounded_md()
            .on_click(cx.listener(|workspace, _, window, cx| workspace.hide_output(&HidePanel, window, cx)));
        let name =
            div().debug_selector(|| format!("output:{title}")).font_weight(FontWeight::SEMIBOLD).child(title.clone());
        // Without `min_w_0`, a long title would push the buttons out of a narrow window.
        let head = div().flex_1().min_w_0().flex().items_center().gap_2().pr_2();
        let head = head.child(name.flex_1().min_w_0().truncate()).child(copy).child(close);
        let has_keyboard = focus.is_focused(window);
        let lines = div()
            .id("output")
            .debug_selector(|| "output".into())
            .role(Role::Document)
            .aria_label(title.clone())
            .when(window.is_a11y_active(), |lines| lines.aria_value(text.clone()))
            .key_context(keys::OUTPUT)
            .track_focus(focus)
            .on_action(cx.listener(Self::hide_output))
            .on_action(cx.listener(|workspace, _: &LeavePanel, window, cx| workspace.focus_document(window, cx)))
            .on_action(cx.listener(|workspace, _: &SelectAbove, _, cx| workspace.scroll_output(1.0, cx)))
            .on_action(cx.listener(|workspace, _: &SelectBelow, _, cx| workspace.scroll_output(-1.0, cx)))
            .flex_1()
            .min_h_0()
            .mx_2()
            .mb_2()
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(if has_keyboard { theme.accent } else { theme.panel }))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .font(code_font())
            .text_size(sized(px(13.0), cx))
            .line_height(height)
            .child(div().debug_selector(|| format!("output says:{text}")).child(text.clone()));
        let lines = div().relative().flex_1().min_h_0().flex().flex_col().child(lines).child(size_wheel(focus.clone()));
        self.render_lower_panel(head, lines, window, cx)
    }
}
