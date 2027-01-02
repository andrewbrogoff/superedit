//! Questions about the place of the caret, and the small window there that shows the answer. The mouse can ask too, see `documentation`.
//!
//! The backend needs time to answer, and the user goes on working. So each question remembers its [`Spot`]. An answer counts only if
//! the user is still there and has done nothing since. The small window closes as soon as they are not there any more.

use crate::button::{choosable, floating, line_id};
use crate::completion::Suggestions;
use crate::definition::Definition;
use crate::document::explain;
use crate::documentation::Known;
use crate::editor::Editor;
use crate::fixes::Fixes;
use crate::font::code_font;
use crate::keys::{self, LeavePanel, OpenSelected, SelectAbove, SelectBelow};
use crate::line::column_width;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    AnyElement, App, AvailableSpace, Canvas, Context, Div, ElementId, Entity, EntityId, Pixels, Role, ScrollStrategy,
    Stateful, Task, UniformListScrollHandle, Window, canvas, div, point, prelude::*, px, rgb, size, uniform_list,
};
use protocol::{Failure, LanguageAsk, Place, Request, Response};
use std::ops::Range;
use text::Selection;

/// The largest size of a list, if there is enough room for it.
const WIDTH: Pixels = px(460.0);
pub(crate) const ROW: Pixels = px(24.0);
pub(crate) const MOST_ROWS: usize = 10;
/// What the edges of a list take of its height.
const EDGES: Pixels = px(10.0);
/// Between the text of a line and what else is known about it.
const GAP: Pixels = px(16.0);

/// Where the user is, and when.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Spot {
    pub editor: EntityId,
    pub version: u64,
    pub selection: Selection,
    /// What [`Workspace::user_acted`] had counted.
    pub acts: u64,
}

impl Spot {
    fn is_same_place(self, other: Self) -> bool {
        Self { acts: other.acts, ..self } == other
    }
}

/// The small window.
pub(crate) struct Popup {
    /// It is shown only as long as the user stays here.
    pub spot: Spot,
    /// The place in the text below which it is.
    pub at: usize,
    pub content: Content,
    /// The chosen line of a list.
    pub chosen: usize,
    scroll: UniformListScrollHandle,
}

pub(crate) enum Content {
    /// Says why there is nothing to show.
    Note(String),
    /// What is known about a place.
    Known(Known),
    Suggestions(Suggestions),
    /// A list is on its way. It ends with the small window, and so does the question.
    Coming {
        _task: Task<()>,
    },
    /// The user has to say which one is meant.
    Definitions(Vec<Definition>),
    /// What the tools can do about a problem. It is empty until one of them has answered.
    Fixes(Fixes),
    /// A field for the new name of something. It has the keyboard.
    NewName {
        old: String,
        field: Entity<Editor>,
    },
}

impl Popup {
    pub fn new(spot: Spot, at: usize, content: Content) -> Self {
        Self { spot, at, content, chosen: 0, scroll: UniformListScrollHandle::new() }
    }

    /// The number of lines to choose from.
    fn count(&self) -> usize {
        match &self.content {
            Content::Note(_) | Content::Known(_) | Content::Coming { .. } | Content::NewName { .. } => 0,
            Content::Suggestions(suggestions) => suggestions.count(),
            Content::Definitions(definitions) => definitions.len(),
            Content::Fixes(fixes) => fixes.rows.len(),
        }
    }

    /// Whether a list is still to come here.
    fn is_coming(&self) -> bool {
        match &self.content {
            Content::Coming { .. } => true,
            Content::Fixes(fixes) => fixes.rows.is_empty(),
            _ => false,
        }
    }

    /// Whether the next key of the user is for this window, which stands over the text of this editor.
    fn waits_for_key_in(&self, editor: EntityId) -> bool {
        self.spot.editor == editor && (self.count() > 0 || matches!(self.content, Content::NewName { .. }))
    }

    /// The text of a line, and more about it.
    pub fn row(&self, index: usize) -> Option<(&str, &str)> {
        match &self.content {
            Content::Note(_) | Content::Known(_) | Content::Coming { .. } | Content::NewName { .. } => None,
            Content::Suggestions(suggestions) => suggestions.row(index),
            Content::Definitions(definitions) => Some((&definitions.get(index)?.label, "")),
            Content::Fixes(fixes) => fixes.rows.get(index).map(|row| (&*row.fix.title, &*row.detail)),
        }
    }

