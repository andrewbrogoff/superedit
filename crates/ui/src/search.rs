//! The panel that searches the text of all files in the open folder.
//!
//! The backend reads the files and sends their lines in the order of the paths. So the list only grows at its end, and the row that
//! the user has chosen stays where it is. A document with unsaved text is searched here, with the same [`Pattern`], because only the
//! window has that text. Each search is known by the number of its request, and lines with another number are dropped.

use crate::backend::Asked;
use crate::button::{button, line_id, tooltip};
use crate::debug_panel::{List, line};
use crate::document::explain;
use crate::editor::{Editor, range_of};
use crate::find::{MOST_LOOKED_FOR, field, render_field, switch_button, with_commas};
use crate::font::with_keycaps;
use crate::keys::{
    self, HidePanel, LeavePanel, MatchCase, OpenSelected, PreviousMatch, RegularExpression, SearchFiles, SelectAbove,
    SelectBelow, WholeWords,
};
use crate::theme::theme;
use crate::workspace::{Goal, Workspace};
use futures::channel::oneshot;
use gpui::{
    App, Context, Div, Entity, FocusHandle, FontWeight, HighlightStyle, Role, ScrollStrategy, Stateful, StyledText,
    Task, Window, div, prelude::*, px, rgb,
};
use protocol::{Failure, FileMatches, MOST_FOUND_BYTES, MOST_FOUND_LINES, Request, Response};
use std::collections::{HashMap, HashSet};
use std::path::{MAIN_SEPARATOR_STR, Path};
use std::{mem, ops::Range, rc::Rc, sync::Arc, time::Duration};
use text::{Match, Pattern, Query};

/// It searches once nothing was typed for this long, because each letter would start a walk through all files.
const DELAY: Duration = Duration::from_millis(250);

pub(crate) struct SearchPanel {
    pub is_shown: bool,
    /// Of the whole panel.
    focus: FocusHandle,
    field: Entity<Editor>,
    only: Entity<Editor>,
    query: Query,
    list: List,
    /// A row for each file with lines, and below it one for each of these lines.
    rows: Vec<Row>,
    chosen: usize,
    /// The files with rows, to know when one of them changes.
    files: HashSet<Rc<str>>,
    /// The bytes of the paths and lines in the rows. They have a limit like the number of lines.
    bytes: usize,
    state: State,
    /// The number of the request that is under way. Lines of any other search are dropped.
    id: Option<u64>,
    /// Whether the rows are still those of the search before. They go when the next one has lines or has ended, so the list is
    /// never empty for a moment after each letter.
    are_old: bool,
    /// What was found in the documents with unsaved text, by their paths from the folder on.
    own: HashMap<String, Vec<Match>>,
    /// Whether a file with rows has changed since it was searched.
    has_changed: bool,
    /// Waits for the user to stop typing, and then for the answer.
    task: Task<()>,
    /// Without this, the search of the unsaved texts stops at the next line.
    wanted: Arc<()>,
}

enum State {
    /// Nothing is looked for.
    Idle,
    Searching,
    /// How many files were left out for which reason, and whether there are more lines than the list takes.
    Done {
        left_out: Vec<(String, u32)>,
        more: bool,
    },
    Failed(String),
}

#[derive(Clone, PartialEq)]
struct Row {
    path: Rc<str>,
    /// `None` in the row of the file itself.
    line: Option<Match>,
}

