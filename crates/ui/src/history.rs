//! The panel "History", in the place of the files: the earlier versions of the file in front, as the local history has them.
//!
//! The backend records them, see its `history.rs`. This file asks for the list whenever it can be another one, and shows a version
//! beside the text in the window, in the view of differences. There the user puts back single changes, or all of them. That edits
//! the document as typing does. So Undo takes it back, and the file changes only when the user saves.

use crate::button::{DoubleClick, button, choosable, tooltip};
use crate::differences::Wish;
use crate::document::{explain, name_of};
use crate::editor::Editor;
use crate::keys::{self, HidePanel, HistoryPanel, LeavePanel, OpenSelected, SelectAbove, SelectBelow};
use crate::staging::{Difference, Source};
use crate::theme::theme;
use crate::two_texts::{Names, content};
use crate::workspace::Workspace;
use gpui::{
    AnyElement, AsyncApp, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, MouseButton, Role, ScrollStrategy,
    Stateful, Task, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, px, rgb, transparent_black,
    uniform_list,
};
use protocol::{Failure, HistoryRequest, Request, Response, Version};
use std::time::{Duration, SystemTime};
use std::{ops::Range, sync::Arc};
use text::{Edit, Group};

/// After this long without an answer, the panel says that it waits. The first recording of a large folder can take a minute.
const MOMENT: Duration = Duration::from_millis(300);

/// The list follows the text once nothing was typed for this long.
const PAUSE: Duration = Duration::from_millis(300);

/// How often the list is drawn again while nothing else happens, because "5 min ago" is soon "6 min ago".
const TICK: Duration = Duration::from_secs(20);

const EARLIER: Names = Names {
    theirs: "earlier",
    unreadable: "This version cannot be compared",
    same: "This earlier version and your text are the same.",
    change_button: "Put back",
    whole_buttons: &["Put back all"],
    side: "earlier",
};

pub(crate) struct History {
    pub is_shown: bool,
    pub focus: FocusHandle,
    /// The file that the list is about and the [`text::Buffer::version`] of its document, as they were when the backend was last asked.
    asked: Option<(String, u64)>,
    /// Whether there may be other versions by now, such as after a recording.
    pub is_outdated: bool,
    /// What the backend said to that: the versions, the newest first, or why there is no list. `None` until it has answered.
    answer: Option<Result<Vec<Version>, String>>,
    /// How many bytes the history of the open folder takes, as last heard.
    bytes: Option<u64>,
    /// Whether a question about the list is with the backend. Each holds the whole text and is answered even if nobody waits any
    /// more, so the next one goes only after the answer.
    is_asking: bool,
    /// Whether an answer has been awaited for longer than a moment.
    is_waiting: bool,
    /// The [`Version::at`] of the line that the keyboard works on.
    chosen: Option<String>,
    double_click: DoubleClick,
    scroll: UniformListScrollHandle,
    /// Asks once the user stops typing, and takes in the answer.
    asking: Task<()>,
    /// Has the panel drawn again from time to time, as long as it is shown.
    clock: Task<()>,
}

/// An earlier version of a file, in the view of differences.
pub(crate) struct Earlier {
    /// The [`Version::at`].
    at: String,
    /// Its text, or why there is none. `None` until it was read.
    text: Option<Result<Arc<str>, String>>,
    /// The version of the document that the view compares it with, and for each change the edit that puts it back.
    shown: Option<(u64, Vec<Edit>)>,
    /// Reads it, and later asks whether its file still has versions to compare. It ends with the view.
    asking: Task<()>,
    /// Compares it with the newest text.
    comparing: Task<()>,
}

impl History {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            focus: cx.focus_handle().tab_stop(true),
            asked: None,
            is_outdated: false,
            answer: None,
            bytes: None,
            is_asking: false,
            is_waiting: false,
            chosen: None,
            double_click: DoubleClick::default(),
            scroll: UniformListScrollHandle::new(),
            asking: Task::ready(()),
            clock: Task::ready(()),
        }
    }
}

