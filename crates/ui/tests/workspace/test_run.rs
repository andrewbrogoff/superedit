//! Running all tests of the project: which tool runs them, what is saved before, and what the window says about the result.

use crate::fake::{FOLDER, Fake, path, stamp};
use crate::screen::{Screen, empty_folder};
use crate::test_results::result;
use crate::test_signs::{self, asked_of, ends};
use gpui::{px, size};
use protocol::{DebugRequest, Event, Failure, Response, TestNews, TestOutcome, TestRunner, TestScope, ToolState};

const RUN: &str = "alt-shift-f10";
const STOP: &str = "ctrl-f2";
const QUESTION: &str = "question:Which tests do you want to run?";
const COMMAND: &str = "cargo test --workspace";
const NOT_COUNTED: &str = "note:Tests are not counted. Look in the output for how many ran.";

/// Opens a window for a project with these files, the last one in front.
fn open(files: &[&str]) -> (Fake, Screen) {
    let all: Vec<_> = files.iter().map(|name| (*name, "one\n")).collect();
    let fake = Fake::with_files(&all);
    let mut screen = fake.open(&empty_folder("tests"));
    for name in files.iter().filter(|name| !name.contains('/')) {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
    }
    (fake, screen)
}

/// The tests that were asked for run.
fn runs(fake: &Fake, screen: &mut Screen) {
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: COMMAND.into() }), screen);
    assert!(screen.sees("program is:Tests: Running") || screen.sees("program is:Tests, out of date: Running"));
}

const CARGO: DebugRequest = DebugRequest::RunTests(TestRunner::Cargo, TestScope::All);
const PYTEST: DebugRequest = DebugRequest::RunTests(TestRunner::Pytest, TestScope::All);
const NODE: DebugRequest = DebugRequest::RunTests(TestRunner::Node, TestScope::All);

#[test]
fn the_files_at_the_top_of_the_folder_say_which_tool_runs_the_tests() {
    for (file, request) in [
        ("Cargo.toml", CARGO),
        ("package.json", NODE),
        ("pyproject.toml", PYTEST),
        ("pytest.ini", PYTEST),
        ("setup.cfg", PYTEST),
        ("tox.ini", PYTEST),
        ("test_all.py", PYTEST),
    ] {
        let (fake, mut screen) = open(&["notes.txt", file]);
        screen.press("alt-4").click("button:Run all tests");
        assert_eq!(fake.debugging(), [request], "{file}");
    }
}

