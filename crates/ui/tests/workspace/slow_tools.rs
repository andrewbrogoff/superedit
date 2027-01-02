//! What the user sees and can do while a language server takes long to answer, or never does.

use crate::buttons::hears;
use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, point, px};
use protocol::{
    Base, Diagnostic, Event, Failure, FileEdits, LanguageAsk, Location, Request, Response, Severity, TextEdit,
    ToBackend, ToolState, UncheckedTypes,
};
use text::Point;

const RENAMING: &str = "notice:ty is still looking for the uses of one";
const REFORMATTING: &str = "notice:ruff is still reformatting a.py";
const DEFINING: &str = "notice:ty is still looking for the definition";
const LISTING: &str = "notice:rust-analyzer is still looking for the tests in a.rs";
const DOCUMENTING: &str = "notice:ty is still looking for the documentation";

fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", "one\none"), ("b.py", "two"), ("notes.txt", "notes")]);
    let mut screen = fake.open(&empty_folder("slow-tools"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    (fake, screen)
}

fn draw(screen: &mut Screen) {
    screen.workspace.update(&mut screen.cx, |_, cx| cx.notify());
}

fn rename(screen: &mut Screen) {
    screen.press("shift-f6").type_text("new").press("enter");
}

fn first_letter(insert: &str) -> TextEdit {
    let start = Point { line: 0, utf16: 0 };
    TextEdit { start, end: Point { utf16: 1, ..start }, insert: insert.into() }
}

fn renamed(version: u64) -> Result<Response, Failure> {
    let edits = vec![first_letter("ph")];
    let files = vec![FileEdits { path: path("a.py"), base: Base::Version(version), edits }];
    Ok(Response::Rename { files, warning: None })
}

/// The questions that the backend was asked and those that were cancelled, each by its number.
fn asked_and_cancelled(fake: &Fake) -> [Vec<u64>; 2] {
    fake.take_messages();
    let state = fake.state();
    let asked = state.received.iter().filter_map(|message| match message {
        ToBackend::Request { id, body: Request::Language { .. } } => Some(*id),
        _ => None,
    });
    let cancelled = state.received.iter().filter_map(|message| match message {
        ToBackend::Cancel { id } => Some(*id),
        _ => None,
    });
    [asked.collect(), cancelled.collect()]
}

/// The tools that were started again.
fn restarted(fake: &Fake) -> Vec<String> {
    fake.take_messages();
    let restart = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::RestartTool { name }, .. } => Some(name.clone()),
        _ => None,
    };
    fake.state().received.iter().filter_map(restart).collect()
}

#[test]
fn a_slow_rename_gets_a_line_after_two_seconds_and_can_be_cancelled() {
    let (fake, mut screen) = open();
    rename(&mut screen);
    assert!(!screen.wait(1_999).sees(RENAMING));
    assert!(screen.wait(1).sees(RENAMING) && screen.sees("work:Renaming one…"));
    screen.click("button:Cancel");
    assert!(!screen.sees(RENAMING) && !screen.sees("work:Renaming one…"));
    let [asked, cancelled] = asked_and_cancelled(&fake);
    assert_eq!((asked.len(), &cancelled), (1, &asked));

    // Some servers answer all the same. Nobody is told, because the user knows what they did.
    fake.answer(renamed(0), &mut screen);
    assert!(!screen.sees("button:Dismiss"));
    screen.shows("one\none");
    // The keyboard is still in the text, and the next question gets its answer.
    rename(&mut screen);
    fake.answer(renamed(0), &mut screen);
    screen.shows("phne\none");
    assert!(!screen.wait(2_000).sees(RENAMING));
    assert_eq!(asked_and_cancelled(&fake)[1], cancelled);
}