/// Asks the local history. If that fails, it asks once more before anybody hears of it: another window may just be deleting old
/// versions, and then Git misses some of them for a moment.
async fn ask(
    workspace: &WeakEntity<Workspace>,
    request: HistoryRequest,
    cx: &mut AsyncApp,
) -> Result<Response, Failure> {
    let mut answer = Err(Failure::Failed("the window was closed".into()));
    for _ in 0..2 {
        let request = Request::History(request.clone());
        let Ok(asked) = workspace.update(cx, |workspace, cx| workspace.request(request, cx)) else { break };
        answer = asked.await;
        if !matches!(answer, Err(Failure::Failed(_))) {
            break;
        }
    }
    answer
}

/// How long ago a time was. Both are in seconds since 1970.
fn ago(time: u64, now: u64) -> String {
    let minutes = now.saturating_sub(time) / 60;
    match (minutes / 1440, minutes / 60, minutes) {
        (1, ..) => "1 day ago".into(),
        (2.., ..) => format!("{} days ago", minutes / 1440),
        (_, 1.., _) => format!("{} h ago", minutes / 60),
        (.., 1..) => format!("{minutes} min ago"),
        _ => "just now".into(),
    }
}

/// What the foot of the panel says, and how much room the copies take.
fn kept(bytes: Option<u64>) -> String {
    let room = bytes.map(|bytes| format!(" {} MB used.", bytes.div_ceil(1_000_000))).unwrap_or_default();
    format!("Kept on this computer for 30 days.{room}")
}

/// What the foot says when the mouse rests on it, in lines that are short enough for a narrow window.
const KEPT_MORE: &str = "The copies take at most 1 GB.\nWhat Git ignores and files over 8 MiB are left out.\n\
    A secret in any other file is copied too.";

/// Showing and hiding it.
impl Workspace {
    /// Shows the panel and gives it the keyboard, or hides it if it has that already.
    pub(crate) fn history_panel(&mut self, _: &HistoryPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.focus.is_focused(window) {
            return self.hide_history(&HidePanel, window, cx);
        }
        if self.store.is_none() {
            return;
        }
        (self.tree.is_shown, self.changes.is_shown, self.history.is_shown) = (false, false, true);
        self.history.is_outdated = true; // A question that failed may work by now.
        self.history.clock = cx.spawn(async move |workspace, cx| {
            let draw = |workspace: &mut Self, cx: &mut Context<Self>| {
                cx.notify();
                workspace.history.is_shown
            };
            while workspace.update(cx, draw).unwrap_or(false) {
                cx.background_executor().timer(TICK).await;
            }
        });
        window.focus(&self.history.focus, cx);
    }

    fn hide_history(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.history.is_shown = false;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn leave_history(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }
}

/// Asking for the list.
impl Workspace {
    /// Why nothing of the open folder is recorded, if the window knows that.
    fn why_history_is_off(&self) -> Option<String> {
        if self.trusted != Some(true) {
            return Some("The local history is off until you trust this folder.".into());
        }
        let folder = self.state_dir.display();
        // The backend is told where to keep the history in a message, which holds only Unicode.
        self.state_dir.to_str().is_none().then(|| {
            format!(
                "No local history is kept, because the name of superedit's own folder is not valid Unicode: {folder}"
            )
        })
    }

    /// The document whose versions are listed: the one in front, or the one that the view in front compares with something.
    /// Otherwise it says why there is no list, as far as that is known without the backend.
    fn listed(&self, cx: &Context<Self>) -> Result<Entity<Editor>, String> {
        if let Some(reason) = self.why_history_is_off() {
            return Err(reason);
        }
        let Some(editor) = self.editor().cloned().or_else(|| self.compared_in_front(cx)) else {
            return Err("Open a file to see its earlier versions.".into());
        };
        let document = &editor.read(cx).document;
        if document.path().is_none() {
            return Err("This text is not in a file yet, so it has no earlier versions.".into());
        }
        if let Some(reason) = document.read_only() {
            return Err(format!("Earlier versions cannot be compared with this text: {reason}."));
        }
        Ok(editor)
    }

