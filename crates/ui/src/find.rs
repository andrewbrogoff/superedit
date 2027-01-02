//! The bar that finds and replaces text in the document in front, or in what a program has printed.
//!
//! A large text takes many frames to search. So that is done on another thread, in a copy of the text. If the text changes in the
//! meantime, what was found moves along with it, and then the new text is searched. A program can print all the time, so a search that
//! ended with each change would never find anything.
//!
//! Each step to a match is a search too, because the bar knows only the first [`MOST_MARKED`] matches, and none while it is closed.

use crate::button::{button, sign_button};
use crate::editor::{Edited, Editor, caret, range_of};
use crate::icon::{ARROW_DOWN, ARROW_UP, icon};
use crate::keys::{
    self, FindText, KeepOneCaret, LeavePanel, MatchCase, NextMatch, OpenSelected, PreviousMatch, RegularExpression,
    ReplaceText, WholeWords,
};
use crate::problems::follow;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    Action, App, Context, Div, Entity, EntityId, FocusHandle, Stateful, Task, Toggled, Window, div, prelude::*, px, rgb,
};
use std::{ops::Range, sync::Arc};
use text::{Change, Edit, Group, MAX_BYTES, Pattern, Query, Selection};

/// What there is to say if the text does not have it.
const NOTHING: &str = "No matches";

/// Only this many matches are marked and counted.
const MOST_MARKED: usize = 10_000;

/// After more edits at once or during one search than this, it is quicker to wait for the next result than to move all marks.
const MOST_FOLLOWED: usize = 100;

/// A held key can come faster than a search in a large text ends. Without a limit, the selection would run on after the key is let go.
const MOST_WAITING: usize = 10;

/// Nobody looks for a longer text than this, in bytes. It may just be selected.
pub(crate) const MOST_LOOKED_FOR: usize = 1000;

pub(crate) struct Find {
    is_shown: bool,
    /// Whether there is a second field, for what takes the place of a match.
    replaces: bool,
    /// Whether it searches what a program has printed.
    in_printout: bool,
    /// Of the whole bar.
    pub focus: FocusHandle,
    field: Entity<Editor>,
    with: Entity<Editor>,
    query: Query,
    /// The editor that was searched last, and the version of its text.
    searched: Option<(EntityId, u64)>,
    search: Option<Search>,
    /// Where the user began to type what they look for. Each letter can lead to another match, but they all count from here.
    from: Option<Range<usize>>,
    /// The match that the last step has selected, and the editor and the version of the text it is in.
    selected: Option<(EntityId, u64, Range<usize>)>,
    /// Whether there are more matches than the marked ones, or what is wrong with the query. `None` without a result.
    result: Option<Result<bool, String>>,
    /// What else there is to say, until the user goes on.
    news: Option<(String, u64)>,
    replacing: Option<Task<()>>,
}

/// A search that is under way. Without this, the thread stops at the next line or match.
struct Search {
    /// The editor, and what was selected in it.
    start: (EntityId, Range<usize>),
    /// The steps that it makes, and those that the user has asked for since. They are for the next search.
    ways: Vec<Way>,
    next: Vec<Way>,
    /// What [`Workspace::user_acted`] had counted at the last of these steps.
    acts: u64,
    _wanted: Arc<()>,
    _task: Task<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// To the selection if that is a match, or to the next one.
    Nearest,
    Next,
    Previous,
}

/// What a search has found.
#[derive(Default)]
struct Found {
    marks: Vec<Range<usize>>,
    has_more: bool,
    /// Where the last step leads, with the line around it.
    goal: Option<(Range<usize>, Range<usize>)>,
    /// What to say about the step.
    news: Option<&'static str>,
}

impl Find {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            replaces: false,
            in_printout: false,
            focus: cx.focus_handle(),
            field: field("Find", "", cx),
            with: field("Replace with", "", cx),
            query: Query::default(),
            searched: None,
            search: None,
            from: None,
            selected: None,
            result: None,
            news: None,
            replacing: None,
        }
    }

    /// What the bar looks for, if the keyboard is in it.
    pub(crate) fn typed(&self, window: &Window, cx: &App) -> Option<Query> {
        self.focus.contains_focused(window, cx).then(|| self.query.clone())
    }
}

