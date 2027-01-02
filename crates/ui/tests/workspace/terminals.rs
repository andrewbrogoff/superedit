//! The panel with the terminals. The backend is not real, but the thread that works out what a terminal shows is, so some tests wait for it.

use crate::fake::{FOLDER, Fake, Repo, path};
use crate::picture::{Glyph, ICON, Picture, all_themes, contrast};
use crate::screen::{Screen, empty_folder, on_this_system};
use crate::themes::Window;
use gpui::{
    Bounds, ClipboardItem, EntityInputHandler, Keystroke, Modifiers, MouseButton, MouseDownEvent, OperatingSystem,
    Pixels, Point, Rgba, ScrollDelta, ScrollEvent, point, px, size,
};
use protocol::{ChangeKind, Event, Failure, FileStatus, Request, Response, TerminalAction, TerminalSize, ToBackend};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use ui::CellColour::{self, Default, Numbered};
use ui::terminal::possible;
use ui::{Choice, Mode, NoTerminals, ThemeName, cell_colours, terminal_colours};

pub const TEXT: &str = "text";
/// Longer than this only takes something that hangs.
const PATIENCE: Duration = Duration::from_secs(60);

pub fn started() -> Result<Response, Failure> {
    Ok(Response::TerminalStarted { shell: "/usr/bin/bash".into(), left_out: None })
}

/// A window in a trusted folder with an open document.
pub struct Story {
    pub fake: Fake,
    pub screen: Screen,
    /// How many bytes each terminal has printed.
    pub printed: HashMap<u64, u64>,
}

impl Story {
    fn new() -> Self {
        let fake = Fake::with_files(&[("a", TEXT)]);
        let mut screen = fake.open(&empty_folder("terminals"));
        screen.double_click("tree:a");
        fake.work(&mut screen);
        Self { fake, screen, printed: HashMap::new() }
    }

    /// Opens the panel, and the first shell in it runs. Returns the number of the terminal.
    pub fn with_shell() -> (Self, u64) {
        let mut story = Self::new();
        story.screen.press("alt-7");
        let id = story.answer(started());
        (story, id)
    }

    /// Somebody types `ls` in a terminal, and meanwhile a hook has stopped their commit.
    fn with_waiting_message() -> (Self, u64) {
        let staged = FileStatus { path: path("main.py"), staged: Some(ChangeKind::Modified), unstaged: None };
        let fake = Fake::with_files(&[("main.py", TEXT)]);
        fake.state().repo = Some(Repo { files: vec![staged], ..Repo::default() });
        let mut screen = fake.open(&empty_folder("terminals"));
        screen.double_click("tree:main.py");
        fake.work(&mut screen);
        screen.press("alt-7");
        let mut story = Self { fake, screen, printed: HashMap::new() };
        let id = story.answer(started());
        story.fake.settle(&mut story.screen);
        story.screen.press("alt-1 ctrl-k").type_text("message");
        story.fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("a hook says no".into()));
        story.fake.state().git_waits = true;
        story.screen.press("ctrl-enter alt-7").type_text("l");
        story.fake.state().git_waits = false;
        story.fake.settle(&mut story.screen);
        story.screen.type_text("s");
        (story, id)
    }

    /// Answers the start that was asked for last.
    pub fn answer(&mut self, result: Result<Response, Failure>) -> u64 {
        let id = *self.fake.terminals().last().expect("no terminal was asked for");
        self.fake.respond(id, result);
        self.screen.cx.run_until_parked();
        id
    }

    /// Closes a tab in which only the shell runs.
    fn close(&mut self, name: &str) {
        self.screen.click(&format!("button:Close {name}"));
        self.fake.work(&mut self.screen);
    }

    pub fn say(&mut self, event: Event) {
        self.fake.say(event, &mut self.screen);
    }

    /// Prints something, and waits until the terminal has read it.
    #[track_caller]
    pub fn print(&mut self, id: u64, text: &str) {
        let printed = self.printed.entry(id).or_default();
        *printed += text.len() as u64;
        let read = ToBackend::Terminal { id, action: TerminalAction::Parsed { through: *printed } };
        self.say(Event::TerminalOutput { id, bytes: text.into() });
        self.until("the output is read", |story| {
            story.fake.take_messages();
            story.fake.state().received.contains(&read)
        });
    }

    /// Presses a key, and returns the text of the terminal in the very next drawing.
    fn first_look(&mut self, key: &str) -> String {
        let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
        let fields = self.screen.fields_after(|window, cx| {
            assert!(window.dispatch_keystroke(key, cx));
            thread::sleep(Duration::from_millis(5)); // A real window draws only when the screen shows its next frame.
        });
        fields.into_iter().find(|[role, ..]| role == "Terminal").expect("the terminal is shown")[2].clone()
    }

    pub fn sees(&mut self, name: &str) -> bool {
        self.screen.sees(name)
    }

    /// What the program in a terminal has got from the keyboard.
    pub fn typed(&self, terminal: u64) -> String {
        let input = |action| if let TerminalAction::Input(bytes) = action { bytes } else { Vec::new() };
        String::from_utf8(self.fake.told(terminal).into_iter().flat_map(input).collect()).unwrap()
    }

    pub fn sizes(&self, terminal: u64) -> Vec<(u16, u16)> {
        let size = |action| match action {
            TerminalAction::Resize(TerminalSize { columns, rows, .. }) => Some((columns, rows)),
            _ => None,
        };
        self.fake.told(terminal).into_iter().filter_map(size).collect()
    }

    #[track_caller]
    pub fn until(&mut self, what: &str, is_so: impl Fn(&mut Self) -> bool) {
        let start = Instant::now();
        while !is_so(self) {
            assert!(start.elapsed() < PATIENCE, "this did not happen: {what}");
            thread::sleep(Duration::from_millis(5));
            self.screen.cx.run_until_parked();
        }
    }
}

#[test]
fn the_first_opening_starts_a_shell_and_the_keyboard_goes_to_it() {
    let mut story = Story::new();
    assert_eq!(story.fake.terminals(), [0; 0], "nothing starts before the user wants it");
    story.screen.press("alt-7");
    assert!(story.sees("terminal says:The shell is starting…") && story.sees(&format!("terminal folder:{FOLDER}")));
    story.screen.type_text("lost");
    let id = story.answer(started());
    assert!(!story.sees("terminal says:The shell is starting…") && story.sees("terminal front:bash"));
    story.screen.type_text("ls é");
    assert_eq!(story.typed(id), "ls é");

    story.screen.press("alt-7");
    assert!(!story.sees("lower panel"));
    story.screen.type_text("1").shows("1text").click("button:Terminal").type_text("x");
    assert_eq!(story.typed(id), "ls éx", "it is still the same shell");
    story.screen.press("shift-escape");
    assert!(!story.sees("lower panel"));
    story.screen.type_text("2").shows("12text");
    assert_eq!(story.fake.terminals(), [id]);
}

#[test]
fn a_shell_needs_a_folder_that_the_user_trusts() {
    let fake = Fake::default();
    let mut screen = Screen::empty(fake.connect(), &empty_folder("terminals"));
    screen.press("alt-7");
    assert!(screen.sees("notice:Open a folder first. A terminal starts in it."));

    screen.open_folder(FOLDER);
    screen.click("button:Do not trust").press("alt-7").click("button:Do not trust");
    fake.work(&mut screen);
    assert!(!screen.sees("lower panel") && !screen.sees("button:Trust"), "a no is not asked about again");
    screen.press("alt-7").click("button:Trust");
    fake.work(&mut screen);
    assert!(screen.sees("lower panel"));
    assert_eq!(fake.terminals().len(), 1);

    // Someone who said no before, or closed the question, must not get a shell for another yes.
    let mut screen = Screen::open(fake.connect(), &empty_folder("terminals"), FOLDER);
    screen.click("button:Do not trust").press("alt-7").press("escape");
    screen.click("button:Trust…").click("button:Trust");
    assert!(!screen.sees("lower panel"));
}

/// On Windows it is not ready.
#[test]
fn a_system_can_go_without_terminals() {
    let mut story = Story::new();
    assert!(story.sees("button:Terminal"));
    story.screen.cx.update(|window, cx| {
        cx.set_global(NoTerminals);
        window.refresh();
    });
    assert!(!story.sees("button:Terminal"));
    story.screen.press("alt-7");
    assert!(!story.sees("lower panel") && story.fake.terminals().is_empty());
    story.screen.type_text("1").shows("1text");
}

