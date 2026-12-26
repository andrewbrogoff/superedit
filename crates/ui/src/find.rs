//! The bar that finds and replaces text in the document in front, or in what a program has printed.
//!
//! A large text takes many frames to search. So that is done on another thread, in a copy of the text. A result counts only for the
//! text that it was made for, and only the newest search counts. Until the next result is there, the marks move along with the text.
//!
//! Each step to a match is a search too, because the bar knows only the first [`MOST_MARKED`] matches, and none while it is closed.

use crate::button::{button, sign_button};
use crate::document::Document;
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

/// After more edits at once than this, it is quicker to wait for the next result than to move all marks.
const MOST_FOLLOWED: usize = 100;

pub(crate) struct Find {
    is_shown: bool,
    /// Whether there is a second field, for what takes the place of a match.
    replaces: bool,
    /// Whether it searches what a program has printed.
    in_printout: bool,
    /// Of the whole bar.
    focus: FocusHandle,
    field: Entity<Editor>,
    with: Entity<Editor>,
    query: Query,
    /// The editor that was searched last, and the version of its text.
    searched: Option<(EntityId, u64)>,
    search: Option<Search>,
    /// Where the user wants to go once the search has ended, and what [`Workspace::user_acted`] had counted then.
    way: Option<(Way, u64)>,
    /// The match that the last step has selected, and the editor and the version of the text it is in.
    selected: Option<(EntityId, u64, Range<usize>)>,
    /// Whether there are more matches than the marked ones, or what is wrong with the query. `None` without a result.
    result: Option<Result<bool, String>>,
    /// What else there is to say, until the user goes on.
    news: Option<(String, u64)>,
    replacing: Option<Task<()>>,
}

/// A search that is under way. Without this, the thread stops at the next match.
struct Search {
    _wanted: Arc<()>,
    _task: Task<()>,
}

#[derive(Clone, Copy)]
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
    /// Where the step leads.
    goal: Option<Range<usize>>,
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
            field: field("", cx),
            with: field("", cx),
            query: Query::default(),
            searched: None,
            search: None,
            way: None,
            selected: None,
            result: None,
            news: None,
            replacing: None,
        }
    }
}

/// Makes a field in which everything is selected.
fn field(text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    let field = cx.new(|cx| {
        let mut editor = Editor::new(Document::field(text), None, cx);
        editor.focus = editor.focus.tab_stop(true).tab_index(-1); // Tab goes from one field to the other before the buttons.
        editor.select(vec![Selection { anchor: 0, head: text.len() }]);
        editor
    });
    cx.subscribe(&field, Workspace::field_was_edited).detach();
    field
}

/// Searches a text. `is_wanted` ends it early.
fn search(
    text: &str,
    query: &Query,
    way: Option<Way>,
    from: Range<usize>,
    is_wanted: impl Fn() -> bool,
) -> Result<Found, String> {
    let pattern = Pattern::new(query)?;
    let matches = || pattern.find(text).take_while(|_| is_wanted());
    let mut marks: Vec<_> = matches().take(MOST_MARKED + 1).collect();
    let has_more = marks.len() > MOST_MARKED;
    marks.truncate(MOST_MARKED);
    let first = marks.first().cloned();
    let after = |place| matches().find(|found| found.start >= place);
    let (goal, around, news) = match way {
        None => (None, None, None),
        Some(Way::Nearest) => (after(from.start), first, None),
        Some(Way::Next) => (after(from.end), first, Some("Went on from the start")),
        Some(Way::Previous) => {
            let before = matches().take_while(|found| found.end <= from.start).last();
            let around = if before.is_none() { matches().last() } else { None };
            (before, around, Some("Went on from the end"))
        }
    };
    let is_around = goal.is_none() && around.is_some();
    Ok(Found { marks, has_more, goal: goal.or(around), news: news.filter(|_| is_around) })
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
        let selected = editor.document.slice(place.clone()).unwrap_or_default();
        let is_one_line = !selected.is_empty() && !selected.contains(['\n', '\r']);
        // The user has not selected a match. It was found with what they have written, and that may be a regular expression.
        let is_match = self.find.selected == Some((id, editor.document.version(), place));
        if is_one_line && !is_match && !self.find.focus.contains_focused(window, cx) {
            self.find.query.look_for(&selected);
        }
        self.find.is_shown = true;
        self.find.replaces = replaces;
        self.find.searched = None; // So the next drawing starts a search.
        self.find.field = field(&self.find.query.text.clone(), cx);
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
        if !self.find.focus.contains_focused(window, cx) {
            self.find.in_printout = self.debug_panel.printout.read(cx).editor.read(cx).focus.is_focused(window);
        }
    }

    fn searched_editor(&self, cx: &App) -> Option<Entity<Editor>> {
        if self.find.in_printout {
            return Some(self.debug_panel.printout.read(cx).editor.clone());
        }
        self.editor().cloned()
    }
}