impl SearchPanel {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            focus: cx.focus_handle(),
            field: field("Search", "", cx),
            only: field("Only in", "", cx),
            query: Query::default(),
            list: List::new(cx),
            rows: Vec::new(),
            chosen: 0,
            files: HashSet::new(),
            bytes: 0,
            state: State::Idle,
            id: None,
            are_old: false,
            own: HashMap::new(),
            has_changed: false,
            task: Task::ready(()),
            wanted: Arc::default(),
        }
    }

    /// Drops the rows of the search before.
    fn forget_old(&mut self) {
        if mem::take(&mut self.are_old) {
            self.rows.clear();
            self.files.clear();
            (self.bytes, self.chosen, self.has_changed) = (0, 0, false);
            self.list.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn line_count(&self) -> usize {
        self.rows.len() - self.files.len()
    }
}

/// Opening and closing.
impl Workspace {
    /// Shows the panel, with the selection or the word at the caret in its field. From the tree, it searches only in the chosen folder.
    pub(crate) fn search_in_files(&mut self, _: &SearchFiles, window: &mut Window, cx: &mut Context<Self>) {
        let looked_for = self.looked_for(window, cx).map(|text| {
            let mut query = self.search_panel.query.clone();
            query.look_for(&text);
            query
        });
        let chosen = self.tree.selected().filter(|(_, is_folder)| *is_folder && self.tree.focus.is_focused(window));
        let folder = chosen.map(|(path, _)| self.path_inside(path).replace(MAIN_SEPARATOR_STR, "/"));
        self.show_search(looked_for, folder, window, cx);
    }

    /// Shows the panel as it was, or hides it if it has the keyboard already. Only an empty field gets the word at the caret, because
    /// the user often comes back from a line of the list, where the caret is in what was found.
    pub(crate) fn search_panel(&mut self, _: &keys::SearchPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_panel.focus.contains_focused(window, cx) {
            return self.hide_search(&HidePanel, window, cx);
        }
        let is_empty = self.search_panel.query.text.is_empty();
        let looked_for = self.looked_for(window, cx).filter(|_| is_empty);
        let query = looked_for.map(|text| Query { text, ..self.search_panel.query.clone() });
        self.show_search(query, None, window, cx);
    }

    /// Shows the panel with the keyboard in its field, and searches if there is something else to look for than before.
    pub(crate) fn show_search(
        &mut self,
        query: Option<Query>,
        only: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.store.is_none() {
            return;
        }
        self.clear_place_below(window, cx);
        self.search_panel.is_shown = true;
        let is_new = query.as_ref().is_some_and(|query| *query != self.search_panel.query) || only.is_some();
        if let Some(query) = query {
            self.search_panel.query = query;
        }
        if let Some(only) = only {
            self.search_panel.only = field("Only in", &only, cx);
        }
        self.search_panel.field = field("Search", &self.search_panel.query.text.clone(), cx);
        self.focus_panel(&self.search_panel.field.read(cx).focus.clone(), window, cx);
        if is_new {
            self.search_all(Duration::ZERO, cx);
        }
        cx.notify();
    }

    /// What the document with the keyboard has selected, or the word at its caret, if that can be looked for.
    fn looked_for(&self, window: &Window, cx: &App) -> Option<String> {
        let editor = self.editor()?.read(cx);
        let lead = editor.lead();
        let place = match lead.anchor == lead.head {
            true => editor.document.words().swap_remove(editor.lead.min(editor.document.selections().len() - 1))?,
            false => range_of(&lead),
        };
        let text = editor.document.slice(place).filter(|_| editor.focus.is_focused(window))?;
        (text.len() <= MOST_LOOKED_FOR && !text.contains(['\n', '\r'])).then_some(text)
    }

    fn hide_search(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.search_panel.is_shown = false;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn leave_search(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }
}

/// Searching.
impl Workspace {
    /// Must be called when a field was edited.
    pub(crate) fn search_field_was_edited(&mut self, field: &Entity<Editor>, cx: &mut Context<Self>) {
        if [&self.search_panel.field, &self.search_panel.only].contains(&field) {
            self.search_all(DELAY, cx);
        }
    }

    fn turn_search_switch(&mut self, switch: fn(&mut Query) -> &mut bool, cx: &mut Context<Self>) {
        *switch(&mut self.search_panel.query) ^= true;
        self.search_all(Duration::ZERO, cx);
    }

    /// Starts a search that takes the place of the last one, after some time in which the user may type on.
    fn search_all(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let is_running = self.search_panel.id.take().is_some();
        let panel = &mut self.search_panel;
        panel.query.text = panel.field.read(cx).document.text();
        panel.wanted = Arc::default();
        panel.are_old = true;
        panel.state = State::Searching;
        cx.notify();
        if panel.query.text.is_empty() {
            panel.forget_old();
            panel.state = State::Idle;
            panel.task = Task::ready(());
            return self.end_search(is_running, cx);
        }
        panel.task = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(own) = workspace.update(cx, |workspace, cx| workspace.search_unsaved(cx)) else { return };
            let own = own.await;
            let Ok(answer) = workspace.update(cx, |workspace, cx| workspace.ask_to_search(own, cx)) else { return };
            let result = answer.await.unwrap_or_else(|_| Err(Failure::Failed(ENDED.into())));
            let _ = workspace.update(cx, |workspace, cx| workspace.files_were_searched(result, cx));
        });
    }

    /// Tells the backend to stop, if it searches. A search for nothing ends the one before and finds nothing.
    fn end_search(&mut self, is_running: bool, cx: &mut Context<Self>) {
        if is_running {
            let nothing =
                Request::Search { path: String::new(), query: Query::default(), only: String::new(), unsaved: vec![] };
            self.ask(nothing, Asked::Once(oneshot::channel().0), cx);
        }
    }

    /// Searches the documents with unsaved text, on another thread. A wrong expression finds nothing, and the backend says why.
    fn search_unsaved(&self, cx: &mut Context<Self>) -> Task<HashMap<String, Vec<Match>>> {
        let text_of = |editor: &Entity<Editor>| {
            let document = &editor.read(cx).document;
            let path = Path::new(document.path().filter(|_| document.is_unsaved())?);
            let inside = path.strip_prefix(&self.tree.root).ok()?.to_str()?;
            Some((inside.replace(MAIN_SEPARATOR_STR, "/"), document.text_later()))
        };
        let texts: Vec<_> = self.editors.iter().filter_map(text_of).collect();
        let query = self.search_panel.query.clone();
        let wanted = Arc::downgrade(&self.search_panel.wanted);
        cx.background_spawn(async move {
            let Ok(pattern) = Pattern::new(&query) else { return HashMap::new() };
            let is_wanted = || wanted.strong_count() > 0;
            let lines = |text: String| pattern.lines(&text, &is_wanted).take(MOST_FOUND_LINES + 1).collect();
            texts.into_iter().map(|(path, text)| (path, lines(text()))).collect()
        })
    }

    fn ask_to_search(
        &mut self,
        own: HashMap<String, Vec<Match>>,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Response, Failure>> {
        let (send, answer) = oneshot::channel();
        let panel = &self.search_panel;
        let (query, only) = (panel.query.clone(), panel.only.read(cx).document.text());
        let unsaved = own.keys().cloned().collect();
        self.search_panel.own = own;
        let request = Request::Search { path: self.tree.root.clone(), query, only, unsaved };
        self.search_panel.id = self.ask(request, Asked::Once(send), cx);
        answer
    }

    /// The backend has found lines in some files. A file without lines is one with unsaved text, which was searched here.
    pub(crate) fn lines_were_found(&mut self, id: u64, files: Vec<FileMatches>, cx: &mut Context<Self>) {
        if self.search_panel.id != Some(id) {
            return;
        }
        let panel = &mut self.search_panel;
        panel.forget_old();
        cx.notify();
        for FileMatches { path, lines } in files {
            let lines = if lines.is_empty() { panel.own.remove(&path).unwrap_or_default() } else { lines };
            // The backend counts the bytes of the path from the folder on, so the same lines fit here.
            let (inside, path_bytes) = (path.replace('/', MAIN_SEPARATOR_STR), path.len());
            let path: Rc<str> = Path::new(&self.tree.root).join(inside).to_string_lossy().into();
            for line in lines {
                // The lines of a file can come in several messages.
                let is_new = panel.rows.last().is_none_or(|last| last.path != path);
                let bytes = panel.bytes + line.text.len() + if is_new { path_bytes } else { 0 };
                if panel.line_count() == MOST_FOUND_LINES || bytes > MOST_FOUND_BYTES {
                    // With the unsaved lines, there are more than the backend has counted.
                    panel.state = State::Done { left_out: Vec::new(), more: true };
                    panel.task = Task::ready(());
                    let is_running = panel.id.take().is_some();
                    return self.end_search(is_running, cx);
                }
                if is_new {
                    panel.files.insert(path.clone());
                    panel.rows.push(Row { path: path.clone(), line: None });
                }
                panel.bytes = bytes;
                panel.rows.push(Row { path: path.clone(), line: Some(line) });
            }
        }
    }

    fn files_were_searched(&mut self, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        let panel = &mut self.search_panel;
        panel.forget_old();
        panel.id = None;
        match result {
            Ok(Response::Searched { left_out, more }) => panel.state = State::Done { left_out, more },
            Err(failure) => panel.state = State::Failed(explain(failure)),
            Ok(_) => {}
        }
        cx.notify();
    }

    /// The user has edited a document. If the list has lines of it, they may be wrong now.
    pub(crate) fn search_saw_edit(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let path = editor.read(cx).document.path();
        if path.is_some_and(|path| self.search_panel.files.contains(path)) {
            self.search_panel.has_changed = true;
            cx.notify();
        }
    }

    /// Another program has changed a file. An open document follows its file, and then says so itself.
    pub(crate) fn search_saw_change(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.search_panel.files.contains(path) && self.position(path, cx).is_none() {
            self.search_panel.has_changed = true;
            cx.notify();
        }
    }
}

/// What the head says when the backend ends during a search. The next one is not asked, because its answer could come much later.
const ENDED: &str = "The search has ended, because the backend ended. Press Enter in the field to search again.";

/// The list.
impl Workspace {
    fn found_above(&mut self, _: &SelectAbove, window: &mut Window, cx: &mut Context<Self>) {
        match self.search_panel.chosen.checked_sub(1) {
            Some(above) => self.choose_found(above, cx),
            None => window.focus(&self.search_panel.field.read(cx).focus.clone(), cx),
        }
    }

    fn found_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.search_panel.rows.len().saturating_sub(1);
        self.choose_found((self.search_panel.chosen + 1).min(last), cx);
    }

    fn choose_found(&mut self, index: usize, cx: &mut Context<Self>) {
        self.search_panel.chosen = index;
        self.search_panel.list.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Opens the file of the chosen row, with the caret at what was found.
    fn open_found(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Row { path, line }) = self.search_panel.rows.get(self.search_panel.chosen).cloned() {
            self.open_file(path.to_string(), line.map(|line| Goal::Point(line.start)), window, cx);
        }
    }
}

