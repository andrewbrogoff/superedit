//! The panel that searches the text of all files in the open folder.
//!
//! The backend reads the files and sends their lines in the order of the paths. So the list only grows at its end, and the row that
//! the user has chosen stays where it is. A document with unsaved text is searched here, with the same [`Pattern`], because only the
//! window has that text: the backend names it where its lines belong. Each search is known by the number of its request, and lines
//! with another number are dropped.
//!
//! The same panel lists the uses of a name. `uses.rs` asks for them.

use crate::backend::Asked;
use crate::button::{button, line_id, tooltip};
use crate::debug_panel::{List, line};
use crate::document::explain;
use crate::editor::{Editor, range_of};
use crate::find::{MOST_LOOKED_FOR, bar_button, field, render_field, switch_button, with_commas};
use crate::font::with_keycaps;
use crate::icon::{ARROW_DOWN, ARROW_UP, icon};
use crate::keys::{
    self, HidePanel, LeavePanel, MatchCase, OpenSelected, PreviousMatch, RegularExpression, SearchFiles, SelectAbove,
    SelectBelow, ShowUses, WholeWords,
};
use crate::theme::theme;
use crate::uses::Uses;
use crate::workspace::{Goal, Workspace};
use futures::channel::oneshot;
use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, HighlightStyle, Role, ScrollStrategy, Stateful,
    StyledText, Task, Window, div, prelude::*, px, rgb,
};
use protocol::{Failure, FileMatches, MOST_FOUND_BYTES, MOST_FOUND_LINES, Request, Response, Stamp};
use std::collections::{HashMap, HashSet};
use std::path::{MAIN_SEPARATOR_STR, Path};
use std::{mem, ops::Range, rc::Rc, sync::Arc, time::Duration};
use text::{Match, Pattern, Query, Twins};

/// It searches once nothing was typed for this long, because each letter would start a walk through all files.
const DELAY: Duration = Duration::from_millis(250);

pub(crate) struct SearchPanel {
    pub is_shown: bool,
    /// Of the whole panel.
    focus: FocusHandle,
    field: Entity<Editor>,
    only: Entity<Editor>,
    query: Query,
    /// If the rows are the uses of a name. Then the fields are not shown, and what is in them waits for the next search.
    pub uses: Option<Uses>,
    pub list: List,
    /// A row for each file with lines, and below it one for each of these lines.
    rows: Vec<Row>,
    pub chosen: usize,
    /// The row that the user went to last. If another one is chosen, a step goes to that.
    visited: Option<usize>,
    /// Every row that the user went to.
    seen: HashSet<usize>,
    /// Whether "Go back" already leads to where the user was before the steps through the uses.
    pub has_way_back: bool,
    news: Option<News>,
    /// The files with rows, to know when one of them changes.
    files: HashSet<Rc<str>>,
    /// The bytes of the paths and lines in the rows. They have a limit like the number of lines.
    bytes: usize,
    pub state: State,
    /// The number of the request that is under way. Lines of any other search are dropped.
    id: Option<u64>,
    /// Whether the rows are still those of the search before. They go when the next one has lines or has ended, so the list is
    /// never empty for a moment after each letter.
    are_old: bool,
    /// Whether the list has all the lines that it takes. The backend goes on to its own limit, and then says what it left out.
    pub is_full: bool,
    /// The documents with unsaved text as they were when the search began, by their paths from the folder on.
    texts: HashMap<String, Text>,
    /// The folders above those files, so that a change of one of them is known as fast.
    above: HashSet<String>,
    /// The files and folders that have changed since then, if they have rows below them or may still get some.
    changed: HashSet<String>,
    /// Whether changes of files were missed since then, so any of them may have changed.
    missed: bool,
    /// Waits for the user to stop typing, and then for the answer.
    pub task: Task<()>,
    /// Adds what was found to the list, one message after the other. In between, it waits for the search of an unsaved text.
    adding: Task<()>,
    /// Without this, the search of an unsaved text stops at the next line.
    wanted: Arc<()>,
}

/// Gives the text of a document, on whichever thread.
type Text = Box<dyn FnOnce() -> String + Send>;

