//! The themes: that the window follows the user and the system, and that everything in it can be read.

use crate::fake::{FOLDER, Fake, NOT_TEXT, Repo, hunk, path};
use crate::picture::{Glyph, ICON, Picture, Studio, all_themes, contrast};
use crate::screen::{BAR, Screen, empty_folder, on_this_system};
use crate::state_files::wait_for_file;
use gpui::{
    AnyWindowHandle, App, Corners, Decorations, InputEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba, ScrollDelta, ScrollEvent, Size, VisualContext,
    WindowAppearance, point, px, rgb, size,
};
use protocol::{
    ChangeKind, Completion, Diagnostic, Event, Failure, FileMatches, FileStatus, Frame, Request, Response, Severity,
    Side, TestNews, TestOutcome, TestResult, TextEdit, ToBackend, Variable,
};
use std::fs;
use std::path::Path;
use std::time::Duration;
use ui::{Choice, Mode, ThemeName, Workspace};

const WINDOW: Size<Pixels> = size(px(1200.0), px(600.0));

/// The whole window, of which pictures can be taken.
pub struct Window {
    studio: Studio,
    /// The backend and the files that it shows.
    pub fake: Fake,
    handle: AnyWindowHandle,
}

impl Window {
    /// Opens a folder in which everything there is to see is a few keys away. The question about trust is open.
    pub fn open(choice: Choice) -> Self {
        let fake = Fake::with_files(&[
            ("src/lib.rs", ""),
            ("a.rs", "// note\nfn area(r: Shape) { let s = \"\\n\"; r.x + 1 }\n"),
            ("photo.png", NOT_TEXT),
        ]);
        let kinds = [ChangeKind::Untracked, ChangeKind::Modified, ChangeKind::Deleted, ChangeKind::Conflicted];
        let changed =
            |(index, kind)| FileStatus { path: path(&format!("src/{index}.rs")), staged: None, unstaged: Some(kind) };
        let files = kinds.into_iter().enumerate().map(changed).collect();
        let mut repo = Repo { branch: "main".into(), files, ..Repo::default() };
        // Every colour of code stands behind both kinds of lines, once as a whole line and once as a word that differs.
        let code = r#"fn f(r: S) { "\n"; r.x + 1 } /*n*/"#;
        let lines = format!("-{code}\n-x = {code};\n-x = y;\n-z!\n+z!\n+x = y;\n+x = {code};\n+{code}");
        *repo.hunks(&path("src/1.rs"), Side::Unstaged) = vec![hunk(0, 0, &lines), hunk(20, 20, "+z")];
        fake.state().repo = Some(repo);
        let mut window = Self::show(fake, Studio::new());
        window.choose(choice);
        window
    }

    fn show(fake: Fake, mut studio: Studio) -> Self {
        studio.cx.update(ui::bind_keys);
        let (connect, state_dir) = (fake.connect(), empty_folder("themes"));
        let window = studio.cx.open_window(WINDOW, |window, cx| {
            gpui::AppContext::new(cx, |cx| {
                let mut workspace = Workspace::new(connect, state_dir, window, cx);
                workspace.mouse_is_here = |_| true;
                workspace.open_folder(Path::new(FOLDER), window, cx);
                workspace
            })
        });
        Self { studio, fake, handle: window.unwrap().into() }
    }

    fn choose(&mut self, choice: Choice) {
        self.studio.cx.update(|cx| ui::choose(choice, cx));
    }

    /// Changes what the system wants.
    fn want(&mut self, appearance: WindowAppearance) {
        self.studio.cx.update(|cx| ui::set_appearance(appearance, cx));
    }

    /// Presses keys one after another, and has the backend answer after each.
    pub fn press(&mut self, keys: &'static str) {
        for key in keys.split(' ') {
            self.studio.take_picture(self.handle); // Keys go to what was drawn last.
            let key = Keystroke::parse(on_this_system(key).leak()).unwrap(); // GPUI wants names that live long.
            self.studio.cx.update_window(self.handle, |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
            self.fake.work_with(|| self.studio.cx.run_until_parked());
        }
    }

    /// Shows the panel with one problem of each kind that it shows.
    fn find_problems(&mut self) {
        let place = |utf16| text::Point { line: 1, utf16 };
        let severities = [Severity::Error, Severity::Warning, Severity::Info];
        let items = severities.map(|severity| {
            let message = "it is wrong".into();
            Diagnostic {
                start: place(0),
                end: place(2),
                severity,
                message,
                source: "rustc".into(),
                code: Some("E0308".into()),
            }
        });
        let found = Event::Diagnostics {
            unchecked_types: None,
            tool: "rust-analyzer".into(),
            path: path("a.rs"),
            version: Some(1),
            items: items.into(),
        };
        self.fake.send(found);
        self.press("alt-6");
    }

    /// Shows the panel with a problem at the start of a file.
    #[cfg(target_os = "linux")]
    fn find_a_problem_in(&mut self, name: &str, message: &str) {
        let [start, end] = [0, 2].map(|utf16| text::Point { line: 0, utf16 });
        let (severity, message, source) = (Severity::Error, message.into(), "rustc".into());
        let items = vec![Diagnostic { start, end, severity, message, source, code: None }];
        self.fake.send(Event::Diagnostics {
            unchecked_types: None,
            tool: "rust-analyzer".into(),
            path: path(name),
            version: None,
            items,
        });
        self.press("alt-6");
    }

    /// Does everything there is to do, also what waits for a pause.
    pub fn settle(&mut self) {
        for _ in 0..3 {
            self.studio.cx.advance_clock(Duration::from_millis(100));
            self.fake.work_with(|| self.studio.cx.run_until_parked());
        }
    }

    /// Moves the window to a screen that has this many pixels for each of ours.
    pub fn set_scale(&mut self, factor: f32) {
        self.studio.cx.simulate_window_scale_factor_change(self.handle, factor);
    }

    /// Answers the question.
    pub fn trust(&mut self) {
        self.press("tab enter");
        let keystroke = Keystroke::parse("enter").unwrap();
        self.send(KeyUpEvent { keystroke });
        self.fake.work_with(|| self.studio.cx.run_until_parked());
    }

    /// Commits what is staged, which a hook does not let through.
    pub fn fail_to_commit(&mut self) {
        self.press("ctrl-k x");
        self.fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("a.rs: too long".into()));
        self.press("ctrl-enter");
        self.fake.state().repo.as_mut().unwrap().failure = None;
        self.settle();
    }