#[test]
fn if_several_tools_fit_the_user_picks_one_and_enter_picks_it_again() {
    let (fake, mut screen) = open(&["Cargo.toml", "setup.py"]);
    screen.press(RUN);
    assert!(screen.sees(QUESTION) && !screen.sees("button:JavaScript and TypeScript: node --test"));
    screen.click("button:Cancel");
    assert_eq!(fake.debugging(), []);
    screen.press(RUN).click("button:Python: pytest");
    assert_eq!(fake.debugging(), [PYTEST]);
    runs(&fake, &mut screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    screen.press(RUN).press_button();
    assert_eq!(fake.debugging(), [PYTEST]);
}

#[test]
fn if_no_tool_fits_the_user_can_still_pick_any() {
    let (fake, mut screen) = open(&["notes.txt", "part/Cargo.toml"]);
    for (answer, request) in
        [("Rust: cargo test", CARGO), ("Python: pytest", PYTEST), ("JavaScript and TypeScript: node --test", NODE)]
    {
        screen.press(RUN).click(&format!("button:{answer}"));
        assert_eq!(fake.debugging(), [request]);
        fake.answer_debugging(Err(Failure::Failed("no".into())), &mut screen);
    }
    screen.press(RUN).press("escape");
    assert_eq!(fake.debugging(), []);
}

#[test]
fn the_result_is_the_command_the_exit_code_and_the_time_but_never_that_all_passed() {
    let (fake, mut screen) = open(&["Cargo.toml"]);
    let text = |screen: &mut Screen| {
        screen.wait(100).press("alt-4 ctrl-a ctrl-c");
        let text = screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap();
        screen.press("escape");
        text
    };
    for (exit, wait, how) in [
        (Some(0), 3_210, "Exit code 0 after 3.2 s"),
        (Some(101), 60_000, "Exit code 101 after 1 min 0 s"),
        (None, 125_900, "No exit code after 2 min 5 s"),
    ] {
        screen.press(RUN);
        assert!(screen.sees("program is:Tests: Starting…"));
        // Building, or a slow answer, is no part of what is shown as the time of the tests.
        screen.wait(1000);
        runs(&fake, &mut screen);
        assert!(screen.sees("lower title:Tests") && screen.sees(&format!("note:{COMMAND}")));
        assert!(!screen.sees("button:Step over") && screen.sees("why:Running"));
        fake.say(Event::Output { text: format!("printed {wait}\n") }, &mut screen);
        screen.wait(wait);
        fake.say(Event::DebugEnded { exit }, &mut screen);
        assert!(screen.sees(&format!("why:{how}")) && screen.sees(&format!("program is:Tests: {how}")), "{how}");
        assert_eq!(screen.sees(NOT_COUNTED), exit == Some(0));
        assert_eq!(text(&mut screen), format!("printed {wait}\n"), "only what this run has printed");
    }
}

#[test]
fn node_counts_only_children_of_the_chosen_suite_towards_its_success() {
    let text = "import { describe, test } from 'node:test';
describe('cart', () => {});
describe('shop', () => test('cart', () => {}));";
    let (fake, mut screen) = test_signs::open("a.test.js", text);
    screen.click("button:Run cart");
    assert_eq!(
        asked_of(TestRunner::Node, &fake, &mut screen),
        TestScope::Named { path: path("a.test.js"), name: "cart".into() }
    );
    // A helper has its own cart suite. In this file cart is also the name of a test in another suite.
    let child = |file, suite: &str, name: &str| {
        let full = format!("{suite} > {name}");
        let TestNews::Result(mut test) = result(file, &full, TestOutcome::Passed, "") else { unreachable!() };
        test.around.push(suite.len() as u32);
        TestNews::Result(test)
    };
    ends(&fake, &mut screen, vec![child("helper.js", "cart", "total"), child("a.test.js", "shop", "cart")]);
    assert!(screen.sees("warning before all"));
    assert!(screen.sees("note:This test did not run, only others in this file with the same name."));
}

#[test]
fn node_requires_a_repeated_test_to_pass_every_time() {
    let text = "import { test } from 'node:test';\n\nfor (const skip of [false, true]) test('total', {skip});";
    use TestOutcome::{Passed, Skipped};
    for outcomes in [[Passed, Skipped], [Skipped, Passed]] {
        let (fake, mut screen) = test_signs::open("a.test.js", text);
        screen.click("button:Run total");
        asked_of(TestRunner::Node, &fake, &mut screen);
        let total = |outcome| result("a.test.js", "total", outcome, "");
        ends(&fake, &mut screen, outcomes.into_iter().map(total).collect());
        assert!(screen.sees("warning before all"));
        assert!(screen.sees("why:1 passed, 1 skipped, exit code 0 after 0.0 s · total"));
    }
}

#[test]
fn a_run_that_cannot_start_says_why() {
    let (fake, mut screen) = open(&["Cargo.toml"]);
    screen.press(RUN);
    let reason = "cargo was not found on PATH. It comes with Rust";
    fake.answer_debugging(Err(Failure::Unsupported(reason.into())), &mut screen);
    assert!(screen.sees(&format!("notice:The tests were not started: {reason}")));
    assert!(screen.sees("program is:Tests: Not started"));
    fake.say(Event::FileChanged { path: path("a"), stamp: None }, &mut screen);
    fake.say(Event::ChangesMissed, &mut screen);
    assert!(screen.sees("program is:Tests: Not started"), "there is no result that could be out of date");
}

#[test]
fn nothing_runs_without_a_folder_or_without_trust() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("tests"));
    screen.press(RUN);
    assert!(!screen.sees(QUESTION) && !screen.sees("question:Do you trust this folder?"));

    let fake = Fake::with_files(&[("Cargo.toml", "one\n")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("tests"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.press(RUN);
    assert!(screen.sees("question:Do you trust this folder?"));
    screen.click("button:Trust");
    assert_eq!(fake.debugging(), [], "the answer was about trust, not about the tests");
    screen.press(RUN);
    assert_eq!(fake.debugging(), [CARGO]);
}

#[test]
fn the_user_decides_what_happens_to_unsaved_changes() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs", "b.rs"]);
    // A new document is no part of the project yet.
    screen.press("alt-insert").type_text("new").press("alt-left").type_text("x");
    let detail = |names| format!("detail:The tests read the files on disk, without what is not saved in {names}.");
    screen.press(RUN);
    assert!(screen.sees("question:b.rs has changes that are not saved.") && screen.sees(&detail("b.rs")));
    screen.click("button:Cancel").press("alt-left").type_text("y").press(RUN);
    assert!(screen.sees("question:2 files have changes that are not saved.") && screen.sees(&detail("a.rs, b.rs")));
    assert_eq!((fake.debugging(), fake.saves().len()), (vec![], 0));

    screen.click("button:Run saved files");
    assert_eq!((fake.debugging(), fake.saves().len()), (vec![CARGO], 0));
    screen.press(STOP);
    (0..2).for_each(|_| fake.answer_debugging(Ok(Response::Done), &mut screen));

    screen.press(RUN).click("button:Save all and run");
    assert_eq!((fake.debugging(), fake.saves().len()), (vec![], 2), "the tests would read the old texts");
    assert!(!screen.cx.did_prompt_for_new_path());
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap() + &fake.read("b.rs").unwrap(), "yone\nxone\n");
    assert_eq!(fake.debugging(), [CARGO]);
    runs(&fake, &mut screen);
}

