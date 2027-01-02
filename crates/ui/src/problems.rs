//! The problems that tools find in the code: a wavy line under the text, the message at that place, and a panel with all of them.
//!
//! A tool says which problems a file has, as places in the text that it knows. By then the user may have typed on. So an open
//! document has a [`Mark`] for each of its problems, which moves along with every edit until the tool reports again. `drawing` draws
//! the marks. What the tools said last is kept too, because a file without a tab has no marks.

use crate::backend::Asked;
use crate::button::{button, choosable, line_id};
use crate::documentation::Known;
use crate::editor::Editor;
use crate::font::with_keycaps;
use crate::keys::{
    self, HidePanel, LeavePanel, NextProblem, OpenSelected, PreviousProblem, ProblemsPanel, SelectAbove, SelectBelow,
    ShowFixes, ShowProblem,
};
use crate::popup::{Content, Popup};
use crate::theme::theme;
use crate::tools::start_again_button;
use crate::workspace::{Goal, Workspace};
use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, ListAlignment, ListState, MouseDownEvent, Role,
    Stateful, Window, div, list, prelude::*, px, relative, rgb, transparent_black,
};
use protocol::{Diagnostic, Request, Severity, UncheckedTypes};
use std::{collections::BTreeMap, ops::Range, rc::Rc};
use text::{Buffer, Edit, Point};

pub(crate) struct Problems {
    pub is_shown: bool,
    /// What each tool said last about a file, by the path of the file and the name of the tool. There are no empty lists.
    found: BTreeMap<String, BTreeMap<String, Vec<Rc<Diagnostic>>>>,
    /// The line of the panel that the keyboard works on. After a problem is solved, that is the next one.
    chosen: usize,
    /// The problem that was chosen when the mouse went down on the button for its fixes.
    pressed: Option<Row>,
    focus: FocusHandle,
    /// The lines that were drawn last. How high each one is depends on its message.
    rows: Rc<Vec<Row>>,
    scroll: ListState,
}

impl Problems {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            found: BTreeMap::new(),
            chosen: 0,
            pressed: None,
            focus: cx.focus_handle().tab_stop(true),
            rows: Rc::default(),
            // Enough beyond the edge that the next line is known when the keyboard goes there.
            scroll: ListState::new(0, ListAlignment::Top, px(100.0)),
        }
    }
}

/// A problem in an open document. It is gone as soon as its text is replaced, also if Undo brings that back. The tool reports again
/// after the edit, and says it once more if it is still there.
pub(crate) struct Mark {
    tool: String,
    pub found: Rc<Diagnostic>,
    /// The bytes it is about, in the text as it is now.
    pub range: Range<usize>,
}

impl Mark {
    /// Returns `None` if the text has no such place.
    fn new(tool: &str, found: &Rc<Diagnostic>, text: &Buffer) -> Option<Self> {
        let start = text.offset(found.start)?;
        // For some tools, a problem in the last line ends in the line after it.
        let end = text.offset(found.end).unwrap_or(text.len());
        Some(Self { tool: tool.into(), found: found.clone(), range: start..end })
    }

    /// See [`follow`].
    pub fn follow(&mut self, edits: &[Edit]) -> bool {
        follow(&mut self.range, edits)
    }
}

/// Moves a marked part of the text along with some edits, which are sorted. Returns false if one of them replaced it.
pub(crate) fn follow(range: &mut Range<usize>, edits: &[Edit]) -> bool {
    let Range { start, end } = *range;
    // What is typed right beside it does not belong to it.
    *range = moved(start, edits, true)..moved(end, edits, false);
    !edits.iter().any(|edit| edit.range.start <= start && end <= edit.range.end)
}

/// Where a place is after some edits, which are sorted. What is inserted right there is before it only if it `goes_behind`.
pub(crate) fn moved(place: usize, edits: &[Edit], goes_behind: bool) -> usize {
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
#[derive(PartialEq)]
struct Row {
    path: Rc<str>,
    place: Point,
    found: Rc<Diagnostic>,
}

impl Row {
    /// From top to bottom. At one place, the order must not depend on which tool reported last, or the list would jump.
    fn order(&self) -> (Point, u8, &str, &str) {
        (self.place, self.found.severity as u8, &self.found.source, &self.found.message)
    }
}

/// What the tools say.
impl Workspace {
    pub(crate) fn problems_were_found(
        &mut self,
        tool: String,
        path: String,
        version: Option<u64>,
        items: Vec<Diagnostic>,
        unchecked_types: Option<UncheckedTypes>,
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
            editor.update(cx, |editor, _| {
                if tool == "tsc" {
                    editor.unchecked_types = unchecked_types;
                }
                editor.reported.insert(tool, version);
            });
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
            editor.update(cx, |editor, _| editor.forget_problems());
        }
    }

    /// The problems of all files, file by file and from top to bottom. Hints are left out: a tool can have hundreds, and none has
    /// to be solved.
    fn problem_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        for (path, by_tool) in &self.problems.found {
            let start = rows.len();
            let path: Rc<str> = path.as_str().into();
            let mut add = |place, found: &Rc<Diagnostic>| {
                if found.severity != Severity::Hint {
                    rows.push(Row { path: path.clone(), place, found: found.clone() });
                }
            };
            if let Some(index) = self.position(&path, cx) {
                let Editor { document, marks, .. } = self.editors[index].read(cx);
                for mark in marks {
                    add(document.point(mark.range.start).expect("marks are in the document"), &mark.found);
                }
            } else {
                by_tool.values().flatten().for_each(|found| add(found.start, found));
            }
            rows[start..].sort_by(|a, b| a.order().cmp(&b.order()));
        }
        rows
    }
}

