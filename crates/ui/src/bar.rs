//! The bar on top of the window: the name of the open folder, the branch it is on, and at its right end what starts and stops a program.

use crate::document::name_of;
use crate::font::with_keycaps;
use crate::git::Status;
use crate::icon::{BRANCH, icon};
use crate::starting::FIRST;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, Div, FontWeight, Pixels, div, prelude::*, px, rgb};

const HEIGHT: Pixels = px(32.0);

impl Workspace {
    pub(crate) fn render_bar(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let shrink = if self.debugger.is_testing { FIRST } else { 1.0 };
        let folder = name_of(Some(&self.tree.root)).to_owned();
        let folder = div()
            .debug_selector(|| format!("folder:{folder}"))
            .min_w_0()
            .flex_shrink(shrink)
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .child(with_keycaps(folder));
        let branch =
            self.git.status.as_ref().and_then(|status| status.as_ref().ok()).map(|Status { branch, .. }| {
                let name = div().debug_selector(|| format!("branch:{branch}")).min_w_0().truncate();
                let sign = icon(BRANCH, px(14.0), theme.faint_text);
                div()
                    .min_w_0()
                    .flex_shrink(shrink)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(rgb(theme.faint_text))
                    .child(sign)
                    .child(name.child(with_keycaps(branch.clone())))
            });
        let bar = div().h(HEIGHT).flex_none().flex().items_center().gap(px(14.0)).px(px(14.0));
        bar.border_b_1().border_color(rgb(theme.border)).child(folder).children(branch).child(self.render_starting(cx))
    }
}
