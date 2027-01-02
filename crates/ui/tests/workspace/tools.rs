//! What the user hears about language servers and other outside tools.

use crate::buttons::hears;
use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use protocol::{Diagnostic, Event, Failure, Severity, ToBackend, ToolState};
use text::Point;

fn say(fake: &Fake, screen: &mut Screen, name: &str, state: ToolState) {
    fake.say(Event::Tool { name: name.into(), state }, screen);
}

fn stopped(reason: &str) -> ToolState {
    ToolState::Stopped { last_error: reason.into() }
}

fn missing(hint: &str) -> ToolState {
    ToolState::Missing { hint: hint.into() }
}

fn open() -> (Fake, Screen) {
    let fake = Fake::default();
    let screen = fake.open(&empty_folder("tools"));
    (fake, screen)
}

#[test]
fn problems_of_tools_stay_until_they_are_over() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "file watcher", stopped("changes may be missed"));
    say(&fake, &mut screen, "ty", missing("install it"));
    let (watcher, ty) = ("notice:file watcher: changes may be missed", "notice:ty: install it");
    assert!(screen.wait(100_000).sees(watcher) && screen.sees(ty));
    say(&fake, &mut screen, "ty", ToolState::Ready);
    assert!(screen.sees(watcher) && !screen.sees(ty));
    say(&fake, &mut screen, "file watcher", ToolState::Starting);
    assert!(!screen.sees(watcher));
}

#[test]
fn a_dismissed_problem_does_not_come_back() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "ty", missing("install it"));
    screen.click("button:Dismiss");
    assert!(!screen.sees("notice:ty: install it"));
    // It is found missing once more, also by the next backend.
    say(&fake, &mut screen, "ty", ToolState::Starting);
    say(&fake, &mut screen, "ty", missing("install it"));
    assert!(!screen.sees("notice:ty: install it"));
    fake.end(&mut screen);
    say(&fake, &mut screen, "ty", missing("install it"));
    assert!(!screen.sees("notice:ty: install it"));
    // Another tool and another problem are news.
    say(&fake, &mut screen, "clangd", missing("install it"));
    say(&fake, &mut screen, "ty", stopped("it crashed"));
    assert!(screen.sees("notice:clangd: install it") && screen.sees("notice:ty: it crashed"));
}

/// The tool stops while the button is down, so another line is under the mouse.
#[test]
fn a_problem_that_was_not_seen_is_not_dismissed() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "ty", missing("install it"));
    screen.click_during("button:Dismiss", |screen| say(&fake, screen, "ty", stopped("it crashed")));
    assert!(screen.sees("notice:ty: it crashed"));
    screen.click_during("button:Dismiss", |screen| say(&fake, screen, "ruff", missing("install it")));
    assert!(!screen.sees("notice:ty: it crashed") && screen.sees("notice:ruff: install it"));
}

#[test]
fn a_missing_tool_is_not_told_again_by_each_question() {
    let fake = Fake::with_files(&[("a.py", "one")]);
    let mut screen = fake.open(&empty_folder("tools-questions"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    let unsupported = || Err(Failure::Unsupported("install it".into()));
    say(&fake, &mut screen, "ty", missing("install it"));
    for key in ["ctrl-b", "ctrl-space"] {
        screen.press(key);
        fake.answer(unsupported(), &mut screen);
        assert!(screen.sees("notice:ty: install it") && !screen.sees("popup"));
    }
    screen.press("shift-f6").type_text("two").press("enter");
    fake.answer(unsupported(), &mut screen);
    assert!(screen.sees("notice:one was not renamed, and nothing was changed."));
    // Without the line, a key that does nothing would be a riddle.
    screen.click("button:Dismiss").click("button:Dismiss");
    assert!(!screen.sees("notice:ty: install it"));
    screen.press("ctrl-b");
    fake.answer(unsupported(), &mut screen);
    assert!(screen.sees("note:install it"));
}

#[test]
fn a_new_backend_starts_its_tools_anew() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "ty", stopped("it crashed"));
    fake.end(&mut screen);
    assert!(!screen.sees("notice:ty: it crashed"));
}

