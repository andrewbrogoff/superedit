//! One test of the project under the debugger: with the key at the caret or from the panel, what is shown meanwhile, and its result.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use crate::test_results::{beside, failed, passed, result, tell};
use protocol::{DebugRequest, Event, Frame, Response, Step, TestNews, TestOutcome, TestRunner, TestScope};

const DEBUG: &str = "ctrl-shift-f9";
const STOP: &str = "ctrl-f2";
const SEVERAL: &str = "notice:These are several tests. Choose one of them in the panel Tests, and debug that.";
const ONLY_ONE: &str =
    "notice:Only one test can be debugged at a time. Put the caret into it, or choose it in the panel Tests.";
const ONLY_PYTHON: &str = "notice:Only tests of Python can be debugged so far.";
const TESTS: &str = "import shop\n\ndef test_one():\n    assert shop.open\n\ndef test_cases(a):\n    assert a\n";

/// `test_a.py` is in front, with a breakpoint in the first test, where the caret is too.
fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("test_a.py", TESTS), ("shop.py", "open = 1\n")]);
    let mut screen = fake.open(&empty_folder("debugged-test"));
    screen.double_click("tree:test_a.py");
    fake.work(&mut screen);
    screen.press("down down down ctrl-f8");
    (fake, screen)
}

/// The name of the test that is to be debugged now, and nothing else is asked.
#[track_caller]
fn asked(fake: &Fake, screen: &mut Screen) -> String {
    fake.work(screen);
    let requests = fake.debugging();
    let [DebugRequest::DebugTest { runner: TestRunner::Pytest, scope, breakpoints }] = &requests[..] else {
        panic!("{requests:?}")
    };
    assert_eq!(breakpoints, &[(path("test_a.py"), vec![3])]);
    let TestScope::Named { path: file, name } = scope else { panic!("{scope:?}") };
    assert_eq!(file, &path("test_a.py"));
    name.clone()
}

/// The test that was asked for runs.
#[track_caller]
fn runs(fake: &Fake, screen: &mut Screen) -> String {
    let name = asked(fake, screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), screen);
    name
}

fn ends(fake: &Fake, screen: &mut Screen, results: Vec<TestNews>) {
    let mut news = vec![TestNews::Found(results.len() as u32)];
    news.extend(results);
    news.push(TestNews::End);
    tell(fake, screen, news);
    fake.say(Event::DebugEnded { exit: Some(0) }, screen);
}

fn pauses(fake: &Fake, screen: &mut Screen, file: &str, line: u32) {
    fake.say(Event::Stopped { thread: 1, reason: "breakpoint".into() }, screen);
    let frame = Frame { id: 1, name: "test_one".into(), place: Some((path(file), line)) };
    fake.answer_debugging(Ok(Response::Frames(vec![frame])), screen);
    fake.work(screen);
    fake.answer_debugging(Ok(Response::Variables(vec![])), screen);
    assert_eq!(screen.paused_line(), Some(line));
}

fn not_run(name: &str) -> TestNews {
    result("test_a.py", name, TestOutcome::NotRun, "")
}

#[test]
fn it_is_debugged_like_a_program_and_its_result_is_that_of_a_test() {
    let (fake, mut screen) = open();
    screen.double_click("tree:shop.py");
    fake.work(&mut screen);
    screen.double_click("tree:test_a.py").press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "test_one");
    assert!(screen.sees("lower title:Debug") && screen.sees("why:Tests: Running · test_one"));
    // The debugger hears of breakpoints, and the lines are those of the start.
    screen.press("up ctrl-f8");
    let lines = DebugRequest::Breakpoints { path: path("test_a.py"), lines: vec![3, 2] };
    assert_eq!(fake.debugging(), [lines]);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    screen.press("ctrl-f8");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    pauses(&fake, &mut screen, "test_a.py", 3);
    assert!(screen.sees("why:Stopped at a breakpoint") && screen.sees("program is:Paused"));
    screen.press("f8");
    assert_eq!(fake.debugging(), [DebugRequest::Step { thread: 1, step: Step::Over }]);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    // This file was open at the start. So if it is opened again, it is known that it is still the same.
    screen.double_click("tree:shop.py").press("ctrl-f4");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    pauses(&fake, &mut screen, "shop.py", 0);
    assert!(
        screen.sees("front:shop.py") && !screen.sees("note:Changed since the start, so lines may be wrong: shop.py")
    );
    screen.press("f9");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.say(Event::Output { text: "said by it".into() }, &mut screen);

    screen.double_click("tree:test_a.py");
    ends(&fake, &mut screen, vec![failed("test_one", "assert 0")]);
    assert!(screen.sees("button:test_one: failed. Run again") && screen.paused_line().is_none());
    assert!(screen.sees("why:Tests: 1 failed after 0.0 s · test_one") && !screen.sees(SEVERAL));
    // What it has printed is in both panels.
    assert_eq!(beside(&mut screen), "said by it");
    screen.press("alt-4");
    assert_eq!(beside(&mut screen), "said by it");
    // Whatever comes now is about nothing that is known.
    tell(&fake, &mut screen, vec![passed("test_one"), passed("test_cases")]);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    assert!(screen.sees("button:test_one: failed. Run again") && screen.sees("button:Run test_cases"));

    // Without the debugger, the other panel has nothing to say about it.
    screen.press("alt-shift-f10").press("alt-5");
    assert!(screen.sees("lower title:Debug") && screen.sees("why:"));
}