/// Makes a field in which everything is selected.
pub(crate) fn field(name: &'static str, text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    let field = cx.new(|cx| {
        let mut editor = Editor::field(name, text, cx);
        editor.focus = editor.focus.tab_stop(true).tab_index(-1); // Tab goes from one field to the other before the buttons.
        editor.select(vec![Selection { anchor: 0, head: text.len() }]);
        editor
    });
    cx.subscribe(&field, Workspace::field_was_edited).detach();
    field
}

/// Searches a text, and goes some steps from a place in it. It ends early if `is_wanted` says no.
fn search(
    text: &str,
    query: &Query,
    ways: &[Way],
    from: Range<usize>,
    is_wanted: impl Fn() -> bool,
) -> Result<Found, String> {
    let pattern = Pattern::new(query)?;
    let matches = || pattern.find(text, &is_wanted);
    let mut marks: Vec<_> = matches().take(MOST_MARKED + 1).collect();
    let has_more = marks.len() > MOST_MARKED;
    marks.truncate(MOST_MARKED);
    let first = marks.first().cloned();
    let rest = || has_more.then(|| matches().skip(MOST_MARKED)).into_iter().flatten();
    let all = || marks.iter().cloned().chain(rest());
    let after = |place| all().find(|found| found.start >= place);
    let (mut goal, mut news) = (None, None);
    for way in ways {
        let from = goal.unwrap_or(from.clone());
        (goal, news) = match way {
            Way::Nearest => (after(from.start), None),
            Way::Next => (after(from.end), Some("Went on from the start")),
            Way::Previous => (all().take_while(|found| found.end <= from.start).last(), Some("Went on from the end")),
        };
        if goal.is_some() {
            news = None;
        } else {
            goal = if *way == Way::Previous { all().last() } else { first.clone() };
        }
    }
    let news = news.filter(|_| goal.is_some());
    let goal = goal.map(|goal| {
        let before = text[..goal.start].rsplit(['\n', '\r']).next().unwrap_or_default();
        let end = text[goal.end..].find(['\n', '\r']).map_or(text.len(), |place| goal.end + place);
        (goal.clone(), goal.start - before.len()..end)
    });
    Ok(Found { marks, has_more, goal, news })
}

/// Where a place is after some edits, which came one after the other. `None` if one of them touches it.
fn after(mut place: Range<usize>, edits: &[(Range<usize>, usize)]) -> Option<Range<usize>> {
    for (removed, inserted) in edits {
        if removed.end < place.start {
            let start = place.start - removed.len() + inserted;
            place = start..start + place.len();
        } else if removed.start <= place.end {
            return None;
        }
    }
    Some(place)
}

/// Opening and closing.
impl Workspace {
    pub(crate) fn find_text(&mut self, _: &FindText, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }

    pub(crate) fn replace_text(&mut self, _: &ReplaceText, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(true, window, cx);
    }