#[test]
fn a_save_that_is_under_way_is_waited_for_without_a_question() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    screen.type_text("x").press("ctrl-s").press(RUN);
    assert_eq!(fake.debugging(), []);
    // The tests will read this file as it is now.
    fake.say(Event::FileChanged { path: path("b.rs"), stamp: Some(stamp("")) }, &mut screen);
    fake.work(&mut screen);
    assert_eq!((fake.debugging(), fake.saves().len()), (vec![CARGO], 1));
    runs(&fake, &mut screen);
    assert!(!screen.sees("program is:Tests, out of date: Running"));
}

#[test]
fn nothing_runs_if_a_text_cannot_be_saved() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("x").press(RUN).click("button:Save all and run");
    fake.work(&mut screen);
    let failure = "notice:The tests were not started, because a.rs is not saved";
    assert!(screen.sees(failure));
    assert_eq!(fake.debugging(), []);

    // Only the last failure stays, and only until a start works.
    fake.state().save_failure = None;
    screen.press(RUN).click("button:Save all and run");
    fake.work(&mut screen);
    assert!(screen.sees(failure), "it is not known yet whether they run");
    fake.answer_debugging(Err(Failure::Failed("no".into())), &mut screen);
    let newer = "notice:The tests were not started: no";
    assert!(!screen.sees(failure) && screen.sees(newer));
    screen.press(RUN);
    runs(&fake, &mut screen);
    assert!(!screen.sees(newer));
}

/// Says that this file has another text now, or is gone. Returns whether the window calls the result out of date.
fn makes_outdated(fake: &Fake, screen: &mut Screen, file: &str, text: Option<&str>) -> bool {
    fake.say(Event::FileChanged { path: path(file), stamp: text.map(stamp) }, screen);
    let shown = std::path::Path::new(file).components().collect::<std::path::PathBuf>();
    let note = format!("note:Out of date: {} has changed since the start.", shown.display());
    let is_outdated = screen.sees(&note);
    assert_eq!(screen.sees("program is:Tests, out of date: Running"), is_outdated, "{file}");
    is_outdated
}

