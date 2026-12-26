//! Where the user left the window, so that the next one opens there: the last folder with its tabs and panels, and the size and place of
//! the window.
//!
//! Two small files in the state folder keep this, see `state_file`. `folders.json` has the folders that were opened last, the newest
//! first. `window.json` has what belongs to no folder. Every two seconds, and at its end, the window writes what has changed.
//!
//! A tab can be the reason for a crash, and the next start would open it again. So a folder is marked as "opening" on the disk before the
//! first of its tabs comes back, until all of them could be seen. A start that finds this mark leaves the tabs closed.

use crate::backend::Asked;
use crate::editor::Editor;
use crate::keys::{self, GoToFile};
use crate::panel::{FIRST_HEIGHT, FIRST_WIDTH};
use crate::state_file;
use crate::workspace::{Goal, Workspace};
use futures::channel::oneshot::{self, Canceled};
use gpui::{
    App, Bounds, Context, DEFAULT_WINDOW_SIZE, DisplayId, Pixels, PlatformDisplay, Point, Size, Window, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use protocol::{Failure, Request, Response};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::{fs, io, mem};

const FOLDERS: &str = "folders.json";
const WINDOW: &str = "window.json";

const MOST_FOLDERS: usize = 30;
const MOST_TABS: usize = 100;

/// How small the user can make the window. The files, and beside them a few lines of text, still fit.
pub const LEAST_SIZE: Size<Pixels> = size(px(420.0), px(240.0));

/// What the title bar and the borders of the system may add at each side of the window. GPUI does not count them.
const BORDER: Pixels = px(32.0);

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Folder {
    path: String,
    /// Whether a window has begun to open it, and nobody knows yet how that ends.
    opening: bool,
    tabs: Vec<Tab>,
    /// The path of the tab in front.
    front: Option<String>,
    panel: Panel,
    lower_panel: LowerPanel,
}

/// A tab with a file. New documents are not among them. If they have text, a journal keeps that.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Tab {
    path: String,
    caret: text::Point,
    /// How far it is scrolled, as in [`Editor`].
    top: f64,
    left: Pixels,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Panel {
    #[default]
    Files,
    Changes,
    Hidden,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum LowerPanel {
    #[default]
    Hidden,
    Problems,
    Debug,
}

/// What `window.json` holds.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Frame {
    /// The place when it is neither maximized nor in full screen, or `None` if the user never changed it.
    bounds: Option<Bounds<Pixels>>,
    /// The screen that `bounds` is on.
    screen: Option<String>,
    is_maximized: bool,
    panel_width: Pixels,
    lower_height: Pixels,
}

impl Default for Frame {
    fn default() -> Self {
        let (panel_width, lower_height) = (FIRST_WIDTH, FIRST_HEIGHT);
        Self { bounds: None, screen: None, is_maximized: false, panel_width, lower_height }
    }
}

/// What a [`Workspace`] knows about its place.
pub(crate) struct Place {
    /// What was last written about the open folder, or read when it was opened.
    folder: Option<Folder>,
    /// The same about the window.
    written: Frame,
    /// Where the window is now. The sizes of the panels in it are those from the start.
    frame: Frame,
    /// Whether all tabs are back. Before that, those that are open are not what the user wants to find the next time.
    is_back: bool,
    /// Where the window was when it was last looked at.
    seen: Bounds<Pixels>,
    /// Whether the system has put the window where it wants it.
    is_settled: bool,
    /// Whether the user was told that nothing can be written.
    has_failed: bool,
    /// The folder that was open last, until it is known whether it is still there.
    pub looking_for: Option<String>,
}

impl Place {
    pub fn new(state_dir: &Path, window: &Window) -> Self {
        let frame: Frame = state_file::read(state_dir, WINDOW);
        Self {
            folder: None,
            written: frame.clone(),
            frame,
            is_back: false,
            seen: window.bounds(),
            is_settled: false,
            has_failed: false,
            looking_for: None,
        }
    }

    /// The width of the panel at the side and the height of the one below, as the user left them.
    pub fn panel_sizes(&self) -> (Pixels, Pixels) {
        (self.frame.panel_width, self.frame.lower_height)
    }
}

/// A screen of the computer.
pub struct Monitor {
    /// How the system names it now.
    pub id: DisplayId,
    /// The same at each start.
    pub name: Option<String>,
    /// The part that no taskbar covers.
    pub visible: Bounds<Pixels>,
}

impl Monitor {
    fn of(display: &dyn PlatformDisplay) -> Self {
        Self { id: display.id(), name: name_of(display), visible: display.visible_bounds() }
    }

    /// All screens, the main one first. Wayland names no main one and places windows by itself, so there are none then.
    pub(crate) fn all(cx: &App) -> Vec<Self> {
        let Some(main) = cx.primary_display() else { return Vec::new() };
        [main].into_iter().chain(cx.displays()).map(|display| Self::of(&*display)).collect()
    }
}

fn name_of(display: &dyn PlatformDisplay) -> Option<String> {
    display.uuid().ok().map(|name| name.to_string())
}

/// What the system must know before it opens the window: where the last one was, or else the middle of the main screen, which is the first.
pub fn window_options(monitors: &[Monitor], state_dir: &Path) -> WindowOptions {
    let Frame { bounds, screen, is_maximized, .. } = state_file::read(state_dir, WINDOW);
    let own = monitors.iter().find(|monitor| monitor.name == screen);
    let monitor = own.or(monitors.first());
    let bounds = match (bounds, monitor) {
        (Some(bounds), Some(monitor)) => moved_into(monitor.visible, bounds),
        (Some(bounds), None) => bounds,
        (None, Some(monitor)) => first_place(monitor.visible),
        (None, None) => Bounds::new(Point::default(), DEFAULT_WINDOW_SIZE),
    };
    let window_bounds = if is_maximized { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) };
    WindowOptions {
        window_bounds: Some(window_bounds),
        window_min_size: Some(LEAST_SIZE),
        display_id: monitor.map(|monitor| monitor.id), // Windows wants to hear it for any screen but the main one.
        ..Default::default()
    }
}