pub(crate) enum State {
    /// Nothing is looked for, or the user has cancelled it.
    Idle,
    Searching,
    /// How many files were left out for which reason, how many folders were not read, and whether there are more lines than the
    /// list takes.
    Done {
        left_out: Vec<(String, u32)>,
        unread: u32,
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

/// What has become of the last step.
struct News {
    /// What `Workspace::acts` was. The next key or click ends the news.
    acts: u64,
    /// If not, there was no line to go to.
    has_gone: bool,
    /// What a screen reader says once the line is in front. It stays the same when the search finds more.
    label: Option<String>,
}

impl SearchPanel {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            focus: cx.focus_handle(),
            field: field("Search", "", cx),
            only: field("Only in", "", cx),
            query: Query::default(),
            uses: None,
            list: List::new(cx),
            rows: Vec::new(),
            chosen: 0,
            visited: None,
            seen: HashSet::new(),
            has_way_back: false,
            news: None,
            files: HashSet::new(),
            bytes: 0,
            state: State::Idle,
            id: None,
            are_old: false,
            is_full: false,
            texts: HashMap::new(),
            above: HashSet::new(),
            changed: HashSet::new(),
            missed: false,
            task: Task::ready(()),
            adding: Task::ready(()),
            wanted: Arc::default(),
        }
    }

    /// Whether the keyboard is in "Search" or "Only in".
    pub fn is_in_field(&self, window: &Window, cx: &App) -> bool {
        [&self.field, &self.only].iter().any(|field| field.read(cx).focus.is_focused(window))
    }