/// Such as `1 line` and `2,345 lines`.
fn counted(count: usize, what: &str) -> String {
    format!("{} {what}{}", with_commas(count), if count == 1 { "" } else { "s" })
}

/// The part of a line that a row shows, and where the match is in it. Space at the start is left out. If the match would be
/// further right than there is `room` for, in characters, what comes long before it is left out too.
fn shown_part(found: &Match, room: usize) -> (String, Range<usize>) {
    let text = &found.text;
    // The backend counts in units of UTF-16, like everybody who tells a place in a line.
    let place = |units: u32| {
        let mut passed = found.cut;
        let is_there = |(_, character): &(usize, char)| {
            let before = passed;
            passed += character.len_utf16() as u32;
            before >= units
        };
        text.char_indices().find(is_there).map_or(text.len(), |(place, _)| place)
    };
    let (start, end) = (place(found.start.utf16), place(found.end.utf16));
    let first = (text.len() - text.trim_start().len()).min(start);
    let is_in_view = text[first..end].chars().count() <= room;
    let near = text[first..start].char_indices().rev().nth(room / 3).map_or(first, |(place, _)| first + place);
    let from = if is_in_view { first } else { near };
    let dots = if from > first || found.cut > 0 { "…" } else { "" };
    // A tab is as long as a space in bytes, so the places stay.
    (format!("{dots}{}", text[from..].replace('\t', " ")), dots.len() + start - from..dots.len() + end - from)
}