#[test]
fn escape_cancels_only_what_has_a_line() {
    let (fake, mut screen) = open();
    screen.press("ctrl-alt-l");
    rename(&mut screen);
    screen.wait(1_000).press("ctrl ctrl-down").press("escape");
    assert!(screen.wait(1_000).sees(RENAMING) && screen.sees(REFORMATTING), "that was for the second caret");
    screen.press("ctrl ctrl-up").press("escape"); // The lower one was left.
    assert!(!screen.sees(RENAMING) && !screen.sees(REFORMATTING));
    let [asked, cancelled] = asked_and_cancelled(&fake);
    assert_eq!(cancelled, asked);
    screen.type_text("+").shows("+one\n+one"); // Both carets are still there.
    screen.press("escape").type_text("-").shows("+-one\n+one");

    // In a field, the key is for the field.
    rename(&mut screen);
    screen.wait(2_000).press("ctrl-shift-f").press("escape");
    assert!(screen.sees(RENAMING));
}

#[test]
fn only_the_last_of_two_wishes_to_reformat_has_a_line() {
    let (fake, mut screen) = open();
    screen.press("ctrl-alt-l ctrl-alt-l").wait(2_000);
    let [asked, cancelled] = asked_and_cancelled(&fake);
    assert_eq!((asked.len(), &cancelled[..]), (2, &asked[..1]));
    screen.click("button:Cancel");
    assert!(!screen.sees(REFORMATTING));
    for _ in asked {
        fake.answer(Ok(Response::Edits(vec![first_letter("+")])), &mut screen);
    }
    screen.shows("one\none");
}

#[test]
fn a_definition_is_looked_for_only_while_the_user_waits() {
    for (does, is_wanted) in [("", true), ("right left", false), ("ctrl-b", true)] {
        let (fake, mut screen) = open();
        screen.press("ctrl-b").wait(2_000);
        assert!(screen.sees(DEFINING));
        if !does.is_empty() {
            screen.press(does);
        }
        let [asked, cancelled] = asked_and_cancelled(&fake);
        assert_eq!(cancelled.is_empty(), does.is_empty(), "{does}");
        assert_eq!(cancelled, asked[..cancelled.len()], "{does}");
        assert_eq!(screen.wait(2_000).sees(DEFINING), is_wanted, "{does}");
        let start = Point { line: 1, utf16: 1 };
        fake.answer_newest(
            Ok(Response::Locations(vec![Location { path: path("a.py"), start, end: start }])),
            &mut screen,
        );
        assert_eq!(screen.sees("caret:2:2"), is_wanted, "{does}");
        assert!(!screen.sees(DEFINING));
    }
}

/// The small window says it sooner. Escape closes that, and nobody waits any more.
#[test]
fn a_key_that_shows_documentation_gets_both_lines() {
    let (fake, mut screen) = open();
    screen.press("ctrl-q");
    assert!(screen.wait(1_999).sees("note:Asking ty…") && !screen.sees(DOCUMENTING));
    assert!(screen.wait(1).sees("note:Asking ty…") && screen.sees(DOCUMENTING));
    screen.press("escape");
    assert!(!screen.sees("popup") && !screen.sees(DOCUMENTING));
    let [asked, cancelled] = asked_and_cancelled(&fake);
    assert_eq!((asked.len(), cancelled), (1, asked));
}

/// The server need not look for what the mouse has only passed.
#[test]
fn the_mouse_gets_no_line_but_its_old_question_is_cancelled() {
    let (fake, mut screen) = open();
    let start = screen.cx.debug_bounds("text").unwrap().origin;
    let mut rest_on = |line: f32| {
        let place = start + point(px(7.8 * 5.5), px(22.0 * (line + 0.5))); // Behind the line numbers.
        screen.cx.simulate_mouse_move(place, None, Modifiers::none());
        screen.wait(3_000).sees("button:Cancel")
    };
    assert!(!rest_on(0.0));
    assert!(asked_and_cancelled(&fake)[1].is_empty());
    assert!(!rest_on(1.0));
    let [asked, cancelled] = asked_and_cancelled(&fake);
    assert_eq!((asked.len(), &cancelled[..]), (2, &asked[..1]));
}

