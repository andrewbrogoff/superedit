//! The panel "History", in the place of the files: the earlier versions of the file in front, as the local history has them.
//!
//! The backend records them, see its `history.rs`. This file asks for the list whenever it can be another one, and shows a version
//! beside the text in the window, in the view of differences. There the user puts back single changes, or all of them. That edits
//! the document as typing does. So Undo takes it back, and the file changes only when the user saves.
//!
//! The panel also lists the files that are gone. The view shows the last text of one, and the backend writes it back to its place.

use crate::button::{DoubleClick, button, choosable, tooltip};
use crate::differences::{Content, Wish};
use crate::document::{explain, name_of};
use crate::editor::Editor;
use crate::keys::{self, HidePanel, HistoryPanel, LeavePanel, OpenSelected, SelectAbove, SelectBelow};
use crate::panel::name_before_folder;
use crate::staging::{Difference, Source};
use crate::theme::theme;
use crate::two_texts::{Names, content};
use crate::workspace::Workspace;
use gpui::{
    AnyElement, AsyncApp, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, MouseButton, Role, ScrollStrategy,
    Stateful, Task, Toggled, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, px, rgb, transparent_black,
    uniform_list,
};
use protocol::{Failure, HistoryRequest, Request, Response, Version};
use std::time::{Duration, SystemTime};
use std::{mem, ops::Range, path::Path, sync::Arc};
use text::{Edit, Group};

/// After this long without an answer, the panel says that it waits. The first recording of a large folder can take a minute.
const MOMENT: Duration = Duration::from_millis(300);

/// The list follows the text once nothing was typed for this long.
const PAUSE: Duration = Duration::from_millis(300);

/// How often the list is drawn again while nothing else happens, because "5 min ago" is soon "6 min ago".
const TICK: Duration = Duration::from_secs(20);

const PUT_BACK_FILE: &str = "Put back file";

/// For a file that is gone. Its lines are compared with nothing, and it has one button for all of it.
const GONE: Names =
    Names { unreadable: "This file cannot be shown", same: "This file was empty.", side: "deleted", ..EARLIER };

const LAST_COMMIT: Names = Names {
    theirs: "last commit",
    unreadable: "This file cannot be compared with the last commit",
    same: "Your text is as in the last commit.",
    change_button: "Undo this change",
    whole_buttons: &[],
    side: "committed",
};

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
    /// Whether the list is of the files that are gone, and not of the versions of the file in front.
    of_deleted: bool,
    /// The file that the list is about and the [`text::Buffer::version`] of its document, as they were when the backend was last
    /// asked. The list of deleted files is about no file.
    asked: Option<(Option<String>, u64)>,
    /// Whether there may be other versions by now, such as after a recording.
    pub is_outdated: bool,
    /// What the backend said to that: the versions, the newest first, or why there is no list. `None` until it has answered.
    answer: Option<Result<Vec<Version>, String>>,
    /// How many bytes the history of the open folder takes, as last heard.
    bytes: Option<u64>,
    /// The paths of what the user has left out, as last heard.
    left_out: Vec<String>,
    /// What the backend is changing for the user now, such as `Leaving out target…`. It can have to wait for a long recording.
    pub changing: Option<String>,
    /// The line at the bottom that says what was changed last, and what that was.
    told: Option<(String, HistoryRequest)>,
    /// Whether a question about the list is with the backend. Each holds the whole text and is answered even if nobody waits any
    /// more, so the next one goes only after the answer.
    is_asking: bool,
    /// Whether an answer has been awaited for longer than a moment.
    is_waiting: bool,
    /// The [`History::key`] of the line that the keyboard works on.
    chosen: Option<String>,
    double_click: DoubleClick,
    scroll: UniformListScrollHandle,
    /// Asks once the user stops typing, and takes in the answer.
    asking: Task<()>,
    /// Has the panel drawn again from time to time, as long as it is shown.
    clock: Task<()>,
}

/// Where an earlier version comes from.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Recorded,
    /// The last version of a file that is gone, so that there is no text to compare it with.
    Gone,
    /// The last commit has it, see `undo.rs`.
    LastCommit,
}

