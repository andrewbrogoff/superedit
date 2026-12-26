//! What is known about a name: what is wrong there, and what the language server says about it, such as its type and its documentation.
//!
//! A key asks about the name at the caret, and the mouse about the one that it rests on. Both open the small window of `popup`. The
//! documentation in it is an [`Editor`] that nobody can type in, so it can be scrolled, selected and copied, and it is as safe as any
//! other text: nothing in it is run, opened or loaded. The keyboard always stays where it was.

use crate::commit::ROW;
use crate::document::{Document, explain};
use crate::editor::{Editor, range_of};
use crate::font::code_font;
use crate::highlight::Language;
use crate::keys::{Copy, ShowDocumentation};
use crate::line::{TAB_COLUMNS, column_width};
use crate::popup::{Content, Popup, Spot};
use crate::problems::messages;
use crate::theme::theme;
use crate::workspace::Workspace;
use crate::wrap::Wrap;
use gpui::{
    AnyElement, App, Context, Div, Entity, MouseMoveEvent, Pixels, Point, Size, Window, div, prelude::*, px, rgb, size,
};
use protocol::{Diagnostic, LanguageAsk, Response};
use std::{ops::Range, rc::Rc, time::Duration};

/// So long the mouse must rest before it asks.
const REST: Duration = Duration::from_millis(500);

/// The largest width of the window, and what its edges take of its width and of its height.
const WIDTH: Pixels = px(560.0);
const EDGES: Pixels = px(18.0);
const EDGES_ABOVE_AND_BELOW: Pixels = px(10.0);

/// What the small window says about a place.
#[derive(Clone)]
pub(crate) struct Known {
    pub problems: Vec<Rc<Diagnostic>>,
    /// The documentation, or why there is none. `None` if it was not asked for, or as long as no answer is there.
    pub documentation: Option<Result<Entity<Editor>, String>>,
    /// Whether the mouse has asked, and not a key. Then the window does not need the keyboard to be in the text.
    pub by_mouse: bool,
}