#[test]
fn a_change_during_the_run_makes_the_result_out_of_date() {
    // The window knows only the texts of open files. Those that go away stay closed, or it would ask about their unsaved texts.
    let fake = Fake::with_files(&[("Cargo.toml", "one\n"), ("gone.txt", "one\n"), ("src/lib.rs", "one\n")]);
    let mut screen = fake.open(&empty_folder("tests"));
    screen.double_click("tree:Cargo.toml");
    fake.work(&mut screen);
    for (file, text, is_change) in [
        ("src/lib.rs", Some("two"), true),
        ("src/new.rs", Some(""), true),
        ("src/lib.rs", None, true),
        ("gone.txt", None, true),
        ("new.txt", Some(""), true),
        // As it was at the start. News of a save can come late.
        ("Cargo.toml", Some("one\n"), false),
        ("Cargo.toml", Some("two"), true),
        // Cargo makes its folder under another name first.
        ("targetAbC123", None, false),
        // pytest does the same. Windows and macOS tell of the files in such a folder too, and they can still be there then.
        ("targetAbC123/CACHEDIR.TAG", None, false),
        ("targetAbC123/CACHEDIR.TAG", Some(""), false),
        ("pytest-cache-files-abc/README.md", None, false),
        ("pytest-cache-files-abc/README.md", Some(""), false),
        ("src/gone/a.rs", None, true),
        ("Cargo.lock", Some(""), false),
        ("src/.lib.rs.superedit-0", None, false),
        ("src/.lib.rs.superedit-3", Some(""), false),
        ("test.superedit-integration.py", Some("two"), true),
        ("src/.lib.rs.superedit-01", Some("two"), true),
        ("src/.lib.rs.superedit-0/test.py", Some("two"), true),
        ("src/__pycache__/a.pyc", Some(""), false),
        (".pytest_cache", None, false),
        (".hypothesis/a", Some(""), false),
        (".coverage", Some(""), false),
        (".coverage.computer.7.Xa", Some(""), false),
        (".coveragerc", Some(""), true),
        ("htmlcov/index.html", Some(""), false),
        ("htmlcov/class_index.html", Some(""), false),
        ("htmlcov/function_index.html", Some(""), false),
        ("htmlcov/.gitignore", Some(""), false),
        ("htmlcov/status.json", Some(""), false),
        ("htmlcov/main_py.html", Some(""), false),
        ("htmlcov/z_145eef247bfb46b6_init_py.html", Some(""), false),
        ("htmlcov/z_145eef247bfb46b6_core_pyx.html", Some(""), false),
        ("htmlcov/z_145eef247bfb46b6_.html", Some(""), true),
        ("htmlcov/z_preview.html", Some("two"), true),
        ("htmlcov/favicon_32_cb_c827f16f.png", Some(""), false),
        ("htmlcov/keybd_closed_cb_900cfef5.png", Some(""), false),
        ("htmlcov/style_cb_9ff733b0.css", Some(""), false),
        ("htmlcov/style.css", Some(""), false),
        ("htmlcov/coverage_html.js", Some(""), false),
        ("part/htmlcov/coverage_html_cb_ab12cd34.js", Some(""), false),
        ("src/htmlcov/mod.rs", Some("two"), true),
        ("src/htmlcov/mod.rs", None, true),
        ("src/htmlcov/main.js", Some("two"), true),
        ("src/htmlcov/price.ts", Some("two"), true),
        ("src/htmlcov/editor.html", Some("two"), true),
        ("src/htmlcov/theme.css", Some("two"), true),
        ("src/htmlcov/query.sql", Some("two"), true),
        ("src/htmlcov/fixture.json", Some("two"), true),
        ("src/htmlcov/worker.go", Some("two"), true),
        ("src/htmlcov", None, false),
        ("htmlcov/assets/index.html", Some("two"), true),
        ("htmlcov/chart.png", Some("two"), true),
        ("htmlcov/favicon_dark.png", Some("two"), true),
        ("htmlcov/keybd_layout.png", Some("two"), true),
        ("htmlcov/style_cb_notes.css", Some("two"), true),
        ("htmlcov/coverage_html_cb_notes.js", Some("two"), true),
        ("htmlcov/style_cb_1234abcd0.css", Some("two"), true),
        ("htmlcov/style_cb_1234xyz0.css", Some("two"), true),
        ("htmlcov/style_cb_1234567.css", Some("two"), true),
        ("src/__pycache__/helper.ts", Some("two"), true),
        ("src/.mypy_cache/items.json", Some(""), false),
        ("src/.hypothesis/a.toml", Some(""), false),
        ("src/.hypothesis/a.yaml", Some(""), false),
        ("src/.hypothesis/a.sh", Some("two"), true),
        ("src/htmlcov/coverage_html_cb_notes.py", Some("two"), true),
        ("src/.pytest_cache/test_total.py", Some("two"), true),
        ("src/.cache/.coverage.part/style.css", Some("two"), true),
        ("src/.ruff_cache/coverage_html.js", Some("two"), true),
        ("src/coverage.json/check.zig", Some("two"), true),
        ("coverage.xml", Some(""), false),
        ("part/coverage.json", Some(""), false),
        ("coverage.lcov", Some(""), false),
        ("part/Cargo.lock", Some(""), true),
    ] {
        screen.press(RUN);
        runs(&fake, &mut screen);
        assert_eq!(makes_outdated(&fake, &mut screen, file, text), is_change, "{file}");
        screen.press(STOP);
        fake.answer_debugging(Ok(Response::Done), &mut screen);
        // The next run would wait until the changed file is read.
        fake.work(&mut screen);
    }
}

