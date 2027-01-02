//! How long typing takes in a document that is also written to a journal, sent to the backend and saved. And how long a save takes while
//! another program keeps the real backend busy.
//!
//! These need a quiet computer and a release build, so they only run when asked for:
//!
//! ```sh
//! cargo test --release -p ui --test workspace -- speed --ignored --nocapture --test-threads 1
//! ```
//!
//! The tests of the editor measure all other keys. A real writer thread would also turn each text into JSON, but beside the
//! interface and not in its way.

use crate::fake::{FOLDER, Fake, Repo, hunk, path};
use crate::real::{PATIENCE, Story};
use crate::screen::{Screen, empty_folder, on_this_system};
use crate::state_files::wait_for_file;
use gpui::{
    AnyWindowHandle, HeadlessAppContext, InputEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, point, px, size,
};
use protocol::{
    ChangeKind, DebugRequest, Diagnostic, Event, FileStatus, GitRequest, LineChange, MOST_SHOWN_LINES, Request,
    Response, Severity, Side, TestNews, TestOutcome, TestResult, TestRunner, TestScope, ToBackend,
};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{fs, iter, thread};
use text::Point;
use ui::Workspace;

/// Most screens show 60 pictures in a second, which leaves this long for each.
const FRAME: Duration = Duration::from_millis(16);

/// What no key may exceed in a document of 100,000 lines.
const LONGEST: Duration = Duration::from_millis(100);

/// Opens a large window with real letters and a trusted folder.
fn open(fake: &Fake, state_dir: &Path) -> (HeadlessAppContext, AnyWindowHandle) {
    // Trusts the folder. A release build has no names to click on.
    let mut screen = Screen::open(fake.connect(), state_dir, FOLDER);
    screen.press("tab").press_button();
    wait_for_file(&state_dir.join("trusted-folders.json"), "true"); // Otherwise the next window asks too, and that takes every key.
    let fonts = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), || Ok(None));
    cx.update(ui::bind_keys);
    cx.update(|cx| ui::load_fonts(fonts, cx));
    let connect = fake.connect();
    let window = cx.open_window(size(px(1920.0), px(1200.0)), |window, cx| {
        gpui::AppContext::new(cx, |cx| {
            let mut workspace = Workspace::new(connect, state_dir.into(), window, cx);
            workspace.open_folder(Path::new(FOLDER), window, cx);
            workspace
        })
    });
    let window: AnyWindowHandle = window.unwrap().into();
    fake.work_with(|| cx.run_until_parked());
    // Keys go to what was drawn last.
    cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
    (cx, window)
}