/// Going from one problem to the next in the document in front. As long as it has errors, only those count, and so on.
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
            let how_bad = |mark: &Mark| mark.found.severity as u8;
            let worst = editor.marks.iter().map(how_bad).min();
            let marks = editor.marks.iter().filter(|mark| Some(how_bad(mark)) == worst);
            let mut starts: Vec<_> = marks.map(|mark| mark.range.start).collect();
            starts.sort();
            if let Some(&start) = choose(&starts, editor.lead().head) {
                editor.go_to(start, cx);
            }
        });
        self.focus_document(window, cx);
    }
}

fn how_bad(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "Error",
        Severity::Warning => "Warning",
        Severity::Info => "Info",
        Severity::Hint => "Hint",
    }
}

/// The tool and its own name for the rule, such as `Ruff F401`.
fn found_by(found: &Diagnostic) -> String {
    let Diagnostic { source, code, .. } = found;
    code.as_ref().map_or_else(|| source.clone(), |code| format!("{source} {code}"))
}

/// Some problems, one below the other, each with everything that the tool says about it.
pub(crate) fn messages(found: &[Rc<Diagnostic>], cx: &App) -> Div {
    let theme = theme(cx);
    let message = |found: &Rc<Diagnostic>| {
        let Diagnostic { severity, message, .. } = &**found;
        let tool = found_by(found);
        let tool = div().debug_selector(|| format!("found by:{tool}")).text_color(rgb(theme.faint_text)).child(tool);
        let kind = div().text_color(rgb(theme.severity(*severity))).child(how_bad(*severity));
        let kind = div().flex().gap_2().child(kind).child(tool);
        div().debug_selector(|| format!("message at its place:{message}")).child(kind).child(message.clone())
    };
    div().flex().flex_col().gap_2().children(found.iter().map(message))
}

impl Editor {
    /// Forgets what the tools have said about the document.
    pub(crate) fn forget_problems(&mut self) {
        self.marks.clear();
        self.reported.clear();
        self.unchecked_types = None;
    }

    /// The problems that a caret is in or beside.
    pub(crate) fn problems_at(&self, caret: usize) -> Vec<Rc<Diagnostic>> {
        let touches = |mark: &&Mark| mark.range.start <= caret && caret <= mark.range.end;
        self.marks.iter().filter(touches).map(|mark| mark.found.clone()).collect()
    }
}

impl Workspace {
    /// Shows the messages at the caret.
    pub(crate) fn show_problem(&mut self, _: &ShowProblem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx)) else { return };
        let Some(editor) = self.editor() else { return };
        let caret = spot.selection.head;
        let found = editor.read(cx).problems_at(caret);
        if found.is_empty() {
            return self.note(spot, "There is no problem here.".into(), cx);
        }
        let known = Known { value: None, problems: found, documentation: None, by_mouse: false };
        self.popup = Some(Popup::new(spot, caret, Content::Known(known)));
        cx.notify();
    }
}

/// The panel.
impl Workspace {
    /// Shows the panel and gives it the keyboard, or hides it if it has that already.
    pub(crate) fn problems_panel(&mut self, _: &ProblemsPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.problems.focus.is_focused(window) {
            self.hide_problems(&HidePanel, window, cx);
        } else if self.store.is_some() {
            self.clear_place_below(window, cx);
            self.problems.is_shown = true;
            self.focus_panel(&self.problems.focus, window, cx);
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
        self.problems.scroll.scroll_to_reveal_item(index);
        cx.notify();
    }

    fn open_problem(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        self.open_chosen(Goal::Point, window, cx);
    }

    /// Goes to the chosen problem and asks there what can be done about it.
    fn fix_chosen(&mut self, _: &ShowFixes, window: &mut Window, cx: &mut Context<Self>) {
        self.open_chosen(Goal::Problem, window, cx);
    }

    fn open_chosen(&mut self, goal: fn(Point) -> Goal, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Row { path, place, .. }) = self.chosen_problem(cx) {
            self.open_file(path.to_string(), Some(goal(place)), window, cx);
        }
    }