#[test]
fn a_change_after_the_run_makes_the_result_out_of_date_until_the_next_run() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    let ended = "program is:Tests: Exit code 0 after 0.0 s";
    let outdated = ended.replace("Tests:", "Tests, out of date:");
    let run = |screen: &mut Screen| {
        screen.press(RUN);
        fake.work(screen);
        runs(&fake, screen);
        fake.say(Event::DebugEnded { exit: Some(0) }, screen);
        fake.settle(screen);
        assert!(screen.sees(ended) && !screen.sees(&outdated));
    };
    // What was saved for the tests is told only after their start.
    screen.type_text("x").press("ctrl-s");
    run(&mut screen);
    fake.write("a.rs", Some("other"));
    fake.work(&mut screen);
    assert!(screen.sees(&outdated));

    run(&mut screen);
    fake.say(Event::FileChanged { path: path("Cargo.lock"), stamp: Some(stamp("")) }, &mut screen);
    assert!(screen.sees(&outdated), "Cargo is over, so somebody else has written it");
    run(&mut screen);
    fake.say(
        Event::FileChanged { path: path("test.superedit-integration.py"), stamp: Some(stamp("changed")) },
        &mut screen,
    );
    assert!(screen.sees(&outdated));
    run(&mut screen);
    fake.say(Event::ChangesMissed, &mut screen);
    let missed = "note:Out of date: some changes may have been missed.";
    assert!(screen.sees(&outdated) && screen.sees(missed));
    run(&mut screen);
    fake.end(&mut screen);
    fake.work(&mut screen);
    assert!(screen.sees(&outdated) && screen.sees(missed));
}

#[test]
fn a_change_between_the_end_of_the_tests_and_the_answer_to_their_start_counts() {
    let (fake, mut screen) = open(&["Cargo.toml"]);
    screen.press(RUN);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    fake.say(Event::FileChanged { path: path("a.rs"), stamp: Some(stamp("")) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: COMMAND.into() }), &mut screen);
    assert!(screen.sees(OUTDATED));
}

