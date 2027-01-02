//! Completion: a list of what could be typed at the caret.
//!
//! It appears while the user types a name, and with Ctrl+Space. Each letter asks the language server again, because servers leave out
//! what does not fit the letters so far. Until the new answer is there, the last list is shown, as far as it still fits.
//!
//! Only one question is asked at a time about each document. A slow server would otherwise work through questions whose answers
//! nobody wants any more.

use crate::document::{Document, edit_of};
use crate::editor::{Editor, Typed, caret};
use crate::keys::Complete;
use crate::popup::{Content, Popup, Spot};
use crate::workspace::Workspace;
use gpui::{Context, Entity, EntityId, Window};
use protocol::{Completion, Failure, LanguageAsk, Response, language_servers};
use std::{cmp::Ordering, collections::HashSet, ops::Range};
use text::{Edit, MAX_BYTES};

/// The questions that are still to be asked.
#[derive(Default)]
pub(crate) struct Wishes {
    /// Where the user wants to see suggestions. A new wish replaces the last one.
    next: Option<Wish>,
    /// The documents about which an answer is awaited. The next question about the same one is asked after it.
    asking: HashSet<EntityId>,
}

struct Wish {
    spot: Spot,
    /// Whether the user pressed the key for it. Then they are told if there is nothing to show.
    is_command: bool,
}

/// The answer to one question, and which part of it fits the name before the caret.
pub(crate) struct Suggestions {
    /// The caret when the question was asked.
    asked_at: usize,
    /// How long the text was then.
    asked_length: usize,
    /// Where the name starts that is to be completed, and what it was then.
    name_start: usize,
    asked_name: String,
    all: Vec<Suggestion>,
    /// What to show, as positions in `all`. The best is the first.
    fitting: Vec<usize>,
}

#[derive(Debug)]
pub(crate) struct Suggestion {
    label: String,
    detail: String,
    /// In the text that the question was asked about, from top to bottom.
    edits: Vec<Edit>,
    /// Which of the edits is the one at the caret. Another one can add an import.
    main: usize,
}

impl Suggestions {
    /// Takes in an answer about the text as it is now.
    fn new(found: Vec<Completion>, name: &str, at: usize, document: &Document) -> Self {
        let name_start = at - name.len();
        let suggestion = |Completion { label, detail, edits }| {
            let edits: Option<Vec<_>> = edits.into_iter().map(|edit| edit_of(document, edit)).collect();
            let edits = document.check_edits(edits?).ok()?;
            let main = edits.iter().rposition(|edit| edit.range.start <= at && at <= edit.range.end)?;
            let detail = detail.unwrap_or_default();
            Some(Suggestion { label, detail, edits, main })
        };
        let all = found.into_iter().filter_map(suggestion).collect();
        let (asked_length, asked_name) = (document.len(), name.into());
        let mut suggestions = Self { asked_at: at, asked_length, name_start, asked_name, all, fitting: Vec::new() };
        suggestions.filter(name);
        suggestions
    }

    /// Keeps what fits a name. What fits equally well stays in the order of the server.
    fn filter(&mut self, name: &str) {
        // An edit that starts inside the name needs the letters before it.
        let kept = self.asked_name.bytes().zip(name.bytes()).take_while(|(asked, now)| asked == now).count();
        let can_be_made = |one: &Suggestion| one.edits[one.main].range.start <= self.name_start + kept;
        let all = self.all.iter().enumerate().filter(|(_, one)| can_be_made(one));
        let fits = all.filter_map(|(index, one)| Some((fit(&one.label, name)?, index)));
        let mut fits: Vec<_> = fits.collect();
        fits.sort();
        self.fitting = fits.into_iter().map(|(_, index)| index).collect();
    }

    pub fn count(&self) -> usize {
        self.fitting.len()
    }

    pub fn get(&self, index: usize) -> Option<&Suggestion> {
        Some(&self.all[*self.fitting.get(index)?])
    }

    pub fn row(&self, index: usize) -> Option<(&str, &str)> {
        self.get(index).map(|Suggestion { label, detail, .. }| (label.as_str(), detail.as_str()))
    }
}

/// Says how well a suggestion fits what was typed, from 0 for the very same name. Returns `None` if some letter is missing.
fn fit(label: &str, name: &str) -> Option<u8> {
    let label = label.trim_start_matches(|character| !is_in_name(character)); // clangd puts a sign before some.
    if label == name {
        return Some(0);
    }
    let (label, name) = (label.to_lowercase(), name.to_lowercase());
    if label.starts_with(&name) {
        return Some(1);
    }
    let mut rest = label.chars();
    name.chars().all(|wanted| rest.any(|character| character == wanted)).then_some(2)
}

pub(crate) fn is_in_name(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '$'
}

/// The name at the end of a text. It can be empty.
pub(crate) fn last_name(text: &str) -> &str {
    let before = text.trim_end_matches(is_in_name);
    &text[before.len()..]
}

