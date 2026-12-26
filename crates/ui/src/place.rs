//! Where the user left the window, so that the next one opens there: the last folder with its tabs and panels, and the size and place of
//! the window.
//!
//! Two small files in the state folder keep this, see `state_file`. `folders.json` has the folders that were opened last, the newest
//! first. `window.json` has what belongs to no folder. Every two seconds, and at its end, the window writes what has changed.
//!
//! A tab can be the reason for a crash, and the next start would open it again. So each folder has a small file that says "opening" from
//! before the first of its tabs comes back until all of them could be seen. Meanwhile the window locks it. A start that finds the word
//! without a lock knows that nobody is opening the folder any more, and leaves the tabs closed.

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
use protocol::{Failure, Request, Response, Stamp};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::mem;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

const FOLDERS: &str = "folders.json";
const WINDOW: &str = "window.json";

const MOST_FOLDERS: usize = 30;
const MOST_TABS: usize = 100;

/// How small the user can make the window. The files, and beside them a few lines of text, still fit.
pub const LEAST_SIZE: Size<Pixels> = size(px(420.0), px(240.0));

/// A window that is larger, or farther away, was never on a screen. X11 cannot make one, and the program would end.
const MOST_SIZE: Pixels = px(16_000.0);

/// What the title bar and the borders of the system may add at each side of the window. GPUI does not count them.
const BORDER: Pixels = px(32.0);

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Folder {
    path: String,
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
    Changes,
    Hidden,
    /// Also for a panel that only a newer version has. Otherwise that would cost all folders.
    #[default]
    #[serde(other)]
    Files,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum LowerPanel {
    Problems,
    Debug,
    #[default]
    #[serde(other)]
    Hidden,
}

/// What `window.json` holds.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Frame {
    /// The place when it is neither maximized nor in full screen, or `None` if the user never changed it.
    bounds: Option<Bounds<Pixels>>,
    /// The screen that `bounds` is on.
    screen: Option<String>,
    /// How large that was, as in [`Monitor::visible`].
    screen_size: Size<Pixels>,
    is_maximized: bool,
    panel_width: Pixels,
    lower_height: Pixels,
}

impl Default for Frame {
    fn default() -> Self {
        let (panel_width, lower_height) = (FIRST_WIDTH, FIRST_HEIGHT);
        Self {
            bounds: None,
            screen: None,
            screen_size: Size::default(),
            is_maximized: false,
            panel_width,
            lower_height,
        }
    }
}

impl Frame {
    fn read(state_dir: &Path) -> Self {
        let mut frame: Self = state_file::read(state_dir, WINDOW);
        frame.bounds = frame.bounds.filter(|Bounds { origin, size }| {
            let sizes = [(LEAST_SIZE.width, size.width), (LEAST_SIZE.height, size.height)];
            let places = [(-MOST_SIZE, origin.x), (-MOST_SIZE, origin.y)];
            sizes.iter().chain(&places).all(|(least, now)| (*least..MOST_SIZE).contains(now))
        });
        frame
    }
}

/// What the next start should find.
#[derive(Clone, PartialEq)]
pub(crate) struct Kept {
    folder: Option<Folder>,
    frame: Frame,
}

/// What a [`Workspace`] knows about its place.
pub(crate) struct Place {
    /// What this window has surely written, or read when it opened. All else is still to be written. It has no folder before the first time.
    written: Kept,
    /// Whether something is being written, and nobody knows yet how that ends.
    is_writing: bool,
    /// Where the window is now. The sizes of the panels in it are those from the start.
    frame: Frame,
    /// The files of the tabs that the last window left, in their order. `None` if nothing of this folder is to be kept, as in `--smoke`.
    order: Option<Vec<String>>,
    /// Those of the tabs that are not back yet. Until then they are kept as they were.
    waiting: Vec<Tab>,
    /// Whether it is known if the last start went well. No tab comes back before that.
    is_marked: bool,
    /// The locked file that says "opening". Only the thread that writes uses it.
    mark: Arc<Mutex<Option<File>>>,
    /// Where the window was when it was last looked at.
    seen: Bounds<Pixels>,
    /// Whether nobody has looked yet.
    is_new: bool,
    /// Whether the user was told that nothing can be written.
    has_failed: bool,
    /// The folder that was open last, until it is known whether it is still there.
    pub looking_for: Option<String>,
}

