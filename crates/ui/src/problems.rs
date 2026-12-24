//! The problems that tools find in the code: a wavy line under the text, and a panel with all of them.
//!
//! A tool says which problems a file has, as places in the text that it knows. By then the user may have typed on. So an open
//! document has a [`Mark`] for each of its problems, which moves along with every edit until the tool reports again. `drawing` draws
//! the marks. What the tools said last is kept too, because a file without a tab has no marks.

use crate::document::name_of;
use crate::editor::Editor;
use crate::keys::{
    self, HidePanel, LeavePanel, NextProblem, OpenSelected, PreviousProblem, ProblemsPanel, SelectAbove, SelectBelow,
};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, Role, ScrollStrategy, Stateful,
    UniformListScrollHandle, Window, div, prelude::*, px, rgb, transparent_black, uniform_list,
};
use protocol::{Diagnostic, Severity};
use std::{collections::BTreeMap, ops::Range, path::Path, rc::Rc};
use text::{Buffer, Change, Edit, Point};

pub(crate) struct Problems {
    pub is_shown: bool,
    /// What each tool said last about a file, by the path of the file and the name of the tool. There are no empty lists.
    found: BTreeMap<String, BTreeMap<String, Vec<Rc<Diagnostic>>>>,
    /// The line of the panel that the keyboard works on. After a problem is solved, that is the next one.
    chosen: usize,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl Problems {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            found: BTreeMap::new(),
            chosen: 0,
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
        }
    }
}

/// A problem in an open document.
pub(crate) struct Mark {
    tool: String,
    pub found: Rc<Diagnostic>,
    /// The bytes it is about, in the text as it is now. While it is gone, these are the bytes that took the place of the deleted text.
    pub range: Range<usize>,
    /// If its text was deleted: that text, and where in all that was deleted there it was. The tool may say nothing new when Undo
    /// brings it back.
    gone: Option<(Range<usize>, String)>,
}

impl Mark {
    /// Returns `None` if the text has no such place.
    fn new(tool: &str, found: &Rc<Diagnostic>, text: &Buffer) -> Option<Self> {
        let start = text.offset(found.start)?;
        // For some tools, a problem in the last line ends in the line after it.
        let end = text.offset(found.end).unwrap_or(text.len());
        Some(Self { tool: tool.into(), found: found.clone(), range: start..end, gone: None })
    }

    pub fn is_visible(&self) -> bool {
        self.gone.is_none()
    }

    /// Moves along with some edits, which are sorted. Returns false if it has no place any more.
    pub fn follow(&mut self, change: &Change) -> bool {
        let Range { start, end } = self.range;
        let edits = &change.edits;
        let is_gone = self.gone.is_some();
        let Some(index) = edits.iter().position(|edit| edit.range.start <= start && end <= edit.range.end) else {
            // What is typed right beside a problem does not belong to it, but to what took its place it does.
            self.range = moved(start, edits, !is_gone)..moved(end, edits, is_gone);
            return true;
        };
        let edit = &edits[index];
        let place = moved(edit.range.start, edits, false);
        let inserted = &edit.insert;
        let is_same_place = edit.range == self.range;
        self.range = place..place + inserted.len();
        let before = start - edit.range.start;
        match self.gone.take() {
            None => {
                let inside = before..end - edit.range.start;
                let text = change.removed[index][inside.clone()].into();
                self.gone = Some((inside, text));
            }
            Some((inside, text)) if is_same_place && inserted.get(inside.clone()) == Some(&text) => {
                self.range = place + inside.start..place + inside.end;
            }
            // More was deleted around it, such as by holding Backspace.
            Some((inside, text)) if start == end && inserted.is_empty() => {
                self.gone = Some((inside.start + before..inside.end + before, text));
            }
            Some(_) => return false,
        }
        true
    }
}

/// Where a place is after some edits, which are sorted. What is inserted right there is before it only if it `goes_behind`.
fn moved(place: usize, edits: &[Edit], goes_behind: bool) -> usize {
    let (mut added, mut removed) = (0, 0);
    for Edit { range, insert } in edits.iter().take_while(|edit| edit.range.start <= place) {
        let is_at_start = range.start == place;
        if range.end > place {
            // Its text is replaced.
            let kept = if goes_behind && !is_at_start { insert.len() } else { 0 };
            return range.start + added - removed + kept;
        }
        if !is_at_start || goes_behind {
            added += insert.len();
            removed += range.len();
        }
    }
    place + added - removed
}

