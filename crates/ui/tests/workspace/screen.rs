//! A window with a workspace, and how to use it like a person: press keys, click what is on the screen, and read what is there.
//!
//! The program gives names to what it draws, such as `tab:main.rs` or `button:Save`. The tests find things by these names.

use gpui::{
    App, Entity, InputEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    OperatingSystem, Pixels, PlatformInfo, PlatformTarget, Point, TestAppContext, VisualTestContext, Window, point, px,
    size,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, io};
use ui::{Link, Workspace};

/// The height of the bar on top of the window.
pub const BAR: f32 = 32.0;

pub struct Screen {
    pub cx: VisualTestContext,
    pub workspace: Entity<Workspace>,
}

impl Screen {
    /// Opens a window without a folder.
    pub fn empty(connect: impl Fn() -> io::Result<Link> + 'static, state_dir: &Path) -> Self {
        Self::with(TestAppContext::single(), connect, state_dir, None)
    }

    /// The same, with the keys of another system than the one that runs the tests.
    pub fn on(os: OperatingSystem, connect: impl Fn() -> io::Result<Link> + 'static, state_dir: &Path) -> Self {
        let mut cx = TestAppContext::single();
        cx.set_platform_info(PlatformInfo { os, target: PlatformTarget::Native });
        Self::with(cx, connect, state_dir, None)
    }

    fn with(
        mut cx: TestAppContext,
        connect: impl Fn() -> io::Result<Link> + 'static,
        state_dir: &Path,
        folder: Option<&str>,
    ) -> Self {
        cx.update(ui::bind_keys);
        let state_dir = state_dir.to_path_buf();
        let window = cx.open_window(size(px(2000.0), px(600.0)), |window, cx| {
            let mut workspace = Workspace::new(connect, state_dir, window, cx);
            folder.into_iter().for_each(|folder| workspace.open_folder(folder.as_ref(), window, cx));
            workspace
        });
        let workspace = window.root(&mut cx).unwrap();
        workspace.update(&mut cx, |workspace, _| workspace.mouse_is_here = |_| true);
        let screen = Self { cx: VisualTestContext::from_window(window.into(), &cx), workspace };
        screen.cx.run_until_parked();
        screen
    }

    /// Opens a window with a folder. As in the program, the folder is there before anything is drawn.
    pub fn open(connect: impl Fn() -> io::Result<Link> + 'static, state_dir: &Path, folder: &str) -> Self {
        Self::with(TestAppContext::single(), connect, state_dir, Some(folder))
    }