#[test]
fn a_debugged_test_has_its_buttons_after_a_program_ran_without_the_debugger() {
    let (fake, mut screen) = open();
    screen.press("shift-f10");
    fake.work(&mut screen);
    assert!(matches!(&*fake.debugging(), [DebugRequest::Run { .. }]));
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    assert!(screen.sees("lower title:Run"));
    screen.press(DEBUG);
    assert_eq!(asked(&fake, &mut screen), "test_one");
    runs(&fake, &mut screen);
    assert!(screen.sees("lower title:Debug") && screen.sees("button:Resume"));
}

#[test]
fn a_test_that_the_user_stops_has_no_result() {
    let (fake, mut screen) = open();
    screen.press(DEBUG);
    assert_eq!(asked(&fake, &mut screen), "test_one");
    // Another press while it is still starting changes nothing by itself.
    screen.press(DEBUG);
    assert!(screen.sees("question:The tests are still running."));
    screen.click("button:Cancel");
    assert_eq!(runs(&fake, &mut screen), "test_one");
    pauses(&fake, &mut screen, "test_a.py", 3);
    screen.press(STOP);
    assert_eq!(fake.debugging(), [DebugRequest::Stop]);
    ends(&fake, &mut screen, vec![failed("test_one", "")]);
    assert!(screen.paused_line().is_none() && screen.sees("button:Run test_one"));
    // The next one starts before the last is gone. What that still says is not about the next one.
    screen.press(DEBUG);
    fake.work(&mut screen);
    ends(&fake, &mut screen, vec![failed("test_one", "")]);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("button:Run test_one") && screen.sees("program is:Tests: Starting… · test_one"));
    runs(&fake, &mut screen);
    ends(&fake, &mut screen, vec![passed("test_one")]);
    assert!(screen.sees("button:test_one: passed. Run again"));
}

/// The breakpoints would be at other lines, so there is no choice to go on without a save.
#[test]
fn everything_must_be_saved_first() {
    let (fake, mut screen) = open();
    screen.type_text(" ").press(DEBUG);
    let detail = "The tests read the files on disk, without what is not saved in test_a.py. \
        So breakpoints could be at other lines there.";
    assert!(
        screen.sees("question:test_a.py has changes that are not saved.") && screen.sees(&format!("detail:{detail}"))
    );
    assert!(!screen.sees("button:Run saved files"));
    screen.click("button:Cancel");
    fake.work(&mut screen);
    assert_eq!((fake.debugging(), fake.read("test_a.py").unwrap()), (vec![], TESTS.into()));
    assert!(!screen.sees("notice:The tests were not started, because test_a.py is not saved"), "nothing was tried");
    screen.press(DEBUG).click("button:Save all and debug");
    assert_eq!(runs(&fake, &mut screen), "test_one");
    assert_ne!(fake.read("test_a.py").unwrap(), TESTS);
    ends(&fake, &mut screen, vec![passed("test_one")]);

    // The breakpoint moves with a line that is typed while the file is being saved, but not in the file.
    screen.type_text(" ").press(DEBUG).click("button:Save all and debug").press("home enter");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), []);
    assert!(screen.sees("notice:The tests were not started, because test_a.py is not saved"));
}

/// The usual way: run all, look at what has failed, change the file, and debug it.
#[test]
fn the_case_that_has_failed_is_chosen_after_a_change() {
    let (fake, mut screen) = open();
    let cases = ["test_cases[1]", "test_cases[2]", "test_cases[3]"];
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    ends(&fake, &mut screen, vec![failed("test_one", ""), passed(cases[0]), failed(cases[1], ""), passed(cases[2])]);
    screen.press("down down down");
    // The second time, the last run knows of no failure any more.
    for _ in 0..2 {
        screen.type_text(" ").press("ctrl-s");
        fake.work(&mut screen);
        screen.press(DEBUG);
        assert_eq!(runs(&fake, &mut screen), "test_cases");
        ends(&fake, &mut screen, cases.map(not_run).into());
        assert!(screen.sees("chosen test:test_cases[2]: not run, 12 ms"));
    }
    // What has failed now counts more.
    screen.press("ctrl-shift-f10");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    ends(&fake, &mut screen, vec![passed(cases[0]), passed(cases[1]), failed(cases[2], "")]);
    screen.press(DEBUG);
    assert!(screen.sees("chosen test:test_cases[3]: failed, 12 ms") && fake.debugging().is_empty());
}