/// Asking.
impl Workspace {
    pub(crate) fn show_documentation(&mut self, _: &ShowDocumentation, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx)) else { return };
        let Some(editor) = self.editor().map(|editor| editor.read(cx)) else { return };
        let caret = spot.selection.head;
        let (at, problems) = (editor.name_at(caret).start, editor.problems_at(caret));
        self.ask_about(spot, at, Known { problems, documentation: None, by_mouse: false }, window, cx);
    }

    /// Must be called when the mouse moves, unless it is over something that lies above the window, such as the small window itself.
    pub(crate) fn mouse_moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let acts = self.acts;
        let place = event.position;
        self.mouse_rest = event.pressed_button.is_none().then(|| {
            cx.spawn_in(window, async move |workspace, cx| {
                cx.background_executor().timer(REST).await;
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    // Whoever types does not want a window over the text, wherever the mouse is.
                    if workspace.acts == acts {
                        workspace.mouse_rests(place, window, cx);
                    }
                });
            })
        });
    }

    fn mouse_rests(&mut self, place: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // One that a key has opened is none of its business. And a selection can end outside of the window, and is still to be copied.
        let is_kept = |popup: &Popup| match &popup.content {
            Content::Known(known) => !known.by_mouse || known.selected(cx).is_some(),
            _ => true,
        };
        if self.popup.as_ref().is_some_and(is_kept) {
            return;
        }
        let Some(spot) = self.spot(cx) else { return };
        let found = self.editor().and_then(|editor| editor.read(cx).under_mouse(place, window));
        let Some((name, problems)) = found else {
            self.popup = None;
            return cx.notify();
        };
        let is_shown = |popup: &Popup| {
            popup.at == name.start && matches!(&popup.content, Content::Known(known) if known.problems == problems)
        };
        if !self.popup.as_ref().is_some_and(is_shown) {
            let known = Known { problems, documentation: None, by_mouse: true };
            self.ask_about(spot, name.start, known, window, cx);
        }
    }

    /// Shows what is wrong at a place, and what the language server says about it as soon as that has come.
    fn ask_about(&mut self, spot: Spot, at: usize, known: Known, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = (!known.problems.is_empty()).then(|| Popup::new(spot, at, Content::Known(known.clone())));
        cx.notify();
        let Some(answer) = self.ask_language_at(at, LanguageAsk::Hover, cx) else {
            let reason = self.why_not_asked(cx);
            return self.documentation_came(spot, at, known, Err(reason), cx);
        };
        cx.spawn_in(window, async move |workspace, cx| {
            let documentation = match answer.await {
                Ok(Response::Documentation(text)) if !text.is_empty() => Ok(text),
                Ok(_) => Err("Nothing is known about this.".into()),
                Err(failure) => Err(explain(failure)),
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                let is_wanted = if known.by_mouse {
                    workspace.mouse_waits(spot, at, window, cx)
                } else {
                    workspace.is_waiting(spot, window, cx)
                };
                if is_wanted {
                    workspace.documentation_came(spot, at, known, documentation, cx);
                }
            });
        })
        .detach();
    }

    /// Whether the user has done nothing since the mouse has asked about the name at `at`, and it is still there or in the window about it.
    fn mouse_waits(&self, spot: Spot, at: usize, window: &Window, cx: &App) -> bool {
        let is_there = match &self.popup {
            Some(Popup { at: shown, content: Content::Known(known), .. }) if *shown == at => {
                known.documentation.is_none()
            }
            _ => {
                let editor = self.editor().map(|editor| editor.read(cx));
                let found = editor.and_then(|editor| editor.under_mouse(window.mouse_position(), window));
                found.is_some_and(|(name, _)| name.start == at)
            }
        };
        self.spot(cx) == Some(spot) && is_there
    }

    /// Shows the documentation, or why there is none. The mouse says nothing then, because it often rests somewhere by chance.
    fn documentation_came(
        &mut self,
        spot: Spot,
        at: usize,
        mut known: Known,
        documentation: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        known.documentation = Some(match documentation {
            Ok(text) => Ok(cx.new(|cx| Editor::documentation(&text, cx))),
            Err(reason) if known.by_mouse || self.tools.is_told(&reason) => return,
            Err(reason) => Err(reason),
        });
        self.popup = Some(Popup::new(spot, at, Content::Known(known)));
        cx.notify();
    }

    /// The reason for [`Workspace::can_ask`].
    fn why_not_asked(&self, cx: &App) -> String {
        if self.trusted != Some(true) {
            return "Language servers are off until you trust this folder.".into();
        }
        match self.editor().and_then(|editor| editor.read(cx).document.read_only()) {
            Some(reason) => format!("Language servers do not know this text: {reason}."),
            None => "Language servers know only files. Save this text first.".into(),
        }
    }
}

/// Using the window.
impl Workspace {
    /// Must be called when anything is scrolled but the small window itself.
    pub(crate) fn scrolled(&mut self, cx: &mut Context<Self>) {
        self.mouse_rest = None;
        if self.popup.take_if(|popup| matches!(popup.content, Content::Known(_))).is_some() {
            cx.notify();
        }
    }

    /// Copies what is selected in the documentation. If nothing is, the key does what it does without the window.
    pub(crate) fn copy_documentation(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.popup else { return };
        let Content::Known(known) = &popup.content else { return };
        let Some(editor) = known.selected(cx) else { return };
        editor.update(cx, |editor, cx| editor.copy_places(cx));
        popup.spot.acts = self.acts; // This key alone does not close the window.
        cx.stop_propagation();
    }
}

impl Editor {
    /// Shows a text in Markdown that the user can only read.
    fn documentation(text: &str, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(Document::field(text), Some(Language::Markdown), cx);
        editor.name = Some("Documentation");
        editor.follows_end = Some(false);
        editor.wraps = true;
        editor
    }