    /// Asks for the list again if it can be another one by now: another file is in front, its text has changed, or something was
    /// recorded. This is called before each drawing, and it waits for the answer to the question before.
    pub(crate) fn keep_history_fresh(&mut self, cx: &mut Context<Self>) {
        if !self.history.is_shown {
            return;
        }
        let front = self.listed(cx).ok().and_then(|editor| {
            let document = &editor.read(cx).document;
            Some((document.path()?.to_owned(), document.version()))
        });
        let history = &mut self.history;
        if front == history.asked && !history.is_outdated {
            return;
        }
        let path = |file: &Option<(String, u64)>| file.as_ref().map(|(path, _)| path.clone());
        let is_same_file = path(&front) == path(&history.asked);
        // While a question is on its way, this one waits: it is asked after that answer.
        (history.asked, history.is_outdated) = (front.clone(), history.is_asking);
        if !is_same_file {
            // Nothing of another file stays on the screen. Its question is still on the way, and the list waits for that.
            (history.answer, history.chosen) = (None, None);
            history.is_waiting &= history.is_asking;
        }
        if history.is_asking {
            return;
        }
        history.asking = match path(&front) {
            Some(path) => cx.spawn(async move |workspace, cx| list(workspace, path, is_same_file, cx).await),
            None => Task::ready(()),
        };
    }
}

/// Asks for the versions of a file that differ from the text of its document, and has the panel show the answer.
async fn list(workspace: WeakEntity<Workspace>, path: String, is_same_file: bool, cx: &mut AsyncApp) {
    if is_same_file {
        // While the user types, there is another text all the time. Until then, the list that is there stays.
        cx.background_executor().timer(PAUSE).await;
    }
    let text = |workspace: &mut Workspace, cx: &mut Context<Workspace>| {
        let text = workspace.editors[workspace.position(&path, cx)?].read(cx).document.text();
        workspace.history.is_asking = true;
        Some(text)
    };
    let Ok(Some(text)) = workspace.update(cx, text) else { return };
    let late = cx.spawn({
        let workspace = workspace.clone();
        async move |cx| {
            cx.background_executor().timer(MOMENT).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.history.is_waiting = true;
                cx.notify();
            });
        }
    });
    let answer = ask(&workspace, HistoryRequest::Versions { path: path.clone(), text: Some(text) }, cx).await;
    drop(late);
    let _ = workspace.update(cx, |workspace, cx| {
        let history = &mut workspace.history;
        (history.is_asking, history.is_waiting) = (false, false);
        let versions = answer.map_err(explain).map(|answer| {
            let Response::Versions { versions, bytes } = answer else { return Vec::new() };
            history.bytes = Some(bytes);
            versions
        });
        // Another file may be in front by now. Its list is asked for next.
        if history.asked.as_ref().is_some_and(|(asked, _)| *asked == path) {
            history.answer = Some(versions);
        }
        cx.notify();
    });
}

