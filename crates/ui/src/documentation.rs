//! What is known about a name: what is wrong there, and what the language server says about it, such as its type and its documentation.
//!
//! A key asks about the name at the caret, and the mouse about the one that it rests on. Both open the small window of `popup`. The
//! documentation in it is an [`Editor`] that nobody can type in, so it can be scrolled, selected and copied, and it is as safe as any
//! other text: nothing in it is run, opened or loaded. The keyboard always stays where it was.

use crate::commit::ROW;
use crate::document::{Document, explain};
use crate::editor::{Editor, range_of};
use crate::font::code_font;
use crate::keys::ShowDocumentation;
use crate::line::column_width;
use crate::popup::{Content, Popup, Spot};
use crate::problems::messages;
use crate::theme::theme;
use crate::workspace::Workspace;
use crate::wrap::Wrap;
use futures::future::{Either, select};
use gpui::{
    AnyElement, App, AsyncWindowContext, Context, Div, Entity, MouseMoveEvent, Pixels, Point, Role, Size, Task, Window,
    div, prelude::*, px, rgb, size,
};
use protocol::{Diagnostic, LanguageAsk, Response, TAB_COLUMNS, Variable, language_servers};
use std::{ops::Range, rc::Rc, time::Duration};
use unicode_width::UnicodeWidthStr;

/// So long the mouse must rest before it asks.
const REST: Duration = Duration::from_millis(500);

/// So long a key waits for the answer before the window says that it is on its way.
pub(crate) const SHORT: Duration = Duration::from_millis(500);

/// The largest width of the window, and what its edges take of its width and of its height.
const WIDTH: Pixels = px(560.0);
const EDGES: Pixels = px(18.0);
const EDGES_ABOVE_AND_BELOW: Pixels = px(10.0);

/// The height of the button that asks for fixes, with the gap above it.
const BUTTON: Pixels = px(34.0);

/// A value has at most this many characters there. The panel "Debug" has the rest.
const MOST_OF_VALUE: usize = 2_000;

/// What the small window says about a place.
pub(crate) struct Known {
    pub problems: Vec<Rc<Diagnostic>>,
    /// What a paused program has there, and the [`Paused::number`](crate::paused::Paused::number) of the stop at which it had that.
    pub value: Option<(u64, Variable)>,
    /// The documentation, or why it is not there. `None` if it was not asked for, or if there is nothing to say about that.
    pub documentation: Option<Result<Entity<Editor>, String>>,
    /// Whether the mouse has asked, and not a key. Then the window does not need the keyboard to be in the text.
    pub by_mouse: bool,
}

/// What is still to come. The newest of each kind is the only one that counts, and dropping it gives it up.
#[derive(Default)]
pub(crate) struct Asking {
    /// Waits until the mouse has rested long enough.
    pub mouse_rest: Option<Task<()>>,
    /// The question of the mouse, with where the user was and the start of the name that it is about.
    by_mouse: Option<(Spot, usize, Task<()>)>,
    by_key: Option<Task<()>>,
}