#[test]
fn the_status_bar_says_which_tools_are_starting() {
    let (fake, mut screen) = open();
    say(&fake, &mut screen, "ty", ToolState::Starting);
    assert!(screen.sees("work:Loading ty…"));
    say(&fake, &mut screen, "clangd", ToolState::Starting);
    screen.press("alt-insert");
    assert!(screen.sees("work:Loading clangd, ty…"));
    say(&fake, &mut screen, "ty", ToolState::Ready);
    assert!(screen.sees("work:Loading clangd…"));
    say(&fake, &mut screen, "clangd", stopped("it crashed"));
    assert!(!screen.sees("work:Loading clangd…"));
}

/// A tool reports on a file that it has found nothing.
fn finds_nothing(fake: &Fake, screen: &mut Screen, tool: &str, file: &str, version: Option<u64>) {
    fake.say(
        Event::Diagnostics { unchecked_types: None, tool: tool.into(), path: path(file), version, items: vec![] },
        screen,
    );
}

/// The version of the newest text that the backend knows of a file. The window counts the versions.
fn newest(fake: &Fake, file: &str) -> Option<u64> {
    fake.take_messages();
    let state = fake.state();
    let version_of = |message: &ToBackend| match message {
        ToBackend::Sync(snapshot) if snapshot.path == path(file) => Some(snapshot.version),
        _ => None,
    };
    state.received.iter().rev().find_map(version_of)
}

/// Opens the panel with the problems, and a file in front that has none.
fn open_file(file: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[(file, "one"), ("other.py", "two")]);
    let mut screen = fake.open(&empty_folder("tools-reports"));
    screen.double_click(&format!("tree:{file}"));
    fake.work(&mut screen);
    screen.press("alt-6 escape");
    (fake, screen)
}

#[track_caller]
fn says(screen: &mut Screen, sentence: &str) {
    assert!(screen.sees(&format!("no problems:{sentence}")), "{sentence}");
}

#[test]
fn an_empty_list_says_who_has_reported_on_the_newest_text() {
    let (fake, mut screen) = open_file("a.py");
    let nobody = "ty and ruff have not reported on this text yet.";
    let both = "ty and ruff report no problems.";
    says(&mut screen, nobody);
    let version = newest(&fake, "a.py");
    finds_nothing(&fake, &mut screen, "ruff", "a.py", version);
    says(&mut screen, "ty has not reported on this text yet. ruff reports no problems.");
    finds_nothing(&fake, &mut screen, "ty", "a.py", version);
    says(&mut screen, both);

    // Nobody has reported on the next text, also if a late report on the last one comes in.
    screen.type_text("x");
    says(&mut screen, nobody);
    finds_nothing(&fake, &mut screen, "ty", "a.py", version);
    says(&mut screen, nobody);
    let version = newest(&fake, "a.py");
    for tool in ["ty", "ruff"] {
        finds_nothing(&fake, &mut screen, tool, "a.py", version);
    }
    says(&mut screen, both);
    // It ended, or the project is loaded anew.
    finds_nothing(&fake, &mut screen, "ruff", "a.py", None);
    says(&mut screen, "ruff has not reported on this text yet. ty reports no problems.");

    // Another file is in front.
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    says(&mut screen, nobody);
    finds_nothing(&fake, &mut screen, "ruff", "a.py", version);
    screen.press("ctrl-f4");
    says(&mut screen, both);
    // A tab that is opened again has a new text.
    screen.press("ctrl-z ctrl-f4");
    says(&mut screen, "No file is open.");
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    says(&mut screen, nobody);
}