#[test]
fn a_file_made_during_the_save_was_there_at_the_start() {
    for file in ["test_late.py", "new/test_late.py"] {
        let (fake, mut screen) = open(&["a.py"]);
        screen.type_text("x").press(RUN).click("button:Save all and run");
        fake.say(Event::FileChanged { path: path("never-seen"), stamp: None }, &mut screen);
        fake.say(Event::FileChanged { path: path(file), stamp: Some(stamp("")) }, &mut screen);
        fake.work(&mut screen);
        assert_eq!(fake.debugging(), [PYTEST]);
        runs(&fake, &mut screen);
        assert!(!makes_outdated(&fake, &mut screen, "never-seen", None));
        assert!(makes_outdated(&fake, &mut screen, file, None));
    }
}

/// Cargo.lock counts for whoever does not run Cargo.
#[test]
fn only_cargo_writes_its_lock_file() {
    let (fake, mut screen) = open(&["a.py"]);
    screen.press(RUN);
    runs(&fake, &mut screen);
    assert!(makes_outdated(&fake, &mut screen, "Cargo.lock", Some("")));
}

#[test]
fn either_the_tests_run_or_a_program_is_debugged() {
    let (fake, mut screen) = open(&["a.py"]);
    screen.press("ctrl-f8").press(RUN);
    runs(&fake, &mut screen);
    screen.press("down ctrl-f8");
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [], "without a debugger, nobody asks for breakpoints");
    screen.press("shift-f9");
    assert!(screen.sees("question:The tests are still running."));
    screen.click("button:Cancel").press("shift-f9").click("button:Stop and start again");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(matches!(fake.debugging()[..], [DebugRequest::Launch(_)]));
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("program is:Running") && screen.sees("lower title:Debug") && screen.sees("button:Step over"));
    screen.press(RUN);
    assert!(screen.sees("question:a.py is still being debugged."));
    screen.click("button:Stop and start again");
    assert_eq!(fake.debugging(), [DebugRequest::Stop, PYTEST]);
    // What the program still says is not about the tests.
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    runs(&fake, &mut screen);
    screen.type_text("x");
    let changed = "note:Changed since the start, so lines may be wrong: a.py";
    assert!(!screen.sees(changed), "there are no lines of a debugger");
}

#[test]
fn the_tests_can_be_stopped_and_end_with_the_backend() {
    let (fake, mut screen) = open(&["Cargo.toml"]);
    screen.press(RUN);
    runs(&fake, &mut screen);
    screen.click("button:Stop");
    assert_eq!(fake.debugging(), [DebugRequest::Stop]);
    fake.say(Event::DebugEnded { exit: None }, &mut screen);
    assert!(screen.sees("program is:Tests: Stopping…"), "something that they have started can still run");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("program is:Tests: Stopped"));

    screen.press(RUN);
    runs(&fake, &mut screen);
    fake.end(&mut screen);
    assert!(screen.sees("program is:Tests: The backend ended, and the tests with it"));

    fake.state().cannot_start = true;
    fake.end(&mut screen);
    screen.press(RUN);
    assert!(screen.sees("notice:The tests were not started: the backend ended"));
    assert!(screen.sees("program is:Tests: Not started"));
}

/// Runs the tests of a project of Cargo until they have ended.
fn run_once(fake: &Fake, screen: &mut Screen) {
    screen.press(RUN);
    runs(fake, screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, screen);
}

const ENDED: &str = "program is:Tests: Exit code 0 after 0.0 s";
const OUTDATED: &str = "program is:Tests, out of date: Exit code 0 after 0.0 s";

