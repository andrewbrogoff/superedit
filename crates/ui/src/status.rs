//! The status bar at the bottom of the window. It only informs, except for the buttons for soft wrap and the theme. What the user has to
//! act on is a line above it, see `notice`.

use crate::button::sign_button;
use crate::document::name_of;
use crate::editor::Editor;
use crate::font::with_keycaps;
use crate::state_file;
use crate::text_size::size_news;
use crate::theme::{Choice, FILE, choice, choose, theme};
use crate::workspace::Workspace;
use crate::wrap::{self, Chosen};
use gpui::{App, Context, Div, Role, Stateful, div, prelude::*, px, rgb};
use std::path::Path;
use text::Point;

/// The debugger does not say why. It may still find one when the program has loaded more.
const REFUSED: &str = "The debugger has no place for this breakpoint yet";

const NOT_KEPT: &str = "The next start will not know your choice, because it could not be kept";

impl Workspace {
    pub(crate) fn render_status(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let bar = div().h(px(30.0)).flex_none().flex().items_center().gap(px(18.0)).px_4().border_t_1();
        let bar = bar.border_color(rgb(theme.border)).text_color(rgb(theme.faint_text)).text_size(px(12.0));
        let part = |name, text: String| {
            div().debug_selector(|| format!("{name}:{text}")).child(with_keycaps(text)).flex_none()
        };
        // Cut when nothing is left of the path.
        let news = |name, text| part(name, text).flex_shrink(1.0).min_w_0().truncate();
        let editor = self.editor().map(|editor| editor.read(cx));
        // If there is little room, the start of the path is cut, because the name of the file is at its end.
        let path = part("path", editor.map_or(String::new(), |editor| self.path_to_show(editor))).flex_1().min_w_0();
        let starting = self.tools.starting().map(|names| news("work", format!("Loading {names}…")));
        let renaming = self.renaming.as_ref().map(|name| news("work", format!("Renaming {name}…")));
        let trashing = self.slow_trash(cx).map(|name| news("work", format!("Moving {name} to the trash…")));
        // While its panel is shown, that says it.
        let history = self.history.changing.clone().filter(|_| !self.history.is_shown).map(|text| news("work", text));
        let is_refused = |editor: &&Editor| editor.refused_breakpoints().contains(&editor.line_of(editor.lead().head));
        let refused = editor.filter(is_refused).map(|_| news("breakpoint", REFUSED.into()));
        let ending = editor.map(|editor| wrap::ending(editor.document.path()));
        let Choice { theme, mode } = choice(cx);
        bar.child(path.whitespace_nowrap().overflow_hidden().text_ellipsis_start())
            .children(starting)
            .children(renaming)
            .children(trashing)
            .children(history)
            .children([&self.git.work, &self.git.remote].into_iter().flatten().map(|work| news("work", work.news(cx))))
            .children(self.commit.made.clone().map(|text| news("work", text)))
            .children(refused)
            .children(self.found_news().map(|(text, label)| {
                let line = news("found", text).id("found line");
                line.when_some(label, |line, label| line.role(Role::Status).aria_label(label))
            }))
            .children(size_news(cx).map(|size| part("size", size)))
            .children(editor.map(|editor| part("caret", editor.caret_position())))
            .children(editor.map(|editor| part("ending", editor.line_ending().into())))
            .children(ending.map(|ending| wrap_button(&ending, cx)))
            .child(choice_button("theme", "Theme", format!("{theme:?}"), Choice::with_next_theme, cx))
            .child(choice_button("mode", "Mode", format!("{mode:?}"), Choice::with_next_mode, cx))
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

/// A button that shows whether the lines of such files are wrapped, and changes that for all of them.
fn wrap_button(ending: &str, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let (state, label) = if wrap::is_wrapped(ending, cx) { ("On", "Wrap") } else { ("Off", "No wrap") };
    let files = if ending.is_empty() { "files without an ending".into() } else { format!(".{ending} files") };
    bar_button("wrap", format!("Soft wrap in {files}: {state}"), label.into(), cx).on_click(cx.listener(
        |workspace, _, _, cx| {
            // Not known before the click, because a quick second one comes before the button is drawn again.
            let Some(editor) = workspace.editor() else { return };
            let ending = wrap::ending(editor.read(cx).document.path());
            let wraps = !wrap::is_wrapped(&ending, cx);
            cx.default_global::<Chosen>().set(ending.clone(), wraps);
            cx.refresh_windows();
            // Another window may have chosen something for other files.
            let keep = move |kept: &mut Chosen| kept.set(ending, wraps);
            workspace.keep(NOT_KEPT, move |state_dir| state_file::change(state_dir, wrap::FILE, keep), cx);
        },
    ))
}

fn bar_button(id: &'static str, name: String, label: String, cx: &App) -> Stateful<Div> {
    // All names fit into this, so the button does not move away from the mouse when it shows another one.
    sign_button(id, name, None, label, false, cx).min_w(px(56.0)).h(px(22.0)).rounded_md()
}

/// A button that shows what is chosen, and goes on to the next one.
fn choice_button(
    id: &'static str,
    what: &str,
    chosen: String,
    next: fn(Choice) -> Choice,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    bar_button(id, format!("{what}: {chosen}"), chosen, cx).on_click(cx.listener(move |workspace, _, _, cx| {
        // Not known before the click, because a quick second one comes before the button is drawn again.
        let before = choice(cx);
        let next = next(before);
        choose(next, cx);
        // Another window may have changed the other one.
        let keep = move |kept: &mut Choice| {
            if next.theme != before.theme {
                kept.theme = next.theme;
            }
            if next.mode != before.mode {
                kept.mode = next.mode;
            }
        };
        workspace.keep(NOT_KEPT, move |state_dir| state_file::change(state_dir, FILE, keep), cx);
    }))
}

impl Editor {
    /// The line and the column of the newest caret, such as `9:28`. Both count from one, as in the messages of compilers.
    fn caret_position(&self) -> String {
        let caret = self.lead().head;
        let line = self.document.point(caret).expect("carets are in the document").line;
        let start = self.document.offset(Point { line, utf16: 0 }).expect("the line of the caret exists");
        let before = self.document.slice(start..caret).expect("both ends are between characters");
        format!("{}:{}", line + 1, before.chars().count() + 1)
    }

    /// The place of such a line and column, or the nearest one.
    pub(crate) fn shown_place(&self, line: usize, column: usize) -> usize {
        let line = self.whole_line(line.clamp(1, self.document.line_count()) as u32 - 1);
        let text = self.document.slice(line.clone()).expect("the line is in the document");
        let before = text.trim_end_matches(['\r', '\n']).chars().take(column.saturating_sub(1));
        line.start + before.map(char::len_utf8).sum::<usize>()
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