/// A line of the panel.
struct Row {
    path: Rc<str>,
    place: Point,
    found: Rc<Diagnostic>,
}

/// What the tools say.
impl Workspace {
    pub(crate) fn problems_were_found(
        &mut self,
        tool: String,
        path: String,
        items: Vec<Diagnostic>,
        cx: &mut Context<Self>,
    ) {
        let file = self.problems.found.entry(path.clone()).or_default();
        file.insert(tool.clone(), items.into_iter().map(Rc::new).collect());
        file.retain(|_, found| !found.is_empty());
        if file.is_empty() {
            self.problems.found.remove(&path);
        }
        if let Some(index) = self.position(&path, cx) {
            let editor = self.editors[index].clone();
            self.mark_problems(&editor, Some(&tool), cx);
        }
        cx.notify();
    }

    /// Marks in a document what was found in its file by one tool, or by all.
    pub(crate) fn mark_problems(&self, editor: &Entity<Editor>, only: Option<&str>, cx: &mut Context<Self>) {
        let is_meant = |tool: &str| only.is_none_or(|only| only == tool);
        editor.update(cx, |editor, cx| {
            editor.marks.retain(|mark| !is_meant(&mark.tool));
            let file = editor.document.path().and_then(|path| self.problems.found.get(path));
            for (tool, found) in file.into_iter().flatten().filter(|(tool, _)| is_meant(tool)) {
                editor.marks.extend(found.iter().filter_map(|found| Mark::new(tool, found, &editor.document)));
            }
            cx.notify();
        });
    }

    pub(crate) fn forget_problems(&mut self, cx: &mut Context<Self>) {
        self.problems.found.clear();
        for editor in &self.editors {
            editor.update(cx, |editor, _| editor.marks.clear());
        }
    }

    /// All problems, file by file and from top to bottom.
    fn problem_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        for (path, by_tool) in &self.problems.found {
            let start = rows.len();
            let path: Rc<str> = path.as_str().into();
            let mut add = |place, found: &Rc<Diagnostic>| {
                rows.push(Row { path: path.clone(), place, found: found.clone() });
            };
            if let Some(index) = self.position(&path, cx) {
                let Editor { document, marks, .. } = self.editors[index].read(cx);
                for mark in marks.iter().filter(|mark| mark.is_visible()) {
                    add(document.point(mark.range.start).expect("marks are in the document"), &mark.found);
                }
            } else {
                by_tool.values().flatten().for_each(|found| add(found.start, found));
            }
            rows[start..].sort_by_key(|row| row.place);
        }
        rows
    }
}

/// Going from one problem to the next in the document in front.
impl Workspace {
    pub(crate) fn next_problem(&mut self, _: &NextProblem, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_problem(|starts, caret| starts.iter().find(|start| **start > caret).or(starts.first()), window, cx);
    }

    pub(crate) fn previous_problem(&mut self, _: &PreviousProblem, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_problem(|starts, caret| starts.iter().rfind(|start| **start < caret).or(starts.last()), window, cx);
    }

    /// `choose` gets where the problems start, from top to bottom, and where the caret is.
    fn go_to_problem(
        &mut self,
        choose: impl FnOnce(&[usize], usize) -> Option<&usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor().cloned() else { return };
        editor.update(cx, |editor, cx| {
            let visible = editor.marks.iter().filter(|mark| mark.is_visible());
            let mut starts: Vec<_> = visible.map(|mark| mark.range.start).collect();
            starts.sort();
            if let Some(&start) = choose(&starts, editor.lead().head) {
                editor.go_to(start, cx);
            }
        });
        self.focus_document(window, cx);
    }
}

/// The panel.
impl Workspace {
    /// Shows the panel and gives it the keyboard, or hides it if it has that already.
    pub(crate) fn problems_panel(&mut self, _: &ProblemsPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.problems.focus.is_focused(window) {
            self.hide_problems(&HidePanel, window, cx);
        } else if self.store.is_some() {
            self.problems.is_shown = true;
            window.focus(&self.problems.focus, cx);
            cx.notify();
        }
    }

