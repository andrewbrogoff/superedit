//! How much memory a real window with a large file needs. The test window has only one thread, and what is lost between threads shows
//! only with real ones.
//!
//! This needs a screen, a release build and some minutes, so it only runs when asked for, and alone:
//!
//! ```sh
//! cargo test --release -p ui --test workspace -- memory --ignored --nocapture --test-threads 1
//! ```

use crate::fake::{FOLDER, Fake};
use crate::screen::{Screen, empty_folder};
use gpui::{AnyWindowHandle, AppContext, AsyncApp, Keystroke, WindowOptions};
use std::fs;
use std::path::Path;
use std::time::Duration;
use ui::{Editor, Syntax, Workspace};

/// What the window may need, in MB.
const MOST: usize = 250;

/// How many MB belong to this process alone, with what was swapped out.
fn memory() -> usize {
    let own = |line: &&str| line.starts_with("Private_") || line.starts_with("Swap:");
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

/// Opens the only file, types 600 letters into it and rests, twice, and returns how much memory is needed after each time.
async fn type_much(fake: Fake, window: AnyWindowHandle, cx: &mut AsyncApp) -> [usize; 2] {
    let is_coloured = |cx: &mut AsyncApp| {
        let workspace = window.downcast::<Workspace>().unwrap();
        let is_number = |editor: &Editor| editor.syntax(0..5)[4] == Syntax::Number;
        workspace.read_with(cx, |workspace, cx| workspace.editor().map(|editor| is_number(editor.read(cx)))).unwrap()
    };
    // The list of files comes after some time.
    while is_coloured(cx).is_none() {
        press("down", window, cx);
        press("enter", window, cx);
        wait(50, &fake, cx).await;
    }
    while is_coloured(cx) != Some(true) {
        wait(50, &fake, cx).await;
    }
    println!("opened: {} MB", memory());
    let mut needed = [0; 2];
    for needed in &mut needed {
        for place in ["ctrl-home", "ctrl-end"] {
            press(place, window, cx);
            for _ in 0..300 {
                press("x", window, cx);
                wait(20, &fake, cx).await;
            }
        }
        wait(30_000, &fake, cx).await;
        *needed = memory();
        println!("after 600 letters: {needed} MB");
    }
    needed
}

fn measure(text: &str) {
    let state_dir = empty_folder("memory");
    let fake = Fake::with_files(&[("big.py", text)]);
    // Trusts the folder. A release build has no names to click on.
    Screen::open(fake.connect(), &state_dir, FOLDER).press("tab").press_button();
    gpui_platform::application().run(move |cx| {
        ui::bind_keys(cx);
        ui::load_fonts(cx);
        let connect = fake.connect();
        let window = cx.open_window(WindowOptions::default(), move |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(connect, state_dir, window, cx);
                workspace.open_folder(Path::new(FOLDER), window, cx);
                workspace
            })
        });
        cx.spawn(async move |cx| {
            let [first, second] = type_much(fake, window.await.unwrap().into(), cx).await;
            assert!(first <= MOST && second <= first + first / 10);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

#[test]
#[ignore = "needs a screen, a release build and to run alone"]
fn typing_in_a_large_file_of_real_code_needs_little_memory() {
    let code = [include_str!("../../../../ci/coverage.py"), include_str!("../../../../ci/picture.py")].concat();
    let lines = code.lines().cycle().take(100_000).flat_map(|line| [line, "\n"]);
    measure(&["x = 1\n"].into_iter().chain(lines).collect::<String>());
}

#[test]
#[ignore = "needs a screen, a release build and to run alone"]
fn typing_in_a_large_file_of_short_lines_needs_little_memory() {
    measure(&"x = 1\n".repeat(100_000));
}