    /// Trusts the folder, opens a file and shows what could be typed there.
    fn find_suggestions(&mut self) {
        self.trust();
        self.press("down down enter ctrl-space");
        let start = text::Point { line: 0, utf16: 0 };
        let suggestion = |label: &str| Completion {
            label: label.into(),
            detail: Some("fn(Shape)".into()),
            edits: vec![TextEdit { start, end: start, insert: label.into() }],
        };
        self.fake.send_answer(Ok(Response::Completions(vec![suggestion("measure"), suggestion("scale")])));
        self.studio.cx.run_until_parked();
    }

    /// Trusts the folder, opens a file and pauses a program in it, after a step that has changed a value. The caret is in another line.
    fn pause(&mut self) {
        self.trust();
        self.fake.write("a.py", Some("def f(x):\n    # note\n    return x + 1\n"));
        self.fake.work_with(|| self.studio.cx.run_until_parked());
        self.press("down down enter ctrl-f8 down ctrl-f8 shift-f9");
        self.fake.send(Event::DebugStarted { pid: None });
        self.debugger_says(Response::Done);
        for (reason, value) in [("breakpoint", "1"), ("ValueError: it is wrong", "2")] {
            self.fake.send(Event::Stopped { thread: 1, reason: reason.into() });
            self.studio.cx.run_until_parked();
            let frame = |id, name: &str, place: Option<u32>| Frame {
                id,
                name: name.into(),
                place: place.map(|line| (path("a.py"), line)),
            };
            self.debugger_says(Response::Frames(vec![frame(1, "f", Some(1)), frame(2, "launcher", None)]));
            let variable =
                |name: &str, value: &str, reference| Variable { name: name.into(), value: value.into(), reference };
            self.debugger_says(Response::Variables(vec![variable("Locals", "", 1), variable("Globals", "", 2)]));
            self.debugger_says(Response::Variables(vec![variable("x", value, 0), variable("same", "[3]", 3)]));
            if value == "1" {
                self.press("f8");
                self.debugger_says(Response::Done);
            }
        }
        self.press("up");
    }

    fn debugger_says(&mut self, response: Response) {
        self.fake.send_from_debugger(Ok(response));
        self.studio.cx.run_until_parked();
    }

    /// Goes from the question to a window with a coloured, unsaved document that has a breakpoint, a chosen file in the tree, and lines at the bottom.
    fn fill(&mut self) {
        self.press("escape down down enter x ctrl-f8 alt-1 down enter down");
    }

    fn point_at(&mut self, position: Point<Pixels>) {
        self.send(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::none() });
    }

    /// Sends what a mouse or another device does. The backend has not answered yet then.
    pub fn send(&mut self, event: impl InputEvent) {
        let event = event.to_platform_input();
        self.studio.cx.update_window(self.handle, |_, window, cx| window.dispatch_event(event, cx)).unwrap();
    }

    /// Clicks on the last place where a word can be read.
    pub fn click(&mut self, word: &str) {
        let glyphs = self.picture().glyphs;
        let is_here = |glyphs: &&[Glyph]| glyphs.iter().map(|glyph| glyph.character).eq(word.chars());
        let position = glyphs.windows(word.len()).rfind(is_here).unwrap()[0].place;
        let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::none(), 1);
        self.send(MouseDownEvent { position, button, modifiers, click_count, first_mouse: false });
        self.send(MouseUpEvent { position, button, modifiers, click_count });
    }

    /// Presses the key that copies, and returns what that has put on the clipboard, if anything.
    pub fn copy(&mut self) -> Option<String> {
        self.studio.cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
        self.press("ctrl-c");
        let copied = self.studio.cx.update(|cx| cx.read_from_clipboard()).and_then(|item| item.text());
        copied.filter(|text| !text.is_empty())
    }

    /// Asks or changes something of the whole program.
    pub fn with_app<R>(&mut self, change: impl FnOnce(&mut App) -> R) -> R {
        self.studio.cx.update(change)
    }

    /// Does what only the system can do.
    pub fn with_workspace(
        &mut self,
        change: impl FnOnce(&mut Workspace, &mut gpui::Window, &mut gpui::Context<Workspace>),
    ) {
        let workspace = self.handle.downcast::<Workspace>().unwrap();
        workspace.update(&mut self.studio.cx, change).unwrap();
    }

    /// Draws the window as it is now.
    pub fn picture(&mut self) -> Picture {
        self.studio.take_picture(self.handle)
    }

    /// Two tests have ended, and the keyboard is on the line of the bad one.
    fn show_tests(&mut self) {
        self.press("alt-shift-f10");
        self.fake.send(Event::DebugStarted { pid: None });
        self.debugger_says(Response::TestsStarted { command: "python -m pytest".into() });
        let test = |name: &str, outcome| {
            let (group, name, message) = ("a.py".into(), name.into(), "assert 1 == 2".into());
            TestNews::Result(TestResult {
                group,
                name,
                name_repaired: false,
                is_suite: false,
                around: Vec::new(),
                outcome,
                microseconds: 2_000,
                message,
                place: None,
            })
        };
        let (good, bad) = (
            test(&("test_good_".repeat(20) + "[last]"), TestOutcome::Passed),
            test("test_bad", TestOutcome::SetupFailed),
        );
        self.fake.send(Event::Tests(vec![TestNews::Found(2), good, bad]));
        self.press("alt-4 down down");
        self.settle();
    }

    /// The search in all files has found a line, and could not read a file.
    fn show_found(&mut self) {
        self.press("ctrl-shift-f o enter");
        self.settle();
        let search = |message: &ToBackend| match message {
            ToBackend::Request { id, body: Request::Search { .. } } => Some(*id),
            _ => None,
        };
        let id = self.fake.state().received.iter().rev().find_map(search).unwrap();
        let place = |utf16| text::Point { line: 1, utf16 };
        let line = text::Match { start: place(6), end: place(11), text: "it is found here".into(), cut: 0 };
        self.fake.send(Event::Found { id, files: vec![FileMatches { path: "a.rs".into(), lines: vec![line] }] });
        self.fake.respond(
            id,
            Ok(Response::Searched { left_out: vec![("not text in UTF-8".into(), 1)], unread: 0, more: false }),
        );
        self.settle();
    }

    /// Fails if anything on the screen is hard to read, wherever the mouse is.
    #[track_caller]
    fn is_easy_to_read(&mut self, words: &[&str]) {
        let picture = self.picture();
        let text: String = picture.glyphs.iter().map(|glyph| glyph.character).collect();
        for word in words {
            assert!(text.contains(word), "{word} is not in: {text}");
        }
        for glyph in &picture.glyphs {
            self.point_at(glyph.place);
            for glyph in self.picture().glyphs {
                let contrast = contrast(glyph.colour.unwrap(), glyph.behind);
                assert!(contrast >= 4.5, "{contrast} for {glyph:?}");
            }
        }
    }
}

