//! How much memory a real window with a large file needs. The test window has only one thread, and what is lost between threads shows
//! only with real ones.
//!
//! This needs a screen, a release build and some minutes, so it only runs when asked for. Each test needs a process of its own, because
//! what one leaves behind would count for the next. The program gives itself the setting in the first line, see `MEMORY_SETTING` in `app`.
//!
//! ```sh
//! export GLIBC_TUNABLES=glibc.malloc.arena_max=256
//! cargo test --release -p ui --test workspace -- memory::typing_in_a_large_file_of_real_code --ignored --nocapture
//! cargo test --release -p ui --test workspace -- memory::typing_in_a_large_file_of_short_lines --ignored --nocapture
//! cargo test --release -p ui --test workspace -- memory::a_change_in_every_line --ignored --nocapture
//! cargo test --release -p ui --test workspace -- memory::forty_rests --ignored --nocapture
//! ```

use crate::fake::{FOLDER, Fake};
use crate::real::PATIENCE;
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use gpui::{AnyWindowHandle, App, AppContext, AsyncApp, Keystroke, WindowOptions};
use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};
use ui::{Editor, Syntax, Workspace};

/// What the window may need, in MB.
const MOST: usize = 250;

/// How many MB this process has written for itself, with what was swapped out.
///
/// What it has only read from the files of programs is left out. That counts as its own only while no other process uses the same files,
/// which changes the sum by up to 35 MB from one moment to the next.
fn memory() -> usize {
    let own = |line: &&str| line.starts_with("Private_Dirty:") || line.starts_with("Swap:");
    let sizes = fs::read_to_string("/proc/self/smaps_rollup").unwrap();
    let kilobytes =
        sizes.lines().filter(own).map(|line| line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap());
    kilobytes.sum::<usize>() / 1000
}

/// Lets the window and its other threads work.
async fn wait(milliseconds: u64, fake: &Fake, cx: &mut AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(milliseconds)).await;
    fake.work_with(|| {});
    fake.state().received.clear(); // The texts in there would count too.
}

fn press(key: &'static str, window: AnyWindowHandle, cx: &mut AsyncApp) {
    let key = Keystroke::parse(key).unwrap();
    cx.update_window(window, |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
}

/// Opens the only file, and waits for its colours.
async fn open_file(fake: &Fake, window: AnyWindowHandle, cx: &mut AsyncApp) {
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < PATIENCE, "the file has no colours");
        let workspace = window.downcast::<Workspace>().unwrap();
        let is_number = |editor: &Editor| editor.syntax(0..5)[4] == Syntax::Number;
        let read = |workspace: &Workspace, cx: &App| workspace.editor().map(|editor| is_number(editor.read(cx)));
        match workspace.read_with(cx, read).unwrap() {
            Some(true) => break,
            Some(false) => {}
            // The list of files comes after some time.
            None => ["down", "enter"].into_iter().for_each(|key| press(key, window, cx)),
        }
        wait(50, fake, cx).await;
    }
    println!("opened: {} MB", memory());
}

/// Types letters at both ends of the file and rests. Returns how much memory is needed then.
async fn type_and_rest(letters: usize, rest: u64, fake: &Fake, window: AnyWindowHandle, cx: &mut AsyncApp) -> usize {
    for place in ["ctrl-home", "ctrl-end"] {
        press(place, window, cx);
        for _ in 0..letters / 2 {
            press("x", window, cx);
            wait(20, fake, cx).await;
        }
    }
    wait(rest * 1000, fake, cx).await;
    let needed = memory();
    println!("after {letters} letters: {needed} MB");
    needed
}

/// Whether the promise holds.
async fn typing_needs_little(fake: Fake, window: AnyWindowHandle, cx: &mut AsyncApp) -> bool {
    open_file(&fake, window, cx).await;
    let first = type_and_rest(600, 30, &fake, window, cx).await;
    let again = type_and_rest(600, 30, &fake, window, cx).await;
    first <= MOST && again <= MOST && again <= first + first / 10
}

/// Shows a text in a real window, and tries whether something is right there.
fn check(text: &str, is_right: impl AsyncFnOnce(Fake, AnyWindowHandle, &mut AsyncApp) -> bool + 'static) {
    let state_dir = empty_folder("memory");
    let fake = Fake::with_files(&[("big.py", text)]);
    // Trusts the folder. A release build has no names to click on.
    Screen::open(fake.connect(), &state_dir, FOLDER).press("tab").press_button();
    wait_for_file(&state_dir.join("trusted-folders.json"), "true");
    let result = Rc::new(Cell::new(false));
    let found = result.clone();
    let platform = gpui_platform::current_platform(false);
    let fonts = platform.text_system();
    gpui::Application::with_platform(platform).run(move |cx| {
        ui::bind_keys(cx);
        ui::load_fonts(fonts, cx);
        let connect = fake.connect();
        let window = cx.open_window(WindowOptions::default(), move |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(connect, state_dir, window, cx);
                workspace.open_folder(Path::new(FOLDER), window, cx);
                workspace
            })
        });
        cx.spawn(async move |cx| {
            found.set(is_right(fake, window.await.unwrap().into(), cx).await);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    // Not before the window is closed: some graphics drivers crash if a panic takes it away.
    assert!(result.get());
}

/// 100,000 lines.
fn real_code() -> String {
    let code = [include_str!("../../../../ci/coverage.py"), include_str!("../../../../ci/picture.py")].concat();
    let lines = code.lines().cycle().take(100_000).flat_map(|line| [line, "\n"]);
    ["x = 1\n"].into_iter().chain(lines).collect()
}

/// Each rest starts a new thread for reading. What one of them leaves behind may show only after many.
#[test]
#[ignore = "needs a screen, a release build and to run alone"]
fn forty_rests_leave_nothing_behind() {
    check(&real_code(), async |fake, window, cx| {
        open_file(&fake, window, cx).await;
        for _ in 0..40 {
            if type_and_rest(40, 14, &fake, window, cx).await > MOST {
                return false;
            }
        }
        true
    });
}

#[test]
#[ignore = "needs a screen, a release build and to run alone"]
fn typing_in_a_large_file_of_real_code_needs_little_memory() {
    check(&real_code(), typing_needs_little);
}

#[test]
#[ignore = "needs a screen, a release build and to run alone"]
fn typing_in_a_large_file_of_short_lines_needs_little_memory() {
    check(&"x = 1\n".repeat(100_000), typing_needs_little);
}

/// So many edits at once are read without the old tree. What that tree has left behind must go too.
#[test]
#[ignore = "needs a screen, a release build and to run alone"]
fn a_change_in_every_line_leaves_nothing_behind() {
    check(&"x = 1\n".repeat(100_000), async |fake, window, cx| {
        open_file(&fake, window, cx).await;
        ["ctrl-a", "tab"].into_iter().for_each(|key| press(key, window, cx));
        wait(30_000, &fake, cx).await;
        let needed = memory();
        println!("after a change in every line: {needed} MB");
        let later = type_and_rest(2, 30, &fake, window, cx).await;
        needed.max(later) <= MOST && needed <= later + later / 10
    });
}