/// Asking.
impl Workspace {
    pub(crate) fn show_documentation(&mut self, _: &ShowDocumentation, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx)) else { return };
        let Some(editor) = self.editor() else { return };
        let at = editor.read(cx).name_at(spot.selection.head).start;
        self.asking.by_key = self.ask_about(spot, at, None, window, cx);
    }

    /// Must be called when the mouse moves, unless it is over something that lies above the window, such as the small window itself.
    pub(crate) fn mouse_moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let acts = self.acts;
        let place = event.position;
        self.asking.mouse_rest = event.pressed_button.is_none().then(|| {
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
        if self.tree.menu.is_some() || self.picking.is_some() {
            return; // The user chooses something.
        }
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
        let at = name.start;
        let is_shown = |popup: &Popup| {
            popup.at == at && matches!(&popup.content, Content::Known(known) if known.problems == problems)
        };
        let is_asked = matches!(&self.asking.by_mouse, Some((asked, about, _)) if (*asked, *about) == (spot, at));
        if !self.popup.as_ref().map_or(is_asked, is_shown) {
            let task = self.ask_about(spot, at, Some(place), window, cx);
            self.asking.by_mouse = task.map(|task| (spot, at, task));
        }
    }

    /// Shows what is wrong at a place, and what the language server says about it as soon as that has come. If the mouse asks, `mouse` is
    /// where it is.
    fn ask_about(
        &mut self,
        spot: Spot,
        at: usize,
        mouse: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        // Whoever presses the key again keeps what is there until the new answer comes.
        let is_whole = |known: &Known| !known.by_mouse && known.documentation.is_some();
        let is_kept = match &mut self.popup {
            Some(Popup { at: shown, spot: before, content: Content::Known(known), .. })
                if mouse.is_none() && *shown == at && is_whole(known) =>
            {
                *before = spot;
                true
            }
            _ => false,
        };
        if !is_kept {
            self.show_known(spot, at, mouse, None, window, cx);
        }
        self.look_up(spot, at, mouse.is_some(), cx);
        let path = self.editor()?.read(cx).document.path().unwrap_or_default();
        let tool = language_servers(path).first().copied().unwrap_or("the backend");
        let (work, wanted) = match mouse {
            Some(_) => (None, None),
            None => (Some("looking for the documentation".into()), Some(spot)),
        };
        let Some(place) = self.place_to_ask(at, cx) else {
            let reason = self.editor().map(|editor| Err(self.why_not_asked(editor, cx)));
            self.show_known(spot, at, mouse, reason, window, cx);
            return None;
        };
        let answer = self.ask_patiently(place, LanguageAsk::Hover, work, wanted, cx);
        Some(cx.spawn_in(window, async move |workspace, cx| {
            // Nothing more comes, so the window must not say that it is on its way.
            let give_up = |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                let is_open = |popup: &Popup| {
                    matches!(&popup.content, Content::Known(Known { documentation: Some(Err(_)), by_mouse: false, .. }))
                };
                if workspace.popup.as_ref().is_some_and(is_open) {
                    workspace.show_known(spot, at, mouse, None, window, cx);
                }
            };
            let show = |said, cx: &mut AsyncWindowContext| {
                workspace.update_in(cx, |workspace, window, cx| {
                    let is_wanted = match mouse {
                        Some(_) => workspace.mouse_waits(at, window, cx),
                        None => workspace.is_waiting(spot, window, cx),
                    };
                    if is_wanted {
                        workspace.show_known(spot, at, mouse, Some(said), window, cx);
                    } else if mouse.is_none() {
                        give_up(workspace, window, cx); // Such as while the button to start the tool again is held down.
                    }
                })
            };
            let answer = match select(Box::pin(answer), cx.background_executor().timer(SHORT)).await {
                Either::Left((answer, _)) => answer,
                Either::Right((_, answer)) => {
                    if !is_kept {
                        let _ = show(Err(format!("Asking {tool}…")), cx);
                    }
                    answer.await
                }
            };
            let said = match answer {
                None => {
                    let _ = workspace.update_in(cx, give_up);
                    return;
                }
                Some(Ok(Response::Documentation(text))) if !text.is_empty() => Ok(text),
                Some(Ok(_)) => Err("Nothing is known about this.".into()),
                Some(Err(failure)) => Err(explain(failure)),
            };
            let _ = show(said, cx);
            if mouse.is_some() {
                let _ = workspace.update(cx, |workspace, _| workspace.asking.by_mouse = None);
            }
        }))
    }

    /// Whether an answer for the mouse about the name at `at` can be shown. If the user has done something since, `close_old_popup` closes
    /// the window before it is drawn.
    pub(crate) fn mouse_waits(&self, at: usize, window: &Window, cx: &App) -> bool {
        match &self.popup {
            // The window with the problems there. The mouse may be in it by now.
            Some(Popup { at: shown, content: Content::Known(known), .. }) => known.by_mouse && *shown == at,
            // A key has opened something in the meantime.
            Some(_) => false,
            None => {
                let editor = self.editor().map(|editor| editor.read(cx));
                let found = editor.and_then(|editor| editor.under_mouse(window.mouse_position(), window));
                found.is_some_and(|(name, _)| name.start == at)
            }
        }
    }

    /// Shows what is wrong at a place by now, and the documentation or why there is none. The mouse gets no reasons, because it often
    /// rests somewhere by chance.
    fn show_known(
        &mut self,
        spot: Spot,
        at: usize,
        mouse: Option<Point<Pixels>>,
        said: Option<Result<String, String>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let value = match &mut self.popup {
            Some(Popup { at: shown, content: Content::Known(known), .. }) if *shown == at => known.value.take(),
            _ => None,
        };
        let Some(editor) = self.editor().map(|editor| editor.read(cx)) else { return };
        let problems = match mouse {
            Some(place) => editor.under_mouse(place, window).map_or(vec![], |(_, problems)| problems),
            None => editor.problems_at(spot.selection.head),
        };
        let documentation = match said {
            Some(Ok(text)) => Some(Ok(cx.new(|cx| Editor::documentation(&text, cx)))),
            Some(Err(reason)) if mouse.is_none() && !self.tools.is_told(&reason) => Some(Err(reason)),
            _ => None,
        };
        let is_empty = value.is_none() && problems.is_empty() && documentation.is_none();
        let known = Known { value, problems, documentation, by_mouse: mouse.is_some() };
        self.popup = (!is_empty).then(|| Popup::new(spot, at, Content::Known(known)));
        cx.notify();
    }

    /// Shows what the program has under the name at `at`, with what else is known about that by now.
    pub(crate) fn show_value(
        &mut self,
        spot: Spot,
        at: usize,
        by_mouse: bool,
        value: (u64, Variable),
        cx: &mut Context<Self>,
    ) {
        match &mut self.popup {
            Some(Popup { content: Content::Known(known), .. }) => known.value = Some(value),
            popup => {
                let known = Known { value: Some(value), problems: Vec::new(), documentation: None, by_mouse };
                *popup = Some(Popup::new(spot, at, Content::Known(known)));
            }
        }
        cx.notify();
    }

    /// Why no language server can be asked about this document.
    pub(crate) fn why_not_asked(&self, editor: &Entity<Editor>, cx: &App) -> String {
        if self.trusted != Some(true) {
            return "Language servers are off until you trust this folder.".into();
        }
        match editor.read(cx).document.read_only() {
            Some(reason) => format!("Language servers do not know this text: {reason}."),
            None => "Language servers know only files. Save this text first.".into(),
        }
    }
}