    /// Drops the rows of the search before.
    fn forget_old(&mut self) {
        if mem::take(&mut self.are_old) {
            self.rows.clear();
            self.files.clear();
            self.above.clear();
            (self.bytes, self.chosen, self.is_full) = (0, 0, false);
            (self.visited, self.has_way_back) = (None, false);
            self.seen.clear();
            self.list.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    /// Shows that the uses of a name are looked for, and nothing of what was found before.
    pub fn begin_uses(&mut self, uses: Uses) {
        self.forget_old();
        (self.is_shown, self.uses, self.missed) = (true, Some(uses), false);
        self.changed.clear();
    }

    pub fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// Whether a file with rows is not what was searched any more.
    fn has_changed(&self) -> bool {
        let is_in_list = |path: &String| self.holds(path);
        !self.are_old && (self.missed && !self.files.is_empty() || self.changed.iter().any(is_in_list))
    }

    /// Whether this is a file with rows, or a folder above one: `src` for `src/lib.rs`, which is gone when `src` gets another name.
    fn holds(&self, path: &str) -> bool {
        self.files.contains(path) || self.above.contains(path)
    }

    fn line_count(&self) -> usize {
        self.rows.len() - self.files.len()
    }

    fn lines_left(&self) -> usize {
        MOST_FOUND_LINES - self.line_count()
    }
}

/// Opening and closing.
impl Workspace {
    /// Shows the panel, with the selection or the word at the caret in its field. From the tree, it searches only in the chosen folder.
    pub(crate) fn search_in_files(&mut self, _: &SearchFiles, window: &mut Window, cx: &mut Context<Self>) {
        let looked_for = self.looked_for(window, cx);
        let chosen = self.tree.selected().filter(|(_, is_folder)| *is_folder && self.tree.focus.is_focused(window));
        // With `/` at both ends, the backend takes it letter for letter: a folder can be named `[id]`.
        let folder = chosen.map(|(path, _)| format!("/{}/", self.path_inside(path).replace(MAIN_SEPARATOR_STR, "/")));
        self.show_search(looked_for, folder, window, cx);
    }

    /// Shows the panel as it was, or hides it if it has the keyboard already. Only an empty field gets the word at the caret, because
    /// the user often comes back from a line of the list, where the caret is in what was found.
    pub(crate) fn search_panel(&mut self, _: &keys::SearchPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_panel.focus.contains_focused(window, cx) {
            return self.hide_search(&HidePanel, window, cx);
        }
        if self.search_panel.uses.is_some() {
            self.clear_place_below(window, cx);
            self.search_panel.is_shown = true;
            self.focus_panel(&self.search_panel.list.focus.clone(), window, cx);
            return cx.notify();
        }
        let is_empty = self.search_panel.query.text.is_empty();
        let looked_for = self.looked_for(window, cx).filter(|_| is_empty);
        self.show_search(looked_for, None, window, cx);
    }

    /// Shows the panel with the keyboard in its field, and searches if there is something else to look for than before, or if the rows
    /// are the uses of a name.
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
        // An empty find bar brings nothing along, by its button or by the key.
        let query = query.filter(|query| !query.text.is_empty());
        let is_new = query.as_ref().is_some_and(|query| *query != self.search_panel.query) || only.is_some();
        let shows_uses = self.search_panel.uses.take().is_some();
        if let Some(query) = query {
            self.search_panel.query = query;
        }
        if let Some(only) = only {
            self.search_panel.only = field("Only in", &only, cx);
        }
        self.search_panel.field = field("Search", &self.search_panel.query.text.clone(), cx);
        self.focus_panel(&self.search_panel.field.read(cx).focus.clone(), window, cx);
        if is_new || shows_uses {
            self.search_all(Duration::ZERO, cx);
        }
        if shows_uses {
            self.search_panel.forget_old(); // They are no lines of any search.
        }
        cx.notify();
    }

    /// What the bar that finds text looks for, if the keyboard is there. Or else exactly what the document with the keyboard has
    /// selected, or the word at its caret, if that can be looked for.
    fn looked_for(&self, window: &Window, cx: &App) -> Option<Query> {
        if let Some(typed) = self.find.typed(window, cx) {
            return Some(typed);
        }
        let editor = self.editor()?.read(cx);
        let lead = editor.lead();
        let place = match lead.anchor == lead.head {
            true => editor.document.words().swap_remove(editor.lead.min(editor.document.selections().len() - 1))?,
            false => range_of(&lead),
        };
        let text = editor.document.slice(place).filter(|_| editor.focus.is_focused(window))?;
        let mut query = self.search_panel.query.clone();
        query.look_for(&text);
        (text.len() <= MOST_LOOKED_FOR && !text.contains(['\n', '\r'])).then_some(query)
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

    /// Must be called when another backend has taken the place of one that may still have been searching.
    pub(crate) fn search_again(&mut self, cx: &mut Context<Self>) {
        if matches!(self.search_panel.state, State::Searching) && self.search_panel.uses.is_none() {
            self.search_panel.id = None;
            self.search_all(Duration::ZERO, cx);
        }
    }

    /// Ends whatever still adds rows. Those that are there stay until the next ones come.
    pub(crate) fn end_search(&mut self, cx: &mut Context<Self>) {
        // The backend ends the one before at once. Later, nobody would know that it still runs.
        if self.search_panel.id.take().is_some() {
            let nothing =
                Request::Search { path: String::new(), query: Query::default(), only: String::new(), unsaved: vec![] };
            self.ask(nothing, Asked::Once(oneshot::channel().0), cx);
        }
        let panel = &mut self.search_panel;
        (panel.wanted, panel.adding, panel.task) = (Arc::default(), Task::ready(()), Task::ready(()));
        panel.texts = HashMap::new(); // Each holds the whole text of a document.
        panel.are_old = true;
        panel.state = State::Searching;
        cx.notify();
    }

    /// Starts a search that takes the place of the last one, after some time in which the user may type on.
    fn search_all(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.end_search(cx);
        let panel = &mut self.search_panel;
        panel.query.text = panel.field.read(cx).document.text();
        if panel.query.text.is_empty() {
            panel.forget_old();
            panel.state = State::Idle;
            return;
        }
        panel.task = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(answer) = workspace.update(cx, |workspace, cx| workspace.ask_to_search(cx)) else { return };
            let result = answer.await.unwrap_or_else(|_| Err(Failure::Failed(ENDED.into())));
            // The lines came before the answer, and are in the list before it counts.
            let last = |workspace: &mut Self, _: &mut Context<Self>| {
                mem::replace(&mut workspace.search_panel.adding, Task::ready(()))
            };
            let Ok(adding) = workspace.update(cx, last) else { return };
            adding.await;
            let _ = workspace.update(cx, |workspace, cx| workspace.files_were_searched(result, cx));
        });
    }

