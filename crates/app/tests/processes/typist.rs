//! Someone who types and saves without end, in the real workspace with the real `connect`. Only the screen is not real: it is the one
//! that GPUI has for tests.
//!
//! The typist presses 0 to 9 again and again. So any text that comes back later says whether something is missing or damaged.

#[path = "../../../ui/tests/workspace/screen.rs"]
#[allow(dead_code, reason = "the tests of `ui` need more of it")]
pub mod screen;

use crate::{PATIENCE, roles};
use screen::Screen;
use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, thread};

/// The file in the current folder that the typist works on. What superedit keeps for a crash is beside that folder.
pub const FILE: &str = "digits.txt";

/// How long after a key its digit must be safe from a crash, while the disk works. The machines in CI are shared.
fn promise() -> Duration {
    Duration::from_millis(if env::var_os("CI").is_some() { 100 } else { 50 })
}

/// How many digits a text has. Panics if they are not the ones that the typist typed.
pub fn count(text: &str) -> usize {
    assert_eq!(text, (0..text.len()).map(digit).collect::<String>());
    text.len()
}

/// The key that the typist presses after so many others.
fn digit(count: usize) -> String {
    (count % 10).to_string()
}

/// Goes on from the text that is there, and tells the test how many digits must be safe by now. When the input ends, the typist saves
/// and closes the window at once, without waiting for the save.
pub fn typist() {
    let mut test = roles::report("interface");
    let folder = env::current_dir().unwrap();
    let mut screen = Screen::open(superedit::connect, &folder.with_file_name("state"), folder.to_str().unwrap());
    // The messages come from other threads, which the test screen does not expect.
    screen.cx.executor().allow_parking();
    if screen.sees("button:Do not trust") {
        screen.click("button:Do not trust");
    }
    if screen.texts().is_empty() {
        until(&mut screen, |screen| screen.sees(&format!("tree:{FILE}")));
        screen.double_click(&format!("tree:{FILE}"));
        until(&mut screen, |screen| !screen.texts().is_empty());
    }

    let is_done = Arc::new(AtomicBool::new(false));
    let input_ended = Arc::clone(&is_done);
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        input_ended.store(true, Ordering::Relaxed);
    });
    let mut typed = count(&screen.text());
    writeln!(test, "{typed}").unwrap();
    let mut type_one = |screen: &mut Screen| {
        screen.press("ctrl-end").type_text(&digit(typed));
        typed += 1;
        assert_eq!(count(&screen.text()), typed);
        typed
    };
    let mut on_screen = VecDeque::new();
    while !is_done.load(Ordering::Relaxed) {
        let typed = type_one(&mut screen);
        on_screen.push_back((typed, Instant::now()));
        while let Some((safe, _)) = on_screen.pop_front_if(|(_, since)| since.elapsed() > promise()) {
            writeln!(test, "{safe}").unwrap();
        }
        if typed.is_multiple_of(3) {
            save(&mut screen);
        }
        pass_time(&mut screen);
    }
    // A question that is still to come would stop the closing. After a save that worked, none can come.
    save(&mut screen);
    until(&mut screen, |screen| {
        // Not every time, because superedit does not ask while one save follows the other.
        if screen.sees("button:Choose") {
            save(screen);
        }
        !["●", "changed on disk"].iter().any(|mark| screen.sees(&format!("{mark}:{FILE}")))
    });
    let typed = type_one(&mut screen);
    screen.press("ctrl-s");
    // The window closes at once, or by itself after the save.
    if screen.cx.simulate_close() {
        screen.cx.update(|window, _| window.remove_window());
    }
    until(&mut screen, |screen| !screen.is_open());
    superedit::finish_cleanup();
    // Only now, so the test also fails if something above went wrong after the save.
    writeln!(test, "{typed}").unwrap();
}

/// If the last window died before it heard that its save had worked, superedit asks which text is right.
fn save(screen: &mut Screen) {
    screen.press("ctrl-s");
    for answer in ["button:Choose", "button:Save mine"] {
        if screen.sees(answer) {
            screen.click(answer);
        }
    }
}

#[track_caller]
pub fn until(screen: &mut Screen, is_so: impl Fn(&mut Screen) -> bool) {
    let start = Instant::now();
    while !is_so(screen) {
        assert!(start.elapsed() < PATIENCE, "the typist waited for nothing");
        pass_time(screen);
    }
}

/// The clock of the test screen only moves when it is told to.
fn pass_time(screen: &mut Screen) {
    thread::sleep(Duration::from_millis(5));
    screen.wait(5);
}