/// The rule for when suggestions appear by themselves: in a name, and where the name of a member must follow. `line` is what stands
/// before the caret. In a comment or a string, the server knows that nothing fits.
fn is_worth_asking(line: &str) -> bool {
    let is_number = |name: &str| name.starts_with(|first: char| first.is_numeric());
    let name = last_name(line);
    let before = &line[..line.len() - name.len()];
    if !name.is_empty() {
        return !is_number(name);
    }
    match before.strip_suffix('.') {
        Some(owner) => !owner.ends_with('.') && !is_number(last_name(owner)), // Neither `0..` nor `1.`
        None => before.ends_with("::") || before.ends_with("->"),
    }
}

impl Editor {
    /// The line of the caret up to the caret.
    fn line_before_caret(&self) -> String {
        let at = self.lead().head;
        self.document.slice(self.whole_line(self.line_of(at)).start..at).expect("the caret is in its line")
    }
}

/// Asking.
impl Workspace {
    pub(crate) fn complete(&mut self, _: &Complete, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor() {
            editor.update(cx, Editor::say_if_read_only);
        }
        self.wish_for_suggestions(true, window, cx);
    }

    /// The user has typed or deleted something at the carets.
    pub(crate) fn typed(&mut self, editor: &Entity<Editor>, typed: Typed, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.has_suggestions();
        if was_open {
            self.follow_name(cx); // A note stays. It may say why nothing was typed.
        }
        let editor = editor.read(cx);
        let line = editor.line_before_caret();
        let has_server = editor.document.path().is_some_and(|path| !language_servers(path).is_empty());
        if has_server && is_worth_asking(&line) && (was_open || typed == Typed::Text) {
            self.wish_for_suggestions(false, window, cx);
        }
    }

    fn wish_for_suggestions(&mut self, is_command: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx) else { return };
        self.wishes.next = Some(Wish { spot, is_command });
        if !self.wishes.asking.insert(spot.editor) {
            return;
        }
        cx.spawn_in(window, async move |workspace, cx| {
            let ask = |workspace: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                workspace.ask_for_next(spot.editor, window, cx)
            };
            while let Ok(Some((wish, answer))) = workspace.update_in(cx, ask) {
                let answer = answer.await;
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.suggestions_came(&wish, answer, window, cx);
                });
            }
        })
        .detach();
    }

    fn has_suggestions(&self) -> bool {
        matches!(&self.popup, Some(Popup { content: Content::Suggestions(_), .. }))
    }

    /// Whether the user still wants to see suggestions there. While a list is open, they may also move in it.
    fn is_wanted(&self, wish: &Wish, window: &Window, cx: &Context<Self>) -> bool {
        self.is_waiting(wish.spot, window, cx) || self.has_suggestions() && self.is_at(wish.spot, window, cx)
    }

    /// Asks the next question about a document, unless the user has gone on without typing.
    fn ask_for_next(
        &mut self,
        editor: EntityId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(Wish, impl Future<Output = Result<Response, Failure>> + use<>)> {
        let wish = self.wishes.next.take_if(|wish| wish.spot.editor == editor);
        let wish = wish.filter(|wish| self.is_wanted(wish, window, cx));
        let asked = wish.and_then(|wish| Some((wish, self.ask_language(LanguageAsk::Complete, cx)?)));
        if asked.is_none() {
            self.wishes.asking.remove(&editor);
        }
        asked
    }

    fn suggestions_came(
        &mut self,
        wish: &Wish,
        answer: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_wanted(wish, window, cx) {
            return;
        }
        let found = match answer {
            Ok(Response::Completions(found)) => found,
            Err(failure) if wish.is_command => return self.note_failure(wish.spot, failure, cx),
            _ => return,
        };
        let Some(editor) = self.editor() else { return };
        let editor = editor.read(cx);
        let name = last_name(&editor.line_before_caret()).to_owned();
        let suggestions = Suggestions::new(found, &name, wish.spot.selection.head, &editor.document);
        if suggestions.count() == 0 {
            self.popup = None;
            if wish.is_command {
                let asked = editor.document.path().and_then(|path| language_servers(path).first());
                let note = match asked.filter(|name| self.tools.is_starting(name)) {
                    Some(name) => format!("Nothing fits here yet. Still loading: {name}."),
                    None => "Nothing fits here.".into(),
                };
                self.note(wish.spot, note, cx);
            }
        } else {
            self.show_suggestions(wish.spot, suggestions);
        }
        cx.notify();
    }

    fn show_suggestions(&mut self, spot: Spot, suggestions: Suggestions) {
        // The user may have chosen a line of the list that this one replaces.
        let last = self.popup.as_ref().filter(|popup| popup.chosen > 0).and_then(|popup| popup.row(popup.chosen));
        let chosen = (0..suggestions.count()).find(|index| last.is_some() && suggestions.row(*index) == last);
        let mut popup = Popup::new(spot, suggestions.name_start, Content::Suggestions(suggestions));
        popup.choose(chosen.unwrap_or(0));
        self.popup = Some(popup);
    }

    /// Fits an open list to the name after a letter was typed or deleted, or closes it.
    fn follow_name(&mut self, cx: &mut Context<Self>) {
        let (Some(popup), Some(spot)) = (self.popup.take(), self.spot(cx)) else { return };
        let (Content::Suggestions(mut suggestions), Some(editor)) = (popup.content, self.editor()) else { return };
        let document = &editor.read(cx).document;
        // Nothing but the end of the name may have changed. Otherwise the edits belong elsewhere now.
        let caret = spot.selection.head;
        let is_same_text = document.selections().len() == 1
            && document.len() + suggestions.asked_at == suggestions.asked_length + caret;
        let name = document.slice(suggestions.name_start..caret).unwrap_or_default();
        if is_same_text && caret > suggestions.name_start && name.chars().all(is_in_name) {
            suggestions.filter(&name);
            if suggestions.count() > 0 {
                self.popup = Some(Popup::new(spot, suggestions.name_start, Content::Suggestions(suggestions)));
            }
        }
    }
}

