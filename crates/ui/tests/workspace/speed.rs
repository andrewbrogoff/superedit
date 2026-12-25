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

use crate::fake::{FOLDER, Fake};
use crate::screen::{Screen, empty_folder};
use gpui::{AnyWindowHandle, HeadlessAppContext, Keystroke, px, size};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ui::Workspace;

/// Most screens show 60 pictures in a second, which leaves this long for each.
const FRAME: Duration = Duration::from_millis(16);

/// What no key may exceed in a document of 100,000 lines.
const LONGEST: Duration = Duration::from_millis(100);

/// Types and saves many times. Returns the time that 95% of the keys did not exceed, from the key press to the finished drawing, and
/// the longest one. If `is_stuck`, the disk takes nothing of the journals all the while.
fn measure(name: &str, text: &str, is_stuck: bool) -> (Duration, Duration) {
    let fake = Fake::with_files(&[("big.rs", text)]);
    let state_dir = empty_folder("speed");
    // Answers the question about trust. A release build has no names to click on.
    Screen::open(fake.connect(), &state_dir, FOLDER).press_button();
    let platform = gpui_platform::current_platform(true);
    let mut cx = HeadlessAppContext::with_platform(platform.text_system(), Arc::new(()), || Ok(None));
    cx.update(ui::bind_keys);
    cx.update(|cx| ui::load_fonts(cx));
    let (connect, state) = (fake.connect(), state_dir.clone());
    let window = cx.open_window(size(px(1920.0), px(1200.0)), |window, cx| {
        gpui::AppContext::new(cx, |cx| {
            let mut workspace = Workspace::new(connect, state, window, cx);
            workspace.open_folder(Path::new(FOLDER), window, cx);
            workspace
        })
    });
    let window: AnyWindowHandle = window.unwrap().into();
    fake.work_with(|| cx.run_until_parked());
    // Keys go to what was drawn last.
    cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx)).unwrap();

    // Presses keys so fast that nothing is answered in between, and returns how long that takes.
    let mut press_all = |keys: &[&'static str]| {
        let start = Instant::now();
        for key in keys {
            let key = Keystroke::parse(key).unwrap();
            cx.update_window(window, |_, window, cx| {
                window.dispatch_keystroke(key, cx);
                window.draw(cx).clear(cx);
            })
            .unwrap();
        }
        let time = start.elapsed();
        cx.advance_clock(Duration::from_millis(60)); // Long enough for the text to be sent.
        fake.work_with(|| cx.run_until_parked());
        time
    };
    press_all(&["down"]);
    press_all(&["enter"]);
    press_all(&["ctrl-end"]);
    if is_stuck {
        press_all(&["/"]);
        crate::recovery::make_stuck(&state_dir);
        press_all(&["ctrl-s", "/"]);
        fake.state().received.clear(); // Only the saves from here on count.
    }
    // The first `x` after a save starts a journal, which writes the whole text. Saving copies the text twice.
    let rounds: Vec<_> = (0..20).map(|_| ["x", "y", "enter", "z", "ctrl-s"].map(|key| press_all(&[key]))).collect();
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