    pub fn open_folder(&mut self, folder: impl AsRef<Path>) {
        let workspace = self.workspace.clone();
        self.cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| workspace.open_folder(folder.as_ref(), window, cx));
        });
        self.cx.run_until_parked();
    }

    /// Closes the window without asking or saving, as when the system ends. What waits for the journals is still written. The tests in
    /// `app` kill a real process.
    pub fn kill(mut self) {
        let is_open = self.is_open();
        drop(self.workspace); // In the program, only the window holds it.
        if is_open {
            self.cx.update(|window, _| window.remove_window());
        }
        self.cx.cx.update(|_| {}); // GPUI looks at the end of each update for what nobody holds any more.
        self.cx.run_until_parked();
    }

    /// Presses keys, such as `ctrl-z`. Several are separated by spaces. On a Mac, it presses those that do the same there.
    pub fn press(&mut self, keys: &str) -> &mut Self {
        let keys: Vec<_> = keys.split(' ').map(on_this_system).collect();
        self.cx.simulate_keystrokes(&keys.join(" "));
        self
    }

    /// Presses these keys on whichever system the test runs.
    pub fn press_exactly(&mut self, keys: &str) {
        let keys: Vec<_> = keys.split(' ').map(above_the_letters).collect();
        self.cx.simulate_keystrokes(&keys.join(" "));
    }

    /// Presses and releases Enter on a button that has the focus.
    pub fn press_button(&mut self) -> &mut Self {
        let keystroke = Keystroke::parse("enter").unwrap();
        self.press("enter");
        self.cx.simulate_event(KeyUpEvent { keystroke });
        self
    }

    pub fn type_text(&mut self, text: &str) -> &mut Self {
        let os = self.cx.update(|_, cx| cx.platform_info().os);
        // Unlike `simulate_input` of GPUI, which presses one more key without a name.
        for character in text.split("").filter(|character| !character.is_empty()) {
            let keystroke = Keystroke::parse_with_os(character, os).unwrap();
            self.cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx));
        }
        self.cx.run_until_parked();
        self
    }

    pub fn wait(&mut self, milliseconds: u64) -> &mut Self {
        self.cx.executor().advance_clock(Duration::from_millis(milliseconds));
        self.cx.run_until_parked();
        self
    }

    /// Waits until something with this name is on the screen, or is gone. For what our threads do at their own pace.
    #[track_caller]
    pub fn wait_until_sees(&mut self, name: &str, is_there: bool) {
        let start = Instant::now();
        while self.wait(500).sees(name) != is_there {
            assert!(start.elapsed().as_secs() < 60, "{name} is still {}", if is_there { "missing" } else { "there" });
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Whether something with this name is on the screen.
    pub fn sees(&mut self, name: &str) -> bool {
        self.place(name).is_some()
    }

    #[track_caller]
    pub fn click(&mut self, name: &str) -> &mut Self {
        let place = self.place(name).unwrap_or_else(|| panic!("{name} is not on the screen"));
        self.cx.simulate_click(place, Modifiers::none());
        self
    }

    /// Presses the mouse button on something, lets `change` happen, and releases it at the same place.
    #[track_caller]
    pub fn click_during(&mut self, name: &str, change: impl FnOnce(&mut Self)) {
        let place = self.place(name).unwrap_or_else(|| panic!("{name} is not on the screen"));
        self.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
        change(self);
        self.cx.simulate_mouse_up(place, MouseButton::Left, Modifiers::none());
    }

    /// Presses a key, and clicks on what is there until the window is drawn again.
    #[track_caller]
    pub fn press_and_click(&mut self, key: &str, name: &str) {
        let position = self.place(name).unwrap_or_else(|| panic!("{name} is not on the screen"));
        let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
        self.cx.update(|window, cx| {
            window.dispatch_keystroke(key, cx);
            // GPUI draws only after everything that waits is done, and this comes right after the key and what the key leads to.
            window.defer(cx, move |window, cx| {
                window.defer(cx, move |window, cx| click_at(position, window, cx));
            });
        });
        self.cx.run_until_parked();
    }

    /// Clicks on something, and presses a key before anything else can happen.
    #[track_caller]
    pub fn click_and_press(&mut self, name: &str, key: &str) {
        let position = self.place(name).unwrap_or_else(|| panic!("{name} is not on the screen"));
        let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
        self.cx.update(|window, cx| {
            click_at(position, window, cx);
            window.dispatch_keystroke(key, cx);
        });
        self.cx.run_until_parked();
    }

    /// What a screen reader is told about each field and the terminal: its role, its name and its text.
    pub fn fields(&mut self) -> Vec<[String; 3]> {
        self.fields_after(|_, _| {})
    }

    /// The same, as it is in the first drawing after a change.
    pub fn fields_after(&mut self, change: impl FnOnce(&mut Window, &mut App)) -> Vec<[String; 3]> {
        self.cx.simulate_accessibility_activation();
        self.cx.update(|window, cx| {
            change(window, cx);
            window.draw(cx).clear(cx);
        });
        self.drawn_fields()
    }

    /// The same, as it was when the window was drawn last. A screen reader must be there already.
    pub fn drawn_fields(&mut self) -> Vec<[String; 3]> {
        let nodes = self.told(["role", "label", "value"]).into_iter();
        nodes.filter(|[role, ..]| role.contains("TextInput") || role == "Terminal").collect()
    }

    /// The documentation in the small window, if there is some.
    pub fn documentation(&mut self) -> Option<String> {
        let mut fields = self.fields().into_iter();
        fields.find(|[_, name, _]| name == "Documentation").map(|[.., text]| text)
    }

    /// What a screen reader says for each tab.
    pub fn tab_names(&mut self) -> Vec<String> {
        self.fields(); // It has the window drawn for a screen reader.
        let nodes = self.told(["role", "label"]).into_iter();
        nodes.filter(|[role, _]| role == "Tab").map(|[_, label]| label).collect()
    }

    /// The names of the buttons that look pressed, such as those of the open panels.
    pub fn pressed(&mut self) -> Vec<String> {
        self.fields(); // It has the window drawn for a screen reader.
        let nodes = self.told(["toggled", "label"]).into_iter();
        nodes.filter(|[toggled, _]| toggled == "True").map(|[_, label]| label).collect()
    }

    fn told<const N: usize>(&mut self, what: [&str; N]) -> Vec<[String; N]> {
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json().expect("a screen reader is there"));
        let tree: Value = serde_json::from_str(&tree).unwrap();
        let nodes = tree["nodes"].as_object().unwrap().values().map(|node| &node["aria"]);
        nodes.map(|node| what.map(|key| node[key].as_str().unwrap_or("").to_owned())).collect()
    }

    /// Clicks a second time before the window is drawn again.
    #[track_caller]
    pub fn click_twice_at_once(&mut self, name: &str) {
        let position = self.place(name).unwrap_or_else(|| panic!("{name} is not on the screen"));
        self.cx.update(|window, cx| {
            click_at(position, window, cx);
            click_at(position, window, cx);
        });
        self.cx.run_until_parked();
    }

    /// Clicks while the key is held that goes to a definition.
    #[track_caller]
    pub fn command_click(&mut self, place: Point<Pixels>) -> &mut Self {
        let modifiers = self.cx.update(|_, cx| Modifiers::secondary_key(cx));
        self.cx.simulate_click(place, modifiers);
        self
    }

    #[track_caller]
    pub fn double_click(&mut self, name: &str) -> &mut Self {
        let position = self.place(name).unwrap_or_else(|| panic!("{name} is not on the screen"));
        self.click_again(position, 1).click_again(position, 2)
    }

    /// The system says how many quick clicks there were at this place, with this one.
    pub fn click_again(&mut self, position: Point<Pixels>, click_count: usize) -> &mut Self {
        let (button, modifiers, first_mouse) = (MouseButton::Left, Modifiers::none(), false);
        self.cx.simulate_event(MouseDownEvent { position, button, modifiers, click_count, first_mouse });
        self.cx.simulate_event(MouseUpEvent { position, button, modifiers, click_count });
        self
    }

    #[track_caller]
    pub fn middle_click(&mut self, name: &str) {
        let place = self.place(name).unwrap_or_else(|| panic!("{name} is not on the screen"));
        self.cx.simulate_mouse_down(place, MouseButton::Middle, Modifiers::none());
        self.cx.simulate_mouse_up(place, MouseButton::Middle, Modifiers::none());
    }

    /// A place on something, near its left edge. In the middle of a tab with a short name is already its close button.
    pub fn place(&mut self, name: &str) -> Option<Point<Pixels>> {
        // GPUI wants names that live as long as the program. There are few of them.
        let bounds = self.cx.debug_bounds(name.to_owned().leak())?;
        Some(point(bounds.left() + px(4.0), bounds.center().y))
    }

    /// Something in the window must have the keyboard, and it must be on the screen. Otherwise keys do nothing, or change a hidden text.
    #[track_caller]
    pub fn check_keyboard(&mut self) {
        let is_drawn =
            |window: &mut Window, cx: &mut App| window.focused(cx).is_some_and(|focus| focus.is_rendered(window));
        assert!(self.cx.update(is_drawn), "nothing on the screen has the keyboard");
    }

    /// The text of the document in front.
    #[track_caller]
    pub fn text(&self) -> String {
        self.cx.read(|cx| self.workspace.read(cx).editor().expect("no document is open").read(cx).buffer().text())
    }

    /// Whether the document in front has text that is not in its file, as far as the window knows.
    #[track_caller]
    pub fn has_unsaved_text(&self) -> bool {
        self.cx.read(|cx| self.workspace.read(cx).editor().expect("no document is open").read(cx).buffer().is_dirty())
    }

    /// The lines with a breakpoint in the document in front.
    #[track_caller]
    pub fn breakpoints(&self) -> Vec<u32> {
        self.cx.read(|cx| self.workspace.read(cx).editor().expect("no document is open").read(cx).breakpoints())
    }

    /// The line at which the program is paused, in the document in front.
    #[track_caller]
    pub fn paused_line(&self) -> Option<u32> {
        self.cx.read(|cx| self.workspace.read(cx).editor().expect("no document is open").read(cx).paused_line())
    }

    /// Where the caret is in the document in front.
    #[track_caller]
    pub fn caret(&self) -> usize {
        let editor =
            self.workspace.read_with(&self.cx, |workspace, _| workspace.editor().expect("no document").clone());
        editor.read_with(&self.cx, |editor, _| editor.buffer().selections()[0].head)
    }

    /// The texts of all documents, in the order of the tabs.
    pub fn texts(&self) -> Vec<String> {
        self.cx.read(|cx| {
            let editors = self.workspace.read(cx).editors();
            editors.iter().map(|editor| editor.read(cx).buffer().text()).collect()
        })
    }

    #[track_caller]
    pub fn shows(&mut self, text: &str) -> &mut Self {
        assert_eq!(self.text(), text);
        self
    }

    /// Whether the window is still there.
    pub fn is_open(&self) -> bool {
        !self.cx.windows().is_empty()
    }
}

