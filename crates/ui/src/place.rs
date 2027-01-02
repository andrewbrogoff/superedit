//! Where the user left the window, so that the next one opens there: the last folder with its tabs and panels, and the size and place of
//! the window.
//!
//! Two small files in the state folder keep this, see `state_file`. `folders.json` has the folders that were opened last, the newest
//! first. `window.json` has what belongs to no folder. When a folder opens, every two seconds and at its end, the window hands over what
//! the next start should find. The thread that writes knows best what is on the disk, so it finds out what of that is new.
//!
//! A tab can be the reason for a crash, and the next start would open it again. Each window locks a file for its folder that says
//! "opening" from before the first of its tabs comes back until all of them have their colours. A start that finds the word without
//! a lock knows that a window ended before then, and leaves the tabs closed.

mod bounds;

use crate::backend::Asked;
use crate::editor::Editor;
use crate::folders::why;
use crate::keys::{self, GoToFile};
use crate::panel::{FIRST_HEIGHT, FIRST_WIDTH};
use crate::running::has_window;
use crate::state_file;
use crate::text_size::{NORMAL, chosen_size};
use crate::workspace::{Goal, Workspace};
use futures::channel::oneshot::{self, Canceled};
use futures::future::{Either, select};
use gpui::{
    App, Bounds, Context, DEFAULT_WINDOW_SIZE, DisplayId, Pixels, PlatformDisplay, Point, Size, Window, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use protocol::{Failure, Request, Response, Stamp};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::fs::{self, File};
use std::io::{self, Write};
use std::mem;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const FOLDERS: &str = "folders.json";
const WINDOW: &str = "window.json";

const MOST_FOLDERS: usize = 30;
const MOST_TABS: usize = 100;

/// Home appears if the last folder has not answered by then. Sooner, it would flash by at each start.
const HOME_COMES: Duration = Duration::from_millis(300);

/// How small the user can make the window. The files, and beside them a few lines of text, still fit.
pub const LEAST_SIZE: Size<Pixels> = size(px(bounds::LEAST_WIDTH), px(bounds::LEAST_HEIGHT));

/// What the title bar and the borders of the system may add at each side of the window. GPUI does not count them.
const BORDER: Pixels = px(32.0);

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Folder {
    path: String,
    /// When a window opened it for the last time. Older versions did not note that.
    opened: Option<SystemTime>,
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
    left: f64,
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
    Tests,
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
    /// Whether the user has closed the last folder and opened none since. Only [`note_closed`] changes this in the file.
    is_closed: bool,
    text_size: i32,
    text_size_changed: Option<SystemTime>,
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
            is_closed: false,
            text_size: NORMAL,
            text_size_changed: None,
        }
    }
}

impl Frame {
    fn read(state_dir: &Path) -> Self {
        let mut frame: Self = state_file::read(state_dir, WINDOW).unwrap_or_default();
        frame.bounds = frame.bounds.filter(|Bounds { origin, size }| {
            bounds::valid([origin.x.into(), origin.y.into(), size.width.into(), size.height.into()])
        });
        frame
    }
}

/// What this window has written, or read when it opened. Only the thread that writes uses it.
struct OnDisk {
    /// `None` until the folder was written for the first time.
    folder: Option<Folder>,
    frame: Frame,
    /// The locked file that says "opening".
    mark: Option<File>,
}

