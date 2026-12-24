//! The stripe at the left edge of the window, with an icon for each panel, and the panel beside it.

use crate::button::sign_button;
use crate::icon::{FOLDER, PLUS, icon};
use crate::keys::{FilesPanel, NewFile};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, CursorStyle, DragMoveEvent, Empty, FontWeight, Pixels, Toggled, Window, div, prelude::*, px, rgb};

const STRIPE: Pixels = px(44.0);
const ICON: Pixels = px(16.0);

/// The width of the panel until the user drags its edge.
pub(crate) const FIRST_WIDTH: Pixels = px(176.0);
const LEAST_WIDTH: Pixels = px(120.0);
/// What a wide panel leaves for the text.
const LEAST_TEXT: Pixels = px(200.0);

/// What the user drags to make the panel wider or narrower.
struct Edge;

/// The width that a panel can have in this window. It is never less than the least, also in a very small window.
fn within_limits(width: Pixels, window: &Window) -> Pixels {
    width.min(window.viewport_size().width - STRIPE - LEAST_TEXT).max(LEAST_WIDTH)
}

impl Workspace {
    /// How wide the panel is, or `None` while it is hidden.
    pub(crate) fn panel_width(&self, window: &Window) -> Option<Pixels> {
        self.tree.is_shown.then(|| within_limits(self.tree.width, window))
    }

    pub(crate) fn render_stripe(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let is_shown = self.tree.is_shown;
        let colour = if is_shown { theme.accent } else { theme.faint_text };
        let files = sign_button("files", "Files", Some(&FilesPanel), icon(FOLDER, ICON, colour), is_shown, cx)
            .size(px(32.0))
            .rounded_lg()
            .aria_toggled(if is_shown { Toggled::True } else { Toggled::False })
            .on_click(cx.listener(|workspace, _, window, cx| workspace.files_panel(&FilesPanel, window, cx)));
        let stripe = div().w(STRIPE).flex_none().flex().flex_col().items_center().py(px(6.0));
        stripe.border_r_1().border_color(rgb(theme.border)).child(files)
    }

    pub(crate) fn render_panel(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let new_file =
            sign_button("new file", "New file", Some(&NewFile), icon(PLUS, ICON, theme.faint_text), false, cx)
                .size(px(24.0))
                .rounded_md()
                .on_click(cx.listener(|workspace, _, window, cx| workspace.new_file(&NewFile, window, cx)));
        let title = div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child("Files");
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
        div()
            .debug_selector(|| "panel".into())
            .relative()
            .w(within_limits(self.tree.width, window))
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(theme.border))
            .child(head.child(title).child(new_file))
            .child(self.render_tree(cx))
            .child(edge)
    }
}