/// The window is drawn again while the button is down.
#[test]
fn a_tool_that_is_too_slow_can_be_started_again() {
    type Ask = fn(&mut Screen);
    let questions: [(Ask, &str, &str); 4] = [
        (rename, RENAMING, "ty"),
        (|screen| _ = screen.press("ctrl-alt-l"), REFORMATTING, "ruff"),
        (|screen| _ = screen.press("ctrl-b"), DEFINING, "ty"),
        (|screen| _ = screen.press("ctrl-q"), DOCUMENTING, "ty"),
    ];
    for (ask, line, tool) in questions {
        let (fake, mut screen) = open();
        ask(&mut screen);
        assert!(screen.wait(2_000).sees(line));
        screen.click_during(&format!("button:Start {tool} again"), draw);
        assert!(!screen.sees(line));
        assert_eq!(restarted(&fake), [tool]);
        let [asked, cancelled] = asked_and_cancelled(&fake);
        assert_eq!((asked.len(), cancelled), (1, asked));
        fake.answer(Err(Failure::Failed("it was stopped".into())), &mut screen);
        assert!(!screen.sees("button:Dismiss") && !screen.sees("popup"));
    }
}

/// Then there is nothing to start again any more, and the small window must not wait for good.
#[test]
fn documentation_can_come_while_the_button_is_held_down() {
    let (fake, mut screen) = open();
    screen.press("ctrl-q");
    assert!(screen.wait(2_000).sees("note:Asking ty…"));
    screen.click_during("button:Start ty again", |screen| {
        fake.answer(Ok(Response::Documentation("about one".into())), screen);
    });
    assert!(!screen.sees(DOCUMENTING) && !screen.sees("note:Asking ty…"));
}

#[test]
fn a_line_goes_away_with_the_backend_or_the_tab() {
    let (fake, mut screen) = open();
    rename(&mut screen);
    assert!(screen.wait(2_000).sees(RENAMING));
    fake.end(&mut screen);
    assert!(!screen.sees(RENAMING) && !screen.sees("work:Renaming one…"));
    assert!(screen.sees("notice:one was not renamed, and nothing was changed: the backend ended"));

    screen.press("ctrl-alt-l").wait(2_000).press("ctrl-f4");
    assert!(!screen.sees(REFORMATTING));
    // No tool is asked about this file.
    screen.double_click("tree:notes.txt");
    fake.work(&mut screen);
    screen.press("ctrl-b");
    assert_eq!(fake.questions().last().unwrap().1, LanguageAsk::Definition);
    assert!(!screen.wait(2_000).sees("button:Cancel"));
}

/// The panel for tests says that it waits. Both ways out end the start of the tests and tell the server.
#[test]
fn a_test_that_waits_for_rust_analyzer_can_be_cancelled() {
    for cancels in [true, false] {
        let fake = Fake::with_files(&[("a.rs", "#[test]\nfn one() {}\n")]);
        let mut screen = fake.open(&empty_folder("slow-tests"));
        screen.double_click("tree:a.rs");
        fake.work(&mut screen);
        screen.click("button:Run one");
        fake.work(&mut screen);
        assert!(screen.wait(2_000).sees(LISTING) && screen.sees("why:Waiting for rust-analyzer… · one"));
        if cancels {
            screen.click("button:Cancel");
        } else {
            screen.press("ctrl-f2");
        }
        assert!(!screen.sees(LISTING) && !screen.sees("why:Waiting for rust-analyzer… · one"));
        assert!(!screen.sees("button:Dismiss"), "the user knows what they did");
        let [asked, cancelled] = asked_and_cancelled(&fake);
        assert_eq!((asked.len(), cancelled), (1, asked));
    }
}

/// A server can hang after it has found problems, and those stay in the list.
#[test]
fn the_keyboard_can_start_a_tool_again_from_the_list_of_problems() {
    let (fake, mut screen) = open();
    let [start, end] = [0, 3].map(|utf16| Point { line: 0, utf16 });
    let (severity, source, code) = (Severity::Error, "ty".into(), None);
    let items = vec![Diagnostic { start, end, severity, message: "wrong".into(), source, code }];
    fake.say(
        Event::Diagnostics { tool: "ty".into(), path: path("a.py"), version: Some(0), items, unchecked_types: None },
        &mut screen,
    );
    screen.press("alt-6 shift-tab").press_button();
    assert_eq!(restarted(&fake), ["ruff"]);
    screen.press("shift-tab").press_button();
    assert_eq!(restarted(&fake), ["ruff", "ty"]);
}