#[test]
fn an_empty_list_says_why_a_tool_has_not_reported() {
    let starting = ToolState::Starting;
    for (file, states, expected) in [
        ("a.rs", &[("rust-analyzer", starting.clone())][..], "rust-analyzer is still starting."),
        ("a.c", &[("clangd", missing("x"))], "clangd is missing, so nothing has checked this."),
        ("a.zig", &[("zls", stopped("x"))], "zls has stopped, so nothing has checked this."),
        ("a.js", &[("tsc", ToolState::Ready)], "tsc has not reported on this text yet."),
        ("a.py", &[("ty", starting.clone()), ("ruff", starting.clone())], "ty and ruff are still starting."),
        (
            "a.py",
            &[("ty", missing("x")), ("ruff", missing("x"))],
            "ty and ruff are missing, so nothing has checked this.",
        ),
        (
            "a.py",
            &[("ty", stopped("x")), ("ruff", stopped("x"))],
            "ty and ruff have stopped, so nothing has checked this.",
        ),
        ("a.py", &[("ty", stopped("x")), ("ruff", missing("x"))], "ty has stopped. ruff is missing."),
        // The tools of other languages do not matter.
        ("a.py", &[("clangd", missing("x"))], "ty and ruff have not reported on this text yet."),
        ("a.txt", &[("ty", starting)], "Nothing checks this kind of file."),
        ("Makefile", &[], "Nothing checks this kind of file."),
    ] {
        let (fake, mut screen) = open_file(file);
        for (name, state) in states {
            say(&fake, &mut screen, name, state.clone());
        }
        says(&mut screen, expected);
    }
}

#[test]
fn a_tool_that_has_reported_is_named_beside_one_that_cannot() {
    let (fake, mut screen) = open_file("a.py");
    let version = newest(&fake, "a.py");
    for tool in ["ty", "ruff"] {
        finds_nothing(&fake, &mut screen, tool, "a.py", version);
    }
    for (state, expected) in [
        (missing("x"), "ruff is missing. ty reports no problems."),
        (ToolState::Starting, "ruff is still starting. ty reports no problems."),
        (ToolState::Ready, "ty and ruff report no problems."),
        (stopped("x"), "ruff has stopped. ty reports no problems."),
    ] {
        say(&fake, &mut screen, "ruff", state);
        says(&mut screen, expected);
    }
    // The next backend starts its tools anew, and nobody knows yet what they find.
    fake.end(&mut screen);
    says(&mut screen, "ty and ruff have not reported on this text yet.");
}

/// rustc is a tool of its own, which rust-analyzer runs. It reads the file on the disk.
#[test]
fn an_empty_list_says_that_rustc_has_not_seen_unsaved_text() {
    let (fake, mut screen) = open_file("a.rs");
    finds_nothing(&fake, &mut screen, "rust-analyzer", "a.rs", newest(&fake, "a.rs"));
    says(&mut screen, "rust-analyzer reports no problems.");
    screen.type_text("x");
    says(&mut screen, "rust-analyzer has not reported on this text yet.");
    finds_nothing(&fake, &mut screen, "rust-analyzer", "a.rs", newest(&fake, "a.rs"));
    says(&mut screen, "rust-analyzer reports no problems. rustc checks only saved text.");
    screen.press("ctrl-s");
    fake.work(&mut screen);
    says(&mut screen, "rust-analyzer reports no problems.");

    // No other tool waits for that.
    let (fake, mut screen) = open_file("a.js");
    screen.type_text("x");
    finds_nothing(&fake, &mut screen, "tsc", "a.js", newest(&fake, "a.js"));
    says(&mut screen, "tsc reports no problems.");
}

/// After too many ends there is no next backend until the user asks for one.
#[test]
fn what_the_tools_said_goes_away_with_the_last_backend() {
    let (fake, mut screen) = open_file("a.py");
    for _ in 0..5 {
        fake.end(&mut screen);
    }
    for tool in ["ty", "ruff"] {
        finds_nothing(&fake, &mut screen, tool, "a.py", newest(&fake, "a.py"));
    }
    let item = Diagnostic {
        start: Point { line: 0, utf16: 0 },
        end: Point { line: 0, utf16: 1 },
        severity: Severity::Warning,
        message: "wrong".into(),
        source: "ty".into(),
        code: None,
    };
    let found = Event::Diagnostics {
        unchecked_types: None,
        tool: "ty".into(),
        path: path("other.py"),
        version: None,
        items: vec![item],
    };
    fake.say(found, &mut screen);
    say(&fake, &mut screen, "ruff", ToolState::Starting);
    assert!(screen.sees("problems:1") && screen.sees("work:Loading ruff…"));
    fake.end(&mut screen);
    assert!(screen.sees("button:Restart") && screen.sees("problems:0") && !screen.sees("work:Loading ruff…"));
    says(&mut screen, "ty and ruff have not reported on this text yet.");
}