    /// Takes the unsaved texts as they are now, and sends the request. What changes from here on is not in the list.
    fn ask_to_search(&mut self, cx: &mut Context<Self>) -> oneshot::Receiver<Result<Response, Failure>> {
        let text_of = |editor: &Entity<Editor>| {
            let document = &editor.read(cx).document;
            let path = Path::new(document.path().filter(|_| document.is_unsaved())?);
            let inside = path.strip_prefix(&self.tree.root).ok()?.to_str()?;
            let text: Text = Box::new(document.text_later());
            Some((inside.replace(MAIN_SEPARATOR_STR, "/"), text))
        };
        let texts: HashMap<_, _> = self.editors.iter().filter_map(text_of).collect();
        let (send, answer) = oneshot::channel();
        let panel = &mut self.search_panel;
        let (query, only) = (panel.query.clone(), panel.only.read(cx).document.text());
        let unsaved = texts.keys().cloned().collect();
        (panel.texts, panel.missed) = (texts, false);
        panel.changed.clear();
        let request = Request::Search { path: self.tree.root.clone(), query, only, unsaved };
        self.search_panel.id = self.ask(request, Asked::Once(send), cx);
        answer
    }

    /// The backend has found lines in some files. A file without lines is a document with unsaved text, which is searched now: by
    /// naming it, the backend says that "Only in" does not leave it out, and where its lines belong.
    pub(crate) fn lines_were_found(&mut self, id: u64, files: Vec<FileMatches>, cx: &mut Context<Self>) {
        if self.search_panel.id != Some(id) {
            return;
        }
        let before = mem::replace(&mut self.search_panel.adding, Task::ready(()));
        self.search_panel.adding = cx.spawn(async move |workspace, cx| {
            before.await;
            for FileMatches { path, mut lines } in files {
                if lines.is_empty() {
                    let Ok(own) = workspace.update(cx, |workspace, cx| workspace.search_unsaved(&path, cx)) else {
                        return;
                    };
                    lines = own.await;
                }
                let _ = workspace.update(cx, |workspace, cx| workspace.add_found(&path, lines, cx));
            }
        });
    }

    /// Searches one document on another thread, for as many lines as the list still takes and one more.
    fn search_unsaved(&mut self, path: &str, cx: &mut Context<Self>) -> Task<Vec<Match>> {
        let panel = &mut self.search_panel;
        // The rows of the search before take no room from this one.
        panel.forget_old();
        // The backend also names a document that was closed in the meantime. And a full list takes no more lines.
        let Some(text) = panel.texts.remove(path).filter(|_| !panel.is_full) else { return Task::ready(Vec::new()) };
        let (query, wanted) = (panel.query.clone(), Arc::downgrade(&panel.wanted));
        let room = panel.lines_left() + 1;
        cx.background_spawn(async move {
            let lines = |pattern: Pattern| pattern.lines(&text(), &|| wanted.strong_count() != 0).take(room).collect();
            // The backend has built the same expression, so it is none that cannot be read.
            Pattern::new(&query).map_or(Vec::new(), lines)
        })
    }

    /// Adds the rows of one file, as long as they fit.
    pub(crate) fn add_found(&mut self, inside: &str, lines: Vec<Match>, cx: &mut Context<Self>) {
        let panel = &mut self.search_panel;
        panel.forget_old();
        cx.notify();
        let path = Path::new(&self.tree.root).join(inside.replace('/', MAIN_SEPARATOR_STR));
        let path: Rc<str> = path.to_string_lossy().into();
        for line in lines {
            // The lines of a file can come in several messages.
            let is_new = panel.rows.last().is_none_or(|last| last.path != path);
            // The backend counts the bytes of the path from the folder on, so the same lines fit here.
            let bytes = panel.bytes + line.text.len() + if is_new { inside.len() } else { 0 };
            // With the unsaved lines, there are more than the backend has counted.
            panel.is_full |= panel.lines_left() == 0 || bytes > MOST_FOUND_BYTES;
            if panel.is_full {
                return;
            }
            if is_new {
                panel.files.insert(path.clone());
                panel.rows.push(Row { path: path.clone(), line: None });
                // All that is above a folder which is known is known too.
                for folder in Path::new(&*path).ancestors().skip(1) {
                    if !panel.above.insert(folder.to_string_lossy().into_owned()) {
                        break;
                    }
                }
            }
            panel.bytes = bytes;
            panel.rows.push(Row { path: path.clone(), line: Some(line) });
        }
    }