    /// The id of a line. It also says what a click does, because two lines can look the same and add different imports.
    fn id(&self, index: usize) -> Option<ElementId> {
        let line = match &self.content {
            Content::Note(_) | Content::Known(_) | Content::Coming { .. } | Content::NewName { .. } => return None,
            Content::Suggestions(suggestions) => format!("{:?}", suggestions.get(index)?),
            Content::Definitions(definitions) => format!("{:?}", definitions.get(index)?),
            Content::Fixes(fixes) => format!("{:?}", fixes.rows.get(index)?),
        };
        Some(line_id(index, line))
    }

    pub fn choose(&mut self, index: usize) {
        self.chosen = index;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
    }
}

/// Asking.
impl Workspace {
    /// Where the user is, unless no document is open.
    pub(crate) fn spot(&self, cx: &App) -> Option<Spot> {
        let editor = self.editor()?;
        let (id, editor) = (editor.entity_id(), editor.read(cx));
        Some(Spot { editor: id, version: editor.document.version(), selection: editor.lead(), acts: self.acts })
    }

    /// Whether a language server can be asked. It cannot if the user does not trust the folder, or if the document has no file yet. Nor does
    /// it know a text that is only the start of a file.
    pub(crate) fn can_ask(&self, cx: &App) -> bool {
        self.editor().is_some_and(|editor| self.can_ask_about(editor, cx))
    }

    fn can_ask_about(&self, editor: &Entity<Editor>, cx: &App) -> bool {
        let document = &editor.read(cx).document;
        self.trusted == Some(true) && document.path().is_some() && document.read_only().is_none()
    }

    /// Asks a language server about the caret, or returns `None` if it cannot be asked.
    pub(crate) fn ask_language(
        &mut self,
        ask: LanguageAsk,
        cx: &mut Context<Self>,
    ) -> Option<impl Future<Output = Result<Response, Failure>> + use<>> {
        let at = self.place_to_ask(self.editor()?.read(cx).lead().head, cx)?;
        Some(self.request(Request::Language { at, ask }, cx))
    }

    /// Makes sure that the servers know the document in front, and returns a place in it. `None` if no server can be asked.
    pub(crate) fn place_to_ask(&mut self, at: usize, cx: &mut Context<Self>) -> Option<Place> {
        let editor = self.editor()?.clone();
        self.place_in(&editor, at, cx)
    }

    /// The same for any open document.
    pub(crate) fn place_in(&mut self, editor: &Entity<Editor>, at: usize, cx: &mut Context<Self>) -> Option<Place> {
        if !self.can_ask_about(editor, cx) {
            return None;
        }
        let editor = editor.read(cx);
        let point = editor.document.point(at).expect("it is a place in the document");
        let at = Place { path: editor.document.path()?.into(), version: editor.document.version(), point };
        self.sync_now(cx);
        Some(at)
    }
}

/// Showing.
impl Workspace {
    /// Shows why there is no answer.
    pub(crate) fn note(&mut self, spot: Spot, text: String, cx: &mut Context<Self>) {
        self.popup = Some(Popup::new(spot, spot.selection.head, Content::Note(text)));
        cx.notify();
    }

    pub(crate) fn note_failure(&mut self, spot: Spot, failure: Failure, cx: &mut Context<Self>) {
        let reason = explain(failure);
        if !self.tools.is_told(&reason) {
            self.note(spot, reason, cx);
        }
    }

    /// Whether the user is still at this place, with the keyboard in the text.
    pub(crate) fn is_at(&self, spot: Spot, window: &Window, cx: &App) -> bool {
        let has_keyboard = self.editor().is_some_and(|editor| editor.read(cx).focus.is_focused(window));
        has_keyboard && self.spot(cx).is_some_and(|now| now.is_same_place(spot))
    }

    /// Whether a late edit of this text would disturb the user: a box or a list over it waits for a key, or a new name for its answer.
    pub(crate) fn is_busy_with(&self, editor: EntityId) -> bool {
        self.renaming.is_some() || self.popup.as_ref().is_some_and(|popup| popup.waits_for_key_in(editor))
    }

    /// Whether the user has done nothing since they were there. After Escape, or after a step to the right and back, they do not
    /// want an answer any more.
    pub(crate) fn is_waiting(&self, spot: Spot, window: &Window, cx: &App) -> bool {
        spot.acts == self.acts && self.is_at(spot, window, cx)
    }

    /// Lets the small window stay after the key or the press that is being handled.
    pub(crate) fn keep_popup(&mut self) {
        if let Some(popup) = &mut self.popup {
            popup.spot.acts = self.acts;
        }
    }

