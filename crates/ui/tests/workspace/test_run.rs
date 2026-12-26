//! Running all tests of the project: which tool runs them, what is saved before, and what the window says about the result.

use crate::fake::{FOLDER, Fake, path, stamp};
use crate::screen::{Screen, empty_folder};
use protocol::{DebugRequest, Event, Failure, Response, TestRunner};

const RUN: &str = "shift-f10";
const STOP: &str = "ctrl-f2";
const QUESTION: &str = "question:Which tests do you want to run?";
const COMMAND: &str = "cargo test --workspace";
const NOT_COUNTED: &str = "note:superedit does not count tests yet. The output says how many ran, or that none did.";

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
    assert!(screen.sees("program is:Tests: Running"));
}

const CARGO: DebugRequest = DebugRequest::RunTests(TestRunner::Cargo);
const PYTEST: DebugRequest = DebugRequest::RunTests(TestRunner::Pytest);
const NODE: DebugRequest = DebugRequest::RunTests(TestRunner::Node);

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
        screen.click("button:Run all tests");
        assert_eq!(fake.debugging(), [request], "{file}");
    }
}

#[test]
fn if_several_tools_fit_the_user_picks_one_and_enter_picks_it_again() {
    let (fake, mut screen) = open(&["Cargo.toml", "setup.py"]);
    screen.press(RUN);
    assert!(screen.sees(QUESTION) && !screen.sees("button:JavaScript: node --test"));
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
        [("Rust: cargo test", CARGO), ("Python: pytest", PYTEST), ("JavaScript: node --test", NODE)]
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
        screen.wait(100).press("alt-5 ctrl-a ctrl-c");
        let text = screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap();
        screen.press("escape");
        text
    };
    for (exit, wait, how) in [
        (Some(0), 3_210, "Ended with exit code 0 after 3.2 s"),
        (Some(101), 60_000, "Ended with exit code 101 after 1 min 0 s"),
        (None, 125_900, "Ended without an exit code after 2 min 5 s"),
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
    fake.work(&mut screen);
    assert_eq!((fake.debugging(), fake.saves().len()), (vec![CARGO], 1));
}

#[test]
fn nothing_runs_if_a_text_cannot_be_saved() {
    let (fake, mut screen) = open(&["Cargo.toml", "a.rs"]);
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("x").press(RUN).click("button:Save all and run");
    fake.work(&mut screen);
    assert!(screen.sees("notice:The tests were not started, because a.rs is not saved"));
    assert_eq!(fake.debugging(), []);
}

/// Says that this file has another text now, or is gone. Returns whether the window calls the result out of date.
fn makes_outdated(fake: &Fake, screen: &mut Screen, file: &str, text: Option<&str>) -> bool {
    fake.say(Event::FileChanged { path: path(file), stamp: text.map(stamp) }, screen);
    let shown = std::path::Path::new(file).components().collect::<std::path::PathBuf>();
    let note = format!("note:Out of date: {} has changed since the tests were started.", shown.display());
    let is_outdated = screen.sees(&note);
    assert_eq!(screen.sees("program is:Tests: Running, out of date"), is_outdated, "{file}");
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
        ("Cargo.lock", Some(""), false),
        ("src/.lib.rs.superedit-0", None, false),
        ("src/__pycache__/a.pyc", Some(""), false),
        (".pytest_cache", None, false),
        (".hypothesis/a", Some(""), false),
        (".coverage", Some(""), false),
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
    let ended = "program is:Tests: Ended with exit code 0 after 0.0 s";
    let outdated = format!("{ended}, out of date");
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
    screen.type_text("y");
    assert!(screen.sees(ended), "the file is still the same");
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.sees(&outdated));
    fake.write("a.rs", Some("other"));
    fake.work(&mut screen);
    assert!(screen.sees(&outdated));

    run(&mut screen);
    fake.say(Event::FileChanged { path: path("Cargo.lock"), stamp: Some(stamp("")) }, &mut screen);
    assert!(screen.sees(&outdated), "Cargo is over, so somebody else has written it");
    run(&mut screen);
    fake.say(Event::ChangesMissed, &mut screen);
    let missed = "note:Out of date: some changes may have been missed since the tests were started.";
    assert!(screen.sees(&outdated) && screen.sees(missed));
    run(&mut screen);
    fake.end(&mut screen);
    fake.work(&mut screen);
    assert!(screen.sees(&outdated) && screen.sees(missed));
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
    assert!(screen.sees("program is:Tests: Stopped"));
    assert_eq!(fake.debugging(), [DebugRequest::Stop]);
    fake.say(Event::DebugEnded { exit: None }, &mut screen);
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