/// The contrast that the accessibility guidelines ask for.
fn everything_in_the_window_is_easy_to_read(theme: ThemeName, mode: Mode) {
    let choice = Choice { theme, mode };
    let mut window = Window::open(choice);
    window.is_easy_to_read(&["Do you trust", "private copies", "Do not trust"]);
    window.press("escape");
    window.is_easy_to_read(&[
        "Choose a file on the left.",
        "until you trust this folder",
        "Trust…",
        &ICON.to_string(),
        "a.rs",
    ]);
    window.fill();
    window.is_easy_to_read(&["●", "×", "only text can be opened", "Dismiss", "fn area"]);
    window.find_problems();
    window.is_easy_to_read(&["Problems", "Error", "Warning", "Info", "it is wrong", "a.rs:2"]);
    window.press("alt-6");
    let sign = window.picture().glyphs.iter().find(|glyph| glyph.character == '×').unwrap().place;
    window.point_at(sign);
    window.studio.cx.advance_clock(Duration::from_secs(1));
    window.is_easy_to_read(&["Close ("]);
    window.press("alt-shift-o down enter");
    window.is_easy_to_read(&["New project", "Python", "Choose…", "Create a Git repository", "Give the project"]);
    // A folder that each system has beside the one that is open here.
    window.press(if cfg!(windows) { "shift-u s e r s enter" } else { "u s r enter" });
    window.is_easy_to_read(&["There is a folder", "Open it", "Cancel"]);

    let mut window = Window::open(choice);
    window.find_suggestions();
    window.is_easy_to_read(&["measure", "scale", "fn(Shape)"]);
    window.press("escape end shift-f6");
    window.is_easy_to_read(&["New name"]);
    window.press("ctrl-e");
    window.is_easy_to_read(&["A part of the path"]);
    window.press("l");
    window.is_easy_to_read(&["lib.rs", "src"]);
    window.press("x");
    window.is_easy_to_read(&["No file fits"]);
    // Every kind of code is a match.
    window.press("escape ctrl-r alt-x . tab");
    window.is_easy_to_read(&["of 50", "Aa", "Replace with", "Replace all"]);
    window.press("shift-tab (");
    window.is_easy_to_read(&["This is not a valid regular expression: unclosed group"]);

    let mut window = Window::open(choice);
    window.trust();
    window.settle();
    window.press("alt-0 down down down down");
    window.is_easy_to_read(&[
        "main",
        "Staged",
        "0.rs",
        "src",
        "A",
        "M",
        "D",
        "!",
        "Message",
        "Nothing is staged",
        "Stage all",
    ]);
    window.press("enter");
    window.settle();
    window.is_easy_to_read(&["Change 1 of 2, line 1", "Stage file", "Open file", "+", "-"]);
    window.press("space");
    window.settle();
    window.press("ctrl-f4");
    window.fail_to_commit();
    window.is_easy_to_read(&["The commit was not made", "too long", "Copy", "Commit"]);

    let mut window = Window::open(choice);
    window.pause();
    window.is_easy_to_read(&["Stopped because of an error", "ValueError: it is wrong", "launcher", "a.py:2", "same"]);
    window.press("alt-5 tab down enter");
    window.is_easy_to_read(&["Locals"]);

    window.press("ctrl-f2");
    window.debugger_says(Response::Done);
    window.show_tests();
    window.is_easy_to_read(&[
        "2 of 2",
        "All tests",
        "1 failed in setup, 1 passed",
        "failed in setup, 2 ms",
        "passed, 2 ms",
        "[last]",
        "assert 1",
    ]);
    window.show_found();
    window.is_easy_to_read(&["Only in", "1 line in 1 file", "1 file was not searched", "a.rs", "it is found here"]);
}

/// Three dots stand for the folders that have no room.
#[test]
fn a_long_path_keeps_the_name_of_the_file() {
    let name = format!("{}/the_name.rs", "folder".repeat(40));
    let mut window = Window::open(Choice::default());
    window.fake.write(&name, Some(""));
    window.fake.work_with(|| window.studio.cx.run_until_parked());
    window.press("escape down right down enter");
    let picture = window.picture();
    let bar = picture.glyphs.iter().filter(|glyph| glyph.place.y > WINDOW.height - px(30.0));
    let text: String = bar.map(|glyph| glyph.character).collect();
    assert!(text.contains('…') && text.contains("the_name.rs"), "{text}");
    assert!(!text.contains("project"), "{text}");
}