    /// Closes the small window if the user has gone on. This is called before each drawing.
    pub(crate) fn close_old_popup(&mut self, window: &Window, cx: &App) {
        let Some(popup) = &self.popup else { return };
        let keyboard = self.keyboard(window, cx);
        let has_keyboard = |editor: &Entity<Editor>| keyboard.as_ref() == Some(&editor.read(cx).focus);
        let is_same_place = self.spot(cx).is_some_and(|now| now.is_same_place(popup.spot));
        let is_there = match &popup.content {
            // The program has run on, so it can be another value by now.
            Content::Known(Known { value: Some((number, _)), .. }) if *number != self.paused.number => false,
            Content::NewName { field, .. } => is_same_place && has_keyboard(field),
            // The keyboard can be anywhere, and any key closes it.
            Content::Known(known) if known.by_mouse => {
                let is_used = known.selected(cx).is_some() || (self.mouse_is_here)(window);
                // The keys for the list are no sign that the user has gone on, because a command can be about what is marked here.
                let lists_commands = keyboard != window.focused(cx);
                (self.spot(cx) == Some(popup.spot) || lists_commands && is_same_place) && is_used
            }
            _ => is_same_place && self.editor().is_some_and(has_keyboard),
        };
        if !is_there {
            self.popup = None;
        }
    }

    /// Puts what belongs to the small window around the text: its keys, and a canvas that shows it.
    pub(crate) fn with_popup(&self, text: Div, cx: &mut Context<Self>) -> Div {
        if self.popup.is_none() {
            return text;
        }
        text.key_context(keys::POPUP)
            .on_action(cx.listener(Self::row_above))
            .on_action(cx.listener(Self::row_below))
            .on_action(cx.listener(Self::take_chosen))
            .on_action(cx.listener(Self::leave_popup))
            .child(popup_canvas(cx))
    }

    fn leave_popup(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        match self.popup.take() {
            Some(_) => self.focus_document(window, cx),
            None => cx.propagate(),
        }
        cx.notify();
    }

    fn row_above(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_row(|chosen| chosen.saturating_sub(1), cx);
    }

    fn row_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_row(|chosen| chosen + 1, cx);
    }

    fn choose_row(&mut self, next: impl FnOnce(usize) -> usize, cx: &mut Context<Self>) {
        match &mut self.popup {
            Some(popup) if popup.count() > 0 => {
                popup.choose(next(popup.chosen).min(popup.count() - 1));
                cx.notify();
            }
            _ => cx.propagate(), // Then the key does what it does without a small window.
        }
    }

    fn take_chosen(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        self.close_old_popup(window, cx); // A click can come after the caret has moved and before the next drawing.
        if self.popup.as_ref().is_some_and(Popup::is_coming) {
            return; // The key is for the list, which the user expects to be there, and not for the text.
        }
        let Some(Popup { content, chosen, .. }) = self.popup.take() else { return cx.propagate() };
        cx.notify();
        match content {
            Content::Note(_) | Content::Known(_) | Content::Coming { .. } => cx.propagate(),
            Content::NewName { old, field } => self.name_was_given(old, &field, window, cx),
            Content::Suggestions(suggestions) => self.take_suggestion(&suggestions, chosen, window, cx),
            Content::Definitions(mut definitions) => self.go_to(definitions.swap_remove(chosen), window, cx),
            Content::Fixes(fixes) => self.make_fix(fixes, chosen, window, cx),
        }
    }

    /// Makes what the small window shows. `room` is the height that it can have.
    fn render_popup(&self, popup: &Popup, room: Pixels, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = floating(cx)
            .debug_selector(|| "popup".into())
            .occlude() // The text behind it gets no clicks.
            .capture_any_mouse_down(|_, window, _| window.prevent_default()) // The keyboard stays where it is.
            .on_mouse_move(cx.listener(|workspace, _, _, _| workspace.asking.mouse_rest = None))
            .max_w(WIDTH.min(window.viewport_size().width))
            .shadow_md();
        let note = match &popup.content {
            Content::Note(text) => Some(text.clone()),
            Content::Fixes(fixes) => fixes.waits_for(),
            _ => None,
        };
        if let Some(text) = note {
            return frame.child(div().debug_selector(|| format!("note:{text}")).child(text)).into_any_element();
        }
        if popup.is_coming() {
            return div().into_any_element();
        }
        if let Content::Known(known) = &popup.content {
            return known.render(frame, room, window, cx);
        }
        if let Content::NewName { field, .. } = &popup.content {
            let label = div().text_color(rgb(theme(cx).faint_text)).child("New name");
            let field = div().key_context(keys::NEW_NAME).w(px(240.0)).h(px(22.0)).child(field.clone());
            let field = field.debug_selector(|| "new name".into());
            return frame.flex().items_center().gap_3().child(label).child(field).into_any_element();
        }
        let rows = cx.processor(|workspace, range: Range<usize>, _, cx| {
            range.filter_map(|index| workspace.render_popup_row(index, cx)).collect()
        });
        let count = popup.count();
        let columns = |(label, detail): (&str, &str)| label.chars().count() + detail.chars().count();
        let widest = (0..count).filter_map(|index| popup.row(index)).map(columns).max().unwrap_or(0);
        let width = column_width(window) * widest as f32 + GAP + px(28.0);
        let is_wide = matches!(&popup.content, Content::Fixes(fixes) if fixes.may_grow);
        frame
            .id("choices")
            .role(Role::ListBox)
            .px_1()
            .w(if is_wide { WIDTH } else { width.min(WIDTH) })
            .h((ROW * count.min(MOST_ROWS) as f32 + EDGES).min(room))
            .font(code_font())
            .child(uniform_list("choice rows", count, rows).size_full().track_scroll(&popup.scroll))
            .into_any_element()
    }

    fn render_popup_row(&self, index: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let popup = self.popup.as_ref()?;
        let (label, detail) = popup.row(index)?;
        let id = popup.id(index)?;
        let row = list_row(id.clone(), label, detail, false, index == popup.chosen, cx);
        Some(row.on_click(cx.listener(move |workspace, _, window, cx| {
            // Another list can have come since the last drawing.
            let is_there = |popup: &&mut Popup| popup.id(index).as_ref() == Some(&id);
            if let Some(popup) = workspace.popup.as_mut().filter(is_there) {
                popup.chosen = index;
                workspace.take_chosen(&OpenSelected, window, cx);
            }
        })))
    }
}