impl OnDisk {
    /// Takes the first free mark for this folder. The system lets go of the locks of a program that ends, so a mark left without a
    /// lock means that a window ended before all was well.
    fn mark(&mut self, state_dir: &Path, folder: &str) -> io::Result<bool> {
        self.unmark()?; // This window can have opened another folder before.
        let marks = state_dir.join("opening");
        fs::create_dir_all(&marks)?;
        let mut path = marks.join(format!("{:016x}", Stamp::of(folder.as_bytes())));
        let mut was_left = false;
        // The files are emptied, never removed. A later window can have crashed even if the first file is empty.
        for number in 1.. {
            let mut options = File::options();
            options.write(true).create(self.mark.is_none()).truncate(false);
            let mut mark = match options.open(&path) {
                Ok(file) => file,
                Err(error) if self.mark.is_some() && error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => return Err(error),
            };
            path.set_extension(number.to_string());
            match mark.try_lock() {
                Err(fs::TryLockError::WouldBlock) => continue,
                result => result?,
            }
            let left = mark.metadata()?.len() > 0;
            was_left |= left;
            if self.mark.is_none() {
                mark.write_all(b"opening")?; // It only has to outlive the program, so there is no need to wait for the disk.
                self.mark = Some(mark);
            } else if left {
                mark.set_len(0)?;
            }
        }
        Ok(was_left)
    }

    fn unmark(&mut self) -> io::Result<()> {
        self.mark.as_ref().map_or(Ok(()), |mark| mark.set_len(0))?;
        self.mark = None;
        Ok(())
    }

    fn write_frame(&mut self, state_dir: &Path, frame: Frame) -> io::Result<()> {
        if self.frame != frame {
            state_file::change(state_dir, WINDOW, |kept: &mut Frame| {
                let old = std::mem::replace(kept, frame.clone());
                kept.is_closed = old.is_closed; // Another window can have noted that since.
                // The user may have changed it in another window since. A time that is still to come is from a wrong clock.
                if old.text_size_changed > kept.text_size_changed && old.text_size_changed <= Some(SystemTime::now()) {
                    (kept.text_size, kept.text_size_changed) = (old.text_size, old.text_size_changed);
                }
            })?;
            self.frame = frame;
        }
        Ok(())
    }

    /// The folders of other windows stay as they are.
    fn write_folder(&mut self, state_dir: &Path, folder: Folder) -> io::Result<()> {
        if self.folder.as_ref() == Some(&folder) {
            return Ok(());
        }
        state_file::change(state_dir, FOLDERS, |folders: &mut Vec<Folder>| {
            let mut folder = folder.clone();
            let now = SystemTime::now();
            for known in folders.iter_mut().chain([&mut folder]) {
                known.opened.take_if(|opened| *opened > now); // The clock was wrong. The folder would be the first until then.
            }
            for known in folders.extract_if(.., |known| known.path == folder.path) {
                folder.opened = folder.opened.max(known.opened); // Another window can have opened it since.
            }
            folders.push(folder);
            folders.sort_by_key(|folder| Reverse(folder.opened));
            folders.truncate(MOST_FOLDERS);
        })?;
        if self.folder.is_none() {
            note_closed(state_dir, false)?; // This folder opens just now.
        }
        self.folder = Some(folder);
        Ok(())
    }
}

/// What a [`Workspace`] knows about its place.
pub(crate) struct Place {
    on_disk: Arc<Mutex<OnDisk>>,
    /// Where the window is now. The sizes of the panels in it are those from the start.
    frame: Frame,
    /// When this window opened its folder. `None` if nothing of the folder is to be kept, as in `--smoke`.
    opened: Option<SystemTime>,
    /// The files of the tabs that the last window left, in their order.
    order: Vec<String>,
    /// Those of the tabs that are not back yet, first the one that was in front. Until then they are kept as they were.
    waiting: Vec<Tab>,
    /// Whether it is known if the last start went well. No tab comes back before that.
    is_marked: bool,
    /// Where the window was when it was last looked at.
    seen: Bounds<Pixels>,
    /// Whether nobody has looked yet.
    is_new: bool,
    /// Whether the user was told that nothing can be written.
    has_failed: bool,
    /// The folder that opens as soon as the disk lets it.
    pub looking_for: Option<String>,
}

