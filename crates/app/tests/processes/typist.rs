//! Someone who types and saves without end, in the real workspace with the real `connect`. Only the screen is not real: it is the one
//! that GPUI has for tests.
//!
//! The typist presses 0 to 9 again and again. So any text that comes back later says whether something is missing or damaged.

#[path = "../../../ui/tests/workspace/screen.rs"]
#[allow(dead_code, reason = "the tests of `ui` need more of it")]
mod screen;

use crate::{PATIENCE, roles};
use screen::Screen;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, thread};

/// The file in the current folder that the typist works on. What superedit keeps for a crash is beside that folder.
pub const FILE: &str = "digits.txt";

/// How many digits a text has. Panics if they are not the ones that the typist typed.
pub fn count(text: &str) -> usize {
    assert_eq!(text, (0..text.len()).map(digit).collect::<String>());
    text.len()
}

/// The key that the typist presses after so many others.
fn digit(count: usize) -> String {
    (count % 10).to_string()
}

/// Goes on from the text that is there, and tells the test how many digits are on the screen. When the input ends, the typist saves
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
        screen.click(&format!("tree:{FILE}"));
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
    while !is_done.load(Ordering::Relaxed) {
        screen.press("ctrl-end").type_text(&digit(typed));
        typed += 1;
        assert_eq!(count(&screen.text()), typed);
        writeln!(test, "{typed}").unwrap();
        if typed.is_multiple_of(3) {
            save(&mut screen);
        }
        pass_time(&mut screen);
    }
    save(&mut screen);
    close(&mut screen);
    until(&mut screen, |screen| {
        // The answer to an earlier save can still bring up the question, and that stops the closing.
        if screen.is_open() && answer_question(screen) {
            close(screen);
        }
        !screen.is_open()
    });
    writeln!(test, "{typed}").unwrap();
    superedit::finish_cleanup();
}

fn save(screen: &mut Screen) {
    screen.press("ctrl-s");
    answer_question(screen);
}

/// If the last window died before it heard that its save had worked, superedit asks which text is right.
fn answer_question(screen: &mut Screen) -> bool {
    if screen.sees("button:Choose") {
        screen.click("button:Choose");
    }
    let is_asked = screen.sees("button:Save mine");
    if is_asked {
        screen.click("button:Save mine");
    }
    is_asked
}

/// The window closes at once, or by itself after the save.
fn close(screen: &mut Screen) {
    if screen.cx.simulate_close() {
        screen.cx.update(|window, _| window.remove_window());
    }
}

fn until(screen: &mut Screen, is_so: impl Fn(&mut Screen) -> bool) {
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