    fn files_were_searched(&mut self, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        let panel = &mut self.search_panel;
        panel.forget_old();
        (panel.id, panel.texts) = (None, HashMap::new());
        match result {
            Ok(Response::Searched { left_out, unread, more }) => {
                panel.state = State::Done { left_out, unread, more: more || panel.is_full };
            }
            Err(failure) => panel.state = State::Failed(explain(failure)),
            Ok(_) => {}
        }
        cx.notify();
    }

    /// The user has edited a document, or has closed it without saving its text.
    pub(crate) fn search_saw_edit(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(path) = editor.read(cx).document.path().map(String::from) {
            self.search_saw(path, cx);
        }
    }

    /// An open document reports edits as it follows its file. When the file disappears there is no edit to report.
    pub(crate) fn search_saw_change(&mut self, path: &str, stamp: Option<Stamp>, cx: &mut Context<Self>) {
        if stamp.is_none() || self.position(path, cx).is_none() {
            self.search_saw(path.into(), cx);
        }
    }

    /// The backend could not follow all changes, so each file of the list may have changed.
    pub(crate) fn search_missed_changes(&mut self, cx: &mut Context<Self>) {
        self.search_panel.missed = true;
        cx.notify();
    }

    /// Notes that the lines of a file are not what is there now. A running search may have read it before, and shows its lines later.
    fn search_saw(&mut self, path: String, cx: &mut Context<Self>) {
        let panel = &mut self.search_panel;
        if panel.holds(&path) || matches!(panel.state, State::Searching) {
            panel.changed.insert(path);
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
            None if self.search_panel.uses.is_some() => {} // There is no field.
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
        self.search_panel.has_way_back = false;
        self.visit_chosen(window, cx);
    }

    fn visit_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.search_panel;
        let Some(Row { path, line }) = panel.rows.get(panel.chosen).cloned() else { return };
        panel.visited = Some(panel.chosen);
        let goal = line.map(|found| {
            let is_same = |index: &usize| {
                let Row { path: inside, line } = &panel.rows[*index];
                let is_like = |other: &Match| (&other.text, other.cut) == (&found.text, found.cut);
                *inside == path && line.as_ref().is_some_and(is_like)
            };
            // How many there are, and whether the user has been to one.
            let count = |rows: Range<usize>| {
                let same = rows.filter(is_same);
                (same.clone().count(), same.clone().any(|index| panel.seen.contains(&index)))
            };
            let (above, went_above) = count(0..panel.chosen);
            let (below, went_below) = count(panel.chosen + 1..panel.rows.len());
            // A use is not each line with the same words.
            let are_all = panel.uses.is_none() && matches!(panel.state, State::Done { more: false, .. });
            Goal::Found(found, Twins { above, below, went_above, went_below, are_all })
        });
        panel.seen.insert(panel.chosen);
        // The user comes from the code that they asked about.
        match panel.uses.is_some() && !mem::replace(&mut panel.has_way_back, true) {
            true => self.leave_for(path.to_string(), goal, window, cx),
            false => self.open_file(path.to_string(), goal, window, cx),
        }
    }