    /// Whether the keyboard is in the list, and a problem is chosen there.
    pub(crate) fn is_at_problem(&self, keyboard: &FocusHandle, cx: &App) -> bool {
        self.problems.focus == *keyboard && self.chosen_problem(cx).is_some()
    }

    /// The list may have become shorter since the last drawing.
    fn chosen_problem(&self, cx: &App) -> Option<Row> {
        let mut rows = self.problem_rows(cx);
        let last = rows.len().checked_sub(1)?;
        Some(rows.swap_remove(self.problems.chosen.min(last)))
    }

    /// This is about the file in front, even when the list has problems in other files.
    fn unchecked_types(&self, cx: &App) -> Option<(String, UncheckedTypes)> {
        let editor = self.editor()?.read(cx);
        Some((editor.document.path()?.to_owned(), editor.unchecked_types.clone()?))
    }

    /// The words are also for screen readers.
    fn type_notice(&self, cx: &mut Context<Self>) -> Option<(String, Div)> {
        let (file, reason) = self.unchecked_types(cx)?;
        let unchecked = "JavaScript types were not checked.";
        let text = match &reason {
            UncheckedTypes::Create(_) => unchecked.to_owned(),
            UncheckedTypes::NoProject(_) if protocol::is_in_package(std::path::Path::new(&self.path_inside(&file))) => {
                unchecked.into()
            }
            UncheckedTypes::NoProject(_) => format!("{unchecked} Start this file with // @ts-check to check it alone."),
            UncheckedTypes::Configure(path) => format!(
                "{unchecked} Set \"checkJs\" to true in compilerOptions in {}, and remove \"noCheck\" if it is on.",
                self.path_inside(path)
            ),
            UncheckedTypes::Excluded(path) if path.ends_with("jsconfig.json") => {
                format!("{unchecked} Include this file in {}.", self.path_inside(path))
            }
            UncheckedTypes::Excluded(path) => format!(
                "{unchecked} Include this file in {} and set \"allowJs\" and \"checkJs\" to true in compilerOptions.",
                self.path_inside(path)
            ),
            UncheckedTypes::Directive => format!("{unchecked} Remove @ts-nocheck from this file to allow checks."),
            UncheckedTypes::Unresolved { .. } | UncheckedTypes::Unknown => {
                "Could not tell whether TypeScript checked JavaScript types.".into()
            }
        };
        let line = div()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .pb_1()
            .debug_selector(|| format!("types:{text}"))
            .child(div().min_w_0().child(text.clone()));
        let UncheckedTypes::Create(path) = reason else { return Some((text, line)) };
        let check = button("check types", "Check types…", cx).on_click(cx.listener(move |workspace, _, window, cx| {
            let question = format!("Add {}?", workspace.path_inside(&path));
            let detail = format!(
                "TypeScript then checks the JavaScript in its folder and below. Some of what it reports may not be a mistake. \
                 To undo this, delete the file. This will be in it:\n\n{}",
                protocol::JSCONFIG.trim_end()
            );
            let (file, path) = (file.clone(), path.clone());
            workspace.ask_user(&question, &detail, &["Add", "Cancel"], window, cx, move |workspace, answer, _, cx| {
                if answer == 0 {
                    let request = Request::CheckJavaScript { file, path: path.clone() };
                    workspace.ask(request, Asked::CheckJavaScript { path }, cx);
                }
            });
        }));
        Some((text, line.child(check)))
    }