    fn open_find(&mut self, replaces: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_searched(window, cx);
        let Some(editor) = self.searched_editor(cx) else { return };
        let (id, editor) = (editor.entity_id(), editor.read(cx));
        let place = range_of(&editor.lead());
        let is_short = !place.is_empty() && place.len() <= MOST_LOOKED_FOR;
        let selected = is_short.then(|| editor.document.slice(place.clone())).flatten();
        let selected = selected.filter(|text| !text.contains(['\n', '\r']));
        // The user has not selected a match. It was found with what they have written, and that may be a regular expression.
        let is_match = self.find.selected == Some((id, editor.document.version(), place));
        if let Some(text) = selected
            && !is_match
            && !self.find.focus.contains_focused(window, cx)
        {
            self.find.query.look_for(&text);
        }
        self.find.is_shown = true;
        self.find.replaces = replaces;
        self.find.searched = None; // So the next drawing starts a search.
        self.find.field = field("Find", &self.find.query.text.clone(), cx);
        window.focus(&self.find.field.read(cx).focus.clone(), cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.is_shown = false;
        self.find.search = None;
        self.unmark(cx);
        if self.find.focus.contains_focused(window, cx) {
            match self.searched_editor(cx).filter(|_| self.find.in_printout) {
                Some(printout) => window.focus(&printout.read(cx).focus.clone(), cx),
                None => self.focus_document(window, cx),
            }
        }
        cx.notify();
    }

    pub(crate) fn close_find_from_text(&mut self, _: &KeepOneCaret, window: &mut Window, cx: &mut Context<Self>) {
        self.close_find(window, cx);
    }

    /// Escape in the bar, or in what a program has printed.
    pub(crate) fn leave_find(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_shown {
            self.close_find(window, cx);
        } else {
            cx.propagate();
        }
    }

    /// The output is searched if the keyboard is there or in its bar, and otherwise the document.
    fn choose_searched(&mut self, window: &Window, cx: &App) {
        self.find.in_printout =
            window.focused(cx).is_some_and(|keyboard| self.searches_printout(&keyboard, window, cx));
    }

    fn searches_printout(&self, keyboard: &FocusHandle, window: &Window, cx: &App) -> bool {
        if self.find.focus.contains(keyboard, window) {
            return self.find.in_printout;
        }
        self.drawn_printout().is_some_and(|shown| shown.read(cx).editor.read(cx).focus == *keyboard)
    }

    /// Whether there is something to search from where the keyboard is.
    pub(crate) fn can_search(&self, keyboard: &FocusHandle, window: &Window, cx: &App) -> bool {
        self.editor().is_some() || self.searches_printout(keyboard, window, cx)
    }

    fn searched_editor(&self, cx: &App) -> Option<Entity<Editor>> {
        if self.find.in_printout {
            return self.drawn_printout().map(|shown| shown.read(cx).editor.clone());
        }
        self.editor().cloned()
    }
}

/// Searching.
impl Workspace {
    /// Searches again if there is another text than before, but only once the running search has ended. This is called before each
    /// drawing.
    pub(crate) fn keep_searching(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.is_shown {
            return;
        }
        if self.find.in_printout && self.drawn_printout().is_none() {
            return self.close_find(window, cx);
        }
        let now = self.searched_editor(cx).map(|editor| (editor.entity_id(), editor.read(cx).document.version()));
        let is_running = self.find.search.is_some() && now.map(|(id, _)| id) == self.find.searched.map(|(id, _)| id);
        if now != self.find.searched && !is_running {
            self.search(Vec::new(), cx);
        }
    }

    /// Starts a search that takes the place of the last one.
    fn search(&mut self, ways: Vec<Way>, cx: &mut Context<Self>) {
        self.find.search = None;
        let before = self.find.searched.take();
        let Some(editor) = self.searched_editor(cx) else { return };
        let shown = editor.read(cx);
        let (id, version, here) = (editor.entity_id(), shown.document.version(), range_of(&shown.lead()));
        let text = shown.document.text_later();
        self.find.searched = Some((id, version));
        if before.is_none_or(|(before, _)| before != id) {
            self.find.result = None;
        }
        if self.find.query.text.is_empty() {
            self.find.result = None;
            return self.unmark(cx);
        }
        let is_match = self.find.selected == Some((id, version, here.clone()));
        let is_typing = ways == [Way::Nearest];
        let from = self.find.from.take().filter(|_| is_typing && is_match).unwrap_or(here.clone());
        self.find.from = is_typing.then(|| from.clone());
        editor.update(cx, |editor, _| editor.found_since = Some(Vec::new()));
        let (query, steps) = (self.find.query.clone(), ways.clone());
        let wanted = Arc::new(());
        let is_wanted = Arc::downgrade(&wanted);
        let found =
            cx.background_spawn(async move { search(&text(), &query, &steps, from, || is_wanted.upgrade().is_some()) });
        let task = cx.spawn(async move |workspace, cx| {
            let found = found.await;
            let _ = workspace.update(cx, |workspace, cx| workspace.search_has_ended(&editor, found, cx));
        });
        let (start, acts) = ((id, here), self.acts);
        self.find.search = Some(Search { start, ways, next: Vec::new(), acts, _wanted: wanted, _task: task });
    }

