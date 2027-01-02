//! The bar on top of the window: the button for all commands, the name of the open folder, the branch it is on, and at its right end
//! what starts and stops a program.

use crate::button::{quiet_sign_button, sign_button};
use crate::document::name_of;
use crate::font::with_keycaps;
use crate::git::Status;
use crate::icon::{ARROW_DOWN, BRANCH, COMMANDS, icon};
use crate::keys::{AllCommands, ChooseBranch, RecentFolders};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, Div, FontWeight, MouseButton, Pixels, div, prelude::*, px, rgb};

const HEIGHT: Pixels = px(32.0);

impl Workspace {
    pub(crate) fn render_bar(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let shrink = self.shrink_of_names();
        let commands = icon(COMMANDS, px(16.0), theme.faint_text);
        let commands = sign_button("commands", "All commands", Some(&AllCommands), commands, false, cx)
            .size(px(24.0))
            .mx(px(-6.0)) // The sign stands above those of the panels.
            .rounded_md()
            .on_mouse_down(MouseButton::Left, cx.listener(|workspace, _, _, _| workspace.keep_popup()))
            .on_click(cx.listener(|workspace, _, window, cx| {
                workspace.close_picker(window, cx); // Another box can be open.
                workspace.all_commands(&AllCommands, window, cx);
            }));
        let folder = name_of(Some(&self.tree.root)).to_owned();
        let name = div().debug_selector(|| format!("folder:{folder}")).min_w_0().truncate();
        let name = name.font_weight(FontWeight::SEMIBOLD).child(with_keycaps(folder));
        // It says that there is a list to open.
        let sign = icon(ARROW_DOWN, px(12.0), theme.faint_text);
        let sign = div().debug_selector(|| "arrow beside the folder".into()).flex_none().child(sign);
        let name = div().min_w_0().flex().items_center().gap(px(5.0)).child(name).child(sign);
        let hint = "Open another folder, or close this one";
        let folder = sign_button("folder", hint, Some(&RecentFolders), name, false, cx)
            .h(px(24.0))
            .px_2()
            .mx(px(-8.0)) // The name stands where the bar begins, and the gap to the branch is as wide as the others.
            .min_w_0()
            .flex_shrink(shrink)
            .rounded_md()
            .on_click(cx.listener(|workspace, _, window, cx| workspace.recent_folders(&RecentFolders, window, cx)));
        let branch =
            self.git.status.as_ref().and_then(|status| status.as_ref().ok()).map(|Status { branch, .. }| {
                let name = div().debug_selector(|| format!("branch:{branch}")).min_w_0().truncate();
                let sign = div().min_w_0().flex().items_center().gap(px(5.0)).text_color(rgb(theme.faint_text));
                let sign = sign.child(icon(BRANCH, px(14.0), theme.faint_text));
                let sign = sign.child(name.child(with_keycaps(branch.clone())));
                let hint = format!("Branch: {branch}");
                let button = match self.picking {
                    Some(_) => quiet_sign_button("branch", hint, sign, false, cx),
                    None => sign_button("branch", hint, Some(&ChooseBranch), sign, false, cx),
                };
                button
                    .h(px(24.0))
                    .px_2()
                    .mx(px(-8.0)) // The name keeps its distance from the others.
                    .min_w_0()
                    .flex_shrink(shrink)
                    .rounded_md()
                    .on_click(
                        cx.listener(|workspace, _, window, cx| workspace.choose_branch(&ChooseBranch, window, cx)),
                    )
            });
        let bar = div().h(HEIGHT).flex_none().flex().items_center().gap(px(14.0)).px(px(14.0)).child(commands);
        bar.border_b_1().border_color(rgb(theme.border)).child(folder).children(branch).child(self.render_starting(cx))
    }
}