fn click_at(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::none(), 1);
    let press = MouseDownEvent { position, button, modifiers, click_count, first_mouse: false };
    window.dispatch_event(press.to_platform_input(), cx);
    let release = MouseUpEvent { position, button, modifiers, click_count };
    window.dispatch_event(release.to_platform_input(), cx);
}

/// The key that does here what `key` does on Linux.
pub fn on_this_system(key: &str) -> String {
    above_the_letters(&if cfg!(target_os = "macos") { on_mac(key) } else { key.into() })
}

/// On Windows, a digit without a character is one of the number pad, where Alt and digits write a character by its number.
fn above_the_letters(key: &str) -> String {
    match key.strip_prefix("alt-") {
        Some(digit) if digit.len() == 1 && digit.parse::<u8>().is_ok() => format!("{key}->{digit}"),
        _ => key.into(),
    }
}

fn on_mac(key: &str) -> String {
    match key {
        "ctrl-tab" | "ctrl-shift-tab" | "ctrl-~" => key.into(),
        "ctrl-f4" => "cmd-w".into(),
        "alt-insert" => "cmd-n".into(),
        "alt-1" => "cmd-1".into(),
        "alt-3" => "cmd-3".into(),
        "alt-9" => "cmd-9".into(),
        "alt-4" => "cmd-4".into(),
        "alt-5" => "cmd-5".into(),
        "alt-6" => "cmd-6".into(),
        "alt-7" => "cmd-7".into(),
        "alt-0" => "cmd-0".into(),
        "shift-f9" => "ctrl-d".into(),
        "shift-f10" => "ctrl-r".into(),
        "ctrl-space" => key.into(),
        "ctrl-shift-f10" => "ctrl-shift-r".into(),
        "ctrl-shift-f9" => "ctrl-shift-d".into(),
        "ctrl-q" => "f1".into(),
        "f3" => "cmd-g".into(),
        "shift-f3" => "cmd-shift-g".into(),
        "alt->" | "alt-<" | "alt-?" | "alt-." | "alt-," | "alt-/" | "alt-:" | "alt-;" => key.replace("alt", "ctrl"),
        "alt-c" | "alt-w" | "alt-x" => format!("cmd-{key}"),
        "ctrl-alt-left" => "cmd-[".into(),
        "ctrl-alt-s" => "cmd-,".into(),
        "alt-shift-o" => "ctrl-shift-o".into(),
        "ctrl-home" => "cmd-up".into(),
        "ctrl-end" => "cmd-down".into(),
        "ctrl-right" => "alt-right".into(),
        "shift-ctrl-right" => "shift-alt-right".into(),
        _ => key.replace("ctrl-", "cmd-"),
    }
}

/// Set in the process of a test that runs alone, to the name of the test. Such a process counts its folders from 0 again.
pub const ALONE: &str = "SUPEREDIT_TEST_IS_ALONE";

/// Makes an empty folder that no other test uses. Skip a leftover folder if permissions prevent cleanup.
pub fn empty_folder(name: &str) -> PathBuf {
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let process = env::var(ALONE).unwrap_or_default();
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-workspace").join(process);
    loop {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let folder = root.join(format!("{name}-{number}"));
        if let Err(error) = fs::remove_dir_all(&folder) {
            // A killed permissions test can leave a read-only folder in the build cache.
            if error.kind() == io::ErrorKind::PermissionDenied && folder.is_dir() {
                continue;
            }
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{}: {error}", folder.display());
        }
        fs::create_dir_all(&folder).unwrap();
        return folder;
    }
}