impl Place {
    pub fn new(state_dir: &Path, window: &Window) -> Self {
        let frame = Frame::read(state_dir);
        Self {
            written: Kept { folder: None, frame: frame.clone() },
            is_writing: false,
            frame,
            order: None,
            waiting: Vec::new(),
            is_marked: false,
            mark: Arc::default(),
            seen: Bounds::new(window.bounds().origin, window.viewport_size()),
            is_new: true,
            has_failed: false,
            looking_for: None,
        }
    }

    /// The user has opened this file, so it needs not come back. If they close it again, it must not.
    pub fn stop_waiting_for(&mut self, path: &str) {
        self.waiting.retain(|tab| tab.path != path);
    }

    /// Which one a tab was the last time.
    fn rank(&self, path: &str) -> Option<usize> {
        self.order.as_ref()?.iter().position(|known| known == path)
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
    /// Whether the program can choose a place on it. Wayland does that by itself. There, GPUI also takes a scale of 125% for 200%, so the
    /// screen can be larger than `visible`.
    pub has_places: bool,
}

impl Monitor {
    /// All screens, the main one first. Only Wayland names no main one.
    pub(crate) fn all(cx: &App) -> Vec<Self> {
        let main = cx.primary_display();
        let has_places = main.is_some();
        let displays = main.into_iter().chain(cx.displays());
        let monitor = |display: Rc<dyn PlatformDisplay>| {
            let (id, name, visible) = (display.id(), name_of(&*display), display.visible_bounds());
            Self { id, name, visible, has_places }
        };
        displays.map(monitor).collect()
    }
}

fn name_of(display: &dyn PlatformDisplay) -> Option<String> {
    display.uuid().ok().map(|name| name.to_string())
}

/// What the system must know before it opens the window: where the last one was, or else the middle of the main screen, which is the first.
pub fn window_options(monitors: &[Monitor], state_dir: &Path) -> WindowOptions {
    let Frame { bounds, screen, screen_size, is_maximized, .. } = Frame::read(state_dir);
    let own = monitors.iter().find(|monitor| monitor.name == screen);
    let monitor = own.or(monitors.first());
    let bounds = match (bounds, monitor) {
        (Some(bounds), Some(monitor)) if monitor.has_places => moved_into(monitor.visible, bounds),
        // On the same screen it fits as it did. How large another one is, is not known better than this.
        (Some(Bounds { origin, size }), Some(monitor)) if own.is_none() || monitor.visible.size != screen_size => {
            Bounds::new(origin, size.min(&monitor.visible.size))
        }
        (Some(bounds), _) => bounds,
        (None, Some(monitor)) if monitor.has_places => first_place(monitor.visible),
        (None, _) => Bounds::new(Point::default(), DEFAULT_WINDOW_SIZE),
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

/// Writes what is known about one folder. Those of other windows stay as they are. The last one that was opened is the first.
fn write_folder(state_dir: &Path, folder: Folder, was_opened: bool) -> io::Result<()> {
    state_file::change(state_dir, FOLDERS, |folders: &mut Vec<Folder>| {
        let before = folders.iter().position(|known| known.path == folder.path);
        before.map(|index| folders.remove(index));
        folders.insert(before.filter(|_| !was_opened).unwrap_or(0), folder);
        folders.truncate(MOST_FOLDERS);
    })
}

/// Marks a folder as "opening". Returns the mark, unless another window is opening the folder too, and whether a window has left it there
/// that ended before all was well. The system lets go of the locks of a program that ends.
fn mark(state_dir: &Path, folder: &str) -> io::Result<(Option<File>, bool)> {
    let marks = state_dir.join("opening");
    fs::create_dir_all(&marks)?;
    let name = format!("{:016x}", Stamp::of(folder.as_bytes()));
    let mut mark = File::options().write(true).create(true).truncate(false).open(marks.join(name))?;
    if mark.try_lock().is_err() {
        return Ok((None, false));
    }
    let was_left = mark.metadata()?.len() > 0;
    mark.write_all(b"opening")?; // This only has to outlive the program, so nobody waits until it is on the disk.
    Ok((Some(mark), was_left))
}

/// Coming back.
impl Workspace {
    /// Whether all tabs of the last time are open again, except for those that cannot be.
    pub fn is_back(&self) -> bool {
        self.place.is_marked && self.place.waiting.is_empty()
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
        let folder = self.tree.root.clone();
        let left = folders(&self.state_dir).into_iter().find(|left| left.path == folder);
        self.place.order = Some(Vec::new());
        if let Some(left) = left {
            self.wait_for_tabs(left, window, cx);
        }

        let place = self.place.mark.clone();
        let marked = self.state_writer.run(move |state_dir| {
            let (mark, was_left) = mark(state_dir, &folder)?;
            *place.lock().unwrap() = mark;
            Ok(was_left)
        });
        cx.spawn(async move |workspace, cx| {
            let marked = marked.await;
            workspace.update(cx, |workspace, cx| workspace.folder_was_marked(marked, cx))
        })
        .detach();
    }

    /// Shows the panels that the last window left open, and notes which tabs must be read again.
    fn wait_for_tabs(&mut self, left: Folder, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.is_shown = left.panel == Panel::Files;
        self.changes.is_shown = left.panel == Panel::Changes;
        self.problems.is_shown = left.lower_panel == LowerPanel::Problems;
        self.debug_panel.is_shown = left.lower_panel == LowerPanel::Debug;

        let order: Vec<_> = left.tabs.iter().map(|tab| tab.path.clone()).collect();
        self.files.recent = order.clone();
        self.files.recent.sort_by_key(|path| Some(path) != left.front.as_ref());
        self.place.order = Some(order);
        match left.front.map(|front| (self.position(&front, cx), front)) {
            Some((Some(index), _)) => self.activate(index, window, cx),
            Some((None, front)) => self.wanted = Some((front, None)),
            None => {}
        }
        self.place.waiting = left.tabs.into_iter().filter(|tab| !self.go_back_to(tab, cx)).collect();
        self.arrange_tabs(cx);
    }

    fn folder_was_marked(&mut self, marked: Result<io::Result<bool>, Canceled>, cx: &mut Context<Self>) {
        self.place.is_marked = true;
        match marked {
            Ok(Ok(true)) if !self.place.waiting.is_empty() => {
                self.place.waiting.clear();
                let key = keys::shortcut(&GoToFile, cx);
                let message = "The last time, superedit ended while it opened this folder. A tab may be the reason, so all of \
                    them are closed.";
                self.tell(format!("{message} {key} lists them."), cx);
            }
            Ok(Err(error)) => self.tell_not_kept(&error, cx),
            _ => {}
        }
        self.read_tabs(cx);
    }

    /// Asks for all files whose tabs are not back yet, the one in front first. A new backend is asked again.
    pub(crate) fn read_tabs(&mut self, cx: &mut Context<Self>) {
        if !self.place.is_marked {
            return;
        }
        let mut paths: Vec<_> = self.place.waiting.iter().map(|tab| tab.path.clone()).collect();
        paths.sort_by_key(|path| self.wanted.as_ref().is_none_or(|(wanted, _)| wanted != path));
        for path in paths {
            self.ask(Request::ReadFile { path: path.clone() }, Asked::Tab { path }, cx);
        }
    }

    pub(crate) fn tab_came(
        &mut self,
        path: &str,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.place.waiting.iter().position(|tab| tab.path == path) else { return };
        let tab = self.place.waiting.remove(index);
        let (text, stamp, is_whole) = match result {
            Ok(Response::File { text, stamp }) => (text, stamp, true),
            Ok(Response::Start { text, stamp }) => (text, stamp, false),
            // Nobody has to hear of that, because agents delete files all day.
            _ => {
                let was_front = self.wanted.take_if(|(wanted, _)| *wanted == tab.path).is_some();
                if was_front && self.editors.is_empty() {
                    self.wanted = self.place.waiting.first().map(|next| (next.path.clone(), None));
                }
                return self.forget_recent(&tab.path);
            }
        };
        self.show_file(tab.path.clone(), &text, stamp, is_whole, window, cx);
        self.go_back_to(&tab, cx);
        self.arrange_tabs(cx);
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

    /// Puts the tabs in the order of the last time. All others, such as unsaved texts without a file, come before them.
    fn arrange_tabs(&mut self, cx: &mut Context<Self>) {
        let front = self.editor().cloned();
        self.editors.sort_by_key(|editor| self.place.rank(editor.read(cx).document.path()?));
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
        if self.place.is_writing || !self.is_back() {
            return;
        }
        self.note_window(window, cx);
        let Some((kept, written)) = self.write_place(cx) else { return };
        self.place.is_writing = true;
        cx.spawn(async move |workspace, cx| {
            let written = written.await;
            workspace.update(cx, |workspace, cx| {
                workspace.place.is_writing = false;
                match written {
                    Ok(Ok(())) => workspace.place.written = kept,
                    Ok(Err(error)) => workspace.tell_not_kept(&error, cx),
                    Err(Canceled) => {}
                }
            })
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
        // On macOS, the size of the bounds counts the title bar, but that of a new window does not.
        let now = Bounds::new(window.bounds().origin, window.viewport_size());
        let before = mem::replace(&mut place.seen, now);
        if was_moved(before, now, mem::replace(&mut place.is_new, false)) {
            let display = window.display(cx);
            place.frame.bounds = Some(now);
            place.frame.screen = display.as_ref().and_then(|display| name_of(&**display));
            place.frame.screen_size = display.map(|display| display.visible_bounds().size).unwrap_or_default();
        }
    }

    /// Has written what is not surely on the disk, and returns that with what will come of it. What fails is new again the next time.
    pub(crate) fn write_place(&self, cx: &App) -> Option<(Kept, oneshot::Receiver<io::Result<()>>)> {
        let written = &self.place.written;
        let (panel_width, lower_height) = (self.tree.width, self.lower_height);
        let kept = Kept {
            folder: self.folder_now(cx),
            frame: Frame { panel_width, lower_height, ..self.place.frame.clone() },
        };
        if kept == *written {
            return None;
        }
        let was_opened = written.folder.is_none();
        let folder = kept.folder.clone().filter(|now| written.folder.as_ref() != Some(now));
        let frame = Some(kept.frame.clone()).filter(|now| written.frame != *now);
        let mark = self.place.mark.clone();
        let result = self.state_writer.run(move |state_dir| {
            // One can fail without the others. The mark goes last, but always, because all went well.
            let frame = frame.map_or(Ok(()), |frame| state_file::change(state_dir, WINDOW, |kept| *kept = frame));
            let folder = folder.map_or(Ok(()), |folder| write_folder(state_dir, folder, was_opened));
            let mut mark = mark.lock().unwrap();
            let unmarked = mark.as_ref().map_or(Ok(()), |mark| mark.set_len(0));
            if unmarked.is_ok() {
                *mark = None;
            }
            frame.and(folder).and(unmarked)
        });
        Some((kept, result))
    }

    /// The open folder as the next start should find it. Tabs that are not back yet are among it.
    fn folder_now(&self, cx: &App) -> Option<Folder> {
        self.place.order.as_ref()?;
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
        let Place { waiting, .. } = &self.place;
        let mut tabs: Vec<_> = self.editors.iter().filter_map(|editor| tab_of(editor.read(cx))).collect();
        if !waiting.is_empty() {
            tabs.extend(waiting.iter().cloned());
            tabs.sort_by_key(|tab| self.place.rank(&tab.path));
        }
        tabs.truncate(MOST_TABS);
        let front = self.editor().and_then(|editor| editor.read(cx).document.path());
        let next = self.wanted.as_ref().filter(|(wanted, _)| waiting.iter().any(|tab| tab.path == *wanted));
        let front = next.map(|(next, _)| next.as_str()).or(front).map(String::from);
        Some(Folder { path: self.tree.root.clone(), tabs, front, panel, lower_panel })
    }

    /// Tells the user that a write has failed, but only once. The next one comes two seconds later.
    fn tell_not_kept(&mut self, error: &io::Error, cx: &mut Context<Self>) {
        if !mem::replace(&mut self.place.has_failed, true) {
            self.tell(
                format!("The next start will not know what is open now, because it could not be kept: {error}"),
                cx,
            );
        }
    }
}

/// Whether the user has moved a window or changed its size since it was looked at. On X11, the system moves a new one by the size of its
/// title bar. If that counted, the window would go down with each start.
pub fn was_moved(before: Bounds<Pixels>, now: Bounds<Pixels>, is_new: bool) -> bool {
    let by = now.origin - before.origin;
    let is_by_title_bar =
        now.size == before.size && [by.x, by.y].iter().all(|by| (px(0.0)..=BORDER * 2.0).contains(by));
    now != before && !(is_new && is_by_title_bar)
}

fn tab_of(editor: &Editor) -> Option<Tab> {
    let document = &editor.document;
    let caret = document.point(editor.lead().head)?;
    Some(Tab { path: document.path()?.into(), caret, top: editor.top, left: editor.left })
}