/// An earlier version of a file, in the view of differences.
pub(crate) struct Earlier {
    /// The [`Version::at`].
    at: String,
    pub kind: Kind,
    /// Its text, or why there is none. `None` until it was read.
    pub text: Option<Result<Arc<str>, String>>,
    /// The version of the document that the view compares it with, and for each change the edit that puts it back.
    pub shown: Option<(u64, Vec<Edit>)>,
    /// The line of the text that the user wants to see, until the view shows it.
    pub line: Option<u32>,
    /// Reads it. It ends with the view.
    _reading: Task<()>,
    /// Compares it with the newest text.
    comparing: Task<()>,
}

impl History {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            focus: cx.focus_handle().tab_stop(true),
            of_deleted: false,
            asked: None,
            is_outdated: false,
            answer: None,
            bytes: None,
            left_out: Vec::new(),
            changing: None,
            told: None,
            is_asking: false,
            is_waiting: false,
            chosen: None,
            double_click: DoubleClick::default(),
            scroll: UniformListScrollHandle::new(),
            asking: Task::ready(()),
            clock: Task::ready(()),
        }
    }

    /// What tells a line from the others: its recording, or its file in the list of deleted files, where one recording can have
    /// several.
    fn key<'version>(&self, version: &'version Version) -> &'version String {
        if self.of_deleted { &version.path } else { &version.at }
    }
}

impl Earlier {
    pub fn new(at: String, kind: Kind, reading: Task<()>) -> Self {
        Self { at, kind, text: None, shown: None, line: None, _reading: reading, comparing: Task::ready(()) }
    }

    /// What the tab calls it.
    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Recorded => "earlier",
            Kind::Gone => "deleted",
            Kind::LastCommit => "last commit",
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
        self.show_history(window, cx);
    }

    pub(crate) fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            // Only the line about what is left out is on the screen then. A list that is on its way goes first.
            let is_told = self.history.told.as_ref().is_some_and(|(told, _)| self.messages.contains(told));
            if is_told && !self.history.is_asking && mem::take(&mut self.history.is_outdated) {
                self.history.asking = cx.spawn(async |workspace, cx| ask_what_is_kept(&workspace, cx).await);
            }
            return;
        }
        let front = if self.history.of_deleted {
            self.why_history_is_off().is_none().then_some((None, 0))
        } else {
            self.listed(cx).ok().and_then(|editor| {
                let document = &editor.read(cx).document;
                Some((Some(document.path()?.to_owned()), document.version()))
            })
        };
        let history = &mut self.history;
        if front == history.asked && !history.is_outdated {
            return;
        }
        let path = |file: &Option<(Option<String>, u64)>| file.as_ref().map(|(path, _)| path.clone());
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
        let path = path(&front);
        self.history.asking = if self.why_history_is_off().is_some() {
            Task::ready(())
        } else {
            cx.spawn(async move |workspace, cx| {
                if let Some(path) = path {
                    list(&workspace, path, is_same_file, cx).await;
                }
                // The foot says it also if there is no list, such as of a folder that is too large to be recorded.
                ask_what_is_kept(&workspace, cx).await;
            })
        };
    }
}

/// Asks how much room the history takes and what is left out.
async fn ask_what_is_kept(workspace: &WeakEntity<Workspace>, cx: &mut AsyncApp) {
    let answer = ask(workspace, HistoryRequest::Kept, cx).await;
    let _ = workspace.update(cx, |workspace, cx| {
        if let Ok(Response::Kept { bytes, left_out }) = answer {
            (workspace.history.bytes, workspace.history.left_out) = (Some(bytes), left_out);
            workspace.withdraw_if_untrue();
            cx.notify();
        }
    });
}

