//! How long the editor takes from a key press to the finished drawing, with the system's own fonts.
//!
//! These need a release build, so they only run when asked for:
//!
//! ```sh
//! cargo test --release -p ui --test editor -- speed --ignored --nocapture --test-threads 1
//! ```
//!
//! What the graphics card does afterwards is not measured. The other thread that reads the code for its colours is measured only when a
//! file is opened.
//! On Linux, only the time counts in which the thread was working, so that other programs do not matter. Elsewhere it is the clock.

use crate::screen::document;
use gpui::{
    AnyWindowHandle, App, Focusable, HeadlessAppContext, InputEvent, Keystroke, Modifiers, ScrollDelta, ScrollEvent,
    Window, point, px, size,
};
#[cfg(target_os = "linux")]
use gpui::{AppContext, AsyncApp, Entity};
use std::{
    fs,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use text::{Buffer, Selection};
use ui::{Editor, Language};

/// Most screens show 60 pictures in a second, which leaves this long for each.
const FRAME: Duration = Duration::from_millis(16);

/// How long this thread has been working so far, if the system says it without `unsafe` code.
fn time_at_work() -> Option<Duration> {
    thread::yield_now(); // The system counts up to here. Otherwise it does so once in a millisecond.
    let times = fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    Some(Duration::from_nanos(times.split(' ').next()?.parse().ok()?))
}

/// Returns how long this thread was working, and how long it took by the clock.
fn time_of(work: impl FnOnce()) -> [Duration; 2] {
    let (start, before) = (Instant::now(), time_at_work());
    work();
    let by_clock = start.elapsed();
    [time_at_work().zip(before).map_or(by_clock, |(now, before)| now - before), by_clock]
}

/// A program with the system's own fonts.
fn program() -> HeadlessAppContext {
    let fonts = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), || Ok(None));
    cx.update(ui::bind_keys);
    cx.update(|cx| ui::load_fonts(fonts, cx));
    cx
}

/// Shows a text in a window. It has no colours yet.
fn open(text: &str, carets: &[usize], language: Option<Language>, cx: &mut HeadlessAppContext) -> AnyWindowHandle {
    let mut buffer = Buffer::new(text).unwrap();
    buffer.set_selections(carets.iter().map(|caret| Selection { anchor: *caret, head: *caret }).collect()).unwrap();
    let window = cx.open_window(size(px(1920.0), px(60.0 * 20.0)), |window, cx| {
        let editor = gpui::AppContext::new(cx, |cx| Editor::new(document(buffer), language, cx));
        window.focus(&editor.focus_handle(cx), cx);
        editor
    });
    window.unwrap().into()
}

