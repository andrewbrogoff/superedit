//! How long typing takes in a document that is also written to a journal, sent to the backend and saved.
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
use crate::screen::{Screen, empty_folder, on_this_system};
use gpui::{AnyWindowHandle, HeadlessAppContext, Keystroke, px, size};
use protocol::{ChangeKind, Event, FileStatus, GitRequest, MOST_SHOWN_LINES, Request, Response, Side, ToBackend};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ui::Workspace;

/// Most screens show 60 pictures in a second, which leaves this long for each.
const FRAME: Duration = Duration::from_millis(16);

/// Opens a large window with real letters and a trusted folder.
fn open(fake: &Fake) -> (HeadlessAppContext, AnyWindowHandle) {
    let state_dir = empty_folder("speed");
    // Trusts the folder. A release build has no names to click on.
    Screen::open(fake.connect(), &state_dir, FOLDER).press("tab").press_button();
    let platform = gpui_platform::current_platform(true);
    let mut cx = HeadlessAppContext::with_platform(platform.text_system(), Arc::new(()), || Ok(None));
    cx.update(ui::bind_keys);
    cx.update(|cx| ui::load_fonts(cx));
    let connect = fake.connect();
    let window = cx.open_window(size(px(1920.0), px(1200.0)), |window, cx| {
        gpui::AppContext::new(cx, |cx| {
            let mut workspace = Workspace::new(connect, state_dir, window, cx);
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

/// Returns how long it takes from the key press to the finished drawing. On a Mac, it presses the key that does the same there.
fn time_of(key: &str, fake: &Fake, (cx, window): &mut (HeadlessAppContext, AnyWindowHandle)) -> Duration {
    let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
    let start = Instant::now();
    cx.update_window(*window, |_, window, cx| {
        window.dispatch_keystroke(key, cx);
        window.draw(cx).clear(cx);
    })
    .unwrap();
    let time = start.elapsed();
    cx.advance_clock(Duration::from_millis(60)); // Long enough for the text to be sent.
    fake.work_with(|| cx.run_until_parked());
    time
}

/// Types and saves many times. Returns the time that 95% of the keys did not exceed.
fn measure(name: &str, text: &str) -> Duration {
    let fake = Fake::with_files(&[("big.rs", text)]);
    let mut opened = open(&fake);
    let mut press = |key| time_of(key, &fake, &mut opened);
    press("down");
    press("enter");
    press("ctrl-end");
    // The first `x` after a save starts a journal, which writes the whole text. Saving copies the text twice.
    let rounds: Vec<_> = (0..20).map(|_| ["x", "y", "enter", "z", "ctrl-s"].map(&mut press)).collect();
    let saved = fake.read("big.rs").unwrap();
    assert!(fake.saves().len() == 20 && saved.matches("xy\nz").count() == 20, "{}", &saved[text.len()..]);
    for (index, what) in ["first letter", "second letter", "Enter", "third letter", "save"].iter().enumerate() {
        let mut times: Vec<_> = rounds.iter().map(|round| round[index]).collect();
        times.sort();
        println!("{name}, {what}: middle {:?}, slowest {:?}", times[10], times[19]);
    }
    let mut times = rounds.concat();
    times.sort();
    times[times.len() * 95 / 100]
}

#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_hundred_thousand_lines_are_typed_and_saved_in_time() {
    let lines = include_str!("../../src/editor.rs").lines().cycle().take(100_000);
    assert!(measure("100,000 lines", &lines.flat_map(|line| [line, "\n"]).collect::<String>()) < FRAME);
}

#[test]
#[ignore = "needs a quiet computer and a release build"]
fn the_largest_document_stays_usable() {
    let line = "let a = \"b\";\n";
    let most = measure("8 MiB", &line.repeat((8 * 1024 * 1024 - 1000) / line.len()));
    assert!(most < 3 * FRAME, "{most:?}");
}

/// Another program has written the file anew, and every breakpoint looks for its line.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_file_with_breakpoints_is_read_again_in_time() {
    for (lines, marked) in [(100_000, 30), (10_000, 2000)] {
        let text = |start: &str| (0..lines).fold(start.to_owned(), |text, line| text + &format!("let a{line} = 1;\n"));
        let fake = Fake::with_files(&[("big.txt", &text("first\n"))]);
        let (mut cx, window) = open(&fake);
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
    let (mut cx, window) = open(&fake);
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
    let mut opened = open(&fake);
    let mut press = |key| time_of(key, &fake, &mut opened);
    for key in ["alt-0", "down", "down", "down"] {
        press(key);
    }
    let start = Instant::now();
    press("enter");
    println!("{changes} changes: opened in {:?}", start.elapsed());
    let mut slowest = Duration::ZERO;
    for key in ["f7", "pagedown", "down", "shift-f7", "pageup", "up"] {
        let mut times: Vec<_> = (0..20).map(|_| press(key)).collect();
        times.sort();
        println!("{changes} changes, {key}: middle {:?}, slowest {:?}", times[10], times[19]);
        slowest = slowest.max(times[18]);
    }
    // Only if all of this was really shown, a change can be staged.
    press("space");
    let is_staging = |message: &ToBackend| {
        matches!(message, ToBackend::Request { body: Request::Git(GitRequest::ApplyHunks { .. }), .. })
    };
    assert!(fake.state().received.iter().any(is_staging));
    assert!(slowest < FRAME, "{slowest:?}");
}