#[test]
fn each_tab_has_its_own_shell_and_name() {
    let (mut story, first) = Story::with_shell();
    story.screen.press_exactly("ctrl-shift-t");
    let second = story.answer(started());
    story.screen.click("button:New terminal");
    let third = story.answer(started());
    assert!(story.sees("terminal behind:bash") && story.sees("terminal behind:bash 2"));
    assert!(story.sees("terminal front:bash 3"));

    story.screen.type_text("3").press("ctrl-tab").type_text("1").press("ctrl-tab").type_text("2");
    story.screen.press("ctrl-shift-tab ctrl-shift-tab").type_text("3").click("terminal behind:bash 2").type_text("2");
    assert_eq!([first, second, third].map(|id| story.typed(id)), ["1", "22", "33"]);

    story.close("bash 2");
    assert!(!story.sees("terminal behind:bash 2") && story.sees("terminal front:bash 3"));
    assert!(story.fake.told(second).contains(&TerminalAction::Stop));
    story.close("bash");
    story.screen.type_text("3");
    assert_eq!(story.typed(third), "333", "the tab in front stays there");
    story.screen.click("button:New terminal");
    story.answer(started());
    assert!(story.sees("terminal front:bash"), "the name is free again");
    story.close("bash");
    assert!(story.sees("terminal front:bash 3"), "the one beside it comes to the front");
    story.close("bash 3");
    assert!(!story.sees("lower panel"));
    story.screen.type_text("1").shows("1text");
}

/// Closing the first of three tabs, and then the one in the middle, which is in front. At last one that is two to the left.
#[test]
fn the_tab_in_front_stays_there_until_it_is_closed() {
    let (mut story, _) = Story::with_shell();
    let others = [2, 3].map(|_| {
        story.screen.click("button:New terminal");
        story.answer(started())
    });
    story.screen.press("ctrl-shift-tab");
    story.close("bash");
    story.screen.type_text("2");
    assert!(story.sees("terminal front:bash 2") && story.sees("terminal behind:bash 3"));
    story.screen.click("button:New terminal");
    story.answer(started());
    story.screen.press("ctrl-tab ctrl-tab");
    story.close("bash 3");
    story.screen.type_text("4");
    assert!(story.sees("terminal front:bash") && story.sees("terminal behind:bash 2"));
    assert_eq!(others.map(|id| story.typed(id)), ["2", ""]);
    story.screen.click("button:New terminal");
    story.answer(started());
    story.close("bash 2");
    assert!(story.sees("terminal front:bash 3") && story.sees("terminal behind:bash"));
}

#[test]
fn there_are_at_most_eight() {
    let mut story = Story::new();
    story.screen.press("alt-7");
    for _ in 0..8 {
        story.screen.click("button:New terminal");
    }
    assert_eq!(story.fake.terminals().len(), 8);
    assert!(story.sees("notice:There are 8 terminals already. Close one first."));
}

#[test]
fn the_tab_in_front_can_be_seen_however_many_there_are() {
    let mut story = Story::new();
    story.screen.press("alt-7");
    for _ in 1..8 {
        story.answer(started());
        story.screen.press_exactly("ctrl-shift-t");
    }
    story.answer(started());
    let is_seen = |story: &mut Story, name: &str| {
        let tab = story.screen.cx.debug_bounds(format!("terminal front:{name}").leak()).unwrap();
        let [row, next] =
            ["terminal tabs", "button:New terminal"].map(|name| story.screen.cx.debug_bounds(name).unwrap());
        assert!(tab.left() >= row.left() && tab.right() <= next.left(), "{name} is at {tab:?} in {row:?}");
    };
    is_seen(&mut story, "bash 8");
    story.screen.cx.simulate_resize(size(px(700.0), px(600.0)));
    is_seen(&mut story, "bash 8");
    for name in ["bash", "bash 2", "bash 3", "bash 4", "bash 5", "bash 6", "bash 7", "bash 8"] {
        story.screen.press("ctrl-tab");
        is_seen(&mut story, name);
    }
}

/// The notice of an ended shell takes its room from the terminal. In a panel as low as it gets, no row is left.
#[test]
fn a_shell_can_start_where_there_is_no_room() {
    let (mut story, id) = Story::with_shell();
    story.screen.cx.simulate_resize(size(px(700.0), px(240.0)));
    story.say(Event::TerminalEnded { id, code: Some(0), reason: String::new() });
    assert!(story.screen.cx.debug_bounds("terminal").unwrap().size.height < CELL.height);
    story.screen.click("button:Start again");
    story.fake.take_messages();
    let sizes = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::StartTerminal { size }, .. } => Some(*size),
        _ => None,
    };
    let last = story.fake.state().received.iter().rev().find_map(sizes).unwrap();
    assert_eq!(last, possible(last), "the backend refuses all others");
}

#[test]
fn a_shell_that_cannot_start_says_why_and_can_be_tried_again() {
    let mut story = Story::new();
    story.screen.press("alt-7");
    let failed = story.answer(Err(Failure::Failed("SHELL must give the full path to a shell".into())));
    let why = format!("terminal says:No shell could start in {FOLDER}: SHELL must give the full path to a shell");
    // As the real backend does after each start.
    story.say(Event::TerminalEnded { id: failed, code: None, reason: "something else".into() });
    assert!(story.sees(&why) && story.screen.tab_names().contains(&"shell (failed)".into()));
    story.screen.type_text("lost").click("button:Retry");
    assert!(!story.sees(&why));
    let id = story.answer(started());
    story.screen.type_text("x");
    assert_eq!((story.typed(failed), story.typed(id)), (String::new(), "x".into()));
    assert!(story.sees("terminal front:bash"));
}

#[test]
fn closing_a_starting_tab_gives_the_keyboard_to_the_other_shell() {
    let (mut story, first) = Story::with_shell();
    story.screen.press_exactly("ctrl-shift-t");
    // While the new shell is starting, Shift+Tab moves the focus to a button.
    story.screen.press("shift-tab").click("button:Close shell");
    assert!(story.sees("terminal front:bash"));
    story.screen.type_text("x");
    assert_eq!(story.typed(first), "x");
}

#[test]
fn a_start_can_be_stopped() {
    let mut story = Story::new();
    story.screen.press("alt-7").click("button:Stop");
    let id = story.fake.terminals()[0];
    assert!(story.fake.told(id).contains(&TerminalAction::Stop));
    assert!(!story.sees("lower panel"));
    story.answer(Err(Failure::Failed("the terminal start was cancelled".into())));
    story.say(Event::TerminalOutput { id, bytes: b"late".into() });
    story.say(Event::TerminalEnded { id, code: None, reason: String::new() });
    assert!(!story.sees("lower panel"));
}

#[test]
fn the_end_of_a_shell_is_told_and_another_one_can_start_there() {
    for (code, reason, said) in [
        (Some(3), "", "Ended with exit code 3"),
        (Some(0), "sleep is still running", "Ended with exit code 0. sleep is still running"),
        (None, "Ended by signal 9", "Ended by signal 9"),
    ] {
        let (mut story, old) = Story::with_shell();
        story.say(Event::TerminalEnded { id: old, code, reason: reason.into() });
        assert!(story.sees(&format!("terminal says:{said}")), "{said}");
        assert!(story.screen.tab_names().contains(&"bash (ended)".into()));
        story.screen.type_text("lost").press("enter");
        assert_eq!(story.typed(old), "");
        // The keys of the window work again.
        story.screen.press("alt-insert");
        assert!(story.sees("front:Untitled"));
        story.screen.click("button:Start again");
        let new = story.answer(started());
        assert!(story.sees("terminal front:bash") && !story.sees(&format!("terminal says:{said}")));
        assert!(story.screen.tab_names().contains(&"bash".into()));
        story.screen.type_text("x");
        assert_eq!(story.typed(new), "x");
    }
}

#[test]
fn after_the_end_of_the_backend_nothing_starts_by_itself() {
    let (mut story, running) = Story::with_shell();
    story.screen.click("button:New terminal");
    let fake = story.fake.clone();
    assert_eq!(fake.terminals().len(), 2);
    fake.end(&mut story.screen);
    fake.work(&mut story.screen);
    let lost = "terminal says:Connection lost. Output may be incomplete.";
    assert!(story.sees(lost) && !story.sees("terminal says:The shell is starting…"), "the one that was starting");
    story.screen.press("ctrl-tab");
    assert!(story.sees(lost), "the one that ran");
    assert_eq!(fake.terminals().len(), 2);
    story.screen.click("button:Start again");
    let id = story.answer(started());
    assert!(id > running && !story.sees(lost));

    fake.state().cannot_start = true;
    fake.end(&mut story.screen);
    story.screen.click("button:Start again");
    assert!(story.sees(lost), "without a backend, the tab stays as it is");
    assert_eq!(fake.terminals().len(), 3);
}