/// Using the window.
impl Workspace {
    /// Must be called when anything is scrolled but the small window itself. What is still to come would open over another text.
    pub(crate) fn scrolled(&mut self, cx: &mut Context<Self>) {
        self.asking = Asking::default();
        if self.popup.take_if(|popup| matches!(popup.content, Content::Known(_))).is_some() {
            cx.notify();
        }
    }

    /// Copies what is selected in the documentation. If nothing is, the key does what it does without the window.
    pub(crate) fn copy_documentation(&mut self, cx: &mut Context<Self>) {
        // While the list of commands is open, the key is for its field.
        let Some(popup) = self.popup.as_ref().filter(|_| self.picking.is_none()) else { return };
        let Content::Known(known) = &popup.content else { return };
        let Some(editor) = known.selected(cx) else { return };
        editor.update(cx, |editor, cx| editor.copy_places(cx));
        self.keep_popup(); // This key alone does not close the window.
        cx.stop_propagation();
    }
}

impl Editor {
    /// Shows a text that the user can only read.
    fn documentation(text: &str, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(Document::field(text), None, cx);
        editor.name = Some("Documentation");
        editor.follows_end = Some(false);
        editor.wraps = true;
        editor
    }

    /// The size at which all of the documentation is in view, or as much of that as there is room.
    fn size_for(&mut self, room: Size<Pixels>, window: &mut Window, cx: &App) -> Size<Pixels> {
        let mut look = div().font(code_font()).text_size(px(13.0));
        window.with_text_style(Some(look.text_style().clone()), |window| {
            // One column more, because a caret needs room too.
            let columns = |line: &str| line.width() + line.matches('\t').count() * usize::from(TAB_COLUMNS) + 1;
            let columns = self.document.text().lines().map(columns).max().unwrap_or(0);
            // GPUI rounds the size of what it draws. With another width than this, it would be drawn again and again.
            let width = (column_width(window) * columns as f32).ceil().min(room.width);
            self.screen.wrap = Some(Wrap::new(width, TAB_COLUMNS, window, cx));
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
    pub fn selected(&self, cx: &App) -> Option<&Entity<Editor>> {
        let editor = self.documentation.as_ref()?.as_ref().ok()?;
        (!range_of(&editor.read(cx).lead()).is_empty()).then_some(editor)
    }

    /// Fills the small window. If there is too little room, the messages and the documentation can be scrolled, each by itself.
    pub fn render(&self, frame: Div, room: Pixels, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
        let view = window.viewport_size();
        let width = WIDTH.min(view.width);
        let room = room.min(view.height / 2.0);
        let has_button = !self.problems.is_empty();
        let mut inside = room - EDGES_ABOVE_AND_BELOW - if has_button { BUTTON } else { px(0.0) };
        let value = self.value.as_ref().map(|(_, Variable { name, value, .. })| {
            let most = inside / 3.0;
            inside -= most;
            let plain = |sign: char| if sign.is_control() && sign != '\n' { ' ' } else { sign };
            let end = if value.chars().nth(MOST_OF_VALUE).is_some() { "…" } else { "" };
            let shown: String = value.chars().take(MOST_OF_VALUE).map(plain).collect();
            let text = format!("{name} = {shown}{end}");
            let line = div().id("value").debug_selector(|| format!("value:{text}")).role(Role::Status);
            let line = line.aria_label(text.clone()).flex_none().max_h(most).overflow_y_scroll();
            line.font(code_font()).text_size(px(13.0)).child(text)
        });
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
        let fix = has_button.then(|| div().flex().flex_none().pt_1().child(Workspace::fix_button(cx)));
        frame.children(value).children(problems).children(documentation).children(fix).into_any_element()
    }
}