// A test for each theme, because they are slow and can run at the same time.
#[test]
fn dark_slate_is_easy_to_read() {
    everything_in_the_window_is_easy_to_read(ThemeName::Slate, Mode::Dark);
}

#[test]
fn light_slate_is_easy_to_read() {
    everything_in_the_window_is_easy_to_read(ThemeName::Slate, Mode::Light);
}

#[test]
fn dark_paper_is_easy_to_read() {
    everything_in_the_window_is_easy_to_read(ThemeName::Paper, Mode::Dark);
}

#[test]
fn light_paper_is_easy_to_read() {
    everything_in_the_window_is_easy_to_read(ThemeName::Paper, Mode::Light);
}

#[test]
fn dark_dusk_is_easy_to_read() {
    everything_in_the_window_is_easy_to_read(ThemeName::Dusk, Mode::Dark);
}

#[test]
fn light_dusk_is_easy_to_read() {
    everything_in_the_window_is_easy_to_read(ThemeName::Dusk, Mode::Light);
}

/// The guidelines ask for 3 for what is not text.
#[test]
fn the_ring_around_the_button_with_the_keyboard_is_easy_to_see_in_every_theme() {
    for choice in all_themes() {
        let mut window = Window::open(choice);
        window.press("escape");
        let before = window.picture().boxes;
        window.press("tab");
        let after = window.picture().boxes;
        let ring = after.iter().find(|colour| !before.contains(colour)).expect("the ring has a colour of its own");
        for other in before {
            assert!(contrast(*ring, other) >= 3.0, "{ring:?} beside {other:?}");
        }
    }
}

#[test]
fn only_the_chosen_test_has_a_ring_while_the_keyboard_is_there() {
    let mut window = Window::open(Choice { theme: ThemeName::Slate, mode: Mode::Dark });
    window.trust();
    window.fake.write("a.py", Some(""));
    window.settle();
    window.show_tests();
    let with_keyboard = window.picture().boxes;
    window.press("escape");
    let without = window.picture().boxes;
    let ring: Vec<_> = with_keyboard.iter().filter(|colour| !without.contains(colour)).collect();
    assert_eq!(ring.len(), 4, "one for each side: {ring:?}");
}

/// Every single colour of a theme differs between dark and light, so this fails if anything on the screen keeps an old one.
#[test]
fn everything_follows_the_system_from_dark_to_light_and_back() {
    let mut window = Window::open(Choice::default());
    window.want(WindowAppearance::Dark);
    let follows = |window: &mut Window| {
        let dark = window.picture();
        window.want(WindowAppearance::Light);
        let light = window.picture();
        window.want(WindowAppearance::Dark);
        assert_eq!(window.picture(), dark);
        assert_eq!((dark.glyphs.len(), dark.boxes.len()), (light.glyphs.len(), light.boxes.len()));
        for (dark, light) in dark.glyphs.iter().zip(&light.glyphs) {
            assert!(dark.colour != light.colour && dark.behind != light.behind, "{dark:?} became {light:?}");
        }
        for (dark, light) in dark.boxes.iter().zip(&light.boxes) {
            let is_shade = *dark == gpui::rgba(0x00000080).into(); // It covers everything behind a question.
            assert!(is_shade || dark != light, "a box stays {dark:?}");
        }
    };
    follows(&mut window);
    window.press("escape");
    window.fill();
    follows(&mut window);
    window.press("escape ctrl-a");
    follows(&mut window);
    window.find_problems();
    follows(&mut window);
    let mut window = Window::open(Choice::default());
    window.want(WindowAppearance::Dark);
    window.find_suggestions();
    follows(&mut window);
    window.press("escape end shift-f6");
    follows(&mut window);
    window.press("escape ctrl-r r");
    follows(&mut window);
    window.press("escape alt-0 down down down down");
    follows(&mut window);
    window.press("enter");
    window.settle();
    follows(&mut window);
    let mut window = Window::open(Choice::default());
    window.want(WindowAppearance::Dark);
    window.pause();
    follows(&mut window);
}

#[test]
fn the_system_is_followed_only_if_the_user_wants_it() {
    let mut window = Window::open(Choice::default());
    for theme in [ThemeName::Slate, ThemeName::Paper, ThemeName::Dusk] {
        let mut background = |mode, system| {
            window.want(system);
            window.choose(Choice { theme, mode });
            window.picture().boxes[0]
        };
        let light = background(Mode::System, WindowAppearance::Light);
        let dark = background(Mode::System, WindowAppearance::Dark);
        assert!(light.l > 0.9 && dark.l < 0.2, "{theme:?}: {light:?} and {dark:?}");
        for system in [WindowAppearance::Light, WindowAppearance::Dark] {
            assert_eq!(background(Mode::Light, system), light);
            assert_eq!(background(Mode::Dark, system), dark);
        }
        assert_eq!(background(Mode::System, WindowAppearance::VibrantDark), dark);
    }
}

/// All colours of the dark themes differ, except for the white caret. So this fails if a click leaves anything as it was.
#[test]
fn each_click_changes_the_whole_window_to_the_next_theme() {
    let mut window = Window::open(Choice { theme: ThemeName::Slate, mode: Mode::Dark });
    window.press("escape");
    window.fill();
    let mut before = colours(&window.picture());
    for name in ["Slate", "Paper", "Dusk"] {
        window.click(name);
        let after = colours(&window.picture());
        let same: Vec<_> = after.iter().filter(|colour| before.contains(colour)).collect();
        assert!(same.is_empty(), "{same:?} stays after a click on {name}");
        before = after;
    }
}

fn colours(picture: &Picture) -> Vec<Rgba> {
    let glyphs = picture.glyphs.iter().flat_map(|glyph| [glyph.colour.unwrap().into(), glyph.behind]);
    let boxes = picture.boxes.iter().map(|colour| Rgba::from(*colour)).filter(|colour| *colour != rgb(0xffffff));
    glyphs.chain(boxes).collect()
}