#[test]
fn a_program_can_change_what_the_arrows_home_and_end_send() {
    let (mut story, id) = Story::with_shell();
    story.print(id, "\x1b[?1h");
    story.screen.press_exactly("up down right left home end shift-up ctrl-end");
    story.print(id, "\x1b[?1l");
    story.screen.press_exactly("up home end");
    assert_eq!(story.typed(id), "\x1bOA\x1bOB\x1bOC\x1bOD\x1bOH\x1bOF\x1b[1;2A\x1b[1;5F\x1b[A\x1b[H\x1b[F");
}

#[test]
fn the_keys_of_the_panels_work_in_a_terminal_and_the_panels_share_a_place() {
    let (mut story, id) = Story::with_shell();
    story.screen.press("alt-6");
    assert!(!story.sees("terminal") && story.sees("problems:0"));
    story.screen.press("alt-7");
    assert!(story.sees("terminal") && !story.sees("problems:0"));
    story.screen.press("alt-5");
    assert!(!story.sees("terminal") && story.sees("printout"));
    story.screen.press("alt-7");
    assert!(story.sees("terminal") && !story.sees("printout"));
    story.screen.press("alt-1");
    assert!(story.sees("terminal") && story.sees("keyboard:a"));
    story.screen.press("alt-7 alt-0").press("alt-7").type_text("x");
    assert_eq!(story.typed(id), "x");
}

fn click_with(button: MouseButton, screen: &mut Screen, name: &str) {
    let place = screen.place(name).unwrap();
    screen.cx.simulate_mouse_down(place, button, Modifiers::none());
    screen.cx.simulate_mouse_up(place, button, Modifiers::none());
}

#[test]
fn a_click_beside_the_tabs_leaves_the_keyboard_where_it_is() {
    let (mut story, id) = Story::with_shell();
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        let click = |screen: &mut Screen, name: &str| click_with(button, screen, name);
        click(&mut story.screen, &format!("terminal folder:{FOLDER}"));
        story.screen.type_text("1").click("tab:a");
        click(&mut story.screen, &format!("terminal folder:{FOLDER}"));
        story.screen.type_text("2");
        click(&mut story.screen, "terminal");
        story.screen.type_text("3");
    }
    assert_eq!((story.typed(id), story.screen.text()), ("131313".into(), format!("222{TEXT}")));
}

/// Otherwise Enter would press the × on which the keyboard was left, and end what runs in the terminal.
#[test]
fn only_the_left_mouse_button_uses_a_tab_and_what_is_beside_it() {
    for name in ["terminal front:bash", "button:Close bash", "button:New terminal"] {
        for button in [MouseButton::Right, MouseButton::Middle] {
            let (mut story, id) = Story::with_shell();
            click_with(button, &mut story.screen, name);
            story.screen.type_text("ls").press("enter");
            assert_eq!((story.typed(id).as_str(), story.fake.terminals().len()), ("ls\r", 1), "{name} {button:?}");
        }
    }
}

/// On a Mac, Cmd never belongs to a program, so there the shortcut of the documents can close a terminal too.
#[test]
fn a_key_closes_the_terminal_and_not_the_document() {
    for (os, close) in [(OperatingSystem::Linux, "ctrl-shift-w"), (OperatingSystem::Mac, "cmd-w")] {
        let fake = Fake::with_files(&[("a", TEXT)]);
        let mut screen = Screen::on(os, fake.connect(), &empty_folder("terminals"));
        screen.open_folder(FOLDER);
        fake.work(&mut screen);
        screen.click("button:Trust");
        screen.double_click("tree:a");
        fake.work(&mut screen);
        screen.click("button:Terminal");
        let id = fake.terminals()[0];
        fake.respond(id, started());
        screen.cx.run_until_parked();
        if os == OperatingSystem::Mac {
            screen.press_exactly("cmd-e");
            assert!(screen.sees("picker"), "the other shortcuts are still for the window");
            screen.press_exactly("escape");
            screen.click("terminal front:bash");
        }
        let place = screen.place("button:Close bash").unwrap();
        screen.cx.simulate_mouse_move(place, None, Modifiers::none());
        screen.wait(600);
        let shown = if os == OperatingSystem::Mac { "Cmd+W" } else { "Ctrl+Shift+W" };
        assert!(screen.sees(&format!("tooltip:Close bash ({shown})")));
        // The key would close something else then.
        screen.click("tab:a");
        screen.cx.simulate_mouse_move(place, None, Modifiers::none());
        screen.wait(600);
        assert!(screen.sees("tooltip:Close bash"), "with the keyboard in the document");
        screen.click("terminal front:bash").click("button:New terminal");
        screen.cx.simulate_mouse_move(place, None, Modifiers::none());
        screen.wait(600);
        assert!(screen.sees("tooltip:Close bash"), "while another tab is in front");
        screen.press_exactly(close);
        fake.work(&mut screen);
        assert!(screen.sees("terminal front:bash"));
        fake.state().programs = vec![(id, "node".into())];
        screen.press_exactly(close);
        fake.work(&mut screen);
        assert!(screen.sees("question:End node in bash?"));
        assert!(!fake.told(id).contains(&TerminalAction::Stop));
        screen.click("button:End");
        assert!(!screen.sees("lower panel") && screen.sees("front:a"));
        // A resize already in progress on the terminal thread can arrive after Stop.
        let mut actions = fake.told(id);
        actions.retain(|action| !matches!(action, TerminalAction::Resize(_)));
        assert_eq!(actions, [TerminalAction::Stop]);
    }
}