#[test]
fn both_ways_to_start_wait_for_the_saves_that_are_under_way() {
    for answer in ["Save all and run", "Run saved files"] {
        let (fake, mut screen) = open(&["Cargo.toml", "a.rs", "b.rs"]);
        screen.type_text("x").press("alt-left").type_text("y").press("ctrl-s").press(RUN);
        assert!(screen.sees("question:b.rs has changes that are not saved."));
        screen.click(&format!("button:{answer}"));
        assert_eq!(fake.debugging(), [], "{answer}: the tests would read the old text of a.rs");
        fake.work(&mut screen);
        assert_eq!(fake.debugging(), [CARGO], "{answer}");
        assert_eq!(fake.read("a.rs").unwrap(), "yone\n");
        let left_out = answer == "Run saved files";
        assert_eq!(fake.read("b.rs").unwrap(), if left_out { "one\n" } else { "xone\n" });
        runs(&fake, &mut screen);
        assert_eq!(screen.sees("note:Tested without what is not saved in b.rs."), left_out);
        fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
        assert_eq!(screen.sees("note:Tested without what is not saved in b.rs."), left_out);
        assert!(screen.sees(ENDED), "{answer}: what is left out is no change");
    }
}

/// The tests read only what is on disk, so typing changes nothing for them there.
#[test]
fn a_file_that_was_left_out_makes_the_result_out_of_date_only_when_it_is_saved() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    screen.type_text("x").press(RUN).click("button:Run saved files");
    runs(&fake, &mut screen);
    screen.type_text("y");
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    screen.type_text("z");
    assert!(screen.sees(ENDED));
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), "xyzone\n");
    assert!(screen.sees(OUTDATED) && screen.sees("note:Out of date: a.rs has changed since the start."));
}

/// A conflict is one of the unsaved texts that the user can leave out. Without that choice, nothing would start.
#[test]
fn a_file_in_conflict_can_be_left_out() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    screen.type_text("x");
    fake.write("a.rs", Some("theirs"));
    fake.work(&mut screen);
    screen.press(RUN).click("button:Run saved files");
    assert_eq!(fake.debugging(), [CARGO]);
    runs(&fake, &mut screen);
    assert!(!makes_outdated(&fake, &mut screen, "a.rs", Some("theirs")));
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    fake.write("a.rs", Some("one\n"));
    fake.work(&mut screen);
    assert!(screen.sees(OUTDATED) && screen.sees("note:Out of date: a.rs has changed since the start."));
}

#[test]
fn what_is_typed_during_the_save_is_not_tested_and_makes_the_result_out_of_date() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    screen.type_text("x").press(RUN).click("button:Save all and run");
    screen.type_text("y");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), "xone\n");
    assert_eq!(fake.debugging(), [CARGO]);
    fake.answer_debugging(Ok(Response::TestsStarted { command: COMMAND.into() }), &mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    assert!(screen.sees("program is:Tests, out of date: Running"));
    assert!(screen.sees("note:Out of date: a.rs has changed since the start."));

    // The same while another file is left out.
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs", "b.rs"]);
    screen.type_text("x").press("alt-left").type_text("y").press("ctrl-s").press(RUN);
    screen.click("button:Run saved files").type_text("z");
    fake.work(&mut screen);
    runs(&fake, &mut screen);
    assert!(screen.sees("note:Out of date: a.rs has changed since the start."));
}

#[test]
fn an_edit_makes_the_result_out_of_date() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    run_once(&fake, &mut screen);
    screen.press("alt-insert").type_text("no part of the project");
    assert!(screen.sees(ENDED));
    screen.press("alt-left").type_text("x");
    assert!(screen.sees(OUTDATED) && screen.sees("note:Out of date: a.rs has changed since the start."));
}