/// Presses keys so fast that nothing is answered in between, and returns how long that takes up to the finished drawing. On a Mac, it
/// presses those that do the same there.
fn time_of(keys: &[&str], fake: &Fake, (cx, window): &mut (HeadlessAppContext, AnyWindowHandle)) -> Duration {
    let keys: Vec<_> = keys.iter().map(|key| Keystroke::parse(on_this_system(key).leak()).unwrap()).collect();
    let start = Instant::now();
    for key in keys {
        cx.update_window(*window, |_, window, cx| {
            window.dispatch_keystroke(key, cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
    }
    let time = start.elapsed();
    cx.advance_clock(Duration::from_millis(60)); // Long enough for the text to be sent.
    fake.work_with(|| cx.run_until_parked());
    time
}

fn click_into_text((cx, window): &mut (HeadlessAppContext, AnyWindowHandle)) {
    let (position, button) = (point(px(1000.0), px(600.0)), MouseButton::Left);
    let click = MouseDownEvent { position, button, modifiers: Modifiers::none(), click_count: 1, first_mouse: false };
    cx.update_window(*window, |_, window, cx| window.dispatch_event(click.to_platform_input(), cx)).unwrap();
}

/// Types and saves many times. Returns the time that 95% of the keys did not exceed, and the longest one. If `is_stuck`, the disk takes
/// nothing of the journals all the while.
fn measure(name: &str, text: &str, is_stuck: bool) -> (Duration, Duration) {
    let fake = Fake::with_files(&[("big.rs", text)]);
    let state_dir = empty_folder("speed");
    let mut opened = open(&fake, &state_dir);
    let mut press = |keys: &[&str]| time_of(keys, &fake, &mut opened);
    press(&["down"]);
    press(&["enter"]);
    press(&["ctrl-end"]);
    if is_stuck {
        press(&["/"]);
        crate::recovery::make_stuck(&state_dir);
        press(&["ctrl-s", "/"]);
        fake.state().received.clear(); // Only the saves from here on count.
    }
    // The first `x` after a save starts a journal, which writes the whole text. Saving copies the text twice.
    let rounds: Vec<_> = (0..20).map(|_| ["x", "y", "enter", "z", "ctrl-s"].map(|key| press(&[key]))).collect();
    let saved = fake.read("big.rs").unwrap();
    assert!(fake.saves().len() == 20 && saved.matches("xy\nz").count() == 20, "{}", &saved[text.len()..]);
    for (index, what) in ["first letter", "second letter", "Enter", "third letter", "save"].iter().enumerate() {
        let mut times: Vec<_> = rounds.iter().map(|round| round[index]).collect();
        times.sort();
        println!("{name}, {what}: middle {:?}, slowest {:?}", times[10], times[19]);
    }
    let mut times = rounds.concat();
    times.sort();
    (times[times.len() * 95 / 100], times[times.len() - 1])
}

/// Types in 100,000 lines. The best of three rounds counts, because other programs can slow down any of them.
fn is_in_time(name: &str, is_stuck: bool) -> bool {
    let lines = include_str!("../../src/editor.rs").lines().cycle().take(100_000);
    let text: String = lines.flat_map(|line| [line, "\n"]).collect();
    (0..3).any(|_| {
        let (most, slowest) = measure(name, &text, is_stuck);
        println!("{name}: 95% within {most:?}, slowest {slowest:?}");
        most < FRAME && slowest < LONGEST
    })
}

#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_hundred_thousand_lines_are_typed_and_saved_in_time() {
    assert!(is_in_time("100,000 lines", false));
}

/// The time from a key in the box to the list that it leads to. All paths fit all these keys, and that is the most work.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_hundred_thousand_files_are_searched_in_time() {
    let name =
        |number| format!("packages/module-{}/source/components/é/IntersectionObserver{number}.test.tsx", number / 40);
    let paths: Vec<_> = (0..100_000).map(name).collect();
    let fake = Fake::with_files(&[("a", "")]);
    fake.state().disk.extend(paths.iter().map(|name| (path(name), String::new())));
    let mut opened = open(&fake, &empty_folder("speed"));
    time_of(&["ctrl-e"], &fake, &mut opened);
    let mut slowest = Duration::ZERO;
    for key in ["s", "\\", "c", "o", "m", "p", "é", "o", "b", "s", "e", "r", "v", "e", "r"] {
        let (cx, window) = &mut opened;
        let start = Instant::now();
        cx.update_window(*window, |_, window, cx| window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(*window, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        println!("{key}: {:?}", start.elapsed());
        slowest = slowest.max(start.elapsed());
    }
    time_of(&["enter"], &fake, &mut opened);
    let is_right = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { path: read, .. }, .. } if *read == path(&paths[0]));
    assert!(fake.state().received.iter().any(is_right), "the keys have not gone to the box");
    assert!(slowest < LONGEST, "{slowest:?}");
}

#[cfg(unix)]
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_hundred_thousand_lines_are_typed_in_time_while_the_disk_is_stuck() {
    assert!(is_in_time("100,000 lines, stuck disk", true));
}

#[test]
#[ignore = "needs a quiet computer and a release build"]
fn the_largest_document_stays_usable() {
    let line = "let a = \"b\";\n";
    let (most, _) = measure("8 MiB", &line.repeat((8 * 1024 * 1024 - 1000) / line.len()), false);
    assert!(most < 3 * FRAME, "{most:?}");
}

/// While the bar is open, each letter in the text or in the field starts a search in all of it.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn finding_text_holds_up_no_key_in_the_largest_document() {
    let line = "let a = \"b\";\n";
    let text = line.repeat((8 * 1024 * 1024 - 1000) / line.len());
    let fake = Fake::with_files(&[("big.txt", &text)]);
    let mut opened = open(&fake, &empty_folder("speed"));
    for key in ["down", "enter", "ctrl-f", "alt-x"] {
        time_of(&[key], &fake, &mut opened);
    }
    let mut check = |place: &str, keys: &[&str], is_edited: bool| {
        let mut times: Vec<_> = (0..10).flat_map(|_| keys).map(|key| time_of(&[key], &fake, &mut opened)).collect();
        times.sort();
        let (most, slowest) = (times[times.len() * 95 / 100], times[times.len() - 1]);
        println!("finding in 8 MiB, keys in the {place}: 95% within {most:?}, slowest {slowest:?}");
        assert!(most < FRAME && slowest < LONGEST);
        let (cx, window) = &mut opened;
        let workspace = window.downcast::<Workspace>().unwrap();
        let now = cx.update(|cx| workspace.read(cx).unwrap().editor().unwrap().read(cx).buffer().text());
        assert_eq!(now != text, is_edited, "the keys have gone elsewhere");
        click_into_text(&mut opened);
    };
    check("field", &["l", "e", "t", ".", "*", "f3", "shift-f3", "backspace", "backspace", "enter"], false);
    check("text", &["x", "y", "f3", "z", "backspace", "shift-f3"], true);
}