/// Keys that are meant for a shell must not end up in the document.
#[test]
fn a_commit_that_fails_does_not_take_the_terminal_away_from_somebody_who_types() {
    let (mut story, id) = Story::with_waiting_message();
    assert_eq!(story.typed(id), "ls");
    assert!(!story.sees("output") && story.screen.pressed().contains(&"Terminal".into()));
    // The message waits, also while the user goes from one terminal to another.
    story.screen.press("ctrl-shift-p").click("button:New terminal");
    assert!(!story.sees("output") && story.sees("terminal says:The shell is starting…"));
    story.answer(started());
    story.screen.press("ctrl-tab").click("terminal behind:bash 2");
    assert!(!story.sees("output") && story.sees("terminal front:bash 2"));
    story.close("bash 2");
    assert!(!story.sees("output") && story.sees("terminal front:bash"));
    story.print(id, &"row\r\n".repeat(100));
    let area = story.screen.cx.debug_bounds("terminal").unwrap();
    let above = point(area.center().x, area.top() - px(60.));
    story.screen.cx.simulate_mouse_down(area.center(), MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
    let workspace = story.screen.workspace.clone();
    story.screen.cx.update(|window, cx| {
        use gpui::Focusable;
        let focus = workspace.read(cx).editor().unwrap().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    assert!(story.sees("output says:a hook says no") && !story.sees("terminal"));
    assert!(!story.screen.pressed().contains(&"Terminal".into()));
    story.screen.wait(500);
    story.print(id, "\x1b[m");
    story.screen.press("alt-7 alt-1");
    assert!(!story.sees("output") && story.sees("terminal"));
    assert!(!story.sees("button:Latest"));
}

/// The user may want this very terminal to repair it, so it starts all the same.
#[test]
fn the_terminal_shows_why_it_cannot_use_a_tool() {
    let (mut story, _) = Story::with_shell();
    story.screen.press_exactly("ctrl-shift-t");
    let reason = "The terminal cannot use the selected Zig. /bin/zig-0.16 must be named zig.";
    let left_out = Some(reason.into());
    let id = story.answer(Ok(Response::TerminalStarted { shell: "/usr/bin/bash".into(), left_out }));
    assert!(story.sees(&format!("notice:{reason}")));
    story.screen.type_text("ls");
    assert_eq!(story.typed(id), "ls");
}

/// Another panel takes the place of the terminal. The message comes first there, with the keyboard, and the next press shows the panel.
#[test]
fn a_waiting_message_is_seen_before_another_panel() {
    for (key, panel) in [("alt-6", "problems:0"), ("alt-5", "printout"), ("alt-4", "printout")] {
        let (mut story, _) = Story::with_waiting_message();
        story.screen.press(key);
        assert!(story.sees("output says:a hook says no") && !story.sees("terminal") && !story.sees(panel), "{key}");
        story.screen.press(key);
        assert!(!story.sees("output") && story.sees(panel), "{key}");
        story.screen.type_text("x").press(key);
        assert!(!story.sees("lower panel"), "it had the keyboard: {key}");

        let (mut story, id) = Story::with_waiting_message();
        story.screen.press(key).type_text("x").press("shift-escape");
        assert!(!story.sees("output") && story.sees(panel), "the message had the keyboard: {key}");
        assert_eq!(story.typed(id), "ls");
    }
}

/// The panel opens by itself then, but behind the message.
#[test]
fn a_program_that_starts_does_not_hide_a_waiting_message() {
    let (mut story, id) = Story::with_waiting_message();
    story.screen.click("button:Debug").type_text("x");
    assert_eq!(story.fake.debugging().len(), 1, "it has started");
    assert!(story.sees("output says:a hook says no") && !story.sees("terminal") && !story.sees("printout"));
    story.screen.press("alt-5");
    assert!(!story.sees("output") && story.sees("printout"));
    assert_eq!(story.typed(id), "ls");
}

#[test]
fn a_terminal_has_as_many_whole_cells_as_there_is_room_for() {
    let (mut story, first) = Story::with_shell();
    story.until("the first size", |story| !story.sizes(first).is_empty());
    let place = story.screen.cx.debug_bounds("terminal").unwrap().size;
    let fits =
        |width: Pixels, height: Pixels| (((width - px(36.0)) / px(7.8)) as u16, ((height - px(4.0)) / px(22.0)) as u16);
    assert_eq!(story.sizes(first), [fits(place.width, place.height)]);

    story.screen.click("button:New terminal");
    let second = story.answer(started());
    story.screen.cx.simulate_resize(size(px(1000.0), px(600.0)));
    story.until("another size", |story| !story.sizes(second).is_empty());
    let narrow = story.screen.cx.debug_bounds("terminal").unwrap().size;
    assert!(narrow.width < place.width);
    assert_eq!(story.sizes(second), [fits(narrow.width, narrow.height)]);
    assert_eq!(story.sizes(first).len(), 1, "a hidden one keeps its size");
    story.screen.press("ctrl-tab");
    story.until("the size of the one in front", |story| story.sizes(first).len() == 2);
    assert_eq!(story.sizes(first)[1], story.sizes(second)[0]);

    // Room for 8 rows, but not for them and the 4 pixels above them.
    story.screen.cx.simulate_resize(size(px(1000.0), px(407.0)));
    assert_eq!(story.screen.cx.debug_bounds("terminal").unwrap().size.height, px(22.0 * 8.0 + 2.0));
    story.until("7 rows", |story| story.sizes(first).last().unwrap().1 == 7);
}

/// The name of the project is at the end of its path, so three dots stand for the start.
#[test]
fn a_folder_without_room_keeps_its_end() {
    let mut shown = String::new();
    for length in (90..150).step_by(3) {
        let glyphs = Drawn::with_shell(&"x".repeat(length)).window.picture().glyphs;
        if let Some(dots) = glyphs.iter().find(|glyph| glyph.character == '…') {
            let is_behind = |glyph: &&Glyph| glyph.place.y == dots.place.y && glyph.place.x > dots.place.x;
            shown = glyphs.iter().filter(is_behind).map(|glyph| glyph.character).collect();
            break;
        }
    }
    let shown = shown.trim_end_matches(['×', ICON]);
    assert!(!shown.is_empty() && FOLDER.ends_with(shown), "{shown}");
}

#[test]
fn an_input_method_gets_the_cursor_but_no_terminal_text() {
    let (mut story, id) = Story::with_shell();
    story.print(id, "shell\r");
    let terminal = story.screen.cx.debug_bounds("terminal").unwrap();
    let start = terminal.origin + point(px(18.0), px(4.0));
    let cursor = Bounds::new(start, CELL);
    let workspace = story.screen.workspace.clone();
    story.screen.cx.update(|window, cx| {
        workspace.update(cx, |system, cx| {
            assert_eq!(system.character_index_for_point(cursor.center(), window, cx), None);
            assert_eq!(system.text_for_range(0..5, &mut None, window, cx), None);
            let place = system.bounds_for_range(0..0, terminal, window, cx).unwrap();
            assert!(is_near(place, cursor), "{place:?}");
        });
    });
}

#[test]
fn a_screen_reader_hears_the_name_and_the_text() {
    let (mut story, _) = Story::with_shell();
    story.screen.click("button:New terminal");
    let id = story.answer(started());
    story.screen.fields(); // From now on, a screen reader is there.
    story.say(Event::TerminalOutput { id, bytes: "$ ls\r\n名前  \x1b[31mred\x1b[9Cend\x1b[0m".into() });
    let expected = ["Terminal", "Terminal, bash 2", "$ ls\n名前  red         end"].map(String::from);
    story.until("the window draws the text by itself", |story| story.screen.drawn_fields().contains(&expected));
}

/// While it is hidden, one picture waits that soon is old. Nobody may see that one, neither in a panel that opens nor in a tab.
#[test]
fn what_was_hidden_is_shown_as_it_is_now() {
    let (mut story, _) = Story::with_shell();
    story.screen.click("button:New terminal");
    let id = story.answer(started());
    story.screen.fields(); // From now on, a screen reader is there.
    for hides_and_shows in ["alt-7", "ctrl-tab"] {
        // The new one comes from another thread. If the machine is very busy, that may need another try. But an old one would be there each time.
        let is_new = (0..20).any(|round| {
            story.screen.press(hides_and_shows);
            story.print(id, "\x1b[2J\x1b[Hold");
            story.print(id, &format!("\x1b[2J\x1b[Hnew {round}"));
            story.first_look(hides_and_shows) == format!("new {round}")
        });
        assert!(is_new, "{hides_and_shows}");
    }
}

/// The size of a cell. The font of these tests is as wide as the real one.
const CELL: gpui::Size<Pixels> = size(px(7.8), px(22.0));

/// A window whose painting can be read, with a shell in it.
struct Drawn {
    window: Window,
    id: u64,
}

/// What is painted in the terminal. Places are counted from the first cell.
struct Cells {
    glyphs: Vec<Glyph>,
    /// With their colours and how strong those are, from 0 to 1.
    boxes: Vec<(Bounds<Pixels>, u32, f32)>,
    corners: Vec<Point<Pixels>>,
}

/// A colour as `0xRRGGBB`. GPUI keeps them in another form, which is not exact.
fn number(colour: impl Into<Rgba>) -> u32 {
    let Rgba { r, g, b, .. } = colour.into();
    [r, g, b].into_iter().fold(0, |number, part| number << 8 | (part * 255.0).round() as u32)
}

impl Drawn {
    fn new() -> Self {
        Self::with_shell("/usr/bin/bash")
    }

    fn with_shell(shell: &str) -> Self {
        let mut window = Window::open(Choice { theme: ThemeName::Slate, mode: Mode::Dark });
        window.trust();
        window.press("alt-7");
        let id = window.fake.terminals()[0];
        window.fake.respond(id, Ok(Response::TerminalStarted { shell: shell.into(), left_out: None }));
        window.settle();
        Self { window, id }
    }

    /// Prints something in an empty terminal, and returns how it is painted.
    fn print(&mut self, output: &str) -> Cells {
        // The colour of the last sign tells that all of it is there, and where the terminal begins: four rows above it.
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let last = 0x010000 + COUNT.fetch_add(1, Ordering::Relaxed);
        let (green, blue) = (last >> 8 & 0xff, last & 0xff);
        let output = format!("\x1b[0m\x1b[2J\x1b[5;1H\x1b[48;2;1;{green};{blue}m \x1b[0m\x1b[H{output}");
        self.window.fake.send(Event::TerminalOutput { id: self.id, bytes: output.into() });
        let start = Instant::now();
        loop {
            self.window.settle();
            let picture = self.window.picture();
            if let Some((sign, _)) = picture.places.iter().find(|(_, colour)| number(*colour) == last) {
                return Cells::new(&picture, sign.origin - point(px(0.0), CELL.height * 4.0));
            }
            assert!(start.elapsed() < PATIENCE, "it was never painted");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Prints something while an input method composes this.
    fn compose(&mut self, text: &str, output: &str) -> Cells {
        self.window.with_workspace(|workspace, window, cx| {
            workspace.replace_and_mark_text_in_range(None, text, None, window, cx);
        });
        self.print(output)
    }

    /// The colours of the letters and of what is behind them.
    fn colours(&mut self, letters: CellColour, behind: CellColour) -> (u32, u32) {
        self.window.with_app(|cx| cell_colours(letters, behind, false, false, false, cx))
    }

    fn caret(&mut self) -> u32 {
        self.window.with_app(|cx| terminal_colours(cx)[258])
    }
}

impl Cells {
    fn new(picture: &Picture, start: Point<Pixels>) -> Self {
        let room = Bounds::new(point(px(0.0), px(0.0)), size(px(2000.0), CELL.height * 4.0));
        let is_inside = |place: Point<Pixels>| room.contains(&(place + point(px(0.1), px(0.1))));
        let glyphs = picture.glyphs.iter().map(|glyph| Glyph { place: glyph.place - start, ..glyph.clone() });
        let boxes = picture.places.iter().map(|(place, colour)| (*place - start, number(*colour), colour.a));
        let corners = picture.corners.iter().map(|corner| *corner - start);
        Self {
            glyphs: glyphs.filter(|glyph| is_inside(glyph.place)).collect(),
            boxes: boxes.filter(|(place, ..)| is_inside(place.origin)).collect(),
            corners: corners.filter(|corner| is_inside(*corner)).collect(),
        }
    }

    /// The row, the column and the character of everything that a font has drawn.
    fn letters(&self) -> Vec<(usize, usize, char)> {
        let cell = |glyph: &Glyph| {
            let column = (glyph.place.x / CELL.width).round();
            let off = glyph.place.x - CELL.width * column;
            assert!(off.abs() <= px(0.5), "{glyph:?} is {off} beside its cell");
            ((glyph.place.y / CELL.height) as usize, column as usize, glyph.character)
        };
        self.glyphs.iter().filter(|glyph| glyph.character != ICON).map(cell).collect()
    }

    fn letter(&self, character: char) -> &Glyph {
        self.glyphs.iter().find(|glyph| glyph.character == character).unwrap()
    }

    /// Where boxes of this colour are.
    fn boxes_in(&self, colour: u32) -> Vec<Bounds<Pixels>> {
        self.boxes.iter().filter(|(_, other, _)| *other == colour).map(|(place, ..)| *place).collect()
    }
}

/// Some cells beside each other, as the screen shows them: its pixels are half as large as ours here.
fn cells(row: usize, column: usize, count: usize) -> Bounds<Pixels> {
    part_of(row, column, [0, 0, 8 * count, 8])
}

/// A part of a cell, in eighths from its upper left corner.
fn part_of(row: usize, column: usize, [left, top, right, bottom]: [usize; 4]) -> Bounds<Pixels> {
    let x = |eighths| CELL.width * (column as f32 + eighths as f32 / 8.0);
    let y = |eighths| CELL.height * (row as f32 + eighths as f32 / 8.0);
    Bounds::from_corners(point(x(left), y(top)), point(x(right), y(bottom)))
}

/// Whether two places are the same but for the pixels that the screen has.
fn is_near(one: Bounds<Pixels>, other: Bounds<Pixels>) -> bool {
    let near = |one: Point<Pixels>, other: Point<Pixels>| {
        (one.x - other.x).abs() <= px(0.5) && (one.y - other.y).abs() <= px(0.5)
    };
    near(one.origin, other.origin) && near(one.bottom_right(), other.bottom_right())
}

#[track_caller]
fn assert_near(places: &[Bounds<Pixels>], expected: &[Bounds<Pixels>], what: &str) {
    let are_near =
        places.len() == expected.len() && places.iter().zip(expected).all(|(one, other)| is_near(*one, *other));
    assert!(are_near, "{what}: {places:?} instead of {expected:?}");
}

#[test]
fn each_character_is_in_its_own_cell() {
    let mut drawn = Drawn::new();
    let cells = drawn.print("ab  名x\r\né🎉z e\u{301}! 🇩🇪x\r\n");
    let expected = [
        (0, 0, 'a'),
        (0, 1, 'b'),
        (0, 4, '名'),
        (0, 6, 'x'),
        (1, 0, 'é'),
        (1, 3, 'z'),
        (1, 5, 'e'),
        (1, 6, '!'),
        (1, 10, 'x'),
    ];
    let letters = cells.letters();
    for letter in expected {
        assert!(letters.contains(&letter), "{letter:?} is not among {letters:?}");
    }
    // Far to the right, a rounded width would be several cells off.
    let row = format!("{}é{}", "x".repeat(70), "y".repeat(9));
    let expected: Vec<_> = row.chars().enumerate().map(|(column, character)| (0, column, character)).collect();
    assert_eq!(drawn.print(&row).letters(), expected);
}

/// So that `l` and `1` cannot be mistaken for each other.
#[test]
fn commands_are_shown_in_the_font_of_the_code() {
    let mut drawn = Drawn::new();
    drawn.window.with_app(|cx| cx.write_to_clipboard(ClipboardItem::new_string("ls\n".into())));
    let paste = if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-shift-v" };
    drawn.window.press(paste);
    let start = Instant::now();
    // The terminal is still empty, so these stand in the question.
    let glyphs = loop {
        drawn.window.settle();
        let glyphs = drawn.window.picture().glyphs;
        if glyphs.iter().any(|glyph| glyph.is_code) {
            break glyphs;
        }
        assert!(start.elapsed() < PATIENCE, "the question was never painted");
        // The terminal can refuse a paste when its thread has not answered in 200 ms.
        let text: String = glyphs.iter().map(|glyph| glyph.character).collect();
        if text.contains("It is busy. Paste again.") {
            drawn.window.click("Dismiss");
            drawn.window.press(paste);
        }
        thread::sleep(Duration::from_millis(5));
    };
    let code = glyphs.iter().filter(|glyph| glyph.is_code).map(|glyph| glyph.character);
    assert_eq!(code.collect::<String>(), "ls");
}

#[test]
fn a_program_chooses_how_its_text_looks() {
    let mut drawn = Drawn::new();
    let (plain, background) = drawn.colours(Default, Default);
    let (red, _) = drawn.colours(Numbered(1), Default);
    let (on_blue, blue) = drawn.colours(Default, Numbered(4));
    let shown =
        drawn.print("a\x1b[1mb\x1b[0;31mc\x1b[0;44mde\x1b[0;7mf\x1b[0;2mg\x1b[0;31;4mh i\x1b[0m名\x1b[44m界\x1b[0m");
    let look = |character| {
        let Glyph { colour, behind, is_bold, .. } = shown.letter(character);
        (number(colour.unwrap()), number(*behind), *is_bold)
    };
    assert_eq!(look('a'), (plain, background, false));
    assert_eq!(look('b'), (plain, background, true));
    assert_eq!(look('c'), (red, background, false));
    assert_eq!(look('d'), (on_blue, blue, false));
    assert_eq!(look('f'), (background, plain, false));
    assert!(look('g').0 != plain && look('g').1 == background);
    assert_near(&shown.boxes_in(blue), &[cells(0, 3, 2), cells(0, 12, 2)], "the backgrounds");
    let [line] = shown.boxes_in(red)[..] else { panic!("one line under all of it") };
    assert!(line.size.height == px(1.0) && line.top() > px(16.0) && line.bottom() < CELL.height, "{line:?}");
    assert!(is_near(
        Bounds { size: size(line.size.width, CELL.height), origin: point(line.left(), px(0.0)) },
        cells(0, 7, 3)
    ));

    let heart = drawn.print("\x1b[44m❤️\x1b[0m");
    assert_near(&heart.boxes_in(blue), &[cells(0, 0, 1)], "the variation selector takes no extra cell in output");
}

#[test]
fn the_cursor_is_where_the_program_wants_it() {
    let mut drawn = Drawn::new();
    let (caret, (letters, background)) = (drawn.caret(), drawn.colours(Default, Default));
    let shown = drawn.print("abc\x1b[1;2H");
    assert_near(&shown.boxes_in(caret), &[cells(0, 1, 1)], "a block");
    let colours: Vec<_> = shown.glyphs.iter().map(|glyph| (glyph.character, number(glyph.colour.unwrap()))).collect();
    assert!(colours.contains(&('b', background)), "what is below can be read");
    assert!(colours.contains(&('a', letters)) && !colours.contains(&('a', background)));
    assert_near(&drawn.print("a名\x1b[1;2H").boxes_in(caret), &[cells(0, 1, 2)], "on a wide character");
    assert_near(&drawn.print("a\x1b[3;9H").boxes_in(caret), &[cells(2, 8, 1)], "on nothing");
    let [line] = drawn.print("\x1b[6 q\x1b[2;3H").boxes_in(caret)[..] else { panic!("one line") };
    assert!(is_near(line, Bounds::new(cells(1, 2, 1).origin, size(px(2.0), CELL.height))), "{line:?}");
    let [line] = drawn.print("\x1b[4 q\x1b[2;3H").boxes_in(caret)[..] else { panic!("one line") };
    let below = point(cells(1, 2, 1).left(), cells(1, 2, 1).bottom() - px(2.0));
    assert!(is_near(line, Bounds::new(below, size(CELL.width, px(2.0)))), "{line:?}");
    assert_near(&drawn.print("\x1b[?25l").boxes_in(caret), &[], "hidden");

    drawn.window.press("alt-1");
    for shape in [2, 4, 6] {
        let frame = drawn.print(&format!("\x1b[?25h\x1b[{shape} qa")).boxes_in(caret);
        let whole = frame.iter().copied().reduce(|one, other| one.union(&other)).unwrap();
        assert_near(&[whole], &[cells(0, 1, 1)], "the keyboard is elsewhere");
        assert!(!frame.iter().any(|line| line.contains(&whole.center())), "only a frame: {frame:?}");
    }
    drawn.window.fake.send(Event::TerminalEnded { id: drawn.id, code: Some(0), reason: String::new() });
    drawn.window.settle();
    let left = drawn.window.picture().places;
    assert!(!left.iter().any(|(_, colour)| number(*colour) == caret), "nothing can be typed any more");
}

/// The user sees what the input method has made so far, where it will go. The program knows nothing of it.
#[test]
fn what_is_composed_is_drawn_at_the_cursor_with_a_line_below() {
    let mut drawn = Drawn::new();
    let (caret, (letters, background)) = (drawn.caret(), drawn.colours(Default, Default));
    let line = |column, count| {
        let start = cells(0, column, count).bottom_left() - point(px(0.0), px(4.0));
        Bounds::new(start, size(CELL.width * count as f32, px(1.0)))
    };
    // Many programs hide the cursor, and it is still the place.
    let shown = drawn.compose("nx名", "\x1b[?25l\x1b[41mabcdefgh\x1b[1;3H");
    for sign in [(0, 2, 'n'), (0, 3, 'x'), (0, 4, '名')] {
        assert!(shown.letters().contains(&sign), "{sign:?}");
    }
    let from_the_left = |colour| {
        let mut boxes = shown.boxes_in(colour);
        boxes.sort_by_key(|place| place.origin.x);
        boxes
    };
    assert_near(&from_the_left(letters), &[line(2, 1), line(3, 1), line(4, 2)], "the line");
    assert_near(&from_the_left(background), &[cells(0, 2, 1), cells(0, 3, 1), cells(0, 4, 2)], "nothing shows through");
    assert_near(&drawn.compose("n", "\x1b[?25h").boxes_in(caret), &[], "instead of the cursor");

    // At the end of the row, all of it can still be read. If it is longer than the row, its end can.
    let columns = drawn.window.fake.told(drawn.id).into_iter().rev().find_map(|action| match action {
        TerminalAction::Resize(size) => Some(usize::from(size.columns)),
        _ => None,
    });
    let columns = columns.unwrap();
    let end = format!("\x1b[1;{columns}H");
    let family = drawn.compose("👨‍👩‍👧‍👦", &end);
    assert_near(&family.boxes_in(background), &[cells(0, columns - 2, 2)], "only two cells are cleared");
    assert_near(&family.boxes_in(letters), &[line(columns - 2, 2)], "one line under the family");
    let mut shown = drawn.compose("名x", &end).letters();
    shown.sort();
    assert_eq!(shown, [(0, columns - 3, '名'), (0, columns - 1, 'x')]);
    let mut shown = drawn.compose(&("ab".to_string() + &"名".repeat(columns / 2)), &end).letters();
    shown.sort();
    assert_eq!((shown[0], shown.len()), ((0, 0, 'b'), 1 + columns / 2), "there are {columns} columns");
    assert_near(&drawn.compose("", "").boxes_in(caret), &[cells(0, 0, 1)], "nothing is composed any more");

    // The input method shows its list at the start of what is composed.
    let mut place_of = |text, sign| {
        drawn.compose(text, &format!("{sign}{end}"));
        let mut place = Bounds::default();
        drawn.window.with_workspace(|workspace, window, cx| {
            place = workspace.bounds_for_range(0..0, place, window, cx).unwrap();
        });
        let first = drawn.window.picture().glyphs.into_iter().find(|glyph| glyph.character == sign).unwrap().place;
        ((place.origin.x - first.x) / CELL.width).round() as usize
    };
    assert_eq!([place_of("", 'Q'), place_of("名x", 'Q')], [columns - 1, columns - 3]);
    let full_row = format!("👨‍👩‍👧‍👦{}", "x".repeat(columns - 2));
    assert_eq!(place_of(&full_row, 'Q'), 0, "the family still fits");
}

/// Lines and corners reach the edges of their cells, and go only to the sides where a neighbour goes on.
#[test]
fn lines_meet_those_in_the_next_cell() {
    let mut drawn = Drawn::new();
    let (colour, _) = drawn.colours(Default, Default);
    let figures = [["┌┬┐", "├┼┤", "└┴┘"], ["╷ ╷", "│ │", "╵ ╵"], ["╶─╴", "   ", "╶─╴"]];
    for figure in figures {
        let shown = drawn.print(&format!("\x1b[?25l{}", figure.join("\r\n")));
        assert_eq!(shown.letters(), [], "no font draws them");
        let lines = shown.boxes_in(colour);
        let reaches = |x: f32, y: f32| {
            let place = point(CELL.width * x, CELL.height * y);
            lines.iter().any(|line| line.dilate(px(0.3)).contains(&place))
        };
        let is_there = |row: usize, column: usize| figure[row].chars().nth(column) != Some(' ');
        for (row, column) in (0..3).flat_map(|row| (0..3).map(move |column| (row, column))) {
            let (x, y) = (column as f32 + 0.5, row as f32 + 0.5);
            let goes_down = row < 2 && is_there(row, column) && is_there(row + 1, column) && figure[1] != "   ";
            let goes_right = column < 2 && is_there(row, column) && is_there(row, column + 1);
            for near in [0.45, 0.49, 0.51, 0.55] {
                assert_eq!(reaches(x, y + near), goes_down, "{figure:?} below {row} {column}");
                assert_eq!(reaches(x + near, y), goes_right, "{figure:?} beside {row} {column}");
            }
            assert_eq!(reaches(x, y), is_there(row, column), "{figure:?} at {row} {column}");
        }
        assert!(!reaches(0.5, 0.05) && !reaches(0.05, 0.5), "{figure:?} has nothing outside");
    }
}

/// The signs that go up, down, left and right, by their names in Unicode: with a light, a heavy and a double line.
const SIDES: [[&str; 3]; 4] = [
    ["│└┕┘┙├┝┟┢┤┥┧┪┴┵┶┷┼┽┾┿╁╅╆╈╘╛╞╡╧╪╵╽", "┃┖┗┚┛┞┠┡┣┦┨┩┫┸┹┺┻╀╂╃╄╇╉╊╋╹╿", "║╙╚╜╝╟╠╢╣╨╩╫╬"],
    ["│┌┍┐┑├┝┞┡┤┥┦┩┬┭┮┯┼┽┾┿╀╃╄╇╒╕╞╡╤╪╷╿", "┃┎┏┒┓┟┠┢┣┧┨┪┫┰┱┲┳╁╂╅╆╈╉╊╋╻╽", "║╓╔╖╗╟╠╢╣╥╦╫╬"],
    ["─┐┒┘┚┤┦┧┨┬┮┰┲┴┶┸┺┼┾╀╁╂╄╆╊╖╜╢╥╨╫╴╼", "━┑┓┙┛┥┩┪┫┭┯┱┳┵┷┹┻┽┿╃╅╇╈╉╋╸╾", "═╕╗╛╝╡╣╤╦╧╩╪╬"],
    ["─┌┎└┖├┞┟┠┬┭┰┱┴┵┸┹┼┽╀╁╂╃╅╉╓╙╟╥╨╫╶╾", "━┍┏┕┗┝┡┢┣┮┯┲┳┶┷┺┻┾┿╄╆╇╈╊╋╺╼", "═╒╔╘╚╞╠╤╦╧╩╪╬"],
];

/// Every line reaches the side of its cell in the same places as the next sign goes on from there.
#[test]
fn lines_of_every_kind_go_on_in_the_next_cell() {
    let mut drawn = Drawn::new();
    let (colour, _) = drawn.colours(Default, Default);
    let round_or_not_whole = "┄┅┆┇┈┉┊┋╌╍╎╏╭╮╯╰╱╲╳";
    for sign in ('─'..='╿').filter(|sign| !round_or_not_whole.contains(*sign)) {
        let shown = drawn.print(&format!("\x1b[?25l\r\n {sign}"));
        assert_eq!(shown.letters(), [], "no font draws {sign}");
        let (lines, cell) = (shown.boxes_in(colour), cells(1, 1, 1));
        for (side, kinds) in SIDES.iter().enumerate() {
            // In half pixels from the middle, which is what this screen has.
            let is_painted = |across: i32| {
                let across = px(across as f32 / 2.0 + 0.25);
                let place = match side {
                    0 => point(cell.center().x + across, cell.top() + px(0.6)),
                    1 => point(cell.center().x + across, cell.bottom() - px(0.6)),
                    2 => point(cell.left() + px(0.6), cell.center().y + across),
                    _ => point(cell.right() - px(0.6), cell.center().y + across),
                };
                lines.iter().any(|line| line.contains(&place))
            };
            let across: Vec<_> = (-6..6).filter(|across| is_painted(*across)).collect();
            let first = across.first().copied().unwrap_or(0);
            let places: Vec<_> = across.iter().map(|place| place - first).collect();
            let expected: &[i32] = match kinds.iter().position(|kind| kind.contains(sign)) {
                None => &[],
                Some(0) => &[0, 1],
                Some(1) => &[0, 1, 2, 3],
                _ => &[0, 1, 4, 5],
            };
            assert_eq!(places, expected, "{sign} at side {side}");
        }
    }
}

/// The nine squares in the middle of a cell, each as large as a light line is thick. Two double lines leave their own middle free.
#[test]
fn double_lines_meet_in_the_middle() {
    let mut drawn = Drawn::new();
    let (colour, _) = drawn.colours(Default, Default);
    for (sign, middle) in [
        ('╔', ["###", "#  ", "# #"]),
        ('╝', ["# #", "  #", "###"]),
        ('╠', ["# #", "#  ", "# #"]),
        ('╦', ["###", "   ", "# #"]),
        ('╬', ["# #", "   ", "# #"]),
        ('╒', [" ##", " # ", " ##"]),
        ('╜', ["# #", "###", "   "]),
        ('╡', ["## ", " # ", "## "]),
        ('╤', ["###", "   ", "###"]),
        ('╥', ["   ", "###", "# #"]),
        ('╟', ["# #", "# #", "# #"]),
        ('╪', ["###", " # ", "###"]),
        ('╫', ["# #", "###", "# #"]),
        ('╆', [" # ", "###", "###"]),
    ] {
        let shown = drawn.print(&format!("\x1b[?25l\r\n {sign}"));
        let lines = shown.boxes_in(colour);
        // The middle of a cell can be half a pixel beside the middle of the line.
        let places = middle.map(|row| row.chars().map(|square| square == '#').collect::<Vec<_>>());
        let is_so = |x: f32, y: f32| {
            places.iter().zip([-1.0, 0.0, 1.0]).all(|(row, down)| {
                row.iter().zip([-1.0, 0.0, 1.0]).all(|(filled, right)| {
                    let place = cells(1, 1, 1).center() + point(px(right + x), px(down + y));
                    lines.iter().any(|line| line.contains(&place)) == *filled
                })
            })
        };
        assert!(
            [-0.25, 0.0, 0.25].into_iter().any(|x| [-0.25, 0.0, 0.25].into_iter().any(|y| is_so(x, y))),
            "{sign}: {lines:?}"
        );
    }
}

/// How many pixels a screen can have for each of ours.
const SCALES: [f32; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];

#[test]
fn lines_are_as_thick_in_every_column() {
    let mut drawn = Drawn::new();
    let (colour, _) = drawn.colours(Default, Default);
    for (scale, sign) in SCALES.into_iter().flat_map(|scale| "│┃║".chars().map(move |sign| (scale, sign))) {
        drawn.window.set_scale(scale);
        let lines = drawn.print(&format!("\x1b[?25l{}", sign.to_string().repeat(100))).boxes_in(colour);
        assert!(lines.len() >= 100, "{sign} at {scale}");
        let other = lines.iter().find(|line| (line.size.width - lines[0].size.width).abs() > px(0.1));
        assert_eq!(other, None, "{sign} at {scale} is not like {:?}", lines[0]);
    }
}

/// The square where two lines form a corner is filled, also for thick ones and wherever the pixels of the screen are.
#[test]
fn corners_are_whole() {
    let mut drawn = Drawn::new();
    let (colour, _) = drawn.colours(Default, Default);
    for (scale, sign) in SCALES.into_iter().flat_map(|scale| "┌┏╔┘┛╝".chars().map(move |sign| (scale, sign)))
    {
        drawn.window.set_scale(scale);
        let lines = drawn.print(&format!("\x1b[?25l\r\n {sign}")).boxes_in(colour);
        let whole = lines.iter().copied().reduce(|one, other| one.union(&other)).unwrap();
        let inside = point(px(0.1), px(0.1));
        let corner = if "┌┏╔".contains(sign) { whole.origin + inside } else { whole.bottom_right() - inside };
        assert!(lines.iter().any(|line| line.contains(&corner)), "{sign} at {scale}: {lines:?}");
    }
}

/// The gaps are as wide where two cells meet as inside one.
#[test]
fn a_line_of_dashes_goes_on_in_the_next_cell() {
    let mut drawn = Drawn::new();
    let (colour, _) = drawn.colours(Default, Default);
    for (sign, count) in "╌╍┄┅┈┉╎╏┆┇┊┋".chars().zip([2, 2, 3, 3, 4, 4].into_iter().cycle()) {
        let is_level = "╌╍┄┅┈┉".contains(sign);
        let shown = drawn.print(&format!("\x1b[?25l{sign}{}{sign}", if is_level { "" } else { "\x1b[2;1H" }));
        assert_eq!(shown.letters(), [], "no font draws {sign}");
        let dashes = shown.boxes_in(colour);
        assert_eq!(dashes.len(), 2 * count, "{sign}");
        for pair in dashes.windows(2) {
            let gap = if is_level { pair[1].left() - pair[0].right() } else { pair[1].top() - pair[0].bottom() };
            assert!(gap > px(0.0), "{sign}: {pair:?}");
        }
        let whole = if is_level { CELL.width } else { CELL.height };
        for (number, dash) in dashes.iter().enumerate() {
            let centre = if is_level { dash.center().x } else { dash.center().y };
            let expected = whole * ((number as f32 + 0.5) / count as f32);
            assert!((centre - expected).abs() < px(0.6), "{sign}: {dashes:?}");
        }
    }
}

#[test]
fn round_corners_go_to_two_sides() {
    let mut drawn = Drawn::new();
    for (corner, x, y) in [('╭', 1.0, 1.0), ('╮', 0.0, 1.0), ('╯', 0.0, 0.0), ('╰', 1.0, 0.0)] {
        let shown = drawn.print(&format!("\x1b[?25l\r\n {corner}"));
        let place = cells(1, 1, 1);
        let has = |x: f32, y: f32| {
            let end = place.origin + point(CELL.width * x, CELL.height * y);
            shown.corners.iter().any(|corner| (corner.x - end.x).abs() < px(1.1) && (corner.y - end.y).abs() < px(1.1))
        };
        assert!(has(x, 0.5) && has(0.5, y), "{corner} {:?}", shown.corners);
        // The curve starts one radius from the centre, on the side of the vertical stroke.
        let turn = (y - 0.5) * (CELL.width / CELL.height);
        assert!(has(0.5, 0.5 + turn) && !has(0.5, 0.5 - turn), "{corner} {:?}", shown.corners);
        assert!(!has(1.0 - x, 0.5) && !has(0.5, 1.0 - y), "{corner} {:?}", shown.corners);
        assert_eq!(shown.letters(), []);
    }
    for (diagonal, ends) in [('╱', [[0.0, 1.0], [1.0, 0.0]]), ('╲', [[0.0, 0.0], [1.0, 1.0]])] {
        for sign in [diagonal, '╳'] {
            let shown = drawn.print(&format!("\x1b[?25l\r\n {sign}"));
            for [x, y] in ends {
                let end = cells(1, 1, 1).origin + point(CELL.width * x, CELL.height * y);
                let is_near = |corner: &Point<Pixels>| (corner.x - end.x).abs() + (corner.y - end.y).abs() < px(1.5);
                assert!(shown.corners.iter().any(is_near), "{sign} {:?}", shown.corners);
            }
            assert_eq!(shown.letters(), []);
        }
    }
}

#[test]
fn blocks_fill_their_part_of_the_cell() {
    let mut drawn = Drawn::new();
    let (colour, _) = drawn.colours(Default, Default);
    let (left, right, upper, lower) = ([0, 4], [4, 8], [0, 4], [4, 8]);
    let quarter = |[left, right]: [usize; 2], [top, bottom]: [usize; 2]| [left, top, right, bottom];
    let [one, two, three, four] =
        [quarter(left, upper), quarter(right, upper), quarter(left, lower), quarter(right, lower)];
    let mut blocks: Vec<(char, Vec<[usize; 4]>)> = vec![
        ('▀', vec![[0, 0, 8, 4]]),
        ('▐', vec![[4, 0, 8, 8]]),
        ('▔', vec![[0, 0, 8, 1]]),
        ('▕', vec![[7, 0, 8, 8]]),
        ('▖', vec![three]),
        ('▗', vec![four]),
        ('▘', vec![one]),
        ('▙', vec![one, three, four]),
        ('▚', vec![one, four]),
        ('▛', vec![one, two, three]),
        ('▜', vec![one, two, four]),
        ('▝', vec![two]),
        ('▞', vec![two, three]),
        ('▟', vec![two, three, four]),
    ];
    blocks.extend("▁▂▃▄▅▆▇█".chars().zip(1..).map(|(block, eighths)| (block, vec![[0, 8 - eighths, 8, 8]])));
    blocks.extend("▏▎▍▌▋▊▉".chars().zip(1..).map(|(block, eighths)| (block, vec![[0, 0, eighths, 8]])));
    for (block, parts) in blocks {
        let shown = drawn.print(&format!("\x1b[?25l\r\n  {block}"));
        let parts: Vec<_> = parts.into_iter().map(|part| part_of(1, 2, part)).collect();
        assert_near(&shown.boxes_in(colour), &parts, &block.to_string());
        assert_eq!(shown.letters(), [], "{block}");
    }
    let shades = drawn.print("\x1b[?25l░▒▓").boxes;
    let strengths: Vec<_> =
        shades.iter().map(|(.., strength)| (strength * 100.0).round()).filter(|a| *a < 100.0).collect();
    assert_eq!(strengths, [25.0, 50.0, 75.0]);
}

/// Without this, a font without these signs would show a box. Each arrow has its point at one side and two corners at the other,
/// which are at a whole pixel if it is filled: else a thin line would be between the arrow and the box beside it.
#[test]
fn a_prompt_can_have_arrows() {
    let mut drawn = Drawn::new();
    let (_, panel) = drawn.colours(Default, Numbered(0));
    for (arrow, tip, base) in
        [('\u{e0b0}', 1.0, 0.0), ('\u{e0b1}', 1.0, 0.0), ('\u{e0b2}', 0.0, 1.0), ('\u{e0b3}', 0.0, 1.0)]
    {
        let shown = drawn.print(&format!("\x1b[?25l\r\n\x1b[30;44m {arrow}"));
        let is_at = |x: f32, y: f32| {
            let place = cells(1, 1, 1).origin + point(CELL.width * x, CELL.height * y);
            shown
                .corners
                .iter()
                .any(|corner| (corner.x - place.x).abs() < px(1.5) && (corner.y - place.y).abs() < px(1.5))
        };
        assert!(is_at(tip, 0.5) && is_at(base, 0.0) && is_at(base, 1.0), "{arrow:?} {:?}", shown.corners);
        assert!(!is_at(base, 0.5), "{arrow:?} {:?}", shown.corners);
        let mut at_base = shown.corners.iter().filter(|corner| (corner.x - CELL.width * (1.0 + base)).abs() < px(1.5));
        let is_edge = "\u{e0b1}\u{e0b3}".contains(arrow);
        let is_whole = |corner: &Point<Pixels>| corner.x == (corner.x * 2.0).round() / 2.0;
        assert!(is_edge || at_base.all(is_whole), "{arrow:?} {:?}", shown.corners);
        assert_eq!(number(shown.letter(ICON).colour.unwrap()), panel, "as a black background would be");
    }
}

#[test]
fn the_scrollbar_and_the_way_back_can_be_seen_in_every_theme() {
    for choice in all_themes() {
        let mut drawn = Drawn::new();
        drawn.window.with_app(|cx| ui::choose(choice, cx));
        drawn.window.fake.send(Event::TerminalOutput { id: drawn.id, bytes: "\r\n".repeat(99).into() });
        drawn.print("Ø");
        // Between the text and the edge of the window, which is 1200 pixels wide.
        let is_bar = |(place, _): &&(Bounds<Pixels>, _)| place.left() >= px(1190.0) && place.right() <= px(1196.0);
        let ends = |picture: &Picture| {
            let bar = || picture.places.iter().filter(is_bar).map(|(place, _)| place);
            (bar().map(|place| place.top()).min().unwrap(), bar().map(|place| place.bottom()).max().unwrap())
        };
        let picture = drawn.window.picture();
        let (top, bottom) = ends(&picture);
        assert!(bottom - top >= px(23.9), "it is large enough to be grabbed");
        let sign = picture.glyphs.iter().find(|glyph| glyph.character == 'Ø').unwrap();
        let (_, bar) = picture.places.iter().find(is_bar).expect("there are older rows");
        assert!(contrast(*bar, sign.behind) >= 3.0, "{choice:?}");
        let delta = ScrollDelta::Lines(point(0.0, 3.0));
        drawn.window.send(ScrollEvent { position: sign.place, delta, ..ScrollEvent::default() });
        let start = Instant::now();
        loop {
            drawn.window.settle();
            let picture = drawn.window.picture();
            let letters: String =
                picture.glyphs.iter().filter(|glyph| !glyph.is_code).map(|glyph| glyph.character).collect();
            if letters.contains("Latest") {
                assert!(ends(&picture).0 < top, "the bar goes up");
                break;
            }
            assert!(start.elapsed() < PATIENCE, "there is no button in the font of the window: {letters}");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Whatever colours the program has chosen.
#[test]
fn what_is_selected_can_be_read_in_every_theme() {
    for choice in all_themes() {
        let mut drawn = Drawn::new();
        drawn.window.with_app(|cx| ui::choose(choice, cx));
        drawn.print("\x1b[31;44mØ\x1b[0mÆ");
        let signs = |drawn: &mut Drawn| {
            drawn.window.settle();
            let glyphs = drawn.window.picture().glyphs.into_iter();
            glyphs.filter(|glyph| "ØÆ".contains(glyph.character)).collect::<Vec<_>>()
        };
        let before = signs(&mut drawn);
        let position = before[0].place + point(px(2.0), px(2.0));
        drawn.window.send(MouseDownEvent { position, click_count: 3, ..MouseDownEvent::default() });
        let start = Instant::now();
        while signs(&mut drawn)[1].behind == before[1].behind {
            assert!(start.elapsed() < PATIENCE, "the selection was never painted");
            thread::sleep(Duration::from_millis(5));
        }
        for sign in signs(&mut drawn) {
            let contrasts = (contrast(sign.colour.unwrap(), sign.behind), contrast(before[1].behind, sign.behind));
            assert!(contrasts.0 >= 4.5 && contrasts.1 > 1.3, "{contrasts:?} for {sign:?} in {choice:?}");
        }
    }
}

#[test]
fn another_theme_colours_what_is_there_and_what_programs_ask_for() {
    let mut drawn = Drawn::new();
    let before = drawn.print("\x1b[31ma").letter('a').colour;
    drawn.window.with_app(|cx| ui::choose(Choice { theme: ThemeName::Paper, mode: Mode::Light }, cx));
    drawn.window.settle();
    let (red, white) = drawn.colours(Numbered(1), Default);
    let glyphs =
        drawn.window.picture().glyphs.into_iter().filter(|glyph| glyph.character == 'a' && glyph.colour != before);
    let colours: Vec<_> = glyphs.map(|glyph| (number(glyph.colour.unwrap()), number(glyph.behind))).collect();
    assert!(colours.contains(&(red, white)), "{colours:x?}");

    drawn.print("\x1b]11;?\x07");
    let told = drawn.window.fake.told(drawn.id);
    assert!(told.contains(&background_answer(white)), "{told:?}");
}

fn background_answer(colour: u32) -> TerminalAction {
    let [red, green, blue] = [colour >> 16, colour >> 8, colour].map(|part| format!("{0:02x}{0:02x}", part as u8));
    TerminalAction::Answer(format!("\x1b]11;rgb:{red}/{green}/{blue}\x07").into())
}

#[test]
fn even_hidden_terminals_answer_with_the_new_background() {
    let (mut story, first) = Story::with_shell();
    story.screen.press_exactly("ctrl-shift-t");
    let second = story.answer(started());
    assert_ne!(first, second);
    story.screen.press("alt-7");
    assert!(!story.sees("lower panel"));
    for mode in [Mode::Dark, Mode::Light] {
        let background = story.screen.cx.update(|_, cx| {
            ui::choose(Choice { theme: ThemeName::Paper, mode }, cx);
            cell_colours(Default, Default, false, false, false, cx).1
        });
        for id in [first, second] {
            story.print(id, "\x1b]11;?\x07");
            let told = story.fake.told(id);
            assert!(told.contains(&background_answer(background)), "{mode:?} {id}: {told:?}");
        }
    }
}