/// Choosing.
impl Workspace {
    pub(crate) fn take_suggestion(
        &mut self,
        suggestions: &Suggestions,
        chosen: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor().cloned() else { return };
        let suggestion = &suggestions.all[suggestions.fitting[chosen]];
        let is_new = editor.update(cx, |editor, cx| editor.complete(suggestion, suggestions.asked_at, window, cx));
        if !is_new {
            cx.propagate(); // The whole name was typed already, so Enter starts a new line.
        }
    }
}

impl Editor {
    /// Makes the edits of a suggestion as one undo step. Returns false if they would change nothing.
    ///
    /// Other carets get the same text if they are at the same place in the same name. The import is added only once.
    fn complete(
        &mut self,
        suggestion: &Suggestion,
        asked_at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let document = &self.document;
        let at = self.lead().head;
        // What was typed since the question belongs to the main edit, and moved everything behind it.
        let moved = |offset: usize| offset + at - asked_at;
        let edit_now = |(index, Edit { range, insert }): (usize, &Edit)| {
            let range = match index.cmp(&suggestion.main) {
                Ordering::Less => range.clone(),
                Ordering::Equal => range.start..moved(range.end),
                Ordering::Greater => moved(range.start)..moved(range.end),
            };
            Edit { range, insert: document.with_line_endings(insert) }
        };
        let mut edits: Vec<_> = suggestion.edits.iter().enumerate().map(edit_now).collect();
        let main = edits[suggestion.main].clone();
        if edits.iter().all(|edit| document.slice(edit.range.clone()).as_ref() == Some(&edit.insert)) {
            return false;
        }

        // An import is a line of its own. If anything else in this line changes, all of it is about this place only, such as `if x {}`
        // for `x.if`, which also deletes the `x.` before the name.
        let line = self.line_of(at);
        let line_start = self.whole_line(line).start;
        let is_above =
            |Edit { range, insert }: &Edit| range.end < line_start || range.end == line_start && insert.ends_with('\n');
        let is_here = |edit: &Edit| !is_above(edit) && self.line_of(edit.range.start) <= line;
        let is_about_name = !edits.iter().enumerate().any(|(index, edit)| index != suggestion.main && is_here(edit));
        let old = document.slice(main.range.clone());
        let in_name = |caret: usize| {
            let name = self.name_at(caret);
            (caret - name.start, document.slice(name))
        };
        let main_in_name = in_name(at);
        let mut carets = document.selections().to_vec();
        let mut places: Vec<Range<usize>> = Vec::new();
        for selection in &mut carets {
            let (before, after) = (at - main.range.start, main.range.end - at);
            let Some(start) = selection.head.checked_sub(before) else { continue };
            let range = start..selection.head + after;
            // The carets are sorted, so of the places so far only the last one can reach this one.
            let mut near = edits.iter().map(|edit| &edit.range).chain(places.last());
            let is_free = near.all(|near| near.end <= range.start || range.end <= near.start);
            let is_same = is_about_name
                && selection.anchor == selection.head
                && is_free
                && document.slice(range.clone()) == old
                && in_name(selection.head) == main_in_name;
            if selection.head == at || is_same {
                *selection = caret(range.end);
                places.push(range);
            }
        }
        if main.insert.len().saturating_mul(places.len()) > MAX_BYTES {
            self.finish_single_edit(None, window, cx); // Before it is copied for each caret.
            return true;
        }
        edits.remove(suggestion.main);
        edits.extend(places.into_iter().map(|range| Edit { range, insert: main.insert.clone() }));
        let change = self.document.edit(|buffer| buffer.select_and_edit(carets, edits).ok());
        self.finish_single_edit(change, window, cx);
        true
    }
}