/// What a tool says can depend on the folder that the file is in.
#[test]
fn what_was_reported_does_not_move_to_another_place() {
    let (fake, mut screen) = open_file("a.py");
    screen.press("alt-insert").type_text("x").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("other.py").into()));
    fake.work(&mut screen);
    for tool in ["ty", "ruff"] {
        finds_nothing(&fake, &mut screen, tool, "other.py", newest(&fake, "other.py"));
    }
    says(&mut screen, "ty and ruff report no problems.");
    screen.press("ctrl-s").click("button:Cancel");
    says(&mut screen, "This text is not in a file yet, so nothing has checked it.");
    screen.press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("new.py").into()));
    fake.work(&mut screen);
    says(&mut screen, "ty and ruff have not reported on this text yet.");
}

#[test]
fn an_empty_list_does_not_blame_the_tools_for_a_text_that_they_never_get() {
    let fake = Fake::with_files(&[("a.py", "one")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("tools-untrusted"), crate::fake::FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.press("alt-6");
    says(&mut screen, "No file is open.");
    screen.press("alt-insert");
    says(&mut screen, "This text is not in a file yet, so nothing has checked it.");
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    says(&mut screen, "This folder is not trusted, so nothing has checked this.");
}

/// What TypeScript says about `a.js`, in which it has found nothing.
fn say_unchecked(fake: &Fake, screen: &mut Screen, unchecked_types: Option<protocol::UncheckedTypes>) {
    let version = newest(fake, "a.js");
    let (tool, path) = ("tsc".into(), path("a.js"));
    fake.say(Event::Diagnostics { tool, path, version, items: vec![], unchecked_types }, screen);
}

const CHECK: &str = "button:Check types…";

#[test]
fn checking_javascript_needs_permission_and_leaves_the_source_in_front() {
    let (fake, mut screen) = open_file("a.js");
    let create = || Some(protocol::UncheckedTypes::Create(path("sub/jsconfig.json")));
    say_unchecked(&fake, &mut screen, create());
    assert!(screen.sees("types:JavaScript types were not checked."));
    assert!(!screen.sees("no problems:tsc reports no problems."));
    screen.click(CHECK);
    let question = path("sub/jsconfig.json");
    let question = std::path::Path::new(&question).strip_prefix(crate::fake::FOLDER).unwrap().display().to_string();
    assert!(screen.sees(&format!("question:Add {question}?")));
    let detail = format!(
        "detail:TypeScript then checks the JavaScript in its folder and below. Some of what it reports may not be a mistake. \
         To undo this, delete the file. This will be in it:\n\n{}",
        protocol::JSCONFIG.trim_end()
    );
    assert!(screen.sees(&detail));
    screen.click("button:Cancel");
    fake.work(&mut screen);
    assert_eq!(fake.read("sub/jsconfig.json"), None);

    // The same with the keyboard alone.
    screen.press("alt-6 shift-tab").press_button().press_button();
    fake.work(&mut screen);
    assert_eq!(fake.read("sub/jsconfig.json").as_deref(), Some(protocol::JSCONFIG));
    assert!(screen.sees("tab:jsconfig.json"));
    screen.shows("one");
    // Adding it again after it was deleted does not open it twice.
    fake.write("sub/jsconfig.json", None);
    fake.work(&mut screen);
    say_unchecked(&fake, &mut screen, create());
    screen.click(CHECK).click("button:Add");
    fake.work(&mut screen);
    screen.press("alt-right alt-right").shows("one");
    // Another window can have been faster.
    say_unchecked(&fake, &mut screen, create());
    screen.click(CHECK).click("button:Add");
    fake.work(&mut screen);
    assert!(
        screen
            .sees(&format!("notice:{} was not created: this is not possible at the moment", path("sub/jsconfig.json")))
    );
}

/// What is wrong in there is up to others.
#[test]
fn nobody_is_told_to_check_the_types_of_a_package() {
    let fake = Fake::with_files(&[("Node_Modules/a.js", "one")]);
    let mut screen = fake.open(&empty_folder("tools-package"));
    screen.double_click("tree:Node_Modules");
    fake.work(&mut screen);
    screen.double_click("tree:a.js");
    fake.work(&mut screen);
    screen.press("alt-6 escape");
    let (tool, path) = ("tsc".into(), path("Node_Modules/a.js"));
    let unchecked_types = Some(protocol::UncheckedTypes::NoProject(0));
    fake.say(Event::Diagnostics { tool, path, version: Some(1), items: vec![], unchecked_types }, &mut screen);
    assert!(screen.sees("types:JavaScript types were not checked."));
}

/// Whether a screen reader is told this name for the list.
fn hears_list(screen: &mut Screen, name: &str) -> bool {
    hears(screen, "ListBox").iter().any(|list| list["label"] == name)
}

#[test]
fn the_list_says_what_keeps_javascript_from_being_checked() {
    use protocol::UncheckedTypes::*;
    let (fake, mut screen) = open_file("a.js");
    let config = || path("tsconfig.json");
    let unresolved = Unresolved { path: config(), check: false, revision: 0 };
    for (reason, advice) in [
        (NoProject(0), " Start this file with // @ts-check to check it alone."),
        (
            Configure(config()),
            " Set \"checkJs\" to true in compilerOptions in tsconfig.json, and remove \"noCheck\" if it is on.",
        ),
        (Excluded(path("sub/jsconfig.json")), " Include this file in sub/jsconfig.json."),
        (
            Excluded(config()),
            " Include this file in tsconfig.json and set \"allowJs\" and \"checkJs\" to true in compilerOptions.",
        ),
        (Directive, " Remove @ts-nocheck from this file to allow checks."),
    ] {
        say_unchecked(&fake, &mut screen, Some(reason));
        assert!(screen.sees(&format!("types:JavaScript types were not checked.{advice}")), "{advice}");
        assert!(!screen.sees(CHECK), "{advice}");
        assert!(hears_list(&mut screen, &format!("Problems: JavaScript types were not checked.{advice}")), "{advice}");
    }
    // Problems in another file do not hide it, also not from a screen reader.
    let at = Point { line: 0, utf16: 0 };
    let (severity, message, source) = (Severity::Error, "elsewhere".into(), "ty".into());
    let items = vec![Diagnostic { start: at, end: at, severity, message, source, code: None }];
    let (tool, path) = ("ty".into(), path("other.py"));
    fake.say(Event::Diagnostics { tool, path, version: None, items, unchecked_types: None }, &mut screen);
    assert!(screen.sees("problems:1") && screen.sees("problem:Error:elsewhere:ty:other.py:1"));
    let directive = "JavaScript types were not checked. Remove @ts-nocheck from this file to allow checks.";
    assert!(screen.sees(&format!("types:{directive}")) && hears_list(&mut screen, &format!("Problems: {directive}")));
    let (tool, path) = ("ty".into(), crate::fake::path("other.py"));
    fake.say(Event::Diagnostics { tool, path, version: None, items: vec![], unchecked_types: None }, &mut screen);
    // The line stays while the user types, or the list would jump with each letter.
    screen.press("escape").type_text("x");
    assert!(screen.sees("types:JavaScript types were not checked. Remove @ts-nocheck from this file to allow checks."));
    say_unchecked(&fake, &mut screen, Some(unresolved));
    assert!(screen.sees("types:Could not tell whether TypeScript checked JavaScript types."));
    say_unchecked(&fake, &mut screen, None);
    says(&mut screen, "tsc reports no problems.");
    say_unchecked(&fake, &mut screen, Some(Unknown));
    assert!(screen.sees("types:Could not tell whether TypeScript checked JavaScript types."));
    say_unchecked(&fake, &mut screen, None);
    says(&mut screen, "tsc reports no problems.");
    // Nobody knows any more what the last server knew.
    say_unchecked(&fake, &mut screen, Some(Directive));
    fake.end(&mut screen);
    assert!(
        !screen.sees("types:JavaScript types were not checked. Remove @ts-nocheck from this file to allow checks.")
    );
}