/// Asks for the versions of a file that differ from the text of its document, or without a file for those that are gone, and has
/// the panel show the answer.
async fn list(workspace: &WeakEntity<Workspace>, path: Option<String>, is_same_file: bool, cx: &mut AsyncApp) {
    if is_same_file {
        // While the user types, there is another text all the time. Until then, the list that is there stays.
        cx.background_executor().timer(PAUSE).await;
    }
    let request = |workspace: &mut Workspace, cx: &mut Context<Workspace>| {
        let request = match &path {
            Some(path) => {
                let text = workspace.editors[workspace.position(path, cx)?].read(cx).document.text();
                HistoryRequest::Versions { path: path.clone(), text: Some(text) }
            }
            None => HistoryRequest::Deleted,
        };
        workspace.history.is_asking = true;
        Some(request)
    };
    let Ok(Some(request)) = workspace.update(cx, request) else { return };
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
    let answer = ask(workspace, request, cx).await;
    drop(late);
    let _ = workspace.update(cx, |workspace, cx| {
        let history = &mut workspace.history;
        (history.is_asking, history.is_waiting) = (false, false);
        let versions = answer
            .map_err(explain)
            .map(|answer| if let Response::Versions(versions) = answer { versions } else { Vec::new() });
        // Another file may be in front by now. Its list is asked for next.
        if history.asked.as_ref().is_some_and(|(asked, _)| *asked == path) {
            history.answer = Some(versions);
        }
        cx.notify();
    });
}

/// What the view of a file that is gone is called: the name first, because a narrow view cuts off the end.
fn title_of_gone(inside: &str) -> String {
    let folder = Path::new(inside).parent().filter(|folder| *folder != Path::new(""));
    let place = folder.map(|folder| format!(" in {}", folder.display())).unwrap_or_default();
    format!("deleted: {}{place}", name_of(Some(inside)))
}

/// Comparing an earlier version with the text, and putting it back.
impl Workspace {
    /// Shows how a listed version differs from the text of its document, or the last text of a file that is gone, and gives the
    /// view the keyboard.
    fn open_version(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(versions)) = &self.history.answer else { return };
        let listed = versions.iter().find(|version| self.history.key(version) == key).cloned();
        let is_gone = self.history.of_deleted;
        let (Some(Version { at, path, .. }), kind) = (listed, if is_gone { Kind::Gone } else { Kind::Recorded }) else {
            return;
        };
        // A version that could not be read is read again.
        let shows_it = |open: &Difference| {
            let is_it =
                |earlier: &Earlier| earlier.at == at && earlier.kind == kind && !matches!(earlier.text, Some(Err(_)));
            open.path == path && matches!(&open.source, Source::History(earlier) if is_it(earlier))
        };
        if !self.difference.as_ref().is_some_and(shows_it) {
            let request = HistoryRequest::Read { at: at.clone(), path: path.clone() };
            let reading = cx.spawn(async move |workspace, cx| {
                let answer = ask(&workspace, request, cx).await;
                let _ = workspace.update(cx, |workspace, cx| workspace.version_was_read(answer, cx));
            });
            let earlier = Earlier::new(at, kind, reading);
            let instead = if is_gone { "Reading the deleted file…" } else { "Reading the earlier version…" };
            self.replace_difference(path, Source::History(earlier), instead, window, cx);
            if is_gone {
                self.wait_for_deleted_file(instead, cx);
            }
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

    /// Compares the earlier version in the view with the text of its document as it is now, and shows the result. A file that is
    /// gone is compared with nothing, so all of its lines are shown as lines that are no longer there.
    pub(crate) fn compare_with_earlier(&mut self, cx: &mut Context<Self>) {
        let Some(Difference { view, path, source: Source::History(earlier) }) = &self.difference else { return };
        let (Some(theirs), kind) = (earlier.text.clone(), earlier.kind) else { return };
        let is_gone = kind == Kind::Gone;
        let (version, mine) = if is_gone {
            (0, String::new())
        } else {
            let Some(index) = self.position(path, cx) else { return };
            let document = &self.editors[index].read(cx).document;
            (document.version(), document.text())
        };
        if earlier.shown.as_ref().is_some_and(|(shown, _)| *shown == version) {
            return;
        }
        let (view, inside) = (view.clone(), self.path_inside(path));
        let compared = cx.background_spawn(async move {
            let names = match kind {
                Kind::Recorded => &EARLIER,
                Kind::Gone => &GONE,
                Kind::LastCommit => &LAST_COMMIT,
            };
            let (content, edits) = content(&inside, theirs.as_deref(), &mine, names);
            if !is_gone {
                return (content, edits);
            }
            // The backend puts the file back as a whole, so there is no edit to keep.
            let (title, whole_buttons) = (title_of_gone(&inside), vec![PUT_BACK_FILE]);
            (Content { title, change_button: None, whole_buttons, has_file: false, ..content }, vec![])
        });
        let comparing = cx.spawn(async move |workspace, cx| {
            let (content, edits) = compared.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if let Some(Difference { source: Source::History(earlier), .. }) = &mut workspace.difference {
                    earlier.shown = Some((version, edits));
                    let line = earlier.line.take();
                    view.update(cx, |view, cx| {
                        view.show(content, cx);
                        line.into_iter().for_each(|line| view.go_to_line(line, cx));
                    });
                }
            });
        });
        if let Some(Difference { source: Source::History(earlier), .. }) = &mut self.difference {
            earlier.comparing = comparing;
        }
    }

    /// Must be called when the file of a document was read. A view that compares its text with an earlier version goes if nothing
    /// can be put back into the text, because it can only be read, as the view that compares it with the file does. It also goes
    /// if the file was read through a link: then it is another file by now, which has no earlier versions.
    pub(crate) fn file_of_earlier_was_read(
        &mut self,
        editor: &Entity<Editor>,
        through_link: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = &editor.read(cx).document;
        let is_listed = |(asked, _): &(Option<String>, u64)| asked.as_deref() == document.path();
        if through_link && self.history.asked.as_ref().is_some_and(is_listed) {
            // The list is of the file that was there before the link. As if it had never been asked for, it goes at once, and
            // the next answer says that this is a link.
            self.history.asked = None;
        }
        let Some(Difference { path, source: Source::History(_), .. }) = &self.difference else { return };
        if document.path() == Some(path) && (through_link || document.read_only().is_some()) {
            self.close_difference(window, cx);
        }
    }

    /// Does what the user wants in the view. "Put back" edits the text, for one change or for all, and nothing writes the file.
    pub(crate) fn wished_of_earlier(&mut self, path: String, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            &self.difference,
            Some(Difference { source: Source::History(Earlier { kind: Kind::Gone, .. }), .. })
        ) {
            // Its only button puts it back. There is no text to change, and no file to open.
            if let Wish::Whole(_) = wish {
                self.put_back_file(path, window, cx);
            }
            return;
        }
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