/// Comparing an earlier version with the text, and putting it back.
impl Workspace {
    /// Shows how a listed version differs from the text of its document, and gives the view the keyboard.
    fn open_version(&mut self, at: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(versions)) = &self.history.answer else { return };
        let Some(Version { at, path, .. }) = versions.iter().find(|version| version.at == at).cloned() else { return };
        // A version that could not be read is read again.
        let shows_it = |open: &Difference| {
            let is_it = |earlier: &Earlier| earlier.at == at && !matches!(earlier.text, Some(Err(_)));
            open.path == path && matches!(&open.source, Source::History(earlier) if is_it(earlier))
        };
        if !self.difference.as_ref().is_some_and(shows_it) {
            let request = HistoryRequest::Read { at: at.clone(), path: path.clone() };
            let reading = cx.spawn(async move |workspace, cx| {
                let answer = ask(&workspace, request, cx).await;
                let _ = workspace.update(cx, |workspace, cx| workspace.version_was_read(answer, cx));
            });
            let earlier = Earlier { at, text: None, shown: None, asking: reading, comparing: Task::ready(()) };
            self.replace_difference(path, Source::History(earlier), "Reading the earlier version…", window, cx);
        }
        self.activate(self.editors.len(), window, cx);
    }

    /// Takes in the text of the version in the view. Nobody else waits for it, because the question goes when the view does.
    fn version_was_read(&mut self, answer: Result<Response, Failure>, cx: &mut Context<Self>) {
        let Some(Difference { source: Source::History(earlier), .. }) = &mut self.difference else { return };
        self.history.is_outdated |= answer.is_err(); // If it is no longer kept, it must go from the list too.
        let text = |answer| if let Response::File { text, .. } = answer { text.into() } else { "".into() };
        earlier.text = Some(answer.map_err(explain).map(text));
        self.compare_with_earlier(cx);
        cx.notify();
    }

    /// Compares the earlier version in the view with the text of its document as it is now, and shows the result.
    pub(crate) fn compare_with_earlier(&mut self, cx: &mut Context<Self>) {
        let Some(Difference { view, path, source: Source::History(earlier) }) = &self.difference else { return };
        let (Some(theirs), Some(index)) = (earlier.text.clone(), self.position(path, cx)) else { return };
        let document = &self.editors[index].read(cx).document;
        let version = document.version();
        if earlier.shown.as_ref().is_some_and(|(shown, _)| *shown == version) {
            return;
        }
        let (view, inside, mine) = (view.clone(), self.path_inside(path), document.text());
        let compared = cx.background_spawn(async move { content(&inside, theirs.as_deref(), &mine, &EARLIER) });
        let comparing = cx.spawn(async move |workspace, cx| {
            let (content, edits) = compared.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if let Some(Difference { source: Source::History(earlier), .. }) = &mut workspace.difference {
                    earlier.shown = Some((version, edits));
                    view.update(cx, |view, cx| view.show(content, cx));
                }
            });
        });
        if let Some(Difference { source: Source::History(earlier), .. }) = &mut self.difference {
            earlier.comparing = comparing;
        }
    }

    /// Must be called when the file of a document was read. A view that compares its text with an earlier version goes if nothing
    /// can be put back into the text, because it can only be read, as the view that compares it with the file does. It also goes
    /// if the file is a link by now, or is behind one: then a save would write the earlier text into another file.
    pub(crate) fn file_of_earlier_was_read(
        &mut self,
        editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = &editor.read(cx).document;
        let Some(Difference { path, source: Source::History(earlier), .. }) = &mut self.difference else { return };
        if document.path() != Some(path) {
            return;
        }
        if document.read_only().is_some() {
            return self.close_difference(window, cx);
        }
        // Only the backend sees a link. An empty text is enough to ask, and the answer is a list unless nothing can be compared.
        let request = HistoryRequest::Versions { path: path.clone(), text: Some(String::new()) };
        earlier.asking = cx.spawn_in(window, async move |workspace, cx| {
            if let Err(Failure::Unsupported(_)) = ask(&workspace, request, cx).await {
                let _ = workspace.update_in(cx, |workspace, window, cx| workspace.close_difference(window, cx));
            }
        });
    }

    /// Does what the user wants in the view. "Put back" edits the text, for one change or for all, and nothing writes the file.
    pub(crate) fn wished_of_earlier(&mut self, path: String, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.wished_of_document(path, wish, window, cx) else { return };
        let Some(Difference { source: Source::History(earlier), .. }) = &self.difference else { return };
        // A press counts only for the text that the view shows. After an edit, it is about to show something else.
        let version = editor.read(cx).document.version();
        let Some((_, edits)) = earlier.shown.as_ref().filter(|(shown, _)| *shown == version) else { return };
        let edits = match *wish {
            Wish::Change(index) => vec![edits[index].clone()],
            _ => edits.clone(),
        };
        editor.update(cx, |editor, cx| {
            let change = editor.document.edit(|buffer| buffer.edit(edits, Group::New).ok());
            editor.finish_single_edit(change, window, cx);
        });
    }
}