/// The state is told only once, so it counts for all later runs too.
#[test]
fn without_a_file_watcher_every_result_is_out_of_date() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    run_once(&fake, &mut screen);
    let say = |name: &str, state, screen: &mut Screen| fake.say(Event::Tool { name: name.into(), state }, screen);
    let stopped = || ToolState::Stopped { last_error: "too many folders".into() };
    say("ty", stopped(), &mut screen);
    say("file watcher", ToolState::Ready, &mut screen);
    assert!(screen.sees(ENDED));
    let reason = "note:Out of date: the file watcher may miss changes.";
    say("file watcher", stopped(), &mut screen);
    assert!(screen.sees(OUTDATED) && screen.sees(reason));
    run_once(&fake, &mut screen);
    assert!(screen.sees(OUTDATED) && screen.sees(reason));
    say("file watcher", ToolState::Ready, &mut screen);
    run_once(&fake, &mut screen);
    assert!(screen.sees(ENDED));
}

/// Cargo makes the lock file at most once in a run, and only if there is none.
#[test]
fn a_change_of_the_lock_file_by_somebody_else_counts() {
    let (fake, mut screen) = open(&["Cargo.toml"]);
    screen.press(RUN);
    runs(&fake, &mut screen);
    assert!(!makes_outdated(&fake, &mut screen, "Cargo.lock", Some("")));
    assert!(makes_outdated(&fake, &mut screen, "Cargo.lock", Some("other")));

    let (fake, mut screen) = open(&["Cargo.toml", "Cargo.lock"]);
    screen.press(RUN);
    runs(&fake, &mut screen);
    assert!(makes_outdated(&fake, &mut screen, "Cargo.lock", Some("other")));
}

/// The output of the last run would look like that of this one.
#[test]
fn a_start_that_does_not_happen_leaves_no_old_output() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    let output = |screen: &mut Screen| {
        screen.wait(100).press("alt-4 ctrl-a ctrl-c");
        let text = screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap();
        screen.press("escape");
        text
    };
    let print = |screen: &mut Screen| {
        screen.press(RUN);
        runs(&fake, screen);
        fake.say(Event::Output { text: "1 passed".into() }, screen);
        fake.say(Event::DebugEnded { exit: Some(0) }, screen);
        assert_eq!(output(screen), "1 passed");
    };
    print(&mut screen);
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("x").press(RUN).click("button:Save all and run");
    fake.work(&mut screen);
    assert!(screen.sees("program is:Tests: Not started") && !screen.sees(&format!("note:{COMMAND}")));
    assert_eq!(output(&mut screen), "\n");
}

#[test]
fn the_result_can_be_read_in_a_narrow_window() {
    let (fake, mut screen) = open(&["Cargo.toml", "a-long-name-of-a-program.py"]);
    screen.press(RUN).click("button:Rust: cargo test");
    runs(&fake, &mut screen);
    screen.wait(5_900);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    fake.say(Event::ChangesMissed, &mut screen);
    let result = "program is:Tests, out of date: Exit code 0 after 5.9 s";
    let bounds = |screen: &mut Screen, name: &str| screen.cx.debug_bounds(name.to_owned().leak()).unwrap();
    let whole = bounds(&mut screen, result).size.width;
    assert!(whole < px(360.0), "it is not cut in a wide window either: {whole}");
    screen.cx.simulate_resize(size(px(480.0), px(400.0)));
    assert_eq!(bounds(&mut screen, result).size.width, whole);
    let notes = bounds(&mut screen, "notes");
    let missed = "note:Out of date: some changes may have been missed.";
    // In the font of the tests, the last one takes two rows.
    for note in [missed, NOT_COUNTED] {
        let note = bounds(&mut screen, note);
        assert!(notes.top() <= note.top() && note.bottom() <= notes.bottom(), "{note:?} in {notes:?}");
    }
    assert_eq!(bounds(&mut screen, missed).top(), notes.top(), "the reason comes first");
    let (command, output) = (bounds(&mut screen, &format!("note:{COMMAND}")), bounds(&mut screen, "printout"));
    assert!(notes.bottom() <= command.top() && command.bottom() <= output.top(), "{command:?} above {output:?}");

    screen.cx.simulate_resize(ui::LEAST_SIZE);
    assert!(bounds(&mut screen, "button:Stop").right() < ui::LEAST_SIZE.width);
}