/// Searching.
impl Workspace {
    /// Searches again if there is another text than before. This is called before each drawing.
    pub(crate) fn keep_searching(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.is_shown {
            return;
        }
        if self.find.in_printout && (!self.debug_panel.is_shown || self.output.is_some()) {
            return self.close_find(window, cx);
        }
        let now = self.searched_editor(cx).map(|editor| (editor.entity_id(), editor.read(cx).document.version()));
        if now != self.find.searched {
            // The user still wants to go there: a program can print all the time, and another one can write the file.
            let way = self.find.way.filter(|(_, acts)| *acts == self.acts).map(|(way, _)| way);
            self.search(way, cx);
        }
    }

    /// Starts a search that takes the place of the last one.
    fn search(&mut self, way: Option<Way>, cx: &mut Context<Self>) {
        let editor = self.searched_editor(cx);
        let now = editor.as_ref().map(|editor| (editor.entity_id(), editor.read(cx).document.version()));
        if now.map(|(id, _)| id) != self.find.searched.map(|(id, _)| id) {
            self.find.result = None;
        }
        self.find.searched = now;
        self.find.search = None;
        self.find.way = way.map(|way| (way, self.acts));
        let Some((editor, (_, version))) = editor.zip(now) else { return };
        let shown = editor.read(cx);
        let (text, from, query) = (shown.document.text_later(), range_of(&shown.lead()), self.find.query.clone());
        let wanted = Arc::new(());
        let is_wanted = Arc::downgrade(&wanted);
        let found =
            cx.background_spawn(async move { search(&text(), &query, way, from, || is_wanted.strong_count() > 0) });
        let task = cx.spawn(async move |workspace, cx| {
            let found = found.await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.find.search = None;
                // Otherwise the next drawing starts another search.
                if editor.read(cx).document.version() == version {
                    workspace.search_has_ended(&editor, found, cx);
                }
            });
        });
        self.find.search = Some(Search { _wanted: wanted, _task: task });
    }

    fn search_has_ended(&mut self, editor: &Entity<Editor>, found: Result<Found, String>, cx: &mut Context<Self>) {
        let is_going = self.find.way.take().is_some_and(|(_, acts)| acts == self.acts);
        let result = found.as_ref().map(|found| found.has_more).map_err(Clone::clone);
        let Found { marks, goal, news, .. } = found.unwrap_or_default();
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
            if let Some(goal) = goal.filter(|_| is_going) {
                self.find.selected = Some((cx.entity_id(), editor.document.version(), goal.clone()));
                editor.go_to_selection(Selection { anchor: goal.start, head: goal.end }, cx);
            }
        });
        if let Some(news) = news {
            self.say(news, cx);
        }
        cx.notify();
    }

    /// Says something about the last command, in the bar or at the caret.
    fn say(&mut self, news: String, cx: &mut Context<Self>) {
        if self.find.is_shown {
            self.find.news = Some((news, self.acts));
        } else if let Some(spot) = self.spot(cx) {
            self.note(spot, news, cx);
        }
        cx.notify();
    }

    fn unmark(&self, cx: &mut Context<Self>) {
        let printout = &self.debug_panel.printout.read(cx).editor;
        for editor in self.editors.iter().chain([&printout.clone()]) {
            editor.update(cx, |editor, _| editor.found.clear());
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
        match &mut self.find.way {
            // While the key is held, it would otherwise end each search in a large text before that has found anything.
            Some((_, acts)) if self.find.search.is_some() => *acts = self.acts,
            _ => self.search(Some(way), cx),
        }
    }

    fn field_was_edited(&mut self, field: Entity<Editor>, _: &Edited, cx: &mut Context<Self>) {
        self.user_acted(); // Input methods write without a key.
        let text = field.read(cx).document.text();
        if text.contains(['\n', '\r']) {
            // It was pasted. The field shows one line, and this comes back here.
            let without = |text: &str| text.replace(['\n', '\r'], "");
            return field.update(cx, |field, cx| {
                let place = without(&text[..field.lead().head]).len();
                let edit = Edit { range: 0..text.len(), insert: without(&text) };
                let change = field.document.edit(|buffer| buffer.edit(vec![edit], Group::Join).ok());
                field.follow(change.expect("the text gets shorter"), cx);
                field.select(vec![caret(place)]);
            });
        }
        if field == self.find.field {
            self.find.query.text = text;
            self.search(Some(Way::Nearest), cx);
        }
        cx.notify();
    }

    fn turn_switch(&mut self, switch: fn(&mut Query) -> &mut bool, cx: &mut Context<Self>) {
        *switch(&mut self.find.query) ^= true;
        self.search(Some(Way::Nearest), cx);
        cx.notify();
    }
}