/// The test window draws after each update, but in a real one the second click can come first.
#[test]
fn two_clicks_before_the_window_is_drawn_again_go_two_steps() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("themes"));
    let (position, button, modifiers) =
        (screen.place("button:Theme: Slate").unwrap(), MouseButton::Left, Modifiers::none());
    screen.cx.update(|window, cx| {
        for click_count in [1, 2] {
            let down = MouseDownEvent { position, button, modifiers, click_count, first_mouse: false };
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(MouseUpEvent { position, button, modifiers, click_count }.to_platform_input(), cx);
        }
    });
    assert!(screen.sees("button:Theme: Dusk"));
}

/// The names on the buttons are not equally long.
#[test]
fn a_button_stays_under_the_mouse() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("themes"));
    let mut places = |theme: &'static str, mode: &'static str| {
        let places = [theme, mode].map(|name| screen.cx.debug_bounds(name).unwrap());
        screen.click(theme).click(mode);
        places
    };
    let first = places("button:Theme: Slate", "button:Mode: System");
    assert_eq!(places("button:Theme: Paper", "button:Mode: Light"), first);
    assert_eq!(places("button:Theme: Dusk", "button:Mode: Dark"), first);
}

#[test]
fn the_choice_is_there_after_a_restart_unless_its_file_is_damaged() {
    let state_dir = empty_folder("themes");
    let open = || Screen::empty(Fake::default().connect(), &state_dir);
    let mut screen = open();
    screen.click("button:Theme: Slate").double_click("button:Mode: System");
    let file = state_dir.join("theme.json");
    wait_for_file(&file, r#""Paper","mode":"Dark""#);
    screen.kill();

    let mut screen = open();
    assert!(screen.sees("button:Theme: Paper") && screen.sees("button:Mode: Dark"));
    let paper = screen.cx.update(|window, _| window.painted_quads()[0].background);
    for (now, next) in [("Paper", "Dusk"), ("Dusk", "Slate"), ("Slate", "Paper")] {
        screen.click(&format!("button:Theme: {now}"));
        wait_for_file(&file, next); // The last one must not come after the damage below.
    }
    assert_eq!(
        screen.cx.update(|window, _| window.painted_quads()[0].background),
        paper,
        "it was Paper from the start"
    );
    screen.kill();

    for damaged in ["", "{\"theme\":\"Pap", "{\"theme\":\"Plaid\",\"mode\":\"Dark\"}", "7"] {
        fs::write(&file, damaged).unwrap();
        let mut screen = open();
        assert!(screen.sees("button:Theme: Slate") && screen.sees("button:Mode: System"), "{damaged}");
        assert!(!screen.sees("button:Dismiss"));
        screen.click("button:Theme: Slate");
        wait_for_file(&file, "Paper");
        screen.kill();
        assert!(open().sees("button:Theme: Paper"), "a click repairs {damaged}");
    }
}

#[test]
fn a_click_keeps_what_was_chosen_in_another_window() {
    let state_dir = empty_folder("themes");
    let open = || Screen::empty(Fake::default().connect(), &state_dir);
    let (mut first, mut second) = (open(), open());
    first.click("button:Theme: Slate");
    second.click("button:Mode: System");
    first.click("button:Theme: Paper");
    wait_for_file(&state_dir.join("theme.json"), r#""Dusk","mode":"Light""#);
    first.kill();
    second.kill();
    let mut next = open();
    assert!(next.sees("button:Theme: Dusk") && next.sees("button:Mode: Light"));
}

#[test]
fn a_choice_that_cannot_be_kept_still_counts_for_now() {
    let state_dir = empty_folder("themes").join("file");
    fs::write(&state_dir, "").unwrap();
    let mut screen = Screen::empty(Fake::default().connect(), &state_dir);
    screen.click("button:Theme: Slate").wait_until_sees("button:Dismiss", true);
    screen.click("button:Dismiss");
    assert!(!screen.sees("button:Dismiss"), "it is said once");
    screen.click("button:Mode: System");
    assert!(screen.sees("button:Theme: Paper") && screen.sees("button:Mode: Light"));
}

#[test]
fn the_buttons_leave_the_keyboard_where_it_is() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("themes"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.click("button:Theme: Slate").click("button:Mode: System").type_text("1").shows("1a");
    // From the tree over the buttons that close the tab and wrap its lines.
    screen.press("alt-1 tab tab tab").press_button().press_button();
    assert!(screen.sees("button:Theme: Slate"), "the button keeps the keyboard when it shows another name");
    screen.press("tab").press_button().press_button();
    assert!(screen.sees("button:Mode: System"));
}

#[test]
fn the_tab_in_front_has_the_shape_of_its_theme() {
    for choice in all_themes() {
        let mut window = Window::open(choice);
        window.press("escape");
        window.fill();
        window.press("escape alt-insert enter"); // Its title is `Untitled`, and `a.rs` is behind it.
        let glyphs = window.picture().glyphs;
        let first = |character| {
            let is_there = |place: Point<Pixels>| place.x > px(220.0) && place.y > px(BAR);
            let beside_the_panel = |glyph: &&Glyph| is_there(glyph.place) && glyph.character == character;
            glyphs.iter().find(beside_the_panel).unwrap()
        };
        let (front, other, text) = (first('U'), first('a'), first('1'));
        let is_like_text = [front.behind == text.behind, other.behind == text.behind];
        let expected = match choice.theme {
            ThemeName::Slate => ([false, true], false),
            ThemeName::Paper => ([true, true], true),
            ThemeName::Dusk => ([true, false], false),
        };
        assert_eq!((is_like_text, front.is_bold), expected, "{choice:?}");
        assert!(!other.is_bold);
    }
}

/// Paper needs the line, because many systems have no bold font for the window. The guidelines ask for a contrast of 3.
#[test]
fn only_the_tab_in_front_of_paper_has_a_line_under_it() {
    for choice in all_themes() {
        let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
        let mut screen = fake.open(&empty_folder("themes"));
        for file in ["tree:a", "tree:b"] {
            screen.double_click(file);
            fake.work(&mut screen);
        }
        screen.cx.update(|_, cx| ui::choose(choice, cx));
        screen.cx.run_until_parked();
        for (front, behind) in [("b", "a"), ("a", "b")] {
            screen.click(&format!("tab:{front}"));
            let mut place = |name: String| screen.cx.debug_bounds(name.leak()).unwrap();
            let (tab, other) = (place(format!("tab:{front}")), place(format!("tab:{behind}")));
            assert_eq!((tab.top(), tab.bottom()), (other.top(), other.bottom()));
            assert_eq!(place(format!("front:{front}")).top(), place(format!("behind:{behind}")).top());

            let quads = screen.cx.update(|window, _| window.painted_quads());
            let row = px(BAR).scale(2.0)..px(BAR + 36.0).scale(2.0);
            let is_line = |quad: &&gpui::Quad| {
                row.contains(&quad.bounds.bottom())
                    && row.contains(&quad.bounds.top())
                    && quad.bounds.size.height <= px(1.0).scale(2.0)
            };
            let lines: Vec<_> = quads.iter().filter(is_line).collect();
            if choice.theme != ThemeName::Paper {
                assert!(lines.is_empty(), "{choice:?}");
                continue;
            }
            let [line] = lines[..] else { panic!("{lines:?}") };
            let under = tab.scale(2.0);
            assert_eq!(
                (line.bounds.left(), line.bounds.right(), line.bounds.bottom()),
                (under.left(), under.right(), under.bottom())
            );
            let colour = line.background.as_solid().unwrap();
            for around in
                quads.iter().filter(|quad| quad.bounds.contains(&line.bounds.origin) && quad.bounds != line.bounds)
            {
                for around in [around.background.as_solid().unwrap(), around.border_color] {
                    assert!(around.a == 0.0 || contrast(colour, around) >= 3.0, "{around:?}");
                }
            }
        }
    }
}

/// In Dusk it is one shape with the text below it: no gap, and no round corners there.
#[test]
fn a_joined_tab_runs_into_the_text() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("themes"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.cx.update(|_, cx| ui::choose(Choice { theme: ThemeName::Dusk, mode: Mode::Dark }, cx));
    screen.cx.run_until_parked();
    let tab = screen.cx.debug_bounds("tab:a").unwrap();
    assert_eq!(tab.bottom(), px(BAR + 36.0), "the height of the row of tabs");
    let corners = screen.cx.update(|window, _| {
        // The last one, because GPUI first paints the inside of a box with round corners, as a box without them.
        let is_tab = |quad: &gpui::Quad| quad.bounds == tab.scale(window.scale_factor());
        window.painted_quads().into_iter().rfind(is_tab).unwrap().corner_radii.map(|radius| radius.as_f32() > 0.0)
    });
    assert_eq!(corners, Corners { top_left: true, top_right: true, bottom_right: false, bottom_left: false });
}

/// GPUI's test window is always light, and nobody can tell it to change. But it can say that something has changed.
#[test]
fn the_window_asks_the_system_again_when_that_has_changed() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("themes"));
    let background = |screen: &mut Screen| screen.cx.update(|window, _| window.painted_quads()[0].background);
    let light = background(&mut screen);
    screen.cx.update(|_, cx| ui::set_appearance(WindowAppearance::Dark, cx));
    assert_ne!(background(&mut screen), light);
    let window = screen.cx.window_handle();
    screen.cx.simulate_window_decorations_change(window, Decorations::Server);
    screen.cx.run_until_parked();
    assert_eq!(background(&mut screen), light);
}