    fn search_has_ended(&mut self, editor: &Entity<Editor>, found: Result<Found, String>, cx: &mut Context<Self>) {
        let Some(Search { ways, next, acts, .. }) = self.find.search.take() else { return };
        cx.notify(); // If the text has changed, or another one is in front, the next drawing starts another search.
        let is_going = acts == self.acts;
        let result = found.as_ref().map(|found| found.has_more).map_err(Clone::clone);
        let Found { marks, goal, news, .. } = found.unwrap_or_default();
        let since = editor.update(cx, |editor, _| editor.found_since.take());
        let now = |place| after(place, since.as_ref()?);
        // Another word in the line can decide whether this is still a match.
        let goal = goal.filter(|_| is_going).map(|(goal, line)| {
            let start = now(line.clone())?.start + goal.start - line.start;
            Some(start..start + goal.len())
        });
        if since.is_none() || goal == Some(None) {
            // The text is quite another one now.
            if is_going {
                self.search([ways, next].concat(), cx);
            }
            return;
        }
        let marks: Vec<_> = marks.into_iter().filter_map(now).collect();
        let news = match &result {
            _ if !is_going => None,
            // The bar says the next two anyway.
            Err(reason) if !self.find.is_shown => Some(reason.clone()),
            Ok(_) if !self.find.is_shown && marks.is_empty() => Some(NOTHING.into()),
            _ => news.map(String::from),
        };
        self.find.result = Some(result);
        self.unmark(cx);
        editor.update(cx, |editor, cx| {
            if self.find.is_shown {
                editor.found = marks;
            }
            if let Some(goal) = goal.flatten() {
                self.find.selected = Some((cx.entity_id(), editor.document.version(), goal.clone()));
                editor.go_to_selection(Selection { anchor: goal.start, head: goal.end }, cx);
            }
        });
        if is_going && !next.is_empty() {
            self.search(next, cx);
        } else if let Some(news) = news {
            self.say(news, cx);
        }
    }

    /// Says something about the last command, in the bar or at the caret.
    fn say(&mut self, news: String, cx: &mut Context<Self>) {
        if self.find.is_shown {
            self.find.news = Some((news, self.acts));
        } else if let Some(spot) = self.spot(cx) {
            match self.is_busy_with(spot.editor) {
                true => self.tell(news, cx), // A note would take the place of the box.
                false => self.note(spot, news, cx),
            }
        }
        cx.notify();
    }

    fn unmark(&self, cx: &mut Context<Self>) {
        let printouts = self.printouts().map(|printout| printout.read(cx).editor.clone());
        for editor in self.editors.iter().chain(&printouts) {
            editor.update(cx, |editor, _| {
                editor.found.clear();
                editor.found_since = None;
            });
        }
    }

    pub(crate) fn next_match(&mut self, _: &NextMatch, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_searched(window, cx);
        self.go_to_match(Way::Next, window, cx);
    }

    pub(crate) fn previous_match(&mut self, _: &PreviousMatch, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_searched(window, cx);
        self.go_to_match(Way::Previous, window, cx);
    }

    fn go_to_match(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.query.text.is_empty() {
            return self.open_find(self.find.replaces, window, cx);
        }
        self.find.is_shown |= self.find.in_printout; // There is no other place to say something about the output.
        let Some(editor) = self.searched_editor(cx) else { return };
        let here = (editor.entity_id(), range_of(&editor.read(cx).lead()));
        match self.find.search.as_mut().filter(|search| search.start == here) {
            // A held key would otherwise end each search in a large text before that has found anything.
            Some(search) => {
                search.acts = self.acts;
                if search.next.len() < MOST_WAITING {
                    search.next.push(way);
                }
            }
            None => self.search(vec![way], cx),
        }
    }

    fn field_was_edited(&mut self, field: Entity<Editor>, _: &Edited, cx: &mut Context<Self>) {
        self.user_acted(cx); // Input methods write without a key.
        if keep_one_line(&field, cx) {
            return;
        }
        let text = field.read(cx).document.text();
        if field == self.find.field {
            self.find.query.text = text;
            self.search(vec![Way::Nearest], cx);
        }
        self.search_field_was_edited(&field, cx);
        cx.notify();
    }