#[test]
fn of_several_cases_the_user_chooses_one() {
    let (fake, mut screen) = open();
    // Nothing is known about them yet, so the start finds them.
    screen.press("down down down").press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "test_cases");
    ends(&fake, &mut screen, ["test_cases[1]", "test_cases[2]"].map(not_run).into());
    assert!(screen.sees("lower title:Tests") && screen.sees("chosen test:test_cases[1]: not run, 12 ms"));
    assert!(screen.sees("program is:Tests: Choose one of 2 to debug · test_cases") && screen.sees("line before all"));
    assert!(screen.sees(SEVERAL) && screen.sees("button:Run test_cases"), "a sign would look like a result");
    screen.press("ctrl-home");
    assert_eq!(screen.caret(), 0, "the keyboard has stayed in the text");
    // Now they are known. The key works in the list as it does in the text.
    screen.press("down down down down down").press(DEBUG).press("down").press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "test_cases[2]");
    assert!(!screen.sees(SEVERAL));
    ends(&fake, &mut screen, vec![passed("test_cases[2]")]);

    // A single one that is known says nothing about the others. The bad ones come first, but not those of another test.
    screen.press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "test_cases");
    let others = [result("shop.py", "test_cases[0]", TestOutcome::Failed, ""), failed("test_cases_too", "")];
    let cases = [passed("test_cases[1]"), failed("test_cases[2]", "")];
    ends(&fake, &mut screen, others.into_iter().chain(cases).collect());
    assert!(screen.sees("chosen test:test_cases[2]: failed, 12 ms"));
    screen.click("button:Debug: test_cases[2]");
    assert_eq!(runs(&fake, &mut screen), "test_cases[2]");
    ends(&fake, &mut screen, vec![not_run("test_cases[2]"), not_run("test_cases[3]")]);

    // Whoever runs all of them has no choice to make.
    screen.press("escape ctrl-shift-f10");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    ends(&fake, &mut screen, vec![passed("test_cases[1]"), passed("test_cases[2]")]);
    assert!(!screen.sees(SEVERAL) && screen.sees("chosen test:test_cases"));

    // After a change, there may be other ones.
    screen.press("escape").press("down").type_text(" ").press("up ctrl-s").press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "test_cases");
    ends(&fake, &mut screen, ["test_cases[1]", "test_cases[2]"].map(not_run).into());

    // A run that has crashed tells only of some, and the one that has crashed it is missing.
    screen.press("ctrl-shift-f10");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(3), passed("test_cases[1]"), passed("test_cases[2]")]);
    fake.say(Event::DebugEnded { exit: Some(139) }, &mut screen);
    screen.press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "test_cases");
}

/// So many as before are offered only if nothing else can be among them now.
#[test]
fn a_part_of_a_class_or_another_conftest_says_nothing_about_the_rest() {
    let (fake, mut screen) = open();
    let class = "class TestCart:\n    def test_price(self, a): pass\n    def test_empty(self): pass\n";
    screen.press("ctrl-end").type_text(class).press("ctrl-s");
    fake.work(&mut screen);
    let [one, two] = ["TestCart::test_price[1]", "TestCart::test_price[2]"];
    screen.press("up up").press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "TestCart::test_price");
    ends(&fake, &mut screen, vec![not_run(one), not_run(two)]);
    screen.press("up").press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "TestCart");
    ends(&fake, &mut screen, [one, two, "TestCart::test_empty"].map(not_run).into());

    fake.write("conftest.py", Some("import pytest"));
    fake.settle(&mut screen);
    screen.press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "TestCart");
}

#[test]
fn what_is_not_one_test_of_python_says_so() {
    let (fake, mut screen) = open();
    screen.press("alt-4").press(DEBUG);
    assert!(screen.sees(ONLY_ONE) && !screen.sees("debug test"));
    screen.press("escape ctrl-home").press(DEBUG);
    assert!(screen.sees(ONLY_ONE), "the caret is in no test");
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    assert!(!screen.sees(ONLY_ONE));
    ends(&fake, &mut screen, vec![passed("test_one")]);
    // The first line stands for all, and the second one for the file.
    screen.press("alt-4");
    assert!(screen.sees(&ONLY_ONE.replace("notice", "button")), "the button says why it does nothing");
    for _ in 0..2 {
        screen.press(DEBUG);
        assert!(screen.sees(ONLY_ONE) && fake.debugging().is_empty());
        screen.click("button:Dismiss").press("down");
    }
    screen.press(DEBUG);
    assert_eq!(runs(&fake, &mut screen), "test_one");

    let fake = Fake::with_files(&[("Cargo.toml", ""), ("a.rs", "#[test]\nfn right() {}\n")]);
    let mut screen = fake.open(&empty_folder("debugged-test"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.press(DEBUG);
    assert!(screen.sees(ONLY_PYTHON));
    screen.click("button:Dismiss");
    screen.press("alt-shift-f10");
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
    ends(&fake, &mut screen, vec![result("a", "right", TestOutcome::Passed, "")]);
    screen.press("alt-4");
    for _ in 0..3 {
        screen.press(DEBUG);
        assert!(screen.sees(ONLY_PYTHON));
        assert!(fake.debugging().is_empty());
        screen.click("button:Dismiss").press("down");
    }
}