/// The caret is in the line above it.
#[test]
fn the_line_at_which_a_program_is_paused_has_a_colour_of_its_own_from_edge_to_edge() {
    for choice in all_themes() {
        let mut window = Window::open(choice);
        window.pause();
        let glyphs = window.picture().glyphs;
        let start_of = |word: &str| {
            let is_here = |glyphs: &&[Glyph]| glyphs.iter().map(|glyph| glyph.character).eq(word.chars());
            glyphs.windows(word.len()).find(is_here).unwrap()[0].clone()
        };
        let [caret, paused, other] = ["def", "# note", "return"].map(|word| start_of(word).behind);
        assert!(caret != other && paused != caret && paused != other, "{choice:?}");
        let quads = window.studio.cx.update_window(window.handle, |_, window, _| window.painted_quads()).unwrap();
        let line = quads.iter().find(|quad| quad.background.as_solid().map(Rgba::from) == Some(paused)).unwrap();
        assert_eq!(line.bounds.right(), WINDOW.width.scale(2.0));
        assert!(line.bounds.left() < px(222.0).scale(2.0), "it starts before the numbers: {:?}", line.bounds);
    }
}

/// The number of a line says whether it has a breakpoint, whether the debugger can stop there, and where the user and the program are.
#[test]
fn a_line_number_looks_like_what_its_line_is() {
    for choice in all_themes() {
        let mut window = Window::open(choice);
        window.pause();
        let mut numbers = |lines| {
            window.fake.send(Event::Breakpoints { path: path("a.py"), lines });
            let mut glyphs = window.picture().glyphs;
            window.press("ctrl-f8 down ctrl-f8 down");
            glyphs.retain(|glyph| glyph.place.x > px(220.0) && glyph.place.y > px(BAR + 36.0));
            let text = glyphs.iter().find(|glyph| glyph.character == 'd').unwrap().place;
            glyphs.retain(|glyph| glyph.place.x < text.x && glyph.place.y >= text.y);
            assert!(text.x - glyphs[0].place.x > px(20.0), "there is room for the marks of changed lines");
            glyphs
        };
        // The debugger has no code for the first one. The program is paused at the second, and the caret is in the first.
        let marked = numbers(vec![None, Some(1)]);
        assert_eq!(marked[..4].iter().map(|glyph| glyph.character).collect::<String>(), "1234");
        let [refused, placed, plain] = [0, 1, 2].map(|index| (marked[index].colour.unwrap(), marked[index].behind));
        assert_eq!(Rgba::from(refused.0), placed.1, "{choice:?}: an outline and a filled mark have the same colour");
        assert!(placed.0 != refused.0 && refused.1 != placed.1 && plain.0 != refused.0 && plain.1 != placed.1);
        // Without breakpoints, and with the caret in the third.
        let bare = numbers(vec![]);
        let [first, paused, caret] = [0, 1, 2].map(|index| bare[index].colour.unwrap());
        assert!(first == plain.0 && paused == caret && paused != plain.0, "{choice:?}");
    }
}