/// GPUI's own choice can be as large as the whole screen. The title bar is then above its upper edge.
fn first_place(visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let room = visible.inset(BORDER).size;
    Bounds::centered_at(visible.center(), DEFAULT_WINDOW_SIZE.min(&room))
}

/// The nearest place that can be seen as a whole. The screen can be another one than the last time, or a smaller one.
fn moved_into(visible: Bounds<Pixels>, place: Bounds<Pixels>) -> Bounds<Pixels> {
    // It can end exactly where the screen does, and its size is not exact after a calculation with a scale.
    if place.is_contained_within(&visible.dilate(px(1.0))) {
        return place;
    }
    let room = visible.inset(BORDER);
    let size = place.size.min(&room.size);
    let last = room.bottom_right() - Point::new(size.width, size.height);
    Bounds::new(place.origin.min(&last).max(&room.origin), size)
}

fn folders(state_dir: &Path) -> Vec<Folder> {
    state_file::read(state_dir, FOLDERS)
}

/// Writes what is known about one folder. Those of other windows stay as they are.
fn write_folder(state_dir: &Path, folder: Folder) -> io::Result<()> {
    state_file::change(state_dir, FOLDERS, |folders: &mut Vec<Folder>| {
        let before = folders.iter().position(|known| known.path == folder.path);
        before.map(|index| folders.remove(index));
        folders.insert(before.filter(|_| !folder.opening).unwrap_or(0), folder);
        folders.truncate(MOST_FOLDERS);
    })
}

/// Coming back.
impl Workspace {
    /// Whether all tabs of the last time are open again, except for those that cannot be.
    pub fn is_back(&self) -> bool {
        self.place.is_back
    }

