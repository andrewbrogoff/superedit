//! What each shortcut does on each system, and who has the keyboard after that.

use crate::fake::{FOLDER, Fake, NOT_TEXT};
use crate::screen::{Screen, empty_folder};
use crate::search::{file, line};
use gpui::{InputEvent, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, OperatingSystem, PlatformInput};
use protocol::{Event, Request, ToBackend, ToolState};

/// The window before each shortcut, as [`describe`] puts it: the tree, three tabs with the second in front, and its three lines.
const BEFORE: &str = "tree, a [b] c: 1/!2/3";

/// What the shortcut is for, its keys on Linux and Windows, those on a Mac, and the window after that.
type Shortcut = (&'static str, &'static [&'static str], &'static [&'static str], &'static str);

/// `+ctrl` holds a key, and `-ctrl` lets it go.
const SHORTCUTS: &[Shortcut] = &[
    ("close the tab", &["ctrl-f4", "ctrl-4"], &["cmd-w"], "tree, a [c]: !c"),
    // A Mac sends `cmd-}` for Cmd+Shift+].
    ("next tab", &["alt-right", "ctrl-tab"], &["cmd-}", "ctrl-tab"], "tree, a b [c]: !c"),
    ("previous tab", &["alt-left", "ctrl-shift-tab"], &["cmd-{", "ctrl-shift-tab"], "tree, [a] b c: !a"),
    ("go to the files", &["alt-1"], &["cmd-1"], "tree, a [b] c: 1/2/3"),
    ("go back", &["alt-1 escape"], &["cmd-1 escape"], BEFORE),
    (
        "hide the files",
        &["alt-1 alt-1", "alt-1 shift-escape"],
        &["cmd-1 cmd-1", "cmd-1 shift-escape"],
        "a [b] c: 1/!2/3",
    ),
    ("show the files", &["alt-1 alt-1 alt-1"], &["cmd-1 cmd-1 cmd-1"], "tree, a [b] c: 1/2/3"),
    ("go to the changes and hide them", &["alt-0 alt-0"], &["cmd-0 cmd-0"], "a [b] c: 1/!2/3"),
    (
        "go to a file",
        &["ctrl-shift-n c enter", "+shift -shift +shift -shift c enter"],
        &["cmd-shift-o c enter", "+shift -shift +shift -shift c enter"],
        "tree, a b [c]: !c",
    ),
    ("go to the last file", &["ctrl-e enter"], &["cmd-e enter"], "tree, a b [c]: !c"),
    ("go to a line", &["ctrl-g 3 enter"], &["cmd-l 3 enter"], "tree, a [b] c: 1/2/!3"),
    ("close the branches", &["ctrl-~ x escape"], &["ctrl-~ x escape"], BEFORE),
    ("redo", &["ctrl-shift-z"], &["cmd-shift-z"], "tree, a [b] c: 1/x!2/3"),
    ("new file", &["alt-insert"], &["cmd-n"], "tree, a b c [Untitled]: !"),
    ("caret above", &["+ctrl -ctrl +ctrl ctrl-up -ctrl"], &["+alt -alt +alt alt-up -alt"], "tree, a [b] c: !1/!2/3"),
    (
        "caret below",
        &["+ctrl -ctrl +ctrl ctrl-down -ctrl"],
        &["+alt -alt +alt alt-down -alt"],
        "tree, a [b] c: 1/!2/!3",
    ),
    // The expression `.` finds each of the three signs.
    ("next match", &["ctrl-f alt-x . escape f3"], &["cmd-f cmd-alt-x . escape cmd-g"], "tree, a [b] c: 1/2/!"),
    (
        "previous match",
        &["ctrl-f alt-x . escape shift-f3"],
        &["cmd-f cmd-alt-x . escape cmd-shift-g"],
        "tree, a [b] c: !/2/3",
    ),
    ("replace", &["ctrl-r 2 tab x enter escape"], &["cmd-r 2 tab x enter escape"], "tree, a [b] c: 1/x!/3"),
    (
        "nothing",
        &["ctrl-n", "ctrl-0", "ctrl-up", "ctrl-down", "ctrl-alt-up", "ctrl-alt-down", "shift-escape"],
        &["ctrl-w", "ctrl-y", "cmd-y", "cmd-alt-up", "cmd-alt-down", "shift-escape"],
        BEFORE,
    ),
];

#[test]
fn each_shortcut_does_on_each_system_what_it_says() {
    for (os, on_a_mac) in
        [(OperatingSystem::Linux, false), (OperatingSystem::Windows, false), (OperatingSystem::Mac, true)]
    {
        for (what, others, mac, after) in SHORTCUTS {
            for keys in if on_a_mac { *mac } else { *others } {
                let mut screen = open_three(os);
                press(&mut screen, keys);
                assert_eq!(describe(&mut screen), *after, "{what}: {keys} on {os:?}");
            }
        }
    }
}

/// The list of lines comes from the backend, so this is not in the table.
#[test]
fn the_keys_for_found_lines_work_on_each_system() {
    let others = [("ctrl-alt-down", "ctrl-alt-up"), ("ctrl-alt-pagedown", "ctrl-alt-pageup")];
    let systems = [
        (OperatingSystem::Linux, &others[..]),
        (OperatingSystem::Windows, &others),
        (OperatingSystem::Mac, &[("cmd-alt-down", "cmd-alt-up")]),
    ];
    for (os, keys) in systems {
        for (next, previous) in keys {
            let fake = Fake::with_files(&[("b", "1\n2\n3")]);
            let mut screen = Screen::on(os, fake.connect(), &empty_folder("keys"));
            screen.open_folder(FOLDER);
            screen.click("button:Trust");
            fake.work(&mut screen);
            screen.click("button:Search").type_text("x").wait(250);
            fake.work(&mut screen);
            let search = |message: &ToBackend| match message {
                ToBackend::Request { id, body: Request::Search { .. } } => Some(*id),
                _ => None,
            };
            let id = fake.state().received.iter().filter_map(search).next_back().expect("nothing was searched");
            let lines = (0..3).zip(["1", "2", "3"]).map(|(number, text)| line(number, text, text)).collect();
            fake.say(Event::Found { id, files: vec![file("b", lines)] }, &mut screen);
            press(&mut screen, next);
            fake.work(&mut screen);
            press(&mut screen, &format!("{next} {next} {previous}"));
            assert!(screen.sees("found:2 of 3") && screen.sees("caret:2:1"), "{next} on {os:?}");
        }
    }
}

/// The keys of `é` as GPUI reports them from the number pad, with Num Lock and without. Windows makes the character if it gets all three.
#[test]
fn an_alt_code_is_left_to_windows() {
    let go_on = |screen: &mut Screen, key: &str| {
        let keystroke = Keystroke::parse_with_os(key, OperatingSystem::Windows).unwrap();
        let event = KeyDownEvent { keystroke, is_held: false, prefer_character_input: false };
        screen.cx.update(|window, cx| window.dispatch_event(PlatformInput::KeyDown(event), cx).propagate)
    };
    for code in [["alt-1", "alt-3", "alt-0"], ["alt-end", "alt-pagedown", "alt-insert"]] {
        let mut screen = open_three(OperatingSystem::Windows);
        let type_code = |screen: &mut Screen| {
            screen.cx.simulate_modifiers_change(Modifiers::alt());
            for key in code {
                assert!(go_on(screen, key), "{key} does not get to Windows");
            }
            screen.cx.simulate_modifiers_change(Modifiers::none());
        };
        type_code(&mut screen);
        assert_eq!(describe(&mut screen), BEFORE, "{code:?}");
        // Right after a code, the shortcuts work again, and Windows does not get those.
        type_code(&mut screen);
        assert!(!go_on(&mut screen, "alt-insert") && !go_on(&mut screen, "alt-1->1"));
        assert_eq!(describe(&mut screen), "tree, a b c [Untitled]: ");
    }
}

/// Opens the window that [`BEFORE`] describes. There is something to redo in it.
fn open_three(os: OperatingSystem) -> Screen {
    let fake = Fake::with_files(&[("a", "a"), ("b", "1\n2\n3"), ("c", "c")]);
    let mut screen = Screen::on(os, fake.connect(), &empty_folder("keys"));
    screen.open_folder(FOLDER);
    screen.click("button:Trust");
    fake.work(&mut screen);
    for name in ["tree:a", "tree:b", "tree:c"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    let undo = if os == OperatingSystem::Mac { "cmd-z" } else { "ctrl-z" };
    screen.click("tab:b").cx.simulate_keystrokes("down x");
    screen.cx.simulate_keystrokes(undo);
    screen
}

/// Presses exactly these keys, on whichever system the test runs.
fn press(screen: &mut Screen, keys: &str) {
    for key in keys.split(' ') {
        match key {
            "+ctrl" => screen.cx.simulate_modifiers_change(Modifiers::control()),
            "+alt" => screen.cx.simulate_modifiers_change(Modifiers::alt()),
            "+shift" => screen.cx.simulate_modifiers_change(Modifiers::shift()),
            "-ctrl" | "-alt" | "-shift" => screen.cx.simulate_modifiers_change(Modifiers::none()),
            _ => screen.press_exactly(key),
        }
    }
}

/// Types `!`, which shows who has the keyboard, and says what is on the screen.
fn describe(screen: &mut Screen) -> String {
    screen.type_text("!");
    let tree = if screen.sees("tree") { "tree, " } else { "" };
    let mut tabs = Vec::new();
    for name in ["a", "b", "c", "Untitled"] {
        if screen.sees(&format!("front:{name}")) {
            tabs.push(format!("[{name}]"));
        } else if screen.sees(&format!("behind:{name}")) {
            tabs.push(name.into());
        }
    }
    format!("{tree}{}: {}", tabs.join(" "), screen.text().replace('\n', "/"))
}

#[test]
fn a_window_without_a_tree_says_how_to_bring_it_back() {
    for (os, key) in
        [(OperatingSystem::Linux, "Alt+1"), (OperatingSystem::Windows, "Alt+1"), (OperatingSystem::Mac, "Cmd+1")]
    {
        let mut screen = Screen::on(os, Fake::default().connect(), &empty_folder("keys"));
        screen.open_folder(FOLDER);
        press(&mut screen, "escape shift-escape"); // The first one is for the question about trust.
        assert!(screen.sees(&format!("hint:Press {key} to see the files.")), "{os:?}");
    }
}

/// Opens a window with two files, whose tree is hidden.
fn hide_tree() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let mut screen = fake.open(&empty_folder("focus"));
    screen.press("shift-escape");
    assert!(!screen.sees("tree"));
    (fake, screen)
}

#[test]
fn without_a_document_and_a_tree_all_shortcuts_still_work() {
    let (fake, mut screen) = hide_tree();
    screen.press("alt-insert").type_text("x").shows("x");
    screen.press("ctrl-f4").click("button:Discard");
    assert!(screen.texts().is_empty());
    screen.press("alt-insert ctrl-f4 alt-1");
    assert!(screen.sees("tree") && screen.sees("hint:Choose a file on the left."));
    screen.press("down enter");
    fake.work(&mut screen);
    screen.type_text("!").shows("!a");
}

#[test]
fn an_answer_gives_the_keyboard_back_to_the_document() {
    let (fake, mut screen) = hide_tree();
    screen.press("alt-1 down enter");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-f4 escape").type_text("2").shows("12a");
    // The answer is to one tab, and then there is another one.
    screen.press("alt-insert").type_text("x").press("ctrl-f4").click("button:Discard").type_text("3").shows("123a");
}

type Step = fn(&mut Screen);

/// Closing the window brings up its own question in place of the one that is open.
#[test]
fn the_answer_to_a_question_that_replaced_another_gives_the_keyboard_back() {
    let open_question: [(&str, Step); 4] = [
        ("Do you trust this folder?", |screen| {
            screen.click("button:Trust…");
        }),
        ("Another program changed a", |screen| {
            screen.click("button:Choose");
        }),
        ("Save the changes in Untitled?", |screen| {
            screen.press("alt-insert").type_text("x").press("ctrl-f4");
        }),
        ("Save the changes in a?", |screen| assert!(!screen.cx.simulate_close())),
    ];
    let answers: [Step; 2] = [
        |screen| {
            screen.press("escape");
        },
        // Around to the last answer, which is Cancel.
        |screen| {
            screen.press("shift-tab").press_button();
        },
    ];
    for (question, open) in open_question {
        for (number, answer) in answers.iter().enumerate() {
            let fake = Fake::with_files(&[("a", "a")]);
            let mut screen = Screen::open(fake.connect(), &empty_folder("focus"), FOLDER);
            screen.press("escape");
            fake.work(&mut screen);
            screen.double_click("tree:a");
            fake.work(&mut screen);
            screen.type_text("1");
            fake.write("a", Some("theirs"));
            fake.work(&mut screen);
            open(&mut screen);
            assert!(screen.sees(&format!("question:{question}")), "{question}");
            assert!(!screen.cx.simulate_close());
            answer(&mut screen);
            assert!(!screen.sees("button:Cancel"), "{question}: answer {number}");
            assert!(screen.type_text("!").text().contains('!'), "{question}: answer {number} loses what is typed next");
        }
    }
}

#[test]
fn a_button_that_goes_away_gives_the_keyboard_back() {
    let fake = Fake::with_files(&[("a", "a"), ("photo", NOT_TEXT)]);
    let mut screen = fake.open(&empty_folder("focus"));
    for name in ["tree:photo", "tree:a"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.press("alt-1 tab tab").press_button(); // The first one is on the button that closes the tab.
    assert!(!screen.sees("button:Dismiss"));
    screen.type_text("!").shows("!a");
}

/// Whoever dismisses all of them with Enter must not end up in the text.
#[test]
fn the_keyboard_goes_from_one_notice_to_the_next() {
    for start_at_the_last in [false, true] {
        let fake = Fake::with_files(&[("a", "a"), ("x", NOT_TEXT), ("y", NOT_TEXT), ("z", NOT_TEXT)]);
        let mut screen = Screen::open(fake.connect(), &empty_folder("focus"), FOLDER);
        screen.press("escape");
        fake.work(&mut screen);
        for name in ["tree:x", "tree:y", "tree:z", "tree:a"] {
            screen.double_click(name);
            fake.work(&mut screen);
        }
        for tool in ["ruff", "ty"] {
            let state = ToolState::Missing { hint: "install it".into() };
            fake.send(Event::Tool { name: tool.into(), state });
        }
        fake.work(&mut screen);
        // The button that closes the tab comes first, and then "Trust…".
        screen.press("alt-1 tab tab tab");
        if start_at_the_last {
            screen.press("tab tab tab tab");
        }
        for _ in 0..5 {
            assert!(screen.sees("button:Dismiss"));
            screen.press_button();
        }
        screen.shows("a");
        assert!(!screen.sees("button:Dismiss"));
        screen.type_text("!").shows("!a");
    }
}

/// The test window draws after each update, but in a real one a key can come first.
#[test]
fn a_key_pressed_before_the_window_is_drawn_again_reaches_the_document() {
    let fake = Fake::with_files(&[("a", "a"), ("photo", NOT_TEXT)]);
    let mut screen = fake.open(&empty_folder("focus"));
    for name in ["tree:photo", "tree:a"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.press("alt-1 tab tab");
    screen.cx.update(|window, cx| {
        let enter = Keystroke::parse("enter").unwrap();
        window.dispatch_keystroke(enter.clone(), cx);
        window.dispatch_event(KeyUpEvent { keystroke: enter }.to_platform_input(), cx);
        window.refresh();
        window.dispatch_keystroke(Keystroke::parse("right").unwrap(), cx);
    });
    assert!(!screen.sees("button:Dismiss"));
    screen.type_text("!").shows("a!");
}

/// It was asked for before the question came.
#[test]
fn a_file_that_opens_behind_a_question_has_the_keyboard_after_the_answer() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("focus"), FOLDER);
    screen.press("escape");
    fake.work(&mut screen);
    screen.double_click("tree:a").press("alt-1").click("button:Trust…");
    fake.work(&mut screen);
    screen.type_text("x").click("button:Trust").type_text("!").shows("!a");
}

#[test]
fn a_click_on_nothing_leaves_the_keyboard_where_it_is() {
    let (fake, mut screen) = hide_tree();
    let problem = ToolState::Stopped { last_error: "stopped".into() };
    fake.say(Event::Tool { name: "ty".into(), state: problem }, &mut screen);
    screen.press("alt-1").click("hint:Choose a file on the left.").click("notice:ty: stopped").press("down enter");
    fake.work(&mut screen);
    screen.press("alt-1 alt-1");
    assert!(!screen.sees("tree"));
    screen.click("notice:ty: stopped").type_text("!").shows("!a");
}