    fn hide_problems(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.problems.is_shown = false;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn leave_problems(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }

    fn problem_above(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_problem(self.problems.chosen.saturating_sub(1), cx);
    }

    fn problem_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.problem_rows(cx).len().saturating_sub(1);
        self.choose_problem((self.problems.chosen + 1).min(last), cx);
    }

    fn choose_problem(&mut self, index: usize, cx: &mut Context<Self>) {
        self.problems.chosen = index;
        self.problems.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open_problem(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.problem_rows(cx);
        // The list may have become shorter since the last drawing.
        if let Some(Row { path, place, .. }) = rows.get(self.problems.chosen).or(rows.last()) {
            self.open_file(path.to_string(), Some(*place), window, cx);
        }
    }

    pub(crate) fn render_problems(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let rows = self.problem_rows(cx);
        let count = rows.len();
        self.problems.chosen = self.problems.chosen.min(count.saturating_sub(1));
        let title = div().font_weight(FontWeight::SEMIBOLD).child("Problems");
        let number = div().debug_selector(|| format!("problems:{count}")).text_color(rgb(theme(cx).faint_text));
        let lines = cx.processor(move |workspace, range: Range<usize>, window, cx| {
            range.map(|index| workspace.render_problem(index, &rows[index], window, cx)).collect()
        });
        let list = div()
            .id("problems list")
            .role(Role::ListBox)
            .aria_label("Problems")
            .key_context(keys::PROBLEMS)
            .track_focus(&self.problems.focus)
            .on_action(cx.listener(Self::hide_problems))
            .on_action(cx.listener(Self::leave_problems))
            .on_action(cx.listener(Self::problem_above))
            .on_action(cx.listener(Self::problem_below))
            .on_action(cx.listener(Self::open_problem))
            .flex_1()
            .min_h_0()
            .px_2()
            .pb_1()
            .child(uniform_list("problem rows", count, lines).size_full().track_scroll(&self.problems.scroll));
        let title = div().flex().gap_2().child(title).child(number.child(count.to_string()));
        self.render_lower_panel(title, list, window, cx)
    }

    fn render_problem(&self, index: usize, row: &Row, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = theme(cx);
        let Diagnostic { severity, message, source, .. } = &*row.found;
        let how_bad = match severity {
            Severity::Error => "Error",
            Severity::Warning => "Warning",
            Severity::Info => "Info",
            Severity::Hint => "Hint",
        };
        let message = message.split_whitespace().collect::<Vec<_>>().join(" "); // It has only one line here.
        let inside = Path::new(&*row.path).strip_prefix(&self.tree.root);
        let file = inside.map_or(name_of(Some(&row.path)).into(), |path| path.display().to_string());
        let place = format!("{file}:{}", row.place.line + 1);
        let is_chosen = index == self.problems.chosen;
        let has_keyboard = is_chosen && self.problems.focus.is_focused(window);
        div()
            .id(index)
            .debug_selector(|| format!("problem:{how_bad}:{message}:{source}:{place}"))
            .role(Role::ListBoxOption)
            .aria_label(format!("{how_bad}: {message}, {source}, {place}"))
            .aria_selected(is_chosen)
            .w_full()
            .h(px(26.0))
            .px_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(|row| row.bg(rgb(theme.hover)))
            .when(is_chosen, |row| row.bg(rgb(theme.chosen)))
            .when(has_keyboard, |row| row.border_color(rgb(theme.accent)))
            .child(div().w(px(56.0)).flex_none().text_color(rgb(theme.severity(*severity))).child(how_bad))
            .child(div().min_w_0().truncate().child(message))
            .child(
                div()
                    .debug_selector(|| "place of a problem".into())
                    .flex_none()
                    .text_color(rgb(theme.faint_text))
                    .child(format!("{source}  {place}")),
            )
            .on_click(cx.listener(move |workspace, _: &ClickEvent, window, cx| {
                workspace.choose_problem(index, cx);
                workspace.open_problem(&OpenSelected, window, cx);
            }))
    }
}