/// The scrollbar has a mark for each of them, wherever it is in the file.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn ten_thousand_problems_changes_and_finds_hold_up_no_key_in_a_million_lines() {
    let places = (0..1_000_000).step_by(100);
    let fake = Fake::with_files(&[("big.txt", &format!("{}y = 1\n", "x = 1\n".repeat(99)).repeat(places.len()))]);
    let changes = places.clone().map(|start| LineChange { start, added: 1, removed: 1 }).collect();
    fake.state().repo.get_or_insert_default().changed_lines.insert(path("big.txt"), changes);
    let mut opened = open(&fake, &empty_folder("speed"));
    for key in ["down", "enter"] {
        time_of(&[key], &fake, &mut opened);
    }
    let problem = |line| Diagnostic {
        start: Point { line, utf16: 0 },
        end: Point { line, utf16: 1 },
        severity: Severity::Warning,
        message: "x".into(),
        source: "ty".into(),
        code: None,
    };
    let (mut slow, rounds) = (Vec::new(), [&["pagedown", "pageup", "ctrl-end", "ctrl-home"][..], &["x", "enter"]]);
    for what in ["changes", "changes and problems", "changes, problems and finds"] {
        match what {
            "changes" => {}
            "changes and problems" => fake.send(Event::Diagnostics {
                unchecked_types: None,
                tool: "ty".into(),
                path: path("big.txt"),
                version: None,
                items: places.clone().map(problem).collect(),
            }),
            _ => {
                time_of(&["ctrl-f", "y"], &fake, &mut opened);
                click_into_text(&mut opened);
            }
        }
        fake.work_with(|| opened.0.run_until_parked());
        for keys in rounds {
            let mut times: Vec<_> = (0..20).flat_map(|_| keys).map(|key| time_of(&[key], &fake, &mut opened)).collect();
            times.sort();
            let (middle, most) = (times[times.len() / 2], times[times.len() * 95 / 100]);
            println!("{what}, {}: middle {middle:?}, 95% within {most:?}", keys.join(" "));
            if most > FRAME {
                slow.push((what, keys));
            }
        }
        time_of(&["ctrl-s"], &fake, &mut opened);
    }
    assert!(slow.is_empty(), "{slow:?}");
}

/// Another program has written the file anew, and every breakpoint looks for its line.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_file_with_breakpoints_is_read_again_in_time() {
    for (lines, marked) in [(100_000, 30), (10_000, 2000)] {
        let text = |start: &str| (0..lines).fold(start.to_owned(), |text, line| text + &format!("let a{line} = 1;\n"));
        let fake = Fake::with_files(&[("big.txt", &text("first\n"))]);
        let (mut cx, window) = open(&fake, &empty_folder("speed"));
        for key in ["down", "enter", "ctrl-end"] {
            let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
            cx.update_window(window, |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
            fake.work_with(|| cx.run_until_parked());
        }
        let toggle = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-f8" } else { "ctrl-f8" }).unwrap();
        let up = Keystroke::parse("up").unwrap();
        cx.update_window(window, |_, window, cx| {
            for key in [&up, &toggle].into_iter().cycle().take(2 * marked) {
                window.dispatch_keystroke(key.clone(), cx);
            }
        })
        .unwrap();
        fake.work_with(|| cx.run_until_parked());
        fake.write("big.txt", Some(&text("new\nfirst\n").replace("999 = 1", "999 = 2")));
        fake.look_for_changes();
        while fake.tell(false) {}
        cx.run_until_parked();
        fake.take_messages();
        while fake.do_file_work() {} // Its folder was read again too.
        while fake.tell(true) {}
        let start = Instant::now();
        cx.run_until_parked();
        let time = start.elapsed();
        let workspace = window.downcast::<Workspace>().unwrap();
        let (first, count) = cx.update(|cx| {
            let editor = workspace.read(cx).unwrap().editor().unwrap().read(cx);
            (editor.buffer().text().lines().next().unwrap().to_owned(), editor.breakpoints().len())
        });
        assert_eq!((first.as_str(), count), ("new", marked));
        println!("reading {lines} lines with {marked} breakpoints again: {time:?}");
        assert!(time < 4 * FRAME);
    }
}