/// The keyboard.
impl Workspace {
    /// Chooses the line below the chosen one or the line above it, or the first line if none is chosen.
    fn choose_version(&mut self, below: bool, cx: &mut Context<Self>) {
        let Some(Ok(versions)) = &self.history.answer else { return };
        let chosen = versions.iter().position(|version| Some(&version.at) == self.history.chosen.as_ref());
        let index = match chosen {
            Some(index) if below => index + 1,
            Some(index) => index.saturating_sub(1),
            None => 0,
        };
        if let Some(version) = versions.get(index) {
            self.history.chosen = Some(version.at.clone());
            self.history.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn open_chosen_version(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if !self.history.focus.is_focused(window) {
            return cx.propagate(); // The key is for a button in the panel.
        }
        if let Some(at) = self.history.chosen.clone() {
            self.open_version(&at, window, cx);
        }
    }
}

/// Drawing it.
impl Workspace {
    pub(crate) fn render_history(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = theme(cx);
        let says = |text: String| {
            let name = format!("history says:{text}");
            div().debug_selector(|| name).text_color(rgb(theme.faint_text)).child(text)
        };
        let listed = self.listed(cx);
        let content = match (&listed, &self.history.answer) {
            (Err(reason), _) => {
                let trust = (self.trusted != Some(true)).then(|| {
                    let trust = button("trust history", "Trust…", cx)
                        .on_click(cx.listener(|workspace, _, window, cx| workspace.ask_for_trust(window, cx)));
                    div().pt_2().flex().child(trust)
                });
                div().child(says(reason.clone())).children(trust).into_any_element()
            }
            (Ok(_), None) => div().into_any_element(),
            (Ok(_), Some(Err(reason))) => says(reason.clone()).into_any_element(),
            (Ok(editor), Some(Ok(versions))) if versions.is_empty() => {
                let name = name_of(editor.read(cx).document.path());
                says(format!(
                    "No earlier version of {name} is kept yet that differs from this text. Each save adds one, and so \
                    does a change by another program."
                ))
                .into_any_element()
            }
            (Ok(_), Some(Ok(versions))) => self.render_versions(versions.len(), cx),
        };
        let waits = self.history.is_waiting.then(|| says("Asking the local history…".into()).px_2().pt_1());
        let foot = self.why_history_is_off().is_none().then(|| {
            let foot = says(kept(self.history.bytes)).flex_none().px_2().py_1().text_size(px(12.0));
            let foot = foot.border_t_1().border_color(rgb(theme.border));
            foot.id("kept").tooltip(|_, cx| tooltip(KEPT_MORE.into(), cx))
        });
        div()
            .id("history list")
            .debug_selector(|| "history".into())
            .role(Role::ListBox)
            .aria_label("History")
            .key_context(keys::HISTORY)
            .track_focus(&self.history.focus)
            .on_action(cx.listener(Self::hide_history))
            .on_action(cx.listener(Self::leave_history))
            .on_action(cx.listener(|workspace, _: &SelectAbove, _, cx| workspace.choose_version(false, cx)))
            .on_action(cx.listener(|workspace, _: &SelectBelow, _, cx| workspace.choose_version(true, cx)))
            .on_action(cx.listener(Self::open_chosen_version))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(waits)
            .child(div().id("history content").flex_1().min_h_0().px_2().py_1().overflow_y_scroll().child(content))
            .children(foot)
    }

    /// Only the lines in view are made, so a long list costs nothing.
    fn render_versions(&self, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let rows = cx.processor(|workspace, range: Range<usize>, window, cx| {
            let now = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
            range.filter_map(|index| workspace.render_version(index, now, window, cx)).collect()
        });
        uniform_list("versions", count, rows).size_full().track_scroll(&self.history.scroll).into_any_element()
    }

    fn render_version(&self, index: usize, now: u64, window: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let Some(Ok(versions)) = &self.history.answer else { return None };
        let Version { at, time, .. } = versions.get(index)?;
        let is_chosen = self.history.chosen.as_ref() == Some(at);
        let has_keyboard = is_chosen && self.history.focus.is_focused(window);
        let when = ago(*time, now);
        let name = format!("{}:{when}", if has_keyboard { "keyboard" } else { "version" });
        let (pressed, clicked) = (at.clone(), at.clone());
        // The recording names the line, so that a click counts only for the version that was under the mouse when the button went down.
        let row = choosable(div().id(ElementId::Name(at.clone().into())), is_chosen, cx)
            .debug_selector(|| name)
            .role(Role::ListBoxOption)
            .aria_label(format!("Version of {when}"))
            .aria_selected(is_chosen)
            .w_full()
            .h(px(26.0))
            .flex()
            .items_center()
            .pl(px(5.0))
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .when(has_keyboard, |row| row.border_color(rgb(theme(cx).accent)))
            .child(when)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event, _, _| workspace.history.double_click.press(&pressed, event)),
            )
            .on_click(cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                window.focus(&workspace.history.focus, cx);
                workspace.history.chosen = Some(clicked.clone());
                if workspace.history.double_click.is_over(&clicked, event) {
                    workspace.open_version(&clicked, window, cx);
                }
                cx.notify();
            }));
        Some(row)
    }
}