    fn turn_switch(&mut self, switch: fn(&mut Query) -> &mut bool, cx: &mut Context<Self>) {
        *switch(&mut self.find.query) ^= true;
        self.search(vec![Way::Nearest], cx);
        cx.notify();
    }
}

/// Replacing.
impl Workspace {
    /// Replaces the selected match and goes to the next one, or replaces all of them. If no match is selected, it only goes there.
    fn replace(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.searched_editor(cx).filter(|_| self.find.replacing.is_none()) else { return };
        let shown = editor.read(cx);
        let (text, version, selected) =
            (shown.document.text_later(), shown.document.version(), shown.document.selections().to_vec());
        let (query, with) = (self.find.query.clone(), self.find.with.read(cx).document.text());
        let only = (!all).then(|| range_of(&shown.lead()));
        let way_back = self.way_back.iter().filter(|(path, _)| shown.document.path() == Some(path));
        let mut kept: Vec<_> = way_back.map(|(_, place)| *place).chain(shown.kept_places()).collect();
        kept.sort_unstable();
        let edits = cx.background_spawn(async move {
            let pattern = Pattern::new(&query).ok()?; // The bar says what is wrong.
            Some(pattern.replacements(&text(), only.as_ref(), &with, MAX_BYTES, &kept))
        });
        let acts = self.acts;
        self.find.replacing = Some(cx.spawn_in(window, async move |workspace, cx| {
            let edits = edits.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.find.replacing = None;
                let Some(edits) = edits.filter(|_| workspace.editors.contains(&editor)) else { return };
                let shown = editor.read(cx);
                if shown.document.version() != version || shown.document.selections() != selected {
                    return workspace
                        .say("Nothing was replaced, because the text or the selection has changed".into(), cx);
                }
                if workspace.is_busy_with(editor.entity_id()) {
                    return workspace
                        .say("Nothing was replaced, because a rename or a list of choices came first".into(), cx);
                }
                let Some((edits, count)) = edits else {
                    return editor.update(cx, |editor, cx| editor.finish_single_edit(None, window, cx));
                };
                let is_waiting = workspace.acts == acts;
                if count > 0 {
                    editor.update(cx, |editor, cx| editor.replace(edits, all, window, cx));
                }
                // Later, because the edit first tells the workspace that the user has acted.
                cx.defer_in(window, move |workspace, window, cx| {
                    if workspace.searched_editor(cx).as_ref() != Some(&editor) {
                        return; // The user has gone to another tab.
                    }
                    if all && count > 0 && is_waiting && workspace.find.focus.contains_focused(window, cx) {
                        workspace.focus_document(window, cx); // So Undo takes it back, and not what was typed in a field.
                    }
                    if !all {
                        workspace.go_to_match(Way::Next, window, cx);
                    } else if count > 0 {
                        workspace.say(format!("Replaced {}", with_commas(count)), cx);
                    }
                });
            });
        }));
    }
}

impl Editor {
    /// Makes the edits that replace one match or all.
    fn replace(&mut self, edits: Vec<Edit>, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let reveal = self.reveal;
        let change = self.document.edit(|buffer| {
            if !all {
                return buffer.replace(edits, Group::New).ok();
            }
            // What is selected was a match. The next letter must not replace it again.
            let carets = buffer.selections().iter().map(|one| caret(range_of(one).end)).collect();
            buffer.select_and_edit(carets, edits).ok()
        });
        self.finish_single_edit(change, window, cx);
        if all {
            self.reveal = reveal; // The view stays where it was.
        }
    }

    /// Moves the marks of matches along with a change.
    pub(crate) fn found_follow(&mut self, change: &Change) {
        if change.edits.len() <= MOST_FOLLOWED {
            self.found.retain_mut(|found| follow(found, &change.edits));
        } else {
            self.found.clear();
        }
        if let Some(since) = &mut self.found_since {
            // From the last to the first, because none of them moves those before it.
            since.extend(change.edits.iter().rev().map(|edit| (edit.range.clone(), edit.insert.len())));
        }
        self.found_since = self.found_since.take().filter(|since| since.len() <= MOST_FOLLOWED);
    }