/// Replacing.
impl Workspace {
    /// Replaces the selected match and goes to the next one, or replaces all of them. If no match is selected, it only goes there.
    fn replace(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.searched_editor(cx).filter(|_| self.find.replacing.is_none()) else { return };
        let shown = editor.read(cx);
        let (text, version, selected) = (shown.document.text_later(), shown.document.version(), shown.lead());
        let (query, with) = (self.find.query.clone(), self.find.with.read(cx).document.text());
        let only = (!all).then(|| range_of(&selected));
        let edits = cx.background_spawn(async move {
            let pattern = Pattern::new(&query).ok()?; // The bar says what is wrong.
            Some(pattern.replacements(&text(), only.as_ref(), &with, MAX_BYTES))
        });
        self.find.replacing = Some(cx.spawn_in(window, async move |workspace, cx| {
            let edits = edits.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.find.replacing = None;
                let Some(edits) = edits else { return };
                let shown = editor.read(cx);
                if shown.document.version() != version || !all && shown.lead() != selected {
                    return workspace
                        .say("Nothing was replaced, because the text or the selection has changed".into(), cx);
                }
                let Some((edits, count)) = edits else {
                    return editor.update(cx, |editor, cx| editor.finish_single_edit(None, window, cx));
                };
                if count > 0 {
                    editor.update(cx, |editor, cx| editor.replace(edits, all, window, cx));
                }
                // Later, because the edit first tells the workspace that the user has acted.
                cx.defer_in(window, move |workspace, window, cx| {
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
        let end = edits.first().map_or(0, |edit| edit.range.start + edit.insert.len());
        let change = self.document.edit(|buffer| buffer.edit(edits, Group::New).ok());
        self.finish_single_edit(change, window, cx);
        if all {
            self.reveal = reveal; // The caret stays where it was, and so does the view.
        } else {
            self.select(vec![caret(end)]);
        }
    }

    /// Moves the marks of matches along with a change.
    pub(crate) fn found_follow(&mut self, change: &Change) {
        if change.edits.len() > MOST_FOLLOWED {
            self.found.clear();
        }
        self.found.retain_mut(|found| follow(found, &change.edits));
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
        let first = render_field(&find.field, "Find", window, cx).on_action(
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
        let close = bar_button("Close search", &LeavePanel, "×", cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.close_find(window, cx)));
        let says = self.find_says(editor.read(cx));
        let says = div().debug_selector(|| format!("find says:{says}")).text_color(rgb(theme.faint_text)).child(says);
        let row = || div().flex().flex_wrap().items_center().gap_1();
        let second = (find.replaces && !in_printout).then(|| {
            let with = render_field(&find.with, "Replace with", window, cx)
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
        let first = row().child(first).children(switches).child(previous).child(next).child(close).child(says);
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
        sign_button(name, name, Some(shortcut), sign, is_on, cx)
            .size(px(26.0))
            .rounded_md()
            .aria_toggled(if is_on { Toggled::True } else { Toggled::False })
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
            _ if self.find.query.text.is_empty() => String::new(),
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

fn bar_button(name: &'static str, shortcut: &dyn Action, sign: impl IntoElement, cx: &App) -> Stateful<Div> {
    sign_button(name, name, Some(shortcut), sign, false, cx).size(px(26.0)).rounded_md()
}

fn render_field(field: &Entity<Editor>, name: &'static str, window: &Window, cx: &App) -> Div {
    let theme = theme(cx);
    let editor = field.read(cx);
    let border = if editor.focus.is_focused(window) { theme.accent } else { theme.border };
    // Not under the caret.
    let hint = div().absolute().top_0().left_2().text_color(rgb(theme.faint_text)).child(name);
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
fn with_commas(number: usize) -> String {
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