/// The window takes in messages for at most 4 ms before it hears the user again. So a key can wait that long, and then for the drawing of
/// everything that came until then.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_program_that_prints_without_end_does_not_slow_typing_down() {
    let fake = Fake::with_files(&[("a.py", "print()\n")]);
    let (mut cx, window) = open(&fake, &empty_folder("speed"));
    let press = |key: &'static str, cx: &mut HeadlessAppContext| {
        let key = Keystroke::parse(key).unwrap();
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(key, cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
    };
    for key in ["down", "enter", if cfg!(target_os = "macos") { "ctrl-d" } else { "shift-f9" }] {
        press(key, &mut cx);
        fake.work_with(|| cx.run_until_parked());
    }
    fake.send(Event::DebugStarted { pid: None });
    fake.send_from_debugger(Ok(Response::Done));
    let line = "\u{1b}[32m2026-01-01\u{1b}[0m a line as programs print them, 80 signs long or a little more\n";
    let mut times = Vec::new();
    for _ in 0..60 {
        let start = Instant::now();
        // About 5 MB in a second.
        for _ in 0..60 {
            fake.send(Event::Output { text: line.repeat(50) });
        }
        cx.run_until_parked();
        let taken_in = start.elapsed();
        cx.background_executor().advance_clock(Duration::from_millis(60));
        let start = Instant::now();
        cx.run_until_parked();
        press("x", &mut cx);
        times.push((start.elapsed(), taken_in));
    }
    let workspace = window.downcast::<Workspace>().unwrap();
    let text = cx.update(|cx| workspace.read(cx).unwrap().editor().unwrap().read(cx).buffer().text());
    assert_eq!(text, "x".repeat(60) + "print()\n", "every key has arrived");
    for key in if cfg!(target_os = "macos") { ["cmd-5", "cmd-a", "cmd-c"] } else { ["alt-5->5", "ctrl-a", "ctrl-c"] } {
        press(key, &mut cx);
    }
    let shown = cx.update(|cx| cx.read_from_clipboard()).and_then(|item| item.text()).unwrap();
    assert!(shown.len() > 700_000 && shown.contains("\n2026-01-01 a line"), "{} bytes are shown", shown.len());
    times.sort();
    println!("a key during endless output: middle {:?}, slowest {:?}", times[30].0, times[59].0);
    println!("taking in 60 ms of output: {:?}", times.iter().map(|(_, taken_in)| taken_in).max().unwrap());
    assert!(times[57].0 + Duration::from_millis(4) < FRAME);
}

/// Each part of the results is drawn, and then a key goes to the text or to the list.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn twenty_thousand_results_do_not_slow_a_key_down() {
    let fake = Fake::with_files(&[("test_a.py", "pass\n")]);
    let mut opened = open(&fake, &empty_folder("speed"));
    for key in ["down", "enter", "alt-shift-f10"] {
        time_of(&[key], &fake, &mut opened);
    }
    fake.send(Event::DebugStarted { pid: None });
    fake.send_from_debugger(Ok(Response::TestsStarted { command: "python -m pytest".into() }));
    fake.send(Event::Tests(vec![TestNews::Found(20_000)]));
    let result = |number: usize| {
        let (group, name) = (path(&format!("tests/test_{}.py", number / 50)), format!("TestGroup::test_{number}"));
        let (outcome, message) = if number % 20 == 0 {
            (TestOutcome::Failed, "wrong\n".repeat(400))
        } else {
            (TestOutcome::Passed, String::new())
        };
        let place = Some((group.clone(), 7));
        TestNews::Result(TestResult {
            group,
            name,
            name_repaired: false,
            is_suite: false,
            around: Vec::new(),
            outcome,
            microseconds: 10,
            message,
            place,
        })
    };
    let mut measure = |what: &str, keys: &[&str], is_running: bool| {
        let mut times = Vec::new();
        for part in 0..40 {
            let news = is_running.then(|| (part * 500..(part + 1) * 500).map(result).collect());
            let start = Instant::now();
            news.into_iter().for_each(|news| fake.send(Event::Tests(news)));
            opened.0.run_until_parked();
            let taken_in = start.elapsed();
            times.push(taken_in + time_of(&[keys[part % keys.len()]], &fake, &mut opened));
        }
        times.sort();
        println!("20,000 results, {what}: middle {:?}, slowest {:?}", times[20], times[39]);
        assert!(times[37] < Duration::from_millis(10), "{times:?}");
    };
    measure("a letter while they come", &["x"], true);
    measure("a letter after that", &["y"], false);
    measure("going through the list", &["alt-4", "down", "down", "up", "escape"], false);
    for key in ["alt-4", "down", "enter"] {
        time_of(&[key], &fake, &mut opened);
    }
    let is_open = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { path: read, .. }, .. } if *read == path("tests/test_0.py"));
    assert!(fake.state().received.iter().any(is_open), "the keys have gone to the list");
}