    /// Goes to the next found line or to the one before, and around the end, also while the panel is hidden.
    pub(crate) fn step_found(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &self.search_panel;
        let (chosen, count) = (panel.chosen, panel.rows.len());
        let was_visited = panel.visited == Some(chosen);
        let is_line = |index: &usize| panel.rows[*index].line.is_some();
        let (ahead, around) = match forward {
            true => ((chosen + usize::from(was_visited)..count).find(is_line), (0..count).find(is_line)),
            false => ((0..count.min(chosen + usize::from(!was_visited))).rfind(is_line), (0..count).rfind(is_line)),
        };
        // Nobody looks for the rows of the search before any more, and behind the last row there may soon be another one.
        let goal = match panel.state {
            State::Searching => ahead.filter(|_| !panel.are_old),
            _ => ahead.or(around),
        };
        // This key has cancelled the opening of the file that the last step goes to.
        let is_coming = || self.backend.opening_paths().any(|path| *path == *panel.rows[chosen].path);
        let goal = goal.or_else(|| (was_visited && !panel.are_old && is_coming()).then_some(chosen));
        self.search_panel.news = Some(News { acts: self.acts, has_gone: goal.is_some(), label: None });
        cx.notify();
        if let Some(goal) = goal {
            self.choose_found(goal, cx);
            self.visit_chosen(window, cx);
        }
    }

    /// Must be called when the caret is at the place that a file was opened for.
    pub(crate) fn step_arrived(&mut self, cx: &App) {
        let Some(((news, None), editor)) = self.found_news().zip(self.editor()) else { return };
        let editor = editor.read(cx);
        let path = self.path_inside(editor.document.path().unwrap_or_default());
        let label = Some(format!("{news}, {path}, line {}", editor.line_of(editor.lead().head) + 1));
        self.search_panel.news = Some(News { acts: self.acts, has_gone: true, label });
    }

    /// What the status bar shows about the last step, and what a screen reader says once it has arrived.
    pub(crate) fn found_news(&self) -> Option<(String, Option<String>)> {
        let panel = &self.search_panel;
        let news = panel.news.as_ref().filter(|news| news.acts == self.acts)?;
        if !news.has_gone {
            let why = match panel.state {
                State::Searching => "Still searching",
                _ if panel.has_rows() => return None, // The search has ended since.
                _ => "There is no found line to go to",
            };
            return Some((why.into(), Some(why.into())));
        }
        let place = panel.rows[..=panel.chosen].iter().filter(|row| row.line.is_some()).count();
        let more = if matches!(panel.state, State::Done { more: true, .. }) { "more than " } else { "" };
        let text = format!("{} of {more}{}", with_commas(place), with_commas(panel.line_count()));
        Some((text, news.label.clone()))
    }
}

/// Such as `1 line` and `2,345 lines`.
fn counted(count: usize, what: &str) -> String {
    format!("{} {what}{}", with_commas(count), if count == 1 { "" } else { "s" })
}

/// Such as `1 file was not searched` and `2 folders were not read`.
fn were_not(count: usize, what: &str, done: &str) -> String {
    format!("{} {} not {done}", counted(count, what), if count == 1 { "was" } else { "were" })
}

/// What the Search panel and the box that goes to a file say about the folders that the walk has left out.
pub(crate) fn not_read(count: u32) -> String {
    were_not(count as usize, "folder", "read")
}