/// A file that is gone.
impl Workspace {
    /// Chooses between the versions of the file in front and the files that are gone. The list gets the keyboard, so that the
    /// arrow keys and Enter go on from the button.
    fn list_deleted(&mut self, of_deleted: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.history.of_deleted = of_deleted;
        window.focus(&self.history.focus, cx);
        cx.notify();
    }

    fn wait_for_deleted_file(&self, message: &str, cx: &mut Context<Self>) {
        let Some(Difference { view, path, .. }) = &self.difference else { return };
        let wait = Content::words(title_of_gone(&self.path_inside(path)), message.into(), vec![]);
        view.update(cx, |view, cx| view.show(Content { has_file: false, ..wait }, cx));
    }

    /// Has the backend write the file in the view back to its place, and then opens it if it is text. Until the answer, the view
    /// has no button: a second press would ask for a file that is there by then. The answer is told even if the view is gone by
    /// then, because the file is written all the same.
    fn put_back_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Difference { view, source: Source::History(earlier), .. }) = &self.difference else { return };
        let (view, at, is_text) = (view.clone(), earlier.at.clone(), matches!(earlier.text, Some(Ok(_))));
        self.wait_for_deleted_file("Putting the file back…", cx);
        let answer = self.request(Request::History(HistoryRequest::PutBack { at, path: path.clone() }), cx);
        // What an earlier try said is no longer so.
        let name = name_of(Some(&path)).to_string();
        let refusal = format!("{name} cannot be put back: ");
        self.messages.retain(|message| !message.starts_with(&refusal));
        let acts = self.acts;
        cx.spawn_in(window, async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                // The user may look at another file by now. That view stays as it is.
                let is_shown = workspace.difference.as_ref().is_some_and(|open| open.view == view);
                match answer {
                    Ok(_) => {
                        if is_shown {
                            workspace.close_difference(window, cx);
                        }
                        // If the user went on working meanwhile, the file must not come to the front and take what is typed.
                        if is_text && workspace.acts == acts {
                            workspace.open_file(path, None, window, cx);
                        }
                        // It was written for the user alone. Nothing else says why a server or a container cannot read it.
                        let rights =
                            if cfg!(unix) { " Only you can read it, because it may have been private." } else { "" };
                        let back = format!(" is back in its place.{rights}");
                        // One line says it, however many files come back.
                        workspace.messages.retain(|message| !message.ends_with(&back));
                        workspace.tell(format!("{name}{back}"), cx);
                        workspace.history.is_outdated = true;
                    }
                    Err(failure) => {
                        workspace.tell(format!("{refusal}{}", explain(failure)), cx);
                        // The text is shown again, with the button for another try.
                        if let Some(Difference { source: Source::History(earlier), .. }) =
                            workspace.difference.as_mut().filter(|_| is_shown)
                        {
                            earlier.shown = None;
                            workspace.compare_with_earlier(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }
}

/// Leaving out and clearing.
impl Workspace {
    /// Asks about the chosen row of the tree.
    pub(crate) fn leave_out_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, _)) = self.tree.selected() else { return };
        let path = path.to_owned();
        match self.why_history_is_off() {
            Some(reason) => self.tell(reason, cx),
            None => self.ask_to_leave_out(path, window, cx),
        }
    }

    /// Asks whether a file or folder is left out from now on. The past still holds its text, so this is also offered with clearing.
    fn ask_to_leave_out(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let question = format!("Leave {} out of the local history?", self.path_inside(&path));
        let detail = "What was recorded before stays, also a secret in it. Only clearing the history removes that: it \
            deletes all earlier versions and deleted files of the open folder, and cannot be taken back.\nNothing new of \
            it is recorded from now on, as long as it and its folders keep their names.";
        let answers = ["Leave out", "Leave out and clear history", "Cancel"];
        self.ask_user(&question, detail, &answers, window, cx, |workspace, answer, window, cx| {
            let request = match answer {
                0 => HistoryRequest::LeaveOut { path, leave: true },
                1 => HistoryRequest::Clear { leaving_out: Some(path) },
                _ => return,
            };
            workspace.change_history(request, window, cx);
        });
    }

    fn ask_to_clear_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = format!("Clear the local history of {}?", name_of(Some(&self.tree.root)));
        let detail = "All earlier versions and deleted files that superedit keeps of this folder are deleted, in every \
            window. This cannot be taken back. What is left out stays left out.";
        self.ask_user(&question, detail, &["Cancel", "Clear history"], window, cx, |workspace, answer, window, cx| {
            if answer == 1 {
                workspace.change_history(HistoryRequest::Clear { leaving_out: None }, window, cx);
            }
        });
    }

    /// Has the backend change what is kept, and then lists again. A failure is told, so that nobody takes a secret for gone that is
    /// still there.
    fn change_history(&mut self, request: HistoryRequest, window: &mut Window, cx: &mut Context<Self>) {
        let (changing, refusal, done) = match &request {
            HistoryRequest::LeaveOut { path, leave: true } => {
                let name = self.path_inside(path);
                let done = format!("{name} is left out of the local history. The panel History can take it in again.");
                (format!("Leaving out {name}…"), format!("{name} was not left out: "), done)
            }
            HistoryRequest::LeaveOut { path, .. } => {
                let name = self.path_inside(path);
                let done = format!("{name} is off the list of what the local history leaves out.");
                (format!("Taking in {name} again…"), format!("{name} was not taken in again: "), done)
            }
            HistoryRequest::Clear { leaving_out } => {
                let left_out = leaving_out.as_ref().map(|path| format!(" {} is left out.", self.path_inside(path)));
                let done = format!("The local history was cleared.{}", left_out.unwrap_or_default());
                ("Clearing the local history…".into(), "The local history was not cleared: ".into(), done)
            }
            _ => unreachable!("the other requests change nothing of what is kept"),
        };
        self.messages.retain(|message| !message.starts_with(&refusal));
        self.history.changing = Some(changing.clone());
        let answer = self.request(Request::History(request.clone()), cx);
        cx.spawn_in(window, async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                let history = &mut workspace.history;
                history.is_outdated = true;
                // The user may have asked for something else meanwhile, which goes on.
                history.changing.take_if(|now| *now == changing);
                // The panel shows what was done. Without it, such as from the tree, nothing would.
                let told = (!history.is_shown).then_some((done, request.clone()));
                match answer {
                    Err(failure) => workspace.tell(format!("{refusal}{}", explain(failure)), cx),
                    Ok(_) => {
                        // One line says it, however much is left out, and none once it can be untrue.
                        let before = mem::replace(&mut history.told, told.clone());
                        workspace.messages.retain(|message| before.as_ref().is_none_or(|(told, _)| told != message));
                        told.into_iter().for_each(|(told, _)| workspace.tell(told, cx));
                        // It shows a text that is deleted now, and could put it back.
                        if matches!(request, HistoryRequest::Clear { .. })
                            && let Some(Difference { source: Source::History(earlier), .. }) = &workspace.difference
                            && earlier.kind != Kind::LastCommit
                        {
                            workspace.close_difference(window, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Another window may have taken in again by now what the line at the bottom says is left out, or the other way round.
    fn withdraw_if_untrue(&mut self) {
        let History { told, left_out, .. } = &mut self.history;
        let is_untrue = |(_, request): &mut (String, HistoryRequest)| {
            let (path, leave) = match request {
                HistoryRequest::LeaveOut { path, leave } => (path, *leave),
                HistoryRequest::Clear { leaving_out: Some(path) } => (path, true),
                _ => return false,
            };
            left_out.iter().any(|out| Path::new(out) == Path::new(path)) != leave
        };
        if let Some((told, _)) = told.take_if(is_untrue) {
            self.messages.retain(|message| *message != told);
        }
    }
}

/// The keyboard.
impl Workspace {
    /// Chooses the line below the chosen one or the line above it, or the first line if none is chosen.
    fn choose_version(&mut self, below: bool, cx: &mut Context<Self>) {
        let Some(Ok(versions)) = &self.history.answer else { return };
        let chosen =
            versions.iter().position(|version| Some(self.history.key(version)) == self.history.chosen.as_ref());
        let index = match chosen {
            Some(index) if below => index + 1,
            Some(index) => index.saturating_sub(1),
            None => 0,
        };
        if let Some(version) = versions.get(index) {
            self.history.chosen = Some(self.history.key(version).clone());
            self.history.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn open_chosen_version(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if !self.history.focus.is_focused(window) {
            return cx.propagate(); // The key is for a button in the panel.
        }
        if let Some(key) = self.history.chosen.clone() {
            self.open_version(&key, window, cx);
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
        let of_deleted = self.history.of_deleted;
        // `None` stands for the files that are gone.
        let listed =
            if of_deleted && self.why_history_is_off().is_none() { Ok(None) } else { self.listed(cx).map(Some) };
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
            (Ok(None), Some(Ok(versions))) if versions.is_empty() => {
                says("No file that was deleted in this folder is kept.".into()).into_any_element()
            }
            (Ok(Some(editor)), Some(Ok(versions))) if versions.is_empty() => {
                let name = name_of(editor.read(cx).document.path());
                says(format!(
                    "No earlier version of {name} is kept yet that differs from this text. Each save adds one, and so \
                    does a change by another program."
                ))
                .into_any_element()
            }
            (Ok(_), Some(Ok(versions))) => self.render_versions(versions.len(), cx),
        };
        let which = self.why_history_is_off().is_none().then(|| {
            let which = [("This file", false), ("Deleted files", true)].map(|(name, deleted)| {
                let list = button(name, name, cx)
                    .on_click(cx.listener(move |workspace, _, window, cx| workspace.list_deleted(deleted, window, cx)));
                // With less room around the words, both fit side by side in a panel of the first width.
                let toggled = if deleted == of_deleted { Toggled::True } else { Toggled::False };
                let list = list.px_1p5().aria_toggled(toggled);
                list.when(deleted != of_deleted, |list| list.bg(transparent_black()).border_color(transparent_black()))
            });
            div().flex_none().flex().flex_wrap().gap_1().px_2().pt_1().children(which)
        });
        let waits = self.history.is_waiting.then(|| says("Asking the local history…".into()).px_2().pt_1());
        let foot = self.why_history_is_off().is_none().then(|| {
            let kept = self.history.changing.clone().unwrap_or_else(|| kept(self.history.bytes));
            let kept = says(kept).id("kept").tooltip(|_, cx| tooltip(KEPT_MORE.into(), cx));
            let left_out = self.history.left_out.iter().map(|path| {
                let inside = self.path_inside(path);
                let path = path.clone();
                let take = button(format!("take in:{inside}"), "Take in again", cx)
                    .px_1p5()
                    .py_0()
                    .aria_label(format!("Take in {inside} again"))
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        // The button goes, and then the text would get the keyboard.
                        window.focus(&workspace.history.focus, cx);
                        workspace.change_history(
                            HistoryRequest::LeaveOut { path: path.clone(), leave: false },
                            window,
                            cx,
                        );
                    }));
                let name = says(inside.clone()).flex_1().min_w_0().truncate();
                let name = name.id(inside.clone()).tooltip(move |_, cx| tooltip(inside.clone(), cx));
                div().flex().items_center().gap_1().pt_1().child(name).child(take)
            });
            let file =
                listed.as_ref().ok().and_then(|editor| editor.as_ref()?.read(cx).document.path().map(String::from));
            let can_go = |file: &String| {
                let is_in = |folder: &String| Path::new(file).starts_with(folder);
                is_in(&self.tree.root) && !self.history.left_out.iter().any(is_in)
            };
            let leave_out = file.filter(can_go).map(|path| {
                button("leave out", "Leave out…", cx).on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.ask_to_leave_out(path.clone(), window, cx);
                }))
            });
            let clear = button("clear history", "Clear history…", cx)
                .on_click(cx.listener(|workspace, _, window, cx| workspace.ask_to_clear_history(window, cx)));
            let buttons = div().flex().flex_wrap().gap_1().pt_1().children(leave_out).child(clear);
            // Said once, so that a narrow panel has room for the names.
            let heading = (!self.history.left_out.is_empty()).then(|| says("Left out:".into()).pt_1());
            let left_out =
                div().id("left out").max_h(px(80.0)).overflow_y_scroll().children(heading).children(left_out);
            let foot = div().flex_none().px_2().py_1().text_size(px(12.0)).border_t_1().border_color(rgb(theme.border));
            foot.child(kept).child(left_out).child(buttons)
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
            .children(which)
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
        let version = versions.get(index)?;
        let key = self.history.key(version);
        let is_chosen = self.history.chosen.as_ref() == Some(key);
        let has_keyboard = is_chosen && self.history.focus.is_focused(window);
        let when = ago(version.time, now);
        let faint = rgb(theme(cx).faint_text);
        let gone = self.history.of_deleted.then(|| self.path_inside(&version.path));
        let (kind, shown, label) = match &gone {
            Some(file) => ("deleted", file.clone(), format!("{file}, deleted {when}")),
            None => ("version", when.clone(), format!("Version of {when}")),
        };
        let name = format!("{}:{shown}", if has_keyboard { "keyboard" } else { kind });
        // A file that is gone shows its name, then its folder, and when it went at the right. That is the last in the line, so
        // it gives way first: files with the same name differ in their folders.
        let place = gone.as_ref().map(|inside| {
            let went = div().debug_selector(|| format!("age of:{inside}")).flex_none().px_1().text_color(faint);
            vec![name_before_folder(inside, cx).child(went.child(when.clone()))]
        });
        let age = || vec![div().flex_1().min_w_0().truncate().child(when.clone())];
        let (pressed, clicked) = (key.clone(), key.clone());
        // The key names the line, so that a click counts only for the version that was under the mouse when the button went down.
        let row = choosable(div().id(ElementId::Name(key.clone().into())), is_chosen, cx)
            .debug_selector(|| name)
            .role(Role::ListBoxOption)
            .aria_label(label.clone())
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
            .children(place.unwrap_or_else(age))
            // The whole path, and the age, which a short line leaves out.
            .when(gone.is_some(), |row| row.tooltip(move |_, cx| tooltip(label.clone(), cx)))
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