fn node_lines(name: &str, count: u32) -> String {
    let tests = (0..count).map(|number| format!("{name}('test_{number}', () => {{}});\n"));
    iter::once("import test from 'node:test';\n".into()).chain(tests).collect::<String>()
}

fn scrolling_result(file: &str, number: u32) -> TestNews {
    let (name, line) = if file == "test_a.py" {
        (format!("test_{}[{}]", number / 2, number % 2), number / 2)
    } else {
        (format!("test_{number}"), number + 1) // The first line imports node:test.
    };
    let group = path(file);
    TestNews::Result(TestResult {
        place: Some((group.clone(), line)),
        group,
        name,
        name_repaired: false,
        is_suite: false,
        around: Vec::new(),
        outcome: TestOutcome::Passed,
        microseconds: 10,
        message: String::new(),
    })
}

/// The release build used for timing has no names on its buttons. Check the same sample in a test window.
#[test]
fn the_scrolling_test_matches_node_results_to_their_lines() {
    use crate::test_signs::{HERE, asked_of, ends};
    let (fake, mut screen) = crate::test_signs::open("test_a.js", &node_lines("test", 2));
    screen.press(HERE);
    asked_of(TestRunner::Node, &fake, &mut screen);
    ends(&fake, &mut screen, vec![scrolling_result("test_a.js", 1)]);
    assert!(screen.sees("button:test_1: passed. Run again") && screen.sees("button:Run test_0"));
}

/// Each line of the file is a test, in Python with two cases.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn the_signs_of_ten_thousand_tests_do_not_slow_scrolling_down() {
    let python = |name: &str| (0..10_000).map(|number| format!("def {name}_{number}(): pass\n")).collect::<String>();
    let mut without = Duration::ZERO;
    for (project, file, name, text) in [
        ("pytest.ini", "test_a.py", "help", python("help")),
        ("pytest.ini", "test_a.py", "test", python("test")),
        ("package.json", "test_a.js", "help", node_lines("help", 10_000)),
        ("package.json", "test_a.js", "test", node_lines("test", 10_000)),
    ] {
        let fake = Fake::with_files(&[(project, ""), (file, &text)]);
        let mut opened = open(&fake, &empty_folder("speed"));
        for key in ["down", "down", "enter", "alt-shift-f10"] {
            time_of(&[key], &fake, &mut opened);
        }
        let (runner, command, count) = if file == "test_a.py" {
            (TestRunner::Pytest, "python -m pytest", 20_000)
        } else {
            (TestRunner::Node, "node --test", 10_000)
        };
        assert_eq!(fake.debugging(), [DebugRequest::RunTests(runner, TestScope::All)]);
        fake.send(Event::DebugStarted { pid: None });
        fake.send_from_debugger(Ok(Response::TestsStarted { command: command.into() }));
        fake.send(Event::Tests(vec![TestNews::Found(count)]));
        for first in (0..count).step_by(500) {
            fake.send(Event::Tests((first..first + 500).map(|number| scrolling_result(file, number)).collect()));
            opened.0.run_until_parked();
        }
        fake.send(Event::Tests(vec![TestNews::End]));
        fake.send(Event::DebugEnded { exit: Some(0) });
        opened.0.run_until_parked();
        // To the end, where the most lines are above the view, and then up.
        let mut times: Vec<_> =
            (0..60).map(|step| time_of(&[if step == 0 { "ctrl-end" } else { "pageup" }], &fake, &mut opened)).collect();
        times.sort();
        println!("10,000 lines of {name} in {file}: middle {:?}, slowest {:?}", times[30], times[59]);
        assert!(times[57] < Duration::from_millis(10), "{times:?}");
        if name == "help" {
            without = times[30];
        } else {
            assert!(times[30] < without + Duration::from_millis(3), "{times:?}");
        }
    }
}