/// Why a folder is not read, for whoever asks.
const UNREAD: &str = "Folders that may not be opened, and folders whose rules for Git are too long";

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
            State::Idle if panel.uses.is_some() => "Cancelled".into(),
            State::Idle | State::Failed(_) => String::new(),
            State::Searching if let Some(uses) = &panel.uses => format!("Asking {}…", uses.tool),
            State::Done { more: false, .. } if lines == 0 && panel.uses.is_some() => "No uses were found".into(),
            State::Done { more: true, .. } if panel.uses.is_some() => format!("{found}. There are more"),
            State::Searching if panel.are_old => "Searching…".into(),
            State::Searching if !panel.is_full => format!("Searching… {found}"),
            State::Done { more: false, .. } if lines == 0 => {
                "No matches in the files searched. Ignored files are not searched.".into()
            }
            State::Done { more: false, .. } => found,
            // A full list says so at once. The backend goes on, to say at its end what it has left out.
            _ if lines < MOST_FOUND_LINES => "More than 4 MiB of lines. Narrow the search.".into(),
            _ => "More than 10,000 lines. Narrow the search.".into(),
        };
        // In a narrow window the words get shorter, and the button stays in sight.
        let faint = || div().min_w_0().truncate().text_color(rgb(theme.faint_text));
        let left_out = match &panel.state {
            State::Done { left_out, .. } if !left_out.is_empty() => {
                let done = if panel.uses.is_some() { "shown" } else { "searched" };
                let says = were_not(left_out.iter().map(|(_, count)| *count as usize).sum(), "file", done);
                let reasons: Vec<_> = left_out.iter().map(|(reason, count)| format!("{count} {reason}")).collect();
                let reasons = reasons.join(", ");
                let words = faint().id("left out").debug_selector(|| format!("left out:{says}:{reasons}"));
                Some(words.tooltip(move |_, cx| tooltip(reasons.clone(), cx)).child(says))
            }
            _ => None,
        };
        let unread = match panel.state {
            State::Done { unread, .. } if unread > 0 => {
                let says = not_read(unread);
                let words = faint().id("unread").debug_selector(|| format!("unread:{says}"));
                Some(words.tooltip(|_, cx| tooltip(UNREAD.into(), cx)).child(says))
            }
            _ => None,
        };
        let changed = panel.has_changed().then(|| {
            let words = faint().debug_selector(|| "files have changed".into());
            words.child("Some of these files have changed")
        });
        let step = |name, shortcut: &dyn gpui::Action, sign, forward| {
            bar_button(name, shortcut, icon(sign, px(16.0), theme.faint_text), cx)
                .on_click(cx.listener(move |workspace, _, window, cx| workspace.step_found(forward, window, cx)))
        };
        let steps = panel.has_rows().then(|| {
            let previous = step("Previous found line", &keys::PreviousFound, ARROW_UP, false);
            div().flex_none().flex().child(previous).child(step("Next found line", &keys::NextFound, ARROW_DOWN, true))
        });
        // More can be there as soon as the server has read more, and nobody says when that is.
        let can_ask_again = !matches!(panel.state, State::Searching) && self.place_of_uses().is_some();
        let again = (can_ask_again || changed.is_some() && panel.uses.is_none()).then(|| {
            button("search again", "Search again", cx).flex_none().on_click(cx.listener(
                |workspace, event, window, cx| {
                    // The button goes away during the search, and would take the keyboard along.
                    if let ClickEvent::Keyboard(_) = event {
                        window.focus(&workspace.search_panel.list.focus.clone(), cx);
                    }
                    match workspace.search_panel.uses {
                        Some(_) => workspace.show_uses_again(window, cx),
                        None => workspace.search_all(Duration::ZERO, cx),
                    }
                },
            ))
        });
        // GNOME keeps the key for itself.
        let uses = (panel.uses.is_none() && self.editor().is_some()).then(|| {
            let hint = format!("Where the name at the caret is used ({})", keys::shortcut(&ShowUses, cx));
            button("find uses", "Find uses", cx).tooltip(move |_, cx| tooltip(hint.clone(), cx)).on_click(cx.listener(
                |workspace, _, window, cx| {
                    workspace.focus_document(window, cx);
                    workspace.show_uses(&ShowUses, window, cx);
                },
            ))
        });
        let back = panel.uses.is_some().then(|| {
            button("back to the search", "Back to the search", cx)
                .on_click(cx.listener(|workspace, _, window, cx| workspace.show_search(None, None, window, cx)))
        });
        let name = panel.uses.as_ref().map_or("Search".into(), |uses| format!("Uses of {}", uses.name));
        let title = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_3()
            .pr(px(10.0))
            .child(
                div()
                    .debug_selector(|| format!("title:{name}"))
                    .max_w_1_2()
                    .flex_none()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(faint().debug_selector(|| format!("search says:{says}")).child(says))
            .children(left_out)
            .children(unread)
            .children(changed)
            .child(div().flex_1())
            .children(steps)
            .children(again)
            .children(uses)
            .children(back);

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
                // The first row is that of a file, and the user came for a line.
                if workspace.search_panel.chosen == 0 {
                    workspace.found_below(&SelectBelow, window, cx);
                }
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
        let fields = panel.uses.is_none().then_some(fields);
        let warning = panel.uses.as_ref().and_then(|uses| uses.warning.clone()).map(|warning| {
            div().debug_selector(|| format!("warning:{warning}")).text_color(rgb(theme.warning)).child(warning)
        });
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
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px(px(18.0))
                    .children(fields)
                    .children(warning)
                    .children(mistake),
            )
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