    /// Opens the folder that was opened last. If there is none any more, the user is asked for one.
    pub fn open_last_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Folder { path, .. }) = folders(&self.state_dir).into_iter().next() else {
            return self.choose_folder(window, cx);
        };
        self.place.looking_for = Some(path.clone());
        // The window must not wait for it, because it can be on a computer in the network that does not answer.
        let looked = cx.background_spawn({
            let path = path.clone();
            async move { fs::read_dir(path).map(drop) }
        });
        cx.spawn_in(window, async move |workspace, cx| {
            let looked = looked.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.place.looking_for = None;
                if workspace.store.is_some() {
                    return; // The user has chosen another one meanwhile.
                }
                match looked {
                    Ok(()) => workspace.open_folder(Path::new(&path), window, cx),
                    Err(error) => {
                        workspace.tell(format!("The last folder, {path}, cannot be opened: {error}"), cx);
                        workspace.choose_folder(window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Brings back the panels and the tabs of the folder that was just opened. Unsaved texts are there already.
    pub(crate) fn bring_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.tree.root.clone();
        let kept = folders(&self.state_dir).into_iter().find(|folder| folder.path == path);
        if let Some(kept) = &kept {
            self.tree.is_shown = kept.panel == Panel::Files;
            self.changes.is_shown = kept.panel == Panel::Changes;
            self.problems.is_shown = kept.lower_panel == LowerPanel::Problems;
            self.debug_panel.is_shown = kept.lower_panel == LowerPanel::Debug;
        }
        let mut kept = Folder { path, ..kept.unwrap_or_default() };
        // The one in front is read first.
        let (mut tabs, others): (Vec<_>, Vec<_>) =
            kept.tabs.iter().cloned().partition(|tab| Some(&tab.path) == kept.front.as_ref());
        tabs.extend(others);
        self.files.recent = tabs.iter().map(|tab| tab.path.clone()).collect();
        if mem::replace(&mut kept.opening, true) && !tabs.is_empty() {
            tabs.clear();
            let key = keys::shortcut(&GoToFile, cx);
            self.tell(
                format!(
                    "The last time, superedit ended while it opened this folder. A tab may be the reason, so all of them \
                    are closed. {key} lists them."
                ),
                cx,
            );
        }
        if let Some(front) = tabs.first().filter(|tab| Some(&tab.path) == kept.front.as_ref()) {
            match self.position(&front.path, cx) {
                Some(index) => self.activate(index, window, cx),
                None => self.wanted = Some((front.path.clone(), None)),
            }
        }
        self.focus_document(window, cx); // The tree has the keyboard, and may be hidden now.

        let order: Vec<_> = kept.tabs.iter().map(|tab| tab.path.clone()).collect();
        let mark = kept.clone();
        let marked = self.state_writer.run(move |state_dir| write_folder(state_dir, mark));
        self.place.folder = Some(kept);
        tabs.retain(|tab| !self.go_back_to(tab, cx));
        self.arrange_tabs(&order, cx);
        let tabs: Vec<_> = tabs.into_iter().map(|tab| (self.read_again(&tab, cx), tab)).collect();
        cx.spawn_in(window, async move |workspace, cx| {
            let marked = marked.await;
            workspace.update(cx, |workspace, cx| workspace.place_was_written(marked, cx))?;
            for (answer, tab) in tabs {
                let answer = answer.await;
                workspace
                    .update_in(cx, |workspace, window, cx| workspace.tab_came(&tab, answer, &order, window, cx))?;
            }
            workspace.update(cx, |workspace, _| workspace.place.is_back = true)
        })
        .detach();
    }

    fn read_again(&mut self, tab: &Tab, cx: &mut Context<Self>) -> oneshot::Receiver<Result<Response, Failure>> {
        let (send, receive) = oneshot::channel();
        self.ask(Request::ReadFile { path: tab.path.clone() }, Asked::Once(send), cx);
        receive
    }

    fn tab_came(
        &mut self,
        tab: &Tab,
        answer: Result<Result<Response, Failure>, Canceled>,
        order: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (text, stamp, is_whole) = match answer {
            Ok(Ok(Response::File { text, stamp })) => (text, stamp, true),
            Ok(Ok(Response::Start { text, stamp })) => (text, stamp, false),
            // Nobody has to hear of that, because agents delete files all day.
            Ok(_) => return self.forget_recent(&tab.path),
            Err(Canceled) => {
                let key = keys::shortcut(&GoToFile, cx);
                let message = "Not all tabs of the last time were opened, because the backend ended.";
                return self.tell(format!("{message} {key} lists them."), cx);
            }
        };
        if self.position(&tab.path, cx).is_some() {
            return; // The user has opened it meanwhile, and may have moved the caret.
        }
        self.show_file(tab.path.clone(), &text, stamp, is_whole, window, cx);
        self.go_back_to(tab, cx);
        self.arrange_tabs(order, cx);
    }

    /// Puts the caret and the view of a tab where they were. Returns whether there is such a tab.
    fn go_back_to(&self, tab: &Tab, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.position(&tab.path, cx) else { return false };
        self.editors[index].update(cx, |editor, cx| {
            editor.go_to_place(Goal::Point(tab.caret), cx);
            (editor.top, editor.left) = (tab.top, tab.left);
            editor.reveal = false; // The user may have scrolled away from the caret.
        });
        true
    }

    /// Puts the tabs in the order of these paths. All others, such as unsaved texts without a file, come before them.
    fn arrange_tabs(&mut self, order: &[String], cx: &mut Context<Self>) {
        let front = self.editor().cloned();
        self.editors.sort_by_key(|editor| {
            let path = editor.read(cx).document.path()?;
            order.iter().position(|known| known == path)
        });
        if let Some(front) = front.and_then(|front| self.editors.iter().position(|editor| *editor == front)) {
            self.active = front;
        }
        cx.notify();
    }
}

/// Keeping it.
impl Workspace {
    /// Writes what has changed since the last time. This is called every two seconds.
    pub(crate) fn keep_place(&mut self, window: &Window, cx: &mut Context<Self>) {
        // By now it was drawn, and that went well.
        if !self.place.is_back || !self.is_complete(cx) {
            return;
        }
        self.note_window(window, cx);
        let Some(written) = self.write_place(cx) else { return };
        cx.spawn(async move |workspace, cx| {
            let written = written.await;
            workspace.update(cx, |workspace, cx| workspace.place_was_written(written, cx))
        })
        .detach();
    }

    /// Notes where the window is. It is asked for before the window closes too.
    pub(crate) fn note_window(&mut self, window: &Window, cx: &App) {
        // In full screen it has no place of its own, and X11 does not say of a minimized window that it was maximized.
        if window.is_fullscreen() || !window.visibility().is_visible() {
            return;
        }
        let place = &mut self.place;
        place.frame.is_maximized = window.is_maximized();
        if window.is_maximized() {
            return;
        }
        let now = window.bounds();
        let before = mem::replace(&mut place.seen, now);
        let was_settled = mem::replace(&mut place.is_settled, true);
        if now != before && (was_settled || !is_by_title_bar(before, now)) {
            place.frame.bounds = Some(now);
            place.frame.screen = window.display(cx).and_then(|display| name_of(&*display));
        }
    }

    /// Has what is new written, and returns what will come of it.
    pub(crate) fn write_place(&mut self, cx: &App) -> Option<oneshot::Receiver<io::Result<()>>> {
        let folder = self.folder_now(cx).filter(|now| self.place.folder.as_ref() != Some(now));
        let (panel_width, lower_height) = (self.tree.width, self.lower_height);
        let frame = Some(Frame { panel_width, lower_height, ..self.place.frame.clone() });
        let frame = frame.filter(|now| self.place.written != *now);
        if folder.is_none() && frame.is_none() {
            return None;
        }
        self.place.folder = folder.clone().or(self.place.folder.take());
        self.place.written = frame.clone().unwrap_or(self.place.written.clone());
        Some(self.state_writer.run(move |state_dir| {
            frame.map_or(Ok(()), |frame| state_file::change(state_dir, WINDOW, |kept| *kept = frame))?;
            folder.map_or(Ok(()), |folder| write_folder(state_dir, folder))
        }))
    }

    /// The open folder as the next start should find it.
    fn folder_now(&self, cx: &App) -> Option<Folder> {
        let folder = Folder { opening: false, ..self.place.folder.clone()? };
        if !self.place.is_back {
            return Some(folder);
        }
        let panel = match (self.tree.is_shown, self.changes.is_shown) {
            (true, _) => Panel::Files,
            (_, true) => Panel::Changes,
            _ => Panel::Hidden,
        };
        let lower_panel = match (self.problems.is_shown, self.debug_panel.is_shown) {
            (true, _) => LowerPanel::Problems,
            (_, true) => LowerPanel::Debug,
            _ => LowerPanel::Hidden,
        };
        let tabs = self.editors.iter().filter_map(|editor| tab_of(editor.read(cx))).take(MOST_TABS).collect();
        let front = self.editor().and_then(|editor| editor.read(cx).document.path()).map(String::from);
        Some(Folder { tabs, front, panel, lower_panel, ..folder })
    }

    /// Tells the user if a write has failed, but only once. The next one comes two seconds later.
    fn place_was_written(&mut self, written: Result<io::Result<()>, Canceled>, cx: &mut Context<Self>) {
        if let Ok(Err(error)) = written
            && !mem::replace(&mut self.place.has_failed, true)
        {
            self.tell(
                format!("The next start will not know what is open now, because it could not be kept: {error}"),
                cx,
            );
        }
    }
}

/// On X11, the system moves a new window by the size of its title bar. If that counted, the window would go down with each start.
fn is_by_title_bar(before: Bounds<Pixels>, now: Bounds<Pixels>) -> bool {
    let moved = now.origin - before.origin;
    now.size == before.size && [moved.x, moved.y].iter().all(|by| (px(0.0)..=BORDER * 2.0).contains(by))
}

fn tab_of(editor: &Editor) -> Option<Tab> {
    let document = &editor.document;
    let caret = document.point(editor.lead().head)?;
    Some(Tab { path: document.path()?.into(), caret, top: editor.top, left: editor.left })
}