    /// Everything in the text that must stay with the words around it.
    fn kept_places(&self) -> impl Iterator<Item = usize> {
        let selections = self.document.selections().iter().flat_map(|one| [one.anchor, one.head]);
        let marks = self.marks.iter().flat_map(|mark| [mark.range.start, mark.range.end]);
        selections.chain(marks).chain(self.places_of_breakpoints())
    }
}

/// Drawing it.
impl Workspace {
    /// The bar, if this is the place for it.
    pub(crate) fn render_find(&self, in_printout: bool, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let find = &self.find;
        if !find.is_shown || find.in_printout != in_printout {
            return None;
        }
        let editor = self.searched_editor(cx)?;
        let theme = theme(cx);
        let first = render_field(&find.field, window, cx).on_action(
            cx.listener(|workspace, _: &OpenSelected, window, cx| workspace.go_to_match(Way::Next, window, cx)),
        );
        let switches = [
            self.render_switch("Match case", "Aa", &MatchCase, |query| &mut query.case, cx),
            self.render_switch("Whole words", "W", &WholeWords, |query| &mut query.words, cx),
            self.render_switch("Regular expression", ".*", &RegularExpression, |query| &mut query.regex, cx),
        ];
        let previous = bar_button("Previous match", &PreviousMatch, icon(ARROW_UP, px(16.0), theme.faint_text), cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.go_to_match(Way::Previous, window, cx)));
        let next = bar_button("Next match", &NextMatch, icon(ARROW_DOWN, px(16.0), theme.faint_text), cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.go_to_match(Way::Next, window, cx)));
        // Some input methods keep the key for themselves.
        let everywhere =
            button("in all files", "In all files", cx).on_click(cx.listener(|workspace, _, window, cx| {
                workspace.show_search(Some(workspace.find.query.clone()), None, window, cx);
            }));
        let close = bar_button("Close search", &LeavePanel, "×", cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.close_find(window, cx)));
        let says = self.find_says(editor.read(cx));
        let says = div().debug_selector(|| format!("find says:{says}")).text_color(rgb(theme.faint_text)).child(says);
        let row = || div().flex().flex_wrap().items_center().gap_1();
        let second = (find.replaces && !in_printout).then(|| {
            let with = render_field(&find.with, window, cx)
                .on_action(cx.listener(|workspace, _: &OpenSelected, window, cx| workspace.replace(false, window, cx)));
            let one = button("replace", "Replace", cx)
                .on_click(cx.listener(|workspace, _, window, cx| workspace.replace(false, window, cx)));
            let all = button("replace all", "Replace all", cx)
                .on_click(cx.listener(|workspace, _, window, cx| workspace.replace(true, window, cx)));
            row().child(with).child(one).child(all)
        });
        let mistake = find.result.as_ref().and_then(|result| result.as_ref().err());
        let mistake = mistake.map(|reason| {
            div().debug_selector(|| format!("mistake:{reason}")).text_color(rgb(theme.error)).child(reason.clone())
        });
        let bar = div()
            .debug_selector(|| "find".into())
            .key_context(keys::FIND)
            .track_focus(&find.focus)
            .tab_group()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .on_action(
                cx.listener(|workspace, _: &MatchCase, _, cx| workspace.turn_switch(|query| &mut query.case, cx)),
            )
            .on_action(
                cx.listener(|workspace, _: &WholeWords, _, cx| workspace.turn_switch(|query| &mut query.words, cx)),
            )
            .on_action(cx.listener(|workspace, _: &RegularExpression, _, cx| {
                workspace.turn_switch(|query| &mut query.regex, cx);
            }))
            .on_action(cx.listener(Self::leave_find));
        let first = row().child(first).children(switches).child(previous).child(next);
        let first = first.child(everywhere).child(close).child(says);
        Some(bar.child(first).children(mistake).children(second))
    }

    fn render_switch(
        &self,
        name: &'static str,
        sign: &'static str,
        shortcut: &dyn Action,
        switch: fn(&mut Query) -> &mut bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_on = *switch(&mut self.find.query.clone());
        switch_button(name, sign, shortcut, is_on, cx)
            .on_click(cx.listener(move |workspace, _, _, cx| workspace.turn_switch(switch, cx)))
    }

    /// Such as `3 of 17`, and what the last command has done.
    fn find_says(&self, editor: &Editor) -> String {
        let count = editor.found.len();
        let total = with_commas(count);
        let selected = range_of(&editor.lead());
        let place = editor.found.binary_search_by_key(&selected.start, |found| found.start);
        let place = place.ok().filter(|index| editor.found[*index] == selected).map(|index| with_commas(index + 1));
        let matches = match (&self.find.result, place) {
            (None | Some(Err(_)), _) => String::new(),
            (Some(Ok(_)), _) if count == 0 => NOTHING.into(),
            (Some(Ok(true)), Some(place)) => format!("{place} of more than {total}"),
            (Some(Ok(true)), None) => format!("More than {total} matches"),
            (_, Some(place)) => format!("{place} of {total}"),
            (_, None) if count == 1 => "1 match".into(),
            (_, None) => format!("{total} matches"),
        };
        let news = self.find.news.as_ref().filter(|(_, acts)| *acts == self.acts).map(|(news, _)| news.clone());
        [Some(matches), news].into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(". ")
    }
}