/// JavaScript has a button of its own above the list.
#[test]
fn the_smallest_window_has_room_for_the_buttons_of_the_problems() {
    let (_fake, mut screen) = open();
    screen.press("alt-6").cx.simulate_resize(ui::LEAST_SIZE);
    let last = screen.cx.debug_bounds("button:Start ruff again").unwrap();
    assert!(last.right() <= ui::LEAST_SIZE.width, "{last:?}");

    let fake = Fake::with_files(&[("a.js", "one")]);
    let mut screen = fake.open(&empty_folder("slow-types"));
    screen.double_click("tree:a.js");
    fake.work(&mut screen);
    let unchecked_types = Some(UncheckedTypes::Create(path("jsconfig.json")));
    let (tool, path) = ("tsc".into(), path("a.js"));
    fake.say(Event::Diagnostics { tool, path, version: Some(0), items: vec![], unchecked_types }, &mut screen);
    screen.press("alt-6").cx.simulate_resize(ui::LEAST_SIZE);
    let check = screen.cx.debug_bounds("button:Check types…").unwrap();
    assert!(check.right() <= ui::LEAST_SIZE.width, "{check:?}");
    screen.press("shift-tab shift-tab").press_button();
    assert_eq!(restarted(&fake), ["tsc"]);
    screen.press("tab").press_button();
    assert!(screen.sees("question:Add jsconfig.json?"));
}

#[test]
fn a_screen_reader_says_what_is_cancelled() {
    let (_fake, mut screen) = open();
    rename(&mut screen);
    screen.press("ctrl-alt-l").wait(2_000);
    let buttons = hears(&mut screen, "Button");
    for name in ["Cancel: ty is still looking for the uses of one", "Cancel: ruff is still reformatting a.py"] {
        assert!(buttons.iter().any(|button| button["label"] == name), "{name} is not in {buttons:?}");
    }
}

/// Otherwise the text would get it, and the next Enter too.
#[test]
fn the_keyboard_goes_from_one_cancelled_line_to_the_next() {
    // The button that closes the tab comes first, and then the two of each line.
    let tabs = "alt-1 tab tab";
    for (tabs, first, second) in [(tabs, RENAMING, REFORMATTING), (&format!("{tabs} tab tab"), REFORMATTING, RENAMING)]
    {
        let (_fake, mut screen) = open();
        rename(&mut screen);
        screen.press("ctrl-alt-l").wait(2_000).press(tabs);
        assert!(screen.sees(RENAMING) && screen.sees(REFORMATTING));
        screen.press_button();
        assert!(!screen.sees(first) && screen.sees(second));
        screen.press_button();
        assert!(!screen.sees(second));
        assert_eq!(screen.text(), "one\none");
    }
}

#[test]
fn the_tools_of_the_file_in_front_can_be_started_again_from_the_problems() {
    let (fake, mut screen) = open();
    let (ty, ruff) = ("button:Start ty again", "button:Start ruff again");
    screen.press("alt-6 escape");
    assert!(screen.sees(ty) && screen.sees(ruff));
    // Whoever has dismissed what was wrong wants to hear of it now.
    let stopped = ToolState::Stopped { last_error: "it crashed".into() };
    for tool in ["ty", "ruff"] {
        fake.say(Event::Tool { name: tool.into(), state: stopped.clone() }, &mut screen);
        screen.click("button:Dismiss");
    }
    screen.click(ruff);
    assert_eq!(restarted(&fake), ["ruff"]);
    assert!(screen.sees("notice:ruff: it crashed") && !screen.sees("notice:ty: it crashed"));
    screen.type_text("+").shows("+one\none"); // The keyboard stays in the text.

    screen.double_click("tree:notes.txt");
    fake.work(&mut screen);
    assert!(!screen.sees(ty) && !screen.sees(ruff));
}

#[test]
fn no_tool_can_be_started_again_without_trust() {
    let fake = Fake::with_files(&[("a.py", "one")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("slow-untrusted"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("alt-6");
    assert!(screen.sees("problems:0") && !screen.sees("button:Start ty again"));
}
