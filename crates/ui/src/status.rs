//! The status bar at the bottom of the window. It only informs: what the user has to act on is a line above it, see `notice`.

use crate::document::name_of;
use crate::editor::Editor;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, Div, div, prelude::*, px, rgb};
use std::path::Path;

impl Workspace {
    pub(crate) fn render_status(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let bar = div().h(px(30.0)).flex_none().flex().items_center().gap(px(18.0)).px_4().border_t_1();
        let bar = bar.border_color(rgb(theme.border)).text_color(rgb(theme.faint_text)).text_size(px(12.0));
        let part = |name, text: String| div().debug_selector(|| format!("{name}:{text}")).child(text).flex_none();
        let renaming = self.renaming.as_ref().map(|name| part("work", format!("Renaming {name}…")));
        let starting = self.tools.starting().map(|names| part("work", format!("Starting {names}…")));
        let work = [starting, renaming].into_iter().flatten();
        let Some(editor) = self.editor() else { return bar.children(work) };
        let editor = editor.read(cx);
        // If there is little room, the start of the path is cut, because the name of the file is at its end.
        let path = part("path", self.path_to_show(editor)).flex_1().min_w_0();
        bar.child(path.whitespace_nowrap().overflow_hidden().text_ellipsis_start())
            .children(work)
            .child(part("caret", editor.caret_position()))
            .child(part("ending", editor.line_ending().into()))
    }

    /// The path from the open folder on, such as `project / src / main.rs`.
    fn path_to_show(&self, editor: &Editor) -> String {
        let path = editor.document.path();
        let root = &self.tree.root;
        let Some(inside) = path.and_then(|path| Path::new(path).strip_prefix(root).ok()) else {
            return path.unwrap_or(name_of(None)).into(); // Not saved yet, or in another folder.
        };
        let names = inside.iter().map(|name| name.to_string_lossy());
        std::iter::once(name_of(Some(root)).into()).chain(names).collect::<Vec<_>>().join(" / ")
    }
}

impl Editor {
    /// The line and the column of the newest caret, such as `9:28`. Both count from one, as in the messages of compilers.
    fn caret_position(&self) -> String {
        let point = self.document.point(self.lead().head).expect("carets are in the document");
        format!("{}:{}", point.line + 1, point.utf16 + 1)
    }

    /// What Enter puts at the end of a line.
    fn line_ending(&self) -> &'static str {
        match self.document.with_line_endings("\n").as_str() {
            "\r\n" => "CRLF",
            "\r" => "CR",
            _ => "LF",
        }
    }
}