/// Presses each key in turn, beginning with the caret at a place in the document, and returns the time that 95% of them did not exceed.
/// The code is read again after each `pause` keys.
fn measure(
    name: &str,
    text: &str,
    caret: usize,
    language: Option<Language>,
    keys: &[&'static str],
    turns: usize,
    pause: usize,
) -> Duration {
    measure_both(name, text, &[caret], language, keys, turns, pause)[1]
}

/// Like `measure`, but with several carets, and it also returns the time that half of the keys did not exceed.
fn measure_both(
    name: &str,
    text: &str,
    carets: &[usize],
    language: Option<Language>,
    keys: &[&'static str],
    turns: usize,
    pause: usize,
) -> [Duration; 2] {
    let mut cx = program();
    let window = open(text, carets, language, &mut cx);
    cx.run_until_parked();

    let (mut times, mut by_clock) = (Vec::new(), Vec::new());
    for turn in 0..turns {
        let key = Keystroke::parse(keys[turn % keys.len()]).unwrap();
        let [at_work, clock] = time_of(|| {
            cx.update_window(window, |_, window, cx| {
                window.dispatch_keystroke(key, cx);
                window.draw(cx).clear(cx);
            })
            .unwrap();
        });
        times.push(at_work);
        by_clock.push(clock);
        if (turn + 1) % pause == 0 {
            cx.run_until_parked(); // Reads the changed code. In between, the old colours are moved along.
        }
    }
    let [at_work, _] = [(times, "at work"), (by_clock, "by the clock")].map(|(mut times, which)| {
        times.sort();
        let [middle, most] = [50, 95].map(|percent| times[times.len() * percent / 100]);
        println!("{name}, {which}: middle {middle:.1?}, 95% {most:.1?}, slowest {:.1?}", times[times.len() - 1]);
        [middle, most]
    });
    at_work
}

/// The file is in memory already. Another thread reads the code for its colours, so until those come, the clock counts.
#[test]
#[ignore = "needs a release build"]
fn a_large_python_file_opens_in_time() {
    let code = [include_str!("../../../../ci/coverage.py"), include_str!("../../../../ci/picture.py")].concat();
    let text: String = code.lines().cycle().take(100_000).flat_map(|line| [line, "\n"]).collect();
    let mut cx = program();
    let mut window = None;
    let [until_text, _] = time_of(|| window = Some(open(&text, &[0], Some(Language::Python), &mut cx)));
    let [_, until_colours] = time_of(|| {
        cx.run_until_parked();
        cx.update_window(window.unwrap(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
    });
    println!("text after {until_text:.1?}, colours {until_colours:.1?} later");
    assert!(until_text < Duration::from_millis(250) && until_text + until_colours < Duration::from_secs(1));
}

const SCRIPT: &str = "// A note.
export class Basket extends Base {
  find(name, by = () => true) {
    const all = this.names.get(name) ?? [];
    if (all.length > 20 || name === \"(\") {
      throw new Error(`${name} has (${all.length})`);
    }
    return all.filter((one) => by(one)).map(({ price }) => price * 1.2);
  }
}
";

const TYPES: &str = "interface Price<T extends object = {}> { readonly sum: number; note?: string | null }
export function total(prices: Price<Map<string, number[]>>[], by: (one: Price) => number): number {
  return prices.map(by).reduce((a: number, b) => a + (b as number), 0);
}
";

/// What a user may do, all over the document.
const KEYS: &[&str] =
    &["pagedown", "x", "down", "enter", "ctrl-end", "y", "pageup", "backspace", "end", "ctrl-z", "ctrl-home"];

fn lines_of_code(count: usize) -> String {
    include_str!("../../src/editor.rs").lines().cycle().take(count).flat_map(|line| [line, "\n"]).collect()
}

#[test]
#[ignore = "needs a release build"]
fn a_hundred_thousand_lines_are_drawn_in_time() {
    assert!(measure("100,000 lines", &lines_of_code(100_000), 0, Some(Language::Rust), KEYS, 300, 20) < FRAME);
}

/// A hundred thousand lines of each language whose grammar came after the first ones, but no more than 4 MB, as large as so much Python: the last line has colours a
/// second after the file is opened, and no key takes longer than a frame. YAML's grammar counts lines in 16 bits and gives up behind line 32,768.
#[test]
#[ignore = "needs a release build"]
fn large_files_of_data_and_text_have_colours_and_take_keys_in_time() {
    let json = tree_sitter_bash::NODE_TYPES.trim_end();
    let files = [
        // One list of many copies, because two documents in one file would be a mistake.
        (Language::Json, format!("[\n{json}{}\n]\n", format!(",\n{json}").repeat(100_000 / json.lines().count() - 1))),
        (Language::Toml, include_str!("../../../../Cargo.lock").into()),
        (Language::Yaml, include_str!("../../../../.github/workflows/ci.yml").into()),
        (Language::Markdown, include_str!("../../../../docs/look.md").into()),
        // So many paragraphs beside each other that looking at each of them would take too long.
        (Language::Markdown, "a `b`\n\n".into()),
        (Language::Shell, include_str!("../../../../ci/install-debuggers.sh").into()),
        (Language::JavaScript, SCRIPT.into()),
        // The same with types takes no longer.
        (Language::TypeScript, [SCRIPT, TYPES].concat()),
        (Language::Tsx, [SCRIPT, TYPES].concat()),
        (Language::Html, page_with(SCRIPT)),
    ];
    // All of them are measured before any is judged, so that one run says everything.
    let mut late = Vec::new();
    for (language, file) in files {
        let most_lines = if language == Language::Yaml { 32_000 } else { 100_000 };
        let copies = (most_lines / file.lines().count()).min(4_000_000 / file.len()).max(1);
        let text = file.repeat(copies);
        let mut cx = program();
        let mut window = None;
        let [_, until_text] = time_of(|| window = Some(open(&text, &[0], Some(language), &mut cx)));
        let [_, until_colours] = time_of(|| cx.run_until_parked());
        let editor = window.unwrap().downcast::<Editor>().unwrap();
        let end = cx.update(|cx| editor.read(cx).unwrap().syntax(text.len() - 2000..text.len()));
        let name = format!("{language:?}, {} lines, {} bytes", text.lines().count(), text.len());
        println!("{name}: colours after {:.1?}", until_text + until_colours);
        assert!(end.iter().any(|kind| *kind != ui::Syntax::Plain), "{name}: no colours at its end");
        let typing = measure(&name, &text, 0, Some(language), KEYS, 300, 20);
        if until_text + until_colours >= Duration::from_secs(1) || typing >= FRAME {
            late.push((name, until_text + until_colours, typing));
        }
    }
    assert!(late.is_empty(), "{late:?}");
}

#[test]
#[ignore = "needs a release build"]
fn the_largest_documents_stay_usable() {
    // The keys add a little, so these start slightly below the 8 MiB that a document can have.
    let room = 8 * 1024 * 1024 - 1000;
    let fill = |piece: &str| piece.repeat(room / piece.len());
    let documents = [
        // It is cut off in the middle of a function each time, so most of it is one large mistake.
        ("8 MiB of broken code", fill(&lines_of_code(100)), Some(Language::Rust)),
        ("one line of 8 MiB", fill("let a = \"b\"; "), Some(Language::Rust)),
        ("one word of 8 MiB", fill("x"), Some(Language::Rust)),
        ("8 MiB of scripts", fill("<script>a</script>"), Some(Language::Html)),
        ("8 MiB of emoji", fill("👩‍👩‍👧‍👦👍🏽🇫🇷❤️ é\n"), None),
        ("one line of emoji", fill("👩‍👩‍👧‍👦👍🏽🇫🇷❤️ é"), None),
    ];
    for (name, text, language) in documents {
        assert!(measure(name, &text, 0, language, KEYS, 60, 20) < 2 * FRAME, "{name}");
    }
}

/// Long lines in several rows, beside the same lines without that. One has a word at each edge, one has no place to break at, and one
/// has letters that are joined.
#[test]
#[ignore = "needs a release build"]
fn wrapped_lines_are_drawn_in_time() {
    let fill = |piece: &str| piece.repeat(1_000_000 / piece.len());
    let code = lines_of_code(100_000);
    let line_starts: Vec<_> = code.match_indices('\n').map(|(end, _)| end + 1).step_by(100).take(1000).collect();
    let documents = [
        ("100,000 lines", code, vec![0]),
        ("1,000 carets", lines_of_code(100_000), line_starts),
        ("1 MB of JSON", fill("{\"name\":\"some\",\"count\":12},"), vec![500_000]),
        ("1 MB of words", fill("let a = \"b\"; "), vec![500_000]),
        ("one word of 1 MB", fill("x"), vec![500_000]),
        ("1 MB of Arabic", fill("السلام عليكم "), vec![0]),
    ];
    let mut slow = Vec::new();
    for (name, text, carets) in documents {
        for wraps in [false, true] {
            let mut cx = program();
            let window = open(&text, &carets, None, &mut cx);
            let editor = window.downcast::<Editor>().unwrap();
            editor.update(&mut cx, |editor, _, _| editor.wraps = wraps).unwrap();
            cx.run_until_parked();
            let mut wide = false;
            for keys in
                [&["x"][..], &["enter", "ctrl-z"], &["up", "down"], &["pagedown"], &["ctrl-end", "ctrl-home"], &[]]
            {
                let mut times = Vec::new();
                for turn in 0..40 {
                    let key = keys.get(turn % keys.len().max(1)).map(|key| Keystroke::parse(key).unwrap());
                    wide = !wide;
                    let [at_work, _] = time_of(|| {
                        cx.update_window(window, |_, window, cx| {
                            match key {
                                Some(key) => _ = window.dispatch_keystroke(key, cx),
                                None => {
                                    window.resize(size(px(if wide { 1500.0 } else { 1400.0 }), px(1200.0)));
                                    window.bounds_changed(cx);
                                }
                            }
                            window.draw(cx).clear(cx);
                        })
                        .unwrap();
                    });
                    times.push(at_work);
                }
                times.sort();
                let what = if keys.is_empty() { "another width".into() } else { keys.join(" ") };
                let most = times[times.len() * 95 / 100];
                println!("{name}, wrapped: {wraps}, {what}: middle {:.1?}, 95% {most:.1?}", times[times.len() / 2]);
                // All rows are measured again in another width, and those of a page below each caret when it gets there first.
                let is_slow = keys.is_empty() || carets.len() > 1 && keys == ["pagedown"];
                if most > if is_slow { Duration::from_millis(100) } else { FRAME } {
                    slow.push(format!("{name}, {wraps}, {what}"));
                }
            }
        }
    }
    assert!(slow.is_empty(), "{slow:#?}");
}

/// Each letter has another width then.
#[test]
#[ignore = "needs a release build"]
fn another_size_of_the_letters_is_drawn_in_time() {
    let fill = |piece: &str| piece.repeat(8 * 1024 * 1024 / piece.len());
    let documents = [
        ("100,000 lines", lines_of_code(100_000)),
        ("one line of 8 MiB", fill("let a = \"b\"; ")),
        ("one line of Greek", fill("αβγ δέ ")),
        ("one line of emoji", fill("👩‍👩‍👧‍👦👍🏽🇫🇷❤️ é")),
    ];
    for (name, text) in documents {
        let mut cx = program();
        let window = open(&text, &[0], None, &mut cx);
        cx.run_until_parked();
        for steps in [1.0, 18.0, -24.0, 5.0] {
            let (position, delta) =
                (point(px(900.0), px(600.0)), ScrollDelta::Pixels(point(px(0.0), px(66.0 * steps))));
            let turn = ScrollEvent { position, delta, modifiers: Modifiers::control(), ..Default::default() };
            // In a test, GPUI draws right after the event. One more drawing here would count twice.
            let [at_work, by_clock] = time_of(|| {
                let send =
                    |_, window: &mut Window, cx: &mut App| _ = window.dispatch_event(turn.to_platform_input(), cx);
                cx.update_window(window, send).unwrap();
            });
            println!("{name}, {steps} steps: {at_work:.1?} at work, {by_clock:.1?} by the clock");
            assert!(at_work < Duration::from_millis(100), "{name}");
        }
    }
}

/// Nobody does this many times in a row, so it may take longer than a frame.
#[test]
#[ignore = "needs a release build"]
fn a_command_on_every_line_of_a_large_document_is_done_in_a_moment() {
    let text = lines_of_code(100_000);
    for command in ["ctrl-/", "tab", "shift-tab", "ctrl-d", "ctrl-y", "ctrl-w"] {
        let keys = ["ctrl-a", command, "ctrl-z"];
        assert!(measure(command, &text, 0, Some(Language::Rust), &keys, 9, 20) < Duration::from_secs(1), "{command}");
    }
    // Then the code has changed in every line, and has been read again since or not.
    let keys = ["ctrl-a", "ctrl-/", "tab", "ctrl-z", "ctrl-/"];
    let documents = [
        ("a { b: c }\n", Language::Css),
        ("```js\na()\n```\n", Language::Markdown),
        ("<p>text</p>\n", Language::Html),
        ("a();\n", Language::Rust),
        ("a()\n", Language::Python),
    ];
    for (lines, language) in documents {
        let text = lines.repeat(100_000 / lines.lines().count());
        for pause in [1, 10] {
            let name = format!("comments in {language:?}, read again after {pause}");
            let time = measure(&name, &text, 0, Some(language), &keys, 10, pause);
            assert!(time < Duration::from_secs(1), "{name}");
        }
    }
}

/// Only what is in view may take time, also if the tree of the code is very wide or very deep.
#[test]
#[ignore = "needs a release build"]
fn colours_are_found_in_time_in_every_tree() {
    let documents = [
        ("comments", "// a\n".repeat(1_000_000), Language::Rust),
        // Without a semicolon, each line is a call of what the one before it returns.
        ("calls in each other", format!("a(\n{}", "a(b)\n".repeat(20_000)), Language::Rust),
        // Each `+` holds all that is before it.
        ("a sum", format!("{}a;", "a+".repeat(500_000)), Language::JavaScript),
        ("a sum in a page", format!("<script>{}a;</script>", "a+".repeat(500_000)), Language::Html),
    ];
    for (name, text, language) in documents {
        let time = measure(name, &text, text.len() / 2, Some(language), &["pagedown", "pageup", "end"], 60, 20);
        assert!(time < FRAME, "{name}");
    }
}

/// What the editor adds by itself needs the tree of the code, and must not be felt.
#[test]
#[ignore = "needs a release build"]
fn typing_in_a_large_document_is_drawn_in_time() {
    let code = lines_of_code(100_000);
    let middle = code[..code.len() / 2].rfind("\n}\n").unwrap() + 3;
    // With an empty line in the middle.
    let flat = |line: &str| [line.repeat(50_000), line.repeat(50_000)].join("\n");
    let (flat_python, flat_rust) = (flat("x = 1\n"), flat("a;\n"));
    let nested = ["f(".repeat(500), ")".repeat(500)].concat();
    // Behind a mistake, each word of the rest is a part of the same piece of code.
    let broken = format!("x = (\n{flat_python}");
    let documents = [
        ("code", &code, middle, Language::Rust),
        ("flat Python", &flat_python, flat_python.len() / 2, Language::Python),
        ("flat Rust", &flat_rust, flat_rust.len() / 2, Language::Rust),
        ("nested calls", &nested, nested.len() * 2 / 3, Language::JavaScript),
        ("broken Python", &broken, broken.len() / 2 + 3, Language::Python),
    ];
    for (name, text, caret, language) in documents {
        for (what, keys) in [
            ("a letter", &["x"][..]),
            ("a bracket", &["(", "x", ")", ";"]),
            ("a quote", &["\"", "x", "\"", ";"]),
            ("a bracket without another one", &["enter", ")"]),
            ("a block", &["{", "enter", "x", "enter", "}", "enter"]),
            ("home", &["home", "end"]),
        ] {
            let name = format!("{what} in {name}");
            let [middle, most] = measure_both(&name, text, &[caret], Some(language), keys, 300, 20);
            assert!(middle < FRAME / 4 && most < FRAME, "{name}");
        }
    }
}

fn page_with(script: &str) -> String {
    format!("<h1 class=\"a\">One</h1>\n<style>\nh1 {{ margin: 4px }}\n</style>\n<script>\n{script}</script>\n")
}

/// Pages in which a key could cost as much as there are scripts, or as one of them is long.
#[test]
#[ignore = "needs a release build"]
fn a_key_in_a_page_with_much_code_is_drawn_in_time() {
    let text = "<p>One of many lines.</p>\n".repeat(2000);
    let large = [&page_with(&SCRIPT.repeat(900_000 / SCRIPT.len())), &*text, &page_with(SCRIPT)].concat();
    let small = page_with("let a = { b: 1 }; f(a);\n").repeat(10_000);
    let one_line = small.replace('\n', " ");
    // Without the end of the first tag, all the rest is one mistake.
    let broken = format!("<div {small}");
    let end_tag = large.find("</script>").unwrap();
    let typed = &["<", "s", "c", "r", "i", "p", "t", ">", "enter", "ctrl-z"][..];
    let again = &["shift-end", "delete", "<", "/", "s", "c", "r", "i", "p", "t", ">", "home"][..];
    for (name, page, caret, keys) in [
        ("a letter in a script of 900 KB", &large, end_tag / 2, &["x"][..]),
        ("all keys in a page of 1 MB", &large, 0, KEYS),
        ("an end tag again and again", &large, end_tag, again),
        ("a start tag at the top", &large, 0, typed),
        ("all keys in 10,000 scripts", &small, 0, KEYS),
        ("a start tag above 10,000 scripts", &small, 0, typed),
        ("10,000 scripts in one line", &one_line, one_line.len() / 2, &["x", "right", "backspace"]),
        ("10,000 scripts behind a mistake", &broken, broken.len() / 2, &["x", "enter"]),
    ] {
        // Once the code is read after every key, and once after several.
        for pause in [1, 7] {
            let name = format!("{name}, read again after {pause}");
            let clock = Instant::now();
            let time = measure(&name, page, caret, Some(Language::Html), keys, 36, pause);
            println!("  {:.1?} for each key with reading", clock.elapsed() / 36);
            assert!(time < FRAME, "{name}");
        }
    }
}

/// Runs a program without a window, but with all of its real threads. The test window has only one.
#[cfg(target_os = "linux")]
fn with_real_threads(work: impl AsyncFnOnce(&mut AsyncApp) + 'static) {
    gpui_platform::headless().run(|cx| {
        cx.spawn(async move |cx| {
            work(cx).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

/// A document that begins to be read for its colours at once.
#[cfg(target_os = "linux")]
fn python(text: &str, cx: &mut AsyncApp) -> Entity<Editor> {
    let buffer = Buffer::new(text).unwrap();
    cx.new(|cx| Editor::new(document(buffer), Some(Language::Python), cx))
}

/// Searches and saves are such work too. There is one thread for each processor.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a release build"]
fn other_work_does_not_wait_until_documents_are_read() {
    with_real_threads(async |cx| {
        let text = "x = 1\n".repeat(50_000);
        let count = thread::available_parallelism().unwrap().get() + 1;
        let documents: Vec<_> = (0..count).map(|_| python(&text, cx)).collect();
        let mut longest = Duration::ZERO;
        for _ in 0..50 {
            let start = Instant::now();
            cx.background_executor().spawn(async {}).await;
            longest = longest.max(start.elapsed());
            cx.background_executor().timer(Duration::from_millis(1)).await;
        }
        println!("other work beside {} documents: {longest:.1?}", documents.len());
        assert!(longest < 2 * FRAME);
    });
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a release build"]
fn a_document_closed_before_it_has_colours_holds_nothing_up() {
    with_real_threads(async |cx| {
        let editor = python(&"x = 1\n".repeat(100_000), cx);
        cx.background_executor().timer(Duration::from_millis(1)).await;
        cx.update(|_| drop(editor));
        // The tree comes in this time.
        let (start, mut longest) = (Instant::now(), Duration::ZERO);
        while start.elapsed() < Duration::from_secs(3) {
            let before = time_at_work().unwrap();
            cx.background_executor().timer(Duration::from_millis(1)).await;
            longest = longest.max(time_at_work().unwrap() - before);
        }
        println!("after closing a document: {longest:.1?}");
        assert!(longest < FRAME);
    });
}