    /// The size at which all of the documentation is in view, or as much of that as there is room.
    fn size_for(&mut self, room: Size<Pixels>, window: &mut Window, cx: &App) -> Size<Pixels> {
        let mut look = div().font(code_font()).text_size(px(13.0));
        window.with_text_style(Some(look.text_style().clone()), |window| {
            // No letter is wider than its bytes, except for a tab. One column more, because a caret needs room too.
            let columns = |line: &str| line.len() + line.matches('\t').count() * TAB_COLUMNS as usize + 1;
            let columns = self.document.text().lines().map(columns).max().unwrap_or(0);
            let width = (column_width(window) * columns as f32).min(room.width);
            self.screen.wrap = Some(Wrap::new(width, window, cx));
            let rows = self.count_rows((room.height / ROW) as usize + 1);
            size(width, (ROW * rows as f32).min(room.height))
        })
    }

    /// The name under the mouse and the problems there, or `None` if there is neither. Without a name, it is an empty place.
    fn under_mouse(&self, place: Point<Pixels>, window: &Window) -> Option<(Range<usize>, Vec<Rc<Diagnostic>>)> {
        let row = self.screen.row_at(place.y)?;
        // Below the last line there is nothing, and after an edit the places are known only once it is drawn.
        let is_in_text =
            self.screen.area.contains(&place) && (row.top..row.top + self.screen.line_height).contains(&place.y);
        if !is_in_text || !self.is_drawn() {
            return None;
        }
        let marks = self.marks_in_view(window).into_iter().filter(|(_, bounds)| bounds.contains(&place));
        let problems: Vec<_> = marks.map(|(mark, _)| mark.found.clone()).collect();
        let x = place.x - self.screen.left_of(row);
        let character = row.start + row.line.character_at(x).start;
        let name = Some(self.name_at(character))
            .filter(|name| (px(0.0)..row.line.width()).contains(&x) && name.contains(&character));
        (name.is_some() || !problems.is_empty()).then(|| (name.unwrap_or(character..character), problems))
    }
}

impl Known {
    /// The documentation, if something is selected in it.
    fn selected(&self, cx: &App) -> Option<&Entity<Editor>> {
        let editor = self.documentation.as_ref()?.as_ref().ok()?;
        (!range_of(&editor.read(cx).lead()).is_empty()).then_some(editor)
    }

    /// Fills the small window. If there is too little room, the messages and the documentation can be scrolled, each by itself.
    pub fn render(&self, frame: Div, room: Pixels, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
        let view = window.viewport_size();
        let width = WIDTH.min(view.width);
        let room = room.min(view.height / 2.0);
        let inside = room - EDGES_ABOVE_AND_BELOW;
        let mut height = px(0.0);
        let documentation = self.documentation.as_ref().map(|documentation| match documentation {
            Ok(editor) => {
                let room = size(width - EDGES, inside);
                let needed = editor.update(cx, |editor, cx| editor.size_for(room, window, cx));
                height = needed.height.min(inside / 2.0);
                let text = div().w(needed.width).h(needed.height).min_h(height).child(editor.clone());
                text.debug_selector(|| "documentation".into())
            }
            Err(reason) => div().flex_none().debug_selector(|| format!("note:{reason}")).child(reason.clone()),
        });
        let problems = (!self.problems.is_empty()).then(|| {
            let problems = div().id("messages").flex_none().max_h(inside - height).overflow_y_scroll();
            problems.child(messages(&self.problems, cx).when(documentation.is_some(), |messages| messages.pb_2()))
        });
        let frame = frame.max_w(width).max_h(room).flex().flex_col();
        // That is what an editor has behind its text.
        let frame = frame.bg(rgb(theme(cx).background));
        frame.children(problems).children(documentation).into_any_element()
    }
}
