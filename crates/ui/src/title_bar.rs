//! A row with the title and the buttons of the window, and edges to resize it.
//!
//! Some desktops leave these to the program, above all GNOME on Wayland. Everywhere else, nothing here is drawn.

use crate::document::name_of;
use crate::theme;
use crate::workspace::Workspace;
use gpui::{
    Context, CursorStyle, Decorations, Div, MouseButton, Pixels, ResizeEdge, Role, Stateful, Tiling, Window, div,
    prelude::*, px, rgb,
};

const HEIGHT: Pixels = px(32.0);
/// How wide an edge is. It covers a little of what is below it, such as the text, so it is only as wide as it must be.
const EDGE: Pixels = px(4.0);
const CORNER: Pixels = px(8.0);

/// The sides at which the window touches something, or `None` if it has a title bar already or needs none.
fn own_tiling(window: &Window) -> Option<Tiling> {
    match window.window_decorations() {
        Decorations::Client { tiling } if !window.is_fullscreen() => Some(tiling),
        _ => None,
    }
}

/// The height of the row, which is zero where there is none.
pub(crate) fn height(window: &Window) -> Pixels {
    own_tiling(window).map_or(px(0.0), |_| HEIGHT)
}

impl Workspace {
    pub(crate) fn window_title(&self) -> String {
        match self.store {
            Some(_) => format!("{} - superedit", name_of(Some(&self.tree.root))),
            None => "superedit".into(),
        }
    }

    pub(crate) fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        own_tiling(window)?;
        let title = self.window_title();
        let title = div()
            .debug_selector(|| format!("title:{title}"))
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .px_3()
            // From here on, the system follows the mouse, and we never hear that the button was released. So this is no click.
            .on_mouse_down(MouseButton::Left, |event, window, _| match event.click_count {
                2 => window.zoom_window(),
                _ => window.start_window_move(),
            })
            .child(title);

        let supported = window.window_controls();
        let line = div().w(px(10.0)).h(px(1.0)).bg(rgb(theme::TEXT));
        let minimise = button("Minimise", line).on_click(|_, window, _| window.minimize_window());
        let zoom = if window.is_maximized() { button("Restore", two_squares()) } else { button("Maximise", square()) };
        let zoom = zoom.on_click(|_, window, _| window.zoom_window());
        let close = button("Close", div().text_size(px(20.0)).pb_1().child("×"));
        let close = close.on_click(cx.listener(|workspace, _, window, cx| {
            if workspace.may_close(window, cx) {
                window.remove_window(); // It asks nobody.
            }
        }));
        let row = div().flex().flex_none().h(HEIGHT).border_b_1().border_color(rgb(theme::BORDER)).child(title);
        let row = row.when(supported.minimize, |row| row.child(minimise));
        Some(row.when(supported.maximize, |row| row.child(zoom)).child(close))
    }
}

fn button(name: &'static str, sign: Div) -> Stateful<Div> {
    div()
        .id(name)
        .debug_selector(|| format!("window:{name}"))
        .role(Role::Button)
        .aria_label(name)
        .w(px(40.0))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .hover(|button| button.bg(rgb(theme::HOVER)))
        .child(sign)
}

fn square() -> Div {
    div().size(px(10.0)).border_1().border_color(rgb(theme::TEXT))
}

/// One in front, and two sides of the one behind it.
fn two_squares() -> Div {
    let part = || div().absolute().size(px(8.0)).border_color(rgb(theme::TEXT));
    let behind = part().top_0().right_0().border_t_1().border_r_1();
    div().relative().size(px(10.0)).child(behind).child(part().bottom_0().left_0().border_1())
}

/// What the mouse can take hold of to resize the window, at each side that touches nothing.
pub(crate) fn resize_edges(window: &Window) -> impl Iterator<Item = Div> + use<> {
    let tiling = own_tiling(window).unwrap_or(Tiling::tiled());
    let (top, left, right, bottom) = (!tiling.top, !tiling.left, !tiling.right, !tiling.bottom);
    let edge = |edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .debug_selector(|| format!("edge:{edge:?}"))
            .absolute()
            .block_mouse_except_scroll()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, _| window.start_window_resize(edge))
    };
    let (up_down, left_right) = (CursorStyle::ResizeUpDown, CursorStyle::ResizeLeftRight);
    let (falling, rising) = (CursorStyle::ResizeUpLeftDownRight, CursorStyle::ResizeUpRightDownLeft);
    let edges = [
        (top, edge(ResizeEdge::Top, up_down).top_0().left_0().w_full().h(EDGE)),
        (bottom, edge(ResizeEdge::Bottom, up_down).bottom_0().left_0().w_full().h(EDGE)),
        (left, edge(ResizeEdge::Left, left_right).top_0().left_0().h_full().w(EDGE)),
        (right, edge(ResizeEdge::Right, left_right).top_0().right_0().h_full().w(EDGE)),
        // The corners come last, so that they are above the sides.
        (top && left, edge(ResizeEdge::TopLeft, falling).top_0().left_0().size(CORNER)),
        (top && right, edge(ResizeEdge::TopRight, rising).top_0().right_0().size(CORNER)),
        (bottom && left, edge(ResizeEdge::BottomLeft, rising).bottom_0().left_0().size(CORNER)),
        (bottom && right, edge(ResizeEdge::BottomRight, falling).bottom_0().right_0().size(CORNER)),
    ];
    edges.into_iter().filter_map(|(is_free, edge)| is_free.then_some(edge))
}
