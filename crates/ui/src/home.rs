//! Home: what a window without a folder shows, and how one gets there.
//!
//! It has a button for any folder of the computer, one for a new project and one for a clone, and below them the list of `folders.rs`,
//! which is open for as long as Home is. That is the first start, after "Close project", and if the last folder is gone or another window
//! has it. Nothing in a listed folder runs.

use crate::button::button;
use crate::folders::Next;
use crate::go_to::Purpose;
use crate::keys;
use crate::picker::LOW;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, Div, FocusHandle, Pixels, Window, div, prelude::*, px, relative, rgb};

impl Workspace {
    pub(crate) fn is_home(&self) -> bool {
        self.picking.as_ref().is_some_and(|open| open.purpose == Purpose::Home)
    }

    /// Shows Home in a window without a folder. The keyboard goes to the field.
    pub(crate) fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_home() {
            self.open_folders(Purpose::Home, window, cx);
        }
    }

    /// Takes Home away, because a folder opens.
    pub(crate) fn leave_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_home() {
            self.close_picker(window, cx);
        }
    }

    /// What has the keyboard on Home, or `None` if there is no folder to look for.
    pub(crate) fn home_field(&self, cx: &Context<Self>) -> Option<FocusHandle> {
        let open = self.picking.as_ref().filter(|open| open.purpose == Purpose::Home)?;
        let is_empty = self.recent.as_ref().is_some_and(Vec::is_empty);
        (!is_empty).then(|| open.view.read(cx).field.read(cx).focus.clone())
    }

    /// The height that notices leave to Home: for the button, the field, a folder, and what is said about it if the window is not low.
    pub(crate) fn least_home(&self, window: &Window) -> Pixels {
        match self.is_home() {
            false => px(0.0),
            true if window.viewport_size().height < LOW => px(140.0),
            true => px(250.0),
        }
    }

    /// Closes the open folder, after the questions that closing the window asks, and shows Home.
    pub(crate) fn close_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_for(Next::Home, window, cx);
    }

    pub(crate) fn render_home(&self, cx: &mut Context<Self>) -> Div {
        let faint = rgb(theme(cx).faint_text);
        let open = button("open", "Open…", cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.choose_folder(false, window, cx)));
        let new = button("new project", "New project…", cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.ask_for_project(window, cx)));
        let clone = button("clone", "Clone…", cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.ask_for_clone(window, cx)));
        let hint = |hint: String| div().debug_selector(|| format!("hint:{hint}")).text_color(faint).child(hint);
        // The folder that the user has chosen, or that of the last time, which comes unless the user does something here.
        let opening =
            self.opening.as_ref().or(self.place.looking_for.as_ref()).map(|folder| hint(format!("Opening {folder}…")));
        let list = self.home_field(cx).and(self.picking.as_ref()).map(|open| open.view.clone());
        let is_empty = list.is_none();
        let first = div().flex_none().flex().items_center().gap_3().child(open).child(new).child(clone);
        let home = div()
            .key_context(keys::HOME)
            .size_full()
            .max_w(px(584.0))
            .px_3()
            .pb_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().h(relative(0.1))) // It gives way in a low window.
            .child(first.children(opening.map(|opening| opening.min_w_0().truncate())))
            .children(list)
            .when(is_empty, |home| home.child(hint("The folders that you open will be listed here.".into())));
        // It does not count for the height of what is around it. Otherwise a long list would make that higher than the window.
        div().absolute().size_full().flex().justify_center().child(home)
    }
}