/// A line of a list to choose from. If there is too little room, `detail` is cut first: at its start if `end_counts`, as for a path.
pub(crate) fn list_row(
    id: ElementId,
    label: &str,
    detail: &str,
    end_counts: bool,
    is_chosen: bool,
    cx: &App,
) -> Stateful<Div> {
    let shown = div().min_w_0().truncate().text_color(rgb(theme(cx).faint_text)).child(detail.to_owned());
    choosable(div().id(id), is_chosen, cx)
        .debug_selector(|| format!("{}:{label}:{detail}", if is_chosen { "chosen" } else { "choice" }))
        .role(Role::ListBoxOption)
        .aria_label(format!("{label} {detail}"))
        .aria_selected(is_chosen)
        .w_full()
        .h(ROW)
        .px_2()
        .flex()
        .items_center()
        .justify_between()
        .gap(GAP)
        .rounded_sm()
        .cursor_pointer()
        .child(div().flex_none().max_w_full().truncate().child(label.to_owned()))
        .child(shown.when(end_counts, Styled::text_ellipsis_start))
}

/// Shows the small window at its place in the text. That is known only once the text was laid out, so this must come after the text.
fn popup_canvas(cx: &mut Context<Workspace>) -> Canvas<()> {
    let workspace = cx.entity();
    let show = move |_, window: &mut Window, cx: &mut App| {
        // The list asks the workspace for its lines while it is measured, so the workspace must be free by then.
        let made = workspace.update(cx, |workspace, cx| {
            let popup = workspace.popup.as_ref().filter(|popup| !matches!(popup.content, Content::Coming { .. }))?;
            let editor = workspace.editor()?.read(cx);
            let line_height = editor.screen.line_height;
            let Some(place) = editor.screen.place_of(popup.at) else {
                workspace.popup = None; // The user scrolled away.
                return None;
            };
            let below = place.y + line_height;
            let room_below = window.viewport_size().height - below;
            // More can still come. The window must not jump to the other side then.
            let side = matches!(popup.content, Content::Known(_) | Content::Fixes(_)).then_some(room_below >= place.y);
            let room = match &popup.content {
                Content::Fixes(fixes) if room_below < place.y => place.y.min(fixes.first_height() + EDGES),
                _ => place.y.max(room_below),
            };
            Some((place, below, side, workspace.render_popup(popup, room, window, cx)))
        });
        let Some((place, below, side, mut popup)) = made else { return };
        let needed = popup.layout_as_root(size(AvailableSpace::MaxContent, AvailableSpace::MaxContent), window, cx);
        let window_size = window.viewport_size();
        let is_below = side.unwrap_or(below + needed.height <= window_size.height);
        let y = if is_below { below } else { place.y - needed.height };
        let x = place.x.min(window_size.width - needed.width).max(px(0.0));
        window.defer_draw(popup, point(x, y), 1, None);
    };
    canvas(show, |_, (), _, _| {})
}