/// As many changes as are shown at all, each with one unchanged line below it.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn tens_of_thousands_of_changes_are_scrolled_in_time() {
    let changes = MOST_SHOWN_LINES as u32 / 3;
    let hunks = (0..changes).map(|number| hunk(number * 2, number * 2, "-let a = 1;\n+let a = 2;\n }"));
    let fake = Fake::with_files(&[("big.rs", &"let a = 2;\n}\n".repeat(changes as usize))]);
    let mut repo = Repo::default();
    *repo.hunks(&path("big.rs"), Side::Unstaged) = hunks.collect();
    repo.files = vec![FileStatus { path: path("big.rs"), staged: None, unstaged: Some(ChangeKind::Modified) }];
    fake.state().repo = Some(repo);
    let mut opened = open(&fake, &empty_folder("speed"));
    let mut press = |key: &str| time_of(&[key], &fake, &mut opened);
    for key in ["alt-0", "down", "down", "down"] {
        press(key);
    }
    let start = Instant::now();
    press("enter");
    println!("{changes} changes: opened in {:?}", start.elapsed());
    let mut slowest = Duration::ZERO;
    for key in ["f7", "pagedown", "down", "shift-down", "shift-f7", "pageup", "up"] {
        let mut times: Vec<_> = (0..20).map(|_| press(key)).collect();
        times.sort();
        println!("{changes} changes, {key}: middle {:?}, slowest {:?}", times[10], times[19]);
        slowest = slowest.max(times[18]);
    }
    // Only if all of this was really shown, a change can be staged.
    press("space");
    let is_staging = |message: &ToBackend| {
        matches!(message, ToBackend::Request { body: Request::Git(GitRequest::ApplyLines { .. }), .. })
    };
    assert!(fake.state().received.iter().any(is_staging));
    assert!(slowest < FRAME, "{slowest:?}");
}

/// Saves again and again while another program makes 12,000 files in the open folder. Returns the time that 95% of the saves did not
/// exceed, from the key until the window knows that the text is on the disk.
fn time_of_saves_beside_a_busy_program() -> Duration {
    let folder = empty_folder("project");
    fs::write(folder.join("a.txt"), "").unwrap();
    let mut story = Story::open(folder.clone(), empty_folder("state"), "Trust");
    story.screen.press("tab").press_button(); // A release build has no names to click on.
    story.until("the file is open", |screen| {
        screen.press("down enter").wait(100);
        !screen.texts().is_empty()
    });
    let maker = thread::spawn(move || {
        for number in 0..12_000 {
            fs::write(folder.join(format!("made-{number}")), "made").unwrap();
            if number % 100 == 0 {
                thread::sleep(Duration::from_millis(20)); // So that it takes a few seconds, as when packages are installed.
            }
        }
    });
    let mut times = Vec::new();
    while !maker.is_finished() {
        story.screen.type_text("x");
        let start = Instant::now();
        story.screen.press("ctrl-s");
        while story.screen.has_unsaved_text() {
            assert!(start.elapsed() < PATIENCE, "the text was not saved");
            story.screen.wait(1);
        }
        times.push(start.elapsed());
    }
    maker.join().unwrap();
    // The last Enter may have come when the file was open already.
    assert_eq!(story.read("a.txt").trim_start(), "x".repeat(times.len()));
    story.end();
    times.sort();
    println!(
        "{} saves beside a busy program: middle {:?}, slowest {:?}",
        times.len(),
        times[times.len() / 2],
        times[times.len() - 1]
    );
    times[times.len() * 95 / 100]
}

#[test]
#[ignore = "needs a quiet computer and a release build"]
fn saving_beside_a_program_that_makes_many_files_is_in_time() {
    let times: Vec<_> = (0..3).map(|_| time_of_saves_beside_a_busy_program()).collect();
    println!("saves beside a busy program: 95% within {times:?}");
    assert!(times.iter().any(|time| *time < Duration::from_millis(150)));
}