/// Drawing it.
impl Workspace {
    pub(crate) fn render_search_panel(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let panel = &self.search_panel;
        let (lines, files) = (panel.line_count(), panel.files.len());
        let found = format!("{} in {}", counted(lines, "line"), counted(files, "file"));
        let says = match &panel.state {
            State::Idle | State::Failed(_) => String::new(),
            State::Searching if panel.are_old => "Searching…".into(),
            State::Searching => format!("Searching… {found}"),
            State::Done { more: true, .. } if lines < MOST_FOUND_LINES => {
                "More than 4 MiB of lines. Narrow the search.".into()
            }
            State::Done { more: true, .. } => "More than 10,000 lines. Narrow the search.".into(),
            State::Done { .. } if lines == 0 => "No file has this text. Ignored files are not searched.".into(),
            State::Done { .. } => found,
        };
        let faint = || div().flex_none().text_color(rgb(theme.faint_text));
        let left_out = match &panel.state {
            State::Done { left_out, .. } if !left_out.is_empty() => {
                let count = left_out.iter().map(|(_, count)| *count as usize).sum();
                let verb = if count == 1 { "was" } else { "were" };
                let says = format!("{} {verb} not searched", counted(count, "file"));
                let reasons: Vec<_> = left_out.iter().map(|(reason, count)| format!("{count} {reason}")).collect();
                let reasons = reasons.join(", ");
                let words = faint().id("left out").debug_selector(|| format!("left out:{says}:{reasons}"));
                Some(words.tooltip(move |_, cx| tooltip(reasons.clone(), cx)).child(says))
            }
            _ => None,
        };
        let changed = panel.has_changed.then(|| {
            let again = button("search again", "Search again", cx)
                .on_click(cx.listener(|workspace, _, _, cx| workspace.search_all(Duration::ZERO, cx)));
            let words = faint().debug_selector(|| "files have changed".into());
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(words.child("Some of these files have changed"))
                .child(again)
        });
        let title = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Search"))
            .child(faint().debug_selector(|| format!("search says:{says}")).child(says))
            .children(left_out)
            .children(changed);

        let turn = |switch: fn(&mut Query) -> &mut bool| {
            cx.listener(move |workspace, _: &gpui::ClickEvent, _, cx| workspace.turn_search_switch(switch, cx))
        };
        let query = &panel.query;
        let switches = [
            switch_button("Match case", "Aa", &MatchCase, query.case, cx).on_click(turn(|query| &mut query.case)),
            switch_button("Whole words", "W", &WholeWords, query.words, cx).on_click(turn(|query| &mut query.words)),
            switch_button("Regular expression", ".*", &RegularExpression, query.regex, cx)
                .on_click(turn(|query| &mut query.regex)),
        ];
        let fields = div()
            .debug_selector(|| "search fields".into())
            .key_context(keys::FIND)
            .tab_group()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .on_action(cx.listener(|workspace, _: &OpenSelected, _, cx| workspace.search_all(Duration::ZERO, cx)))
            // Shift is often still held after a capital letter.
            .on_action(cx.listener(|workspace, _: &PreviousMatch, _, cx| workspace.search_all(Duration::ZERO, cx)))
            .on_action(cx.listener(|workspace, _: &SelectBelow, window, cx| {
                window.focus(&workspace.search_panel.list.focus, cx);
            }))
            .on_action(cx.listener(|workspace, _: &MatchCase, _, cx| {
                workspace.turn_search_switch(|query| &mut query.case, cx);
            }))
            .on_action(cx.listener(|workspace, _: &WholeWords, _, cx| {
                workspace.turn_search_switch(|query| &mut query.words, cx);
            }))
            .on_action(cx.listener(|workspace, _: &RegularExpression, _, cx| {
                workspace.turn_search_switch(|query| &mut query.regex, cx);
            }))
            .child(render_field(&panel.field, window, cx))
            .children(switches)
            .child(render_field(&panel.only, window, cx));
        let mistake = match &panel.state {
            State::Failed(reason) => {
                let words = div().debug_selector(|| format!("mistake:{reason}")).text_color(rgb(theme.error));
                Some(words.child(reason.clone()))
            }
            _ => None,
        };
        let rows = cx.processor(|workspace, range: Range<usize>, window, cx| {
            range.filter_map(|index| workspace.render_found(index, window, cx)).collect()
        });
        let list = self
            .render_list("search list", "Lines that were found", &panel.list, panel.rows.len(), rows)
            .role(Role::ListBox)
            .on_action(cx.listener(Self::found_above))
            .on_action(cx.listener(Self::found_below))
            .on_action(cx.listener(Self::open_found));
        let content = div()
            .id("search")
            .key_context(keys::SEARCH)
            .track_focus(&panel.focus)
            .on_action(cx.listener(Self::hide_search))
            .on_action(cx.listener(Self::leave_search))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex_none().flex().flex_col().gap_1().px(px(18.0)).child(fields).children(mistake))
            .child(div().flex_1().min_h_0().flex().px(px(10.0)).child(list));
        self.render_lower_panel(title, content, window, cx)
    }

    fn render_found(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let theme = theme(cx);
        let panel = &self.search_panel;
        let row = panel.rows.get(index)?.clone();
        let is_chosen = index == panel.chosen;
        let has_keyboard = is_chosen && panel.list.focus.is_focused(window);
        let inside = self.path_inside(&row.path);
        let part = if has_keyboard { "keyboard" } else { "found" };
        let shown = match &row.line {
            None => {
                let label = inside.clone();
                line(line_id(index, &label), is_chosen, has_keyboard, cx)
                    .debug_selector(|| format!("{part} in:{inside}"))
                    .aria_label(label)
                    .child(div().truncate().child(with_keycaps(inside)))
            }
            Some(found) => {
                let number = found.start.line + 1;
                // About what fits beside the stripe and the number, in the letters of this list.
                let room = (window.viewport_size().width - px(150.0)) / px(7.3);
                let (text, marked) = shown_part(found, room.max(20.0) as usize);
                let label = format!("{inside}:{number}: {text}");
                let mark = HighlightStyle { background_color: Some(rgb(theme.found).into()), ..Default::default() };
                line(line_id(index, &label), is_chosen, has_keyboard, cx)
                    .debug_selector(|| format!("{part}:{inside}:{number}:{}:{text}", &text[marked.clone()]))
                    .aria_label(label)
                    .gap_3()
                    .child(
                        div()
                            .w(px(52.0))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .text_color(rgb(theme.faint_text))
                            .child(number.to_string()),
                    )
                    .child(div().min_w_0().truncate().child(StyledText::new(text).with_highlights([(marked, mark)])))
            }
        };
        let shown = shown.role(Role::ListBoxOption).aria_selected(is_chosen);
        Some(shown.on_click(cx.listener(move |workspace, _, window, cx| {
            // A new search can have filled the list since it was drawn.
            if workspace.search_panel.rows.get(index) == Some(&row) {
                workspace.choose_found(index, cx);
                workspace.open_found(&OpenSelected, window, cx);
            }
        })))
    }
}