/// What the keyboard would act on has a ring. A button is pale while there is nothing to step through, or nothing to stop.
#[test]
fn the_debugger_panel_shows_what_can_be_used() {
    for choice in all_themes() {
        let mut window = Window::open(choice);
        window.pause();
        let rings = |window: &mut Window| {
            window.picture();
            let quads = window.studio.cx.update_window(window.handle, |_, window, _| window.painted_quads()).unwrap();
            let has_ring = |quad: &&gpui::Quad| quad.border_widths.left.as_f32() > 0.0 && quad.border_color.a > 0.0;
            let is_in_panel = |quad: &&gpui::Quad| quad.bounds.top() > px(380.0).scale(2.0);
            quads.iter().filter(has_ring).filter(is_in_panel).count()
        };
        // The field has an edge in any case.
        let without = rings(&mut window);
        window.press("alt-5");
        let in_functions = rings(&mut window);
        window.press("tab tab");
        assert!(in_functions > without && rings(&mut window) == in_functions, "{choice:?}: one ring each");
        window.press("escape");
        assert_eq!(rings(&mut window), without);

        // The first button for steps, and the last one in the bar, which stops the program.
        let buttons = |window: &mut Window| {
            let mut icons = window.picture().glyphs;
            icons.retain(|glyph| glyph.character == ICON && glyph.place.x > px(100.0));
            let step = icons.iter().find(|glyph| glyph.place.y > px(330.0)).unwrap();
            let stop = icons.iter().rfind(|glyph| glyph.place.y < px(BAR)).unwrap();
            [step, stop]
                .map(|glyph| (contrast(glyph.behind.blend(glyph.colour.unwrap().into()), glyph.behind), glyph.place))
        };
        let [paused, _] = buttons(&mut window);
        window.press("f9");
        window.studio.cx.update(|cx| cx.background_executor().clone()).advance_clock(Duration::from_millis(200));
        let [running, can_stop] = buttons(&mut window);
        assert!(paused.0 > running.0 && paused.1 == running.1, "{choice:?}: {paused:?} {running:?}");
        window.press("ctrl-f2");
        let [_, stopped] = buttons(&mut window);
        assert!(can_stop.0 > stopped.0 && can_stop.1 == stopped.1, "{choice:?}: {can_stop:?} {stopped:?}");
    }
}

/// An icon must not be painted beside its button.
#[test]
fn icons_are_painted_on_their_buttons() {
    let mut window = Window::open(Choice::default());
    window.press("escape");
    let glyphs = window.picture().glyphs;
    let icons: Vec<_> = glyphs.iter().filter(|glyph| glyph.character == ICON).map(|glyph| glyph.place).collect();
    // Only GPUI's other test window tells where the buttons are.
    let mut screen = Screen::open(window.fake.connect(), &empty_folder("themes"), FOLDER);
    screen.click("button:Do not trust");
    window.fake.work(&mut screen);
    screen.cx.simulate_resize(WINDOW);
    let buttons = [
        "button:All commands",
        "button:Files",
        "button:Changes",
        "button:History",
        "button:Search",
        "button:Tests",
        "button:Debug panel",
        "button:Problems",
        "button:Terminal",
        "arrow:src",
        "button:New file",
        "arrow beside the folder",
        "button:Run",
        "button:Debug",
        "button:Stop",
    ];
    assert_eq!(icons.len(), buttons.len());
    for name in buttons {
        let button = screen.cx.debug_bounds(name).unwrap();
        // The arrow is at the left end of its room, so that it is near the name when it is small.
        assert!(
            icons.iter().any(|icon| (*icon - button.center()).magnitude() < 4.0),
            "{name}: {icons:?} on {button:?}"
        );
    }
}

/// Hovering says what a click would choose. On what is chosen already, it would only hide that.
#[test]
fn what_is_chosen_looks_chosen_under_the_mouse_too() {
    for choice in all_themes() {
        let mut window = Window::open(choice);
        window.press("escape down down enter");
        let picture = window.picture();
        let find = |character, x: std::ops::Range<f32>, y: std::ops::Range<f32>| {
            let is_there = |place: Point<Pixels>| x.contains(&place.x.into()) && y.contains(&(place.y.as_f32() - BAR));
            picture.glyphs.iter().position(|glyph| glyph.character == character && is_there(glyph.place)).unwrap()
        };
        let icon = find(ICON, 0.0..44.0, 0.0..60.0);
        let row = find('a', 44.0..220.0, 36.0..200.0);
        let tab = find('a', 220.0..500.0, 0.0..36.0);
        let other_row = find('s', 44.0..220.0, 36.0..66.0);
        let chosen = [icon, row, tab].map(|index| picture.glyphs[index].behind);
        assert!(chosen[0] == chosen[1] && chosen[0] != picture.glyphs[other_row].behind);
        for mouse in [other_row, icon, row, tab] {
            window.point_at(picture.glyphs[mouse].place);
            let now = window.picture().glyphs;
            assert_eq!([icon, row, tab].map(|index| now[index].behind), chosen, "{:?}", picture.glyphs[mouse]);
        }
    }
}

