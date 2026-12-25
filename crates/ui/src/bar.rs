//! The bar on top of the window: the name of the open folder, and at its right end what starts and stops a program.

use crate::document::name_of;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, Div, FontWeight, Pixels, div, prelude::*, px, rgb};

const HEIGHT: Pixels = px(32.0);

impl Workspace {
    pub(crate) fn render_bar(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let folder = name_of(Some(&self.tree.root)).to_owned();
        let folder = div()
            .debug_selector(|| format!("folder:{folder}"))
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .child(folder);
        let bar = div().h(HEIGHT).flex_none().flex().items_center().gap(px(14.0)).px(px(14.0));
        let bar = bar.border_b_1().border_color(rgb(theme.border)).child(folder);
        bar.child(self.render_starting(cx))
    }
}