impl Place {
    pub fn new(state_dir: &Path, window: &Window) -> Self {
        let frame = Frame::read(state_dir);
        Self {
            on_disk: Arc::new(Mutex::new(OnDisk { folder: None, frame: frame.clone(), mark: None })),
            frame,
            opened: None,
            order: Vec::new(),
            waiting: Vec::new(),
            is_marked: false,
            seen: Bounds::new(window.bounds().origin, window.viewport_size()),
            is_new: true,
            has_failed: false,
            looking_for: None,
        }
    }

    /// The user has this file in a tab, so it needs not come back. If they close that, it must not.
    pub fn stop_waiting_for(&mut self, path: &str) {
        self.waiting.retain(|tab| tab.path != path);
    }

    /// The paths of the tabs of the last time, wherever they are kept. A file can get another name before its tab is back.
    pub fn paths(&mut self) -> impl Iterator<Item = &mut String> {
        self.order.iter_mut().chain(self.waiting.iter_mut().map(|tab| &mut tab.path))
    }

    /// Which one a tab was the last time.
    fn rank(&self, path: &str) -> Option<usize> {
        self.order.iter().position(|known| known == path)
    }

    pub fn text_size(&self) -> (i32, Option<SystemTime>) {
        (self.frame.text_size, self.frame.text_size_changed)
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
        // Linux uses the desktop file with this name to find the window's icon.
        app_id: Some("io.github.andrewbrogoff.superedit".into()),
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
    state_file::read(state_dir, FOLDERS).unwrap_or_default()
}

/// The spelling in the tree. Even a canonical Windows path can have the caller's case.
pub fn disk_spelling(path: &Path) -> std::path::PathBuf {
    if !cfg!(any(windows, target_os = "macos")) {
        return path.to_owned();
    }
    let mut result = std::path::PathBuf::new();
    for part in path.components() {
        result.push(part);
        let std::path::Component::Normal(name) = part else { continue };
        if !result.exists() {
            continue;
        }
        let Ok(entries) = fs::read_dir(result.parent().unwrap()) else { continue };
        let folded = name.to_string_lossy().to_lowercase();
        for actual in entries.flatten().map(|entry| entry.file_name()) {
            if actual == name {
                result.set_file_name(name);
                break;
            }
            if actual.to_string_lossy().to_lowercase() == folded {
                result.set_file_name(actual);
            }
        }
    }
    result
}

/// The deepest recent folder containing an absolute file, then its nearest working copy, then its parent.
pub fn folder_for_file(state_dir: &Path, file: &Path) -> std::path::PathBuf {
    let recent = folders(state_dir);
    let mut parents = file.ancestors().skip(1);
    let known = parents.clone().find(|parent| recent.iter().any(|folder| parent == &Path::new(&folder.path)));
    let project = || parents.find(|parent| parent.join(".git").exists());
    known.or_else(project).unwrap_or_else(|| file.parent().unwrap_or(file)).to_owned()
}

/// The folders that were opened lately, the newest first.
pub(crate) fn recent(state_dir: &Path) -> Vec<String> {
    folders(state_dir).into_iter().map(|folder| folder.path).collect()
}

/// Takes a folder off that list, and leaves those of other windows as they are.
pub(crate) fn forget(state_dir: &Path, path: &str) -> io::Result<()> {
    state_file::change(state_dir, FOLDERS, |folders: &mut Vec<Folder>| folders.retain(|folder| folder.path != path))
}

/// Notes whether the user has closed the last folder, so that the next start shows Home and not that folder.
pub(crate) fn note_closed(state_dir: &Path, is_closed: bool) -> io::Result<()> {
    state_file::change(state_dir, WINDOW, |frame: &mut Frame| frame.is_closed = is_closed)
}

/// Coming back.
impl Workspace {
    /// Whether all tabs of the last time are open again, except for those that cannot be. Reading a text for its colours can end the
    /// program too, so they need those.
    pub fn is_back(&self, cx: &App) -> bool {
        let is_open = self.place.is_marked && self.place.waiting.is_empty();
        is_open && self.editors.iter().all(|editor| editor.read(cx).is_coloured())
    }