/// A button that turns one of the ways to search on or off.
pub(crate) fn switch_button(
    name: &'static str,
    sign: &'static str,
    shortcut: &dyn Action,
    is_on: bool,
    cx: &App,
) -> Stateful<Div> {
    sign_button(name, name, Some(shortcut), sign, is_on, cx).size(px(26.0)).rounded_md().aria_toggled(if is_on {
        Toggled::True
    } else {
        Toggled::False
    })
}

pub(crate) fn bar_button(name: &'static str, shortcut: &dyn Action, sign: impl IntoElement, cx: &App) -> Stateful<Div> {
    sign_button(name, name, Some(shortcut), sign, false, cx).size(px(26.0)).rounded_md()
}

/// Takes pasted line endings out of a field that shows one line. Returns whether there were any. Then the field says once more that it
/// was edited.
pub(crate) fn keep_one_line(field: &Entity<Editor>, cx: &mut App) -> bool {
    let text = field.read(cx).document.text();
    if !text.contains(['\n', '\r']) {
        return false;
    }
    let without = |text: &str| text.replace(['\n', '\r'], "");
    let place = without(&text[..field.read(cx).lead().head]).len();
    fill(field, without(&text), place, cx);
    true
}

/// Gives a field another text, which must be short, and puts the caret there.
pub(crate) fn fill(field: &Entity<Editor>, text: String, place: usize, cx: &mut App) {
    field.update(cx, |field, cx| {
        let edit = Edit { range: 0..field.document.len(), insert: text };
        let change = field.document.edit(|buffer| buffer.edit(vec![edit], Group::Join).ok());
        field.follow(change.expect("the text is short"), cx);
        field.select(vec![caret(place)]);
    });
}

pub(crate) fn render_field(field: &Entity<Editor>, window: &Window, cx: &App) -> Div {
    let theme = theme(cx);
    let editor = field.read(cx);
    let name = editor.name.unwrap_or_default();
    let border = if editor.focus.is_focused(window) { theme.accent } else { theme.border };
    // Not under the caret.
    let hint = div().debug_selector(|| format!("hint:{name}")).absolute().top_0().left_2();
    let hint = hint.text_color(rgb(theme.faint_text)).child(name);
    div()
        .debug_selector(|| format!("{name}:{}", editor.document.text()))
        .relative()
        .flex_1()
        .min_w(px(120.0))
        .max_w(px(360.0))
        .h(px(26.0))
        .px_1()
        .border_1()
        .border_color(rgb(border))
        .rounded_md()
        .bg(rgb(theme.background))
        .child(field.clone())
        .when(editor.document.len() == 0, |field| field.child(hint))
}

/// Such as `23,456`.
pub(crate) fn with_commas(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}