    pub(crate) fn render_problems(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let rows = self.problem_rows(cx);
        let (count, scroll) = (rows.len(), &self.problems.scroll);
        if rows != *self.problems.rows {
            let top = scroll.logical_scroll_top();
            scroll.splice(0..scroll.item_count(), count);
            scroll.scroll_to(top);
            self.problems.rows = Rc::new(rows);
        }
        self.problems.chosen = self.problems.chosen.min(count.saturating_sub(1));
        let title = div().font_weight(FontWeight::SEMIBOLD).child("Problems");
        let number = div().debug_selector(|| format!("problems:{count}")).text_color(rgb(theme(cx).faint_text));
        let rows = self.problems.rows.clone();
        let line = cx.processor(move |workspace, index: usize, window, cx| {
            workspace.render_problem(index, &rows[index], window, cx).into_any_element()
        });
        let (mut words, notice) = self.type_notice(cx).unzip();
        let content = if count > 0 {
            list(self.problems.scroll.clone(), line).size_full().into_any_element()
        } else if notice.is_some() {
            div().into_any_element()
        } else {
            let answer = words.insert(self.what_was_reported(cx)).clone();
            let text = div().debug_selector(|| format!("no problems:{answer}")).text_color(rgb(theme(cx).faint_text));
            text.px_2().child(answer).into_any_element()
        };
        let label = words.map_or("Problems".into(), |words| format!("Problems: {words}"));
        let lines = div()
            .id("problems list")
            .role(Role::ListBox)
            .aria_label(label)
            .key_context(keys::PROBLEMS)
            .track_focus(&self.problems.focus)
            .on_action(cx.listener(Self::hide_problems))
            .on_action(cx.listener(Self::leave_problems))
            .on_action(cx.listener(Self::problem_above))
            .on_action(cx.listener(Self::problem_below))
            .on_action(cx.listener(Self::open_problem))
            .on_action(cx.listener(Self::fix_chosen))
            .flex_1()
            .min_h_0()
            .px_2()
            .pb_1()
            .child(content);
        let fix = (count > 0).then(|| {
            button("fix chosen", "Fix…", cx)
                .on_any_mouse_down(cx.listener(|workspace, _: &MouseDownEvent, _, cx| {
                    workspace.problems.pressed = workspace.chosen_problem(cx);
                }))
                .on_click(cx.listener(|workspace, click: &ClickEvent, window, cx| {
                    // While the button was held down, another problem can have taken the place of the chosen one.
                    let pressed = workspace.problems.pressed.take();
                    if matches!(click, ClickEvent::Keyboard(_)) || pressed == workspace.chosen_problem(cx) {
                        workspace.fix_chosen(&ShowFixes, window, cx);
                    }
                }))
        });
        let again =
            self.tools_in_front(cx).iter().map(|tool| start_again_button(tool, None, cx).flex_shrink(1.0).truncate());
        let title = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .child(title)
            .child(number.child(count.to_string()))
            .children(fix)
            .children(again);
        let body = div().flex().flex_col().flex_1().min_h_0().children(notice).child(lines);
        self.render_lower_panel(title, body, window, cx)
    }

    fn render_problem(&self, index: usize, row: &Row, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = theme(cx);
        let Diagnostic { severity, message, .. } = &*row.found;
        let tool = found_by(&row.found);
        let how_bad = how_bad(*severity);
        // Ruff puts an empty line before its advice.
        let lines: Vec<_> = message.lines().filter(|line| !line.trim().is_empty()).collect();
        let (path, found) = (row.path.clone(), row.found.clone());
        let place = format!("{}:{}", self.path_inside(&row.path), row.place.line + 1);
        let label = format!("{how_bad}: {message}, {tool}, {place}");
        let is_chosen = index == self.problems.chosen;
        let has_keyboard = is_chosen && self.problems.focus.is_focused(window);
        // The same can be wrong twice in a line.
        let id = line_id(index, format!("{label}:{}", row.place.utf16));
        choosable(div().id(id), is_chosen, cx)
            .debug_selector(|| format!("problem:{how_bad}:{message}:{tool}:{place}"))
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(is_chosen)
            .w_full()
            .px_2()
            .py(px(3.0))
            .flex()
            .gap_3()
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .when(has_keyboard, |row| row.border_color(rgb(theme.accent)))
            .child(div().w(px(56.0)).flex_none().text_color(rgb(theme.severity(*severity))).child(how_bad))
            .child(
                div()
                    .debug_selector(|| format!("{}:{message}", if has_keyboard { "keyboard" } else { "message" }))
                    .min_w_0()
                    .flex_1()
                    .child(lines.join("\n")),
            )
            .child(
                div()
                    .debug_selector(|| "place of a problem".into())
                    .flex_none()
                    .max_w(relative(0.5)) // Some rules have long names.
                    .text_color(rgb(theme.faint_text))
                    .child(with_keycaps(format!("{tool}  {place}"))),
            )
            .on_click(cx.listener(move |workspace, _: &ClickEvent, window, cx| {
                // The list can have changed since it was drawn. Compared by value, because a tool often reports the same again.
                let rows = workspace.problem_rows(cx);
                let is_clicked = |at: &usize| rows[*at].path == path && rows[*at].found == found;
                // Some report the same twice, and then the nearest one is meant.
                if let Some(index) = (0..rows.len()).filter(is_clicked).min_by_key(|at| at.abs_diff(index)) {
                    workspace.choose_problem(index, cx);
                    workspace.open_problem(&OpenSelected, window, cx);
                }
            }))
    }
}