    /// Opens the folder that was opened last. If the user has closed it, if it cannot be opened or if another window has it, Home appears.
    pub fn open_last_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let last = folders(&self.state_dir).into_iter().next().filter(|_| !self.place.frame.is_closed);
        let Some(Folder { path, .. }) = last else { return self.go_home(window, cx) };
        self.place.looking_for = Some(path.clone());
        // The window must not wait for it, because it can be on a computer in the network that does not answer.
        let looked = cx.background_spawn({
            let (folder, state_dir) = (PathBuf::from(&path), self.state_dir.clone());
            async move { fs::read_dir(&folder).map(|_| has_window(&state_dir, &folder)) }
        });
        let late = cx.background_executor().timer(HOME_COMES);
        cx.spawn_in(window, async move |workspace, cx| {
            let looked = match select(looked, late).await {
                Either::Left((looked, _)) => looked,
                Either::Right((_, looked)) => {
                    let _ = workspace.update_in(cx, |workspace, window, cx| {
                        if workspace.place.looking_for.as_ref() == Some(&path) {
                            workspace.go_home(window, cx);
                        }
                    });
                    looked.await
                }
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                if workspace.place.looking_for.take_if(|wanted| *wanted == path).is_none() {
                    return; // The user has chosen another one meanwhile, or has begun something on Home.
                }
                match looked {
                    Ok(false) => return workspace.open_folder(Path::new(&path), window, cx),
                    Ok(true) => {} // Two windows do not see each other's unsaved text.
                    Err(error) => {
                        workspace.tell(format!("The last folder, {path}, cannot be opened: {}", why(&error)), cx);
                    }
                }
                workspace.go_home(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Brings back the panels and the tabs of the folder that was just opened. Unsaved texts are there already.
    pub(crate) fn bring_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.tree.root.clone();
        let left = folders(&self.state_dir).into_iter().find(|left| left.path == folder);
        self.place.opened = Some(SystemTime::now());
        if let Some(left) = left {
            self.wait_for_tabs(left, window, cx);
        }

        let on_disk = self.place.on_disk.clone();
        let marked = self.state_writer.run(move |state_dir| on_disk.lock().unwrap().mark(state_dir, &folder));
        cx.spawn(async move |workspace, cx| {
            let marked = marked.await;
            workspace.update(cx, |workspace, cx| workspace.folder_was_marked(marked, cx))
        })
        .detach();
        self.write_place(false, cx); // From now on, this is the last folder.
    }

    /// Shows the panels that the last window left open, and notes which tabs must be read again.
    fn wait_for_tabs(&mut self, mut left: Folder, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.is_shown = left.panel == Panel::Files;
        self.changes.is_shown = left.panel == Panel::Changes;
        self.problems.is_shown = left.lower_panel == LowerPanel::Problems;
        self.debug_panel.is_shown = left.lower_panel == LowerPanel::Debug;
        self.test_panel.is_shown = left.lower_panel == LowerPanel::Tests;
        if !self.tree.is_shown {
            self.focus_document(window, cx); // The tree had the keyboard, and would keep it where no key is heard.
        }

        self.place.order = left.tabs.iter().map(|tab| tab.path.clone()).collect();
        let front = left.front.as_ref();
        left.tabs.sort_by_key(|tab| Some(&tab.path) != front);
        self.files.recent = left.tabs.iter().map(|tab| tab.path.clone()).collect();
        if let Some(index) = front.and_then(|front| self.position(front, cx)) {
            self.activate(index, window, cx);
        }
        self.place.waiting = left.tabs.into_iter().filter(|tab| !self.go_back_to(tab, cx)).collect();
        // If there was no file in front, the first one gets the keyboard, unless an unsaved text has it.
        let next = self.place.waiting.first().filter(|tab| Some(&tab.path) == front || self.editors.is_empty());
        self.wanted = next.map(|tab| (tab.path.clone(), None));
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
        for Tab { path, .. } in self.place.waiting.clone() {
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
        if !matches!(result, Ok(Response::File { .. } | Response::Start { .. })) {
            // Nobody has to hear of that, because agents delete files all day.
            let was_front = self.wanted.take_if(|(wanted, _)| *wanted == tab.path).is_some();
            if was_front && self.editors.is_empty() {
                self.wanted = self.place.waiting.first().map(|next| (next.path.clone(), None));
            }
            return self.forget_recent(&tab.path);
        }
        self.show_file(tab.path.clone(), result, window, cx);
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
        // Home has no tabs to wait for.
        if self.store.is_some() && !self.is_back(cx) {
            return;
        }
        self.note_window(window, cx);
        // While a write waits for the disk, no other has to queue up behind it. The next one brings what is new by then.
        if Arc::strong_count(&self.place.on_disk) == 1 {
            self.write_place(true, cx);
        }
    }

    /// Takes the sizes of the window and its panels from the view of the folder before, which may not have written them yet.
    pub(crate) fn keep_frame_of(&mut self, old: &Self) {
        self.place.frame = old.place.frame.clone();
        (self.tree.width, self.lower_height) = (old.tree.width, old.lower_height);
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

    /// Has written what is new, and tells the user if that fails.
    fn write_place(&self, is_well: bool, cx: &mut Context<Self>) {
        let written = self.hand_over_place(is_well, cx);
        cx.spawn(async move |workspace, cx| {
            if let Ok(Err(error)) = written.await {
                let _ = workspace.update(cx, |workspace, cx| workspace.tell_not_kept(&error, cx));
            }
        })
        .detach();
    }

    /// Gives what the next start should find to the thread that writes. If `is_well`, the folder is not "opening" any more.
    pub(crate) fn hand_over_place(&self, is_well: bool, cx: &App) -> oneshot::Receiver<io::Result<()>> {
        let folder = self.folder_now(cx);
        let (panel_width, lower_height) = (self.tree.width, self.lower_height);
        let (text_size, text_size_changed) = chosen_size(cx);
        let frame = Frame { panel_width, lower_height, text_size, text_size_changed, ..self.place.frame.clone() };
        let on_disk = self.place.on_disk.clone();
        self.state_writer.run(move |state_dir| {
            let mut on_disk = on_disk.lock().unwrap();
            // One can fail without the others. The mark goes last.
            let frame = on_disk.write_frame(state_dir, frame);
            let folder = folder.map_or(Ok(()), |folder| on_disk.write_folder(state_dir, folder));
            let unmarked = if is_well { on_disk.unmark() } else { Ok(()) };
            frame.and(folder).and(unmarked)
        })
    }

    /// The open folder as the next start should find it. Tabs that are not back yet are among it.
    fn folder_now(&self, cx: &App) -> Option<Folder> {
        let opened = Some(self.place.opened?);
        let panel = match (self.tree.is_shown, self.changes.is_shown) {
            (true, _) => Panel::Files,
            (_, true) => Panel::Changes,
            _ => Panel::Hidden,
        };
        let lower_panel = match (self.problems.is_shown, self.debug_panel.is_shown, self.test_panel.is_shown) {
            (true, _, _) => LowerPanel::Problems,
            (_, true, _) => LowerPanel::Debug,
            (_, _, true) => LowerPanel::Tests,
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
        let mut coming = waiting.iter().map(|tab| &*tab.path);
        // The one that was in front stays it until the user chooses another one, also behind an unsaved text that is there already.
        let wanted = self.wanted.as_ref().and_then(|(wanted, _)| coming.clone().find(|path| path == wanted));
        let front = wanted.or(front).or(coming.next()).map(String::from);
        Some(Folder { path: self.tree.root.clone(), opened, tabs, front, panel, lower_panel })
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
