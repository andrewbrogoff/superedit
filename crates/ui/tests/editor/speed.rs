//! How long the editor takes from a key press to the finished drawing, with the system's own fonts.
//!
//! These need a quiet computer and a release build, so they only run when asked for:
//!
//! ```sh
//! cargo test --release -p ui --test editor -- speed --ignored --nocapture --test-threads 1
//! ```
//!
//! What the graphics card does afterwards is not measured. Neither is the other thread that reads the code for its colours.

use crate::screen::document;
use gpui::{AnyWindowHandle, Focusable, HeadlessAppContext, Keystroke, px, size};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use text::{Buffer, Selection};
use ui::{Editor, Language};

/// Most screens show 60 pictures in a second, which leaves this long for each.
const FRAME: Duration = Duration::from_millis(16);

/// Presses each key in turn, and returns the time that 95% of them did not exceed. The code is read again after each `pause` keys.
fn measure(
    name: &str,
    text: &str,
    language: Option<Language>,
    keys: &[&'static str],
    turns: usize,
    pause: usize,
) -> Duration {
    measure_from(0, name, text, language, keys, turns, pause)
}

/// The same with the caret at a place in the document.
fn measure_from(
    caret: usize,
    name: &str,
    text: &str,
    language: Option<Language>,
    keys: &[&'static str],
    turns: usize,
    pause: usize,
) -> Duration {
    let mut cx =
        HeadlessAppContext::with_platform(gpui_platform::current_platform(true).text_system(), Arc::new(()), || {
            Ok(None)
        });
    cx.update(ui::bind_keys);
    cx.update(|cx| ui::load_font(cx));
    let mut buffer = Buffer::new(text).unwrap();
    buffer.set_selections(vec![Selection { anchor: caret, head: caret }]).unwrap();
    let window = cx.open_window(size(px(1920.0), px(60.0 * 20.0)), |window, cx| {
        let editor = gpui::AppContext::new(cx, |cx| Editor::new(document(buffer), language, cx));
        window.focus(&editor.focus_handle(cx), cx);
        editor
    });
    let window: AnyWindowHandle = window.unwrap().into();
    cx.run_until_parked();

    let mut times = Vec::new();
    for turn in 0..turns {
        let key = Keystroke::parse(keys[turn % keys.len()]).unwrap();
        let start = Instant::now();
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(key, cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
        times.push(start.elapsed());
        if (turn + 1) % pause == 0 {
            cx.run_until_parked(); // Reads the changed code. In between, the old colours are moved along.
        }
    }
    times.sort();
    let slowest = times[times.len() - 1];
    let most = times[times.len() * 95 / 100];
    println!("{name}: middle {:?}, 95% {most:?}, slowest {slowest:?}", times[times.len() / 2]);
    most
}

/// What a user may do, all over the document.
const KEYS: &[&str] =
    &["pagedown", "x", "down", "enter", "ctrl-end", "y", "pageup", "backspace", "end", "ctrl-z", "ctrl-home"];

fn lines_of_code(count: usize) -> String {
    include_str!("../../src/editor.rs").lines().cycle().take(count).flat_map(|line| [line, "\n"]).collect()
}

#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_hundred_thousand_lines_are_drawn_in_time() {
    assert!(measure("100,000 lines", &lines_of_code(100_000), Some(Language::Rust), KEYS, 300, 20) < FRAME);
}

#[test]
#[ignore = "needs a quiet computer and a release build"]
fn the_largest_documents_stay_usable() {
    // The keys add a little, so these start slightly below the 8 MiB that a document can have.
    let room = 8 * 1024 * 1024 - 1000;
    let fill = |piece: &str| piece.repeat(room / piece.len());
    let documents = [
        // It is cut off in the middle of a function each time, so most of it is one large mistake.
        ("8 MiB of broken code", fill(&lines_of_code(100)), Some(Language::Rust)),
        ("one line of 8 MiB", fill("let a = \"b\"; "), Some(Language::Rust)),
        ("one word of 8 MiB", fill("x"), Some(Language::Rust)),
        ("8 MiB of emoji", fill("👩‍👩‍👧‍👦👍🏽🇫🇷❤️ é\n"), None),
        ("one line of emoji", fill("👩‍👩‍👧‍👦👍🏽🇫🇷❤️ é"), None),
    ];
    for (name, text, language) in documents {
        assert!(measure(name, &text, language, KEYS, 60, 20) < 2 * FRAME, "{name}");
    }
}

/// Nobody does this many times in a row, so it may take longer than a frame.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn a_command_on_every_line_of_a_large_document_is_done_in_a_moment() {
    let text = lines_of_code(100_000);
    for command in ["ctrl-/", "tab", "shift-tab", "ctrl-d", "ctrl-y", "ctrl-w"] {
        let keys = ["ctrl-a", command, "ctrl-z"];
        assert!(measure(command, &text, Some(Language::Rust), &keys, 9, 20) < Duration::from_secs(1), "{command}");
    }
    // Then the code has changed in every line, and has been read again since or not.
    let keys = ["ctrl-a", "ctrl-/", "tab", "ctrl-z", "ctrl-/"];
    let documents = [
        ("a { b: c }\n", Language::Css),
        ("<p>text</p>\n", Language::Html),
        ("a();\n", Language::Rust),
        ("a()\n", Language::Python),
    ];
    for (line, language) in documents {
        for pause in [1, 10] {
            let name = format!("comments in {language:?}, read again after {pause}");
            let time = measure(&name, &line.repeat(100_000), Some(language), &keys, 10, pause);
            assert!(time < Duration::from_secs(1), "{name}");
        }
    }
}

/// What the editor adds by itself needs the tree of the code, and must not be felt.
#[test]
#[ignore = "needs a quiet computer and a release build"]
fn typing_in_a_large_document_is_drawn_in_time() {
    let code = lines_of_code(100_000);
    let middle = code[..code.len() / 2].rfind("\n}\n").unwrap() + 3;
    let flat = "x = 1\n".repeat(100_000);
    let documents = [("code", &code, middle, Language::Rust), ("flat code", &flat, flat.len() / 2, Language::Python)];
    for (name, text, caret, language) in documents {
        for (what, keys) in [
            ("a letter", &["x"][..]),
            ("a bracket", &["(", "x", ")", ";"]),
            ("a block", &["{", "enter", "x", "enter", "}", "enter"]),
            ("home", &["home", "end"]),
        ] {
            let name = format!("{what} in {name}");
            assert!(measure_from(caret, &name, text, Some(language), keys, 300, 20) < FRAME, "{name}");
        }
    }
}