/// The first line in view can be partly scrolled out. Neither its number nor the background of the caret's line may cover the tabs.
#[test]
fn nothing_of_the_text_is_painted_over_the_tabs() {
    let mut window = Window::open(Choice::default());
    window.fake.write("a.rs", Some(&"line\n".repeat(100)));
    window.press("escape down down enter");
    let mut above_the_text = || {
        let mut glyphs = window.picture().glyphs;
        glyphs.retain(|glyph| glyph.place.x > px(220.0) && glyph.place.y < px(BAR + 42.0));
        let quads = window.studio.cx.update_window(window.handle, |_, window, _| window.painted_quads()).unwrap();
        let boxes = quads.into_iter().map(|quad| (quad.bounds.intersect(&quad.content_mask.bounds), quad.background));
        // The window has two real pixels for each of ours.
        let boxes: Vec<_> = boxes.filter(|(visible, _)| visible.top().as_f32() < 2.0 * (BAR + 42.0)).collect();
        let (position, delta) = (point(px(600.0), px(300.0)), ScrollDelta::Pixels(point(px(0.0), px(-5.0))));
        window.send(ScrollEvent { position, delta, ..Default::default() });
        (glyphs, boxes)
    };
    let before = above_the_text();
    for scrolled in [5, 10, 15, 20] {
        assert!(above_the_text() == before, "scrolled by {scrolled}");
    }
}

/// GPUI draws tooltips and questions outside of the window's own parts, and it can forget which font to take for signs.
#[cfg(target_os = "linux")]
#[test]
fn a_sign_is_drawn_wherever_a_name_or_a_message_has_one() {
    // Not a file whose language the bar names: a glyph is known here by its number alone, and the R of "Rust" has this sign's.
    let mut window = Window::show(Fake::with_files(&[("🎉.txt", "🎉\n")]), Studio::with_real_fonts());
    // No usual font for text has this one.
    let mut places = places_of("🎉", &mut window);
    window.press("escape down enter");
    let [_, _, in_text, _] = places(&mut window)[..] else { panic!("the tree, the tab, the text and the status bar") };

    window.find_a_problem_in("🎉.txt", "no 🎉");
    assert_eq!(places(&mut window).len(), 6, "and in the list, the message and its place");

    window.point_at(in_text + point(px(2.0), px(2.0)));
    window.studio.cx.advance_clock(Duration::from_secs(1));
    assert_eq!(places(&mut window).len(), 7, "and the message over the text");

    window.point_at(point(px(600.0), px(300.0)));
    window.press("escape x ctrl-f4");
    assert_eq!(places(&mut window).len(), 7, "and the question, but no longer the message over the text");
}

/// The window's font has the digit of a keycap, but not the key around it. Then the next letter would be drawn over the key.
#[cfg(target_os = "linux")]
#[test]
fn a_keycap_in_a_name_is_drawn_as_one_sign() {
    let name = "7\u{fe0f}\u{20e3}/1\u{fe0f}\u{20e3}m.py";
    let files = vec![FileStatus { path: path(name), staged: None, unstaged: Some(ChangeKind::Modified) }];
    let mut repo = Repo { files, ..Repo::default() };
    *repo.hunks(&path(name), Side::Unstaged) = vec![hunk(0, 0, "+m")];
    let fake = Fake::with_files(&[(name, "m\n")]);
    fake.state().repo = Some(repo);
    let mut window = Window::show(fake, Studio::with_real_fonts());
    let mut files = places_of("1\u{fe0f}\u{20e3}", &mut window);
    let mut folders = places_of("7\u{fe0f}\u{20e3}", &mut window);
    let mut are_shown = |window: &mut Window, count_of_files, count_of_folders, places| {
        window.settle();
        assert_eq!((files(window).len(), folders(window).len()), (count_of_files, count_of_folders), "{places}");
    };

    window.trust();
    window.press("down enter down enter");
    are_shown(
        &mut window,
        4,
        2,
        "the tree, the status bar, and with the file only the tab and the button that starts it",
    );
    window.press("alt-0");
    are_shown(&mut window, 4, 2, "the list of changed files instead of the tree");
    window.find_a_problem_in(name, "it is wrong");
    are_shown(&mut window, 4, 2, "the place of the problem, whose panel leaves the list no room");
    window.press("alt-0 down down down enter");
    are_shown(
        &mut window,
        5,
        2,
        "the list, two tabs, the title of the differences, and the problem. The folder is only in the last two",
    );
}

/// Finds a sign of our own font for signs in the window.
#[cfg(target_os = "linux")]
fn places_of(sign: &str, window: &mut Window) -> impl FnMut(&mut Window) -> Vec<Point<Pixels>> + use<> {
    let sign = window.studio.sign(sign, window.handle);
    move |window| {
        let glyphs = window.picture().glyphs;
        glyphs.iter().filter(|glyph| glyph.character == sign).map(|glyph| glyph.place).collect()
    }
}

/// Also what is in such a folder, and the row that is chosen.
#[test]
fn what_git_ignores_is_faint_in_the_tree_but_easy_to_read() {
    for choice in all_themes() {
        let mut window = Window::open(choice);
        window.press("escape down right down");
        window.settle();
        let mut colours = |ignored: &[&str]| {
            window.fake.state().ignored = ignored.iter().map(|name| name.to_string()).collect();
            window.fake.send(Event::FileChanged { path: path(".gitignore"), stamp: None });
            window.settle();
            let mut glyphs = window.picture().glyphs;
            glyphs.retain(|glyph| (44.0..220.0).contains(&glyph.place.x.as_f32()));
            ["src", "lib.rs", "a.rs"].map(|name| {
                let is_here = |glyphs: &&[Glyph]| glyphs.iter().map(|glyph| glyph.character).eq(name.chars());
                let glyph = &glyphs.windows(name.len()).find(is_here).unwrap()[0];
                assert!(contrast(glyph.colour.unwrap(), glyph.behind) >= 4.5, "{glyph:?}");
                glyph.colour
            })
        };
        let [normal, inside, other] = colours(&[]);
        assert!(normal == inside && normal == other);
        let [folder, inside, other] = colours(&["src"]);
        assert!(folder != normal && folder == inside && other == normal);
        assert_eq!(colours(&["lib.rs"]), [normal, folder, normal]);
    }
}
