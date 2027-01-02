//! What became of each test: the list, its words and signs, what a test says, and the way to it.

use crate::buttons::hears;
use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, point, px, size};
use proptest::prelude::*;
use protocol::{DebugRequest, Event, Response, TestNews, TestOutcome, TestResult, TestRunner, TestScope};

const RUN: &str = "alt-shift-f10";
const NOT_ALL: &str = "note:These are not all results. The output may say why.";
const OTHER_PACKAGES: &str = "note:Tests with the same names in other packages run too. Only the chosen target counts.";

pub fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("test_a.py", "import a\n\ndef test_a(): pass\n"), ("test_b.py", "one\n")]);
    let screen = fake.open(&empty_folder("test-results"));
    (fake, screen)
}

fn runs(fake: &Fake, screen: &mut Screen) {
    screen.press(RUN);
    fake.work(screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), screen);
}

/// A test in the third line of its file that took 12 ms.
pub fn result(file: &str, name: &str, outcome: TestOutcome, message: &str) -> TestNews {
    let (group, place) = (path(file), Some((path(file), 2)));
    TestNews::Result(TestResult {
        group,
        name: name.into(),
        name_repaired: false,
        is_suite: false,
        around: Vec::new(),
        outcome,
        microseconds: 12_345,
        message: message.into(),
        place,
    })
}

pub fn passed(name: &str) -> TestNews {
    result("test_a.py", name, TestOutcome::Passed, "")
}

pub fn failed(name: &str, message: &str) -> TestNews {
    result("test_a.py", name, TestOutcome::Failed, message)
}

pub fn tell(fake: &Fake, screen: &mut Screen, news: Vec<TestNews>) {
    fake.say(Event::Tests(news), screen);
}

/// Runs the tests to their end after 3.2 s.
fn run_all(fake: &Fake, screen: &mut Screen, news: Vec<TestNews>, exit: Option<i32>) {
    runs(fake, screen);
    tell(fake, screen, news);
    screen.wait(3_210);
    fake.say(Event::DebugEnded { exit }, screen);
}

/// The text beside the list, or the output in the panel Debug.
pub fn beside(screen: &mut Screen) -> String {
    screen.wait(100).click("printout").press("ctrl-a ctrl-c");
    screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap()
}

#[test]
fn the_list_fills_while_the_tests_run() {
    let (fake, mut screen) = open();
    screen.press("alt-4");
    assert!(screen.sees("note:No tests have run yet. Alt+Shift+F10 runs all of them."));
    screen.press(RUN);
    assert_eq!(fake.debugging().len(), 1);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    assert!(screen.sees("why:Running") && screen.sees("chosen test:All tests"));
    tell(&fake, &mut screen, vec![TestNews::Found(4)]);
    assert!(screen.sees("why:Running, 0 of 4"));
    tell(&fake, &mut screen, vec![passed("test_one"), failed("test_two", "no")]);
    assert!(screen.sees("why:Running, 2 of 4: 1 failed, 1 passed"));
    assert!(screen.sees("program is:Tests: Running, 2 of 4: 1 failed, 1 passed"));
    assert!(screen.sees("chosen test:All tests") && screen.sees("test:test_a.py: 1 failed, 1 passed"));
    assert!(screen.sees("test:test_two: failed, 12 ms") && screen.sees("test:test_one: passed, 12 ms"));
    assert!(screen.sees("cross before all"), "nobody has to wait for the end to know that");
    screen.press("down down");
    assert!(screen.sees("chosen test:test_two: failed, 12 ms"), "the list has the keyboard, although it is new");

    // What has a name of its own is no test, and has no place.
    let whole = TestResult {
        group: "package (lib)".into(),
        name: String::new(),
        name_repaired: false,
        is_suite: false,
        around: Vec::new(),
        outcome: TestOutcome::Unreadable,
        microseconds: 1_500_000,
        message: String::new(),
        place: None,
    };
    tell(&fake, &mut screen, vec![TestNews::Result(whole)]);
    assert!(screen.sees("test:package (lib): 1 could not be read"));
    assert!(screen.sees("test:All of it: could not be read, 1.5 s"));
    screen.click("test:All of it: could not be read, 1.5 s").press("enter up enter");
    fake.work(&mut screen);
    assert!(screen.sees("chosen test:package (lib): 1 could not be read") && screen.texts().is_empty());

    // The next run starts with nothing.
    screen.press(RUN).click("button:Stop and start again");
    assert!(screen.sees("chosen test:All tests") && !screen.sees("test:test_a.py: 1 failed, 1 passed"));
}

/// Only a whole report, exit code 0 and a test that has passed make a success.
#[test]
fn a_run_has_passed_only_if_everything_says_so() {
    use TestNews::{End, Found};
    use TestOutcome::*;
    let (fake, mut screen) = open();
    let one = |outcome| result("test_a.py", "test", outcome, "");
    for (news, exit, how, is_whole) in [
        (vec![Found(2), one(Passed), one(Passed), End], Some(0), "2 passed", true),
        (
            vec![Found(3), one(Skipped), one(ExpectedFailure), one(Passed), End],
            Some(0),
            "1 passed, 1 skipped, 1 failed as expected",
            true,
        ),
        (vec![Found(2), one(Passed), one(NoTests), End], Some(0), "1 passed, 1 file without tests", true),
        (vec![Found(2), one(NoTests), one(NoTests), End], Some(0), "2 files without tests, exit code 0", true),
        (vec![Found(1), one(Skipped), End], Some(0), "1 skipped, exit code 0", true),
        (vec![Found(1), one(ExpectedFailure), End], Some(0), "1 failed as expected, exit code 0", true),
        (vec![Found(1), one(Passed), End], Some(1), "1 passed, exit code 1", true),
        (vec![Found(1), one(Passed), End], None, "1 passed, no exit code", true),
        (vec![Found(0), End], Some(5), "No tests found, exit code 5", true),
        (vec![Found(1), one(Passed)], Some(0), "1 passed, exit code 0", false),
        (vec![Found(3), one(Passed), End], Some(0), "1 passed, 2 without a result, exit code 0", false),
        (vec![Found(3), End], Some(2), "3 without a result, exit code 2", false),
        (vec![Found(2), one(Failed), End], Some(1), "1 failed, 1 without a result", false),
        (vec![Found(2), one(Failed), one(Passed), End], Some(0), "1 failed, 1 passed", true),
        (vec![Found(1), one(SetupFailed), End], Some(1), "1 failed in setup", true),
        (vec![Found(1), one(CleanupFailed), End], Some(1), "1 failed in cleanup", true),
        (vec![Found(1), one(Unreadable), End], Some(1), "1 could not be read", true),
        (vec![Found(2), one(NotCounted), one(Passed)], Some(0), "1 passed, 1 not counted, exit code 0", false),
        (vec![Found(2), one(NotCounted), one(Passed), End], Some(0), "1 passed, 1 not counted, exit code 0", false),
        (vec![], Some(0), "Exit code 0", true),
    ] {
        let is_counted = !news.is_empty();
        run_all(&fake, &mut screen, news, exit);
        assert!(screen.sees(&format!("why:{how} after 3.2 s")), "{how}");
        assert_eq!(screen.sees("test:test: no tests reported, 12 ms"), how.contains("without tests"));
        let expected = match how {
            "2 passed" | "1 passed, 1 skipped, 1 failed as expected" | "1 passed, 1 file without tests" => "tick",
            _ if how.contains("1 failed, ") || how.contains("failed in") || how.contains("not be read") => "cross",
            _ => "warning",
        };
        let signs = ["tick", "cross", "warning"].map(|sign| (sign, screen.sees(&format!("{sign} before all"))));
        assert_eq!(signs, signs.map(|(sign, _)| (sign, sign == expected)), "{how}");
        assert_eq!(screen.sees(NOT_ALL), !is_whole, "{how}");
        let uncounted = "note:Tests are not counted. Look in the output for how many ran.";
        assert_eq!(screen.sees(uncounted), !is_counted, "{how}");
    }
}

#[test]
fn a_stopped_run_keeps_what_it_has_told_and_has_not_passed() {
    let (fake, mut screen) = open();
    runs(&fake, &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(2), passed("test_one"), TestNews::End]);
    assert!(!screen.sees("tick before all"), "it is not over yet");
    screen.click("button:Stop");
    tell(&fake, &mut screen, vec![failed("late", "")]);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("why:Stopped, 1 of 2: 1 passed") && screen.sees("warning before all") && !screen.sees(NOT_ALL));
    assert!(screen.sees("chosen test:All tests") && screen.sees("test:test_a.py: 1 passed"));
}

#[test]
fn a_test_shows_what_it_says_and_leads_to_its_place() {
    let (fake, mut screen) = open();
    let long = format!("assert 1 == 2\n{}the end", "line\n".repeat(100));
    let news = vec![TestNews::Found(2), passed("test_good"), failed("test_bad", &long), TestNews::End];
    run_all(&fake, &mut screen, news, Some(1));
    fake.say(Event::Output { text: "too late".into() }, &mut screen);
    screen.press("alt-4 down down");
    assert!(screen.sees("chosen test:test_bad: failed, 12 ms"));
    // The mistake is in the first line, and so that is in view.
    let printout = screen.cx.debug_bounds("printout").unwrap();
    screen.cx.simulate_click(printout.origin + point(px(30.0), px(12.0)), Default::default());
    screen.press("home shift-end ctrl-c");
    assert_eq!(screen.cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("assert 1 == 2"));
    assert_eq!(beside(&mut screen), long);

    screen.press("ctrl-f").type_text("the end").wait(100);
    assert!(screen.sees("find says:1 of 1"), "it can be searched");
    screen.press("escape").click("chosen test:test_bad: failed, 12 ms").press("enter");
    fake.work(&mut screen);
    assert_eq!((screen.text().as_str(), screen.caret()), ("import a\n\ndef test_a(): pass\n", 10));

    screen.press("alt-4 down");
    assert!(screen.sees("chosen test:test_good: passed, 12 ms"));
    screen.press("down");
    assert!(screen.sees("chosen test:test_good: passed, 12 ms"), "it is the last one");
    assert!(beside(&mut screen).starts_with("There is no message here."));
    screen.press("escape ctrl-home").double_click("test:test_bad: failed, 12 ms");
    assert_eq!((screen.caret(), screen.sees("chosen test:test_bad: failed, 12 ms")), (10, true));
    screen.press("alt-4 up up up");
    assert!(screen.sees("chosen test:All tests"));
    screen.press("shift-escape");
    assert!(!screen.sees("lower title:Tests"));
    screen.check_keyboard();
}

#[test]
fn a_file_opens_from_its_line_and_the_first_line_shows_the_whole_output() {
    let (fake, mut screen) = open();
    runs(&fake, &mut screen);
    fake.say(Event::Output { text: "all of it\n".into() }, &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(1), result("test_b.py", "test", TestOutcome::Skipped, "not here")]);
    assert_eq!(beside(&mut screen), "all of it\n");
    screen.press("alt-4 alt-4 enter");
    fake.work(&mut screen);
    assert!(screen.texts().is_empty(), "all tests together have no file");
    screen.press("down enter");
    fake.work(&mut screen);
    assert_eq!(screen.text(), "one\n");
    assert!(screen.sees("chosen test:test_b.py: 1 skipped"));
    screen.click("test:test: skipped, 12 ms");
    assert_eq!(beside(&mut screen), "not here");
    screen.click("test:All tests");
    assert_eq!(beside(&mut screen), "all of it\n");
}

#[test]
fn the_chosen_test_stays_in_view() {
    let (fake, mut screen) = open();
    let mut news = vec![TestNews::Found(40)];
    news.extend((0..40).map(|number| passed(&format!("test_{number}"))));
    run_all(&fake, &mut screen, news, Some(0));
    screen.press("alt-4").press(&["down"; 32].join(" "));
    assert!(screen.sees("chosen test:test_30: passed, 12 ms"));
    screen.press(&["up"; 32].join(" "));
    assert!(screen.sees("chosen test:All tests"));
}

/// A user debugs the program that the tests are about, and comes back.
#[test]
fn the_results_stay_while_a_program_is_debugged() {
    let (fake, mut screen) = open();
    screen.double_click("tree:test_b.py");
    fake.work(&mut screen);
    run_all(&fake, &mut screen, vec![TestNews::Found(1), passed("test_one"), TestNews::End], Some(0));
    fake.say(Event::Output { text: "nothing runs".into() }, &mut screen);
    screen.press("alt-5");
    assert!(screen.sees("lower title:Debug") && screen.sees("why:"), "the result is not about a program");
    screen.press("shift-f9");
    fake.work(&mut screen);
    assert!(matches!(fake.debugging()[..], [DebugRequest::Launch(_)]));
    fake.say(Event::DebugStarted { pid: Some(8) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.say(Event::Output { text: "by the program".into() }, &mut screen);
    tell(&fake, &mut screen, vec![failed("late", "")]);
    screen.wait(100);
    assert!(screen.sees("program is:Running") && screen.sees("lower title:Debug"));
    screen.press("alt-4");
    assert!(screen.sees("why:1 passed after 3.2 s") && screen.sees("tick before all"));
    assert!(screen.sees("test:test_one: passed, 12 ms") && !beside(&mut screen).contains("by the program"));
    let stops = hears(&mut screen, "Button").iter().filter(|button| button["label"] == "Stop").count();
    assert_eq!(stops, 1, "only the bar can stop the program from here");
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    assert!(screen.sees("why:1 passed after 3.2 s") && screen.sees("program is:Ended with exit code 1"));
    // Another file than at the start of the tests makes them out of date, whatever was started since.
    screen.press("escape").type_text("x");
    assert!(screen.sees("why:1 passed after 3.2 s, out of date") && screen.sees("program is:Ended with exit code 1"));
}

/// Nobody has watched the files while there was no backend.
#[test]
fn the_results_are_out_of_date_if_the_backend_ends_under_a_program() {
    let (fake, mut screen) = open();
    screen.double_click("tree:test_b.py");
    fake.work(&mut screen);
    run_all(&fake, &mut screen, vec![TestNews::Found(1), passed("test_one"), TestNews::End], Some(0));
    screen.press("shift-f9");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(8) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    screen.press("alt-4");
    assert!(screen.sees("why:1 passed after 3.2 s"));
    fake.end(&mut screen);
    assert!(screen.sees("why:1 passed after 3.2 s, out of date"));
    assert!(screen.sees("note:Out of date: some changes may have been missed."));
}

/// If something was told twice, nobody knows which of them counts.
#[test]
fn too_many_results_are_no_success() {
    let (fake, mut screen) = open();
    let twice = vec![TestNews::Found(1), passed("test_one"), passed("test_one"), TestNews::End];
    let long = vec![TestNews::Found(3), passed("test_one"), TestNews::NoRoom];
    for (news, how, note) in [
        (twice, "2 passed", "There are more results than tests. The output may say why."),
        (
            long,
            "1 passed, 2 without a result",
            "There are too many results to show all of them. The output may have more.",
        ),
    ] {
        run_all(&fake, &mut screen, news, Some(0));
        assert!(screen.sees(&format!("why:{how}, exit code 0 after 3.2 s")) && screen.sees("warning before all"));
        assert!(screen.sees(&format!("note:{note}")));
    }
}

#[test]
fn the_chosen_test_keeps_its_place_while_failures_come_above_it() {
    let (fake, mut screen) = open();
    runs(&fake, &mut screen);
    let mut news = vec![TestNews::Found(100)];
    news.extend((0..40).map(|number| passed(&format!("test_{number}"))));
    tell(&fake, &mut screen, news);
    let bad = |name: &str| result("test_b.py", name, TestOutcome::Failed, "");
    let chosen = "chosen test:test_10: passed, 12 ms";
    for (keys, first, second) in
        [("alt-4 ".to_owned() + &"down ".repeat(12), "a", "b"), ("up up down down".into(), "c", "d")]
    {
        screen.press(&keys);
        let place = screen.cx.debug_bounds(chosen).unwrap();
        tell(&fake, &mut screen, vec![bad(first), bad(second)]);
        assert_eq!(screen.cx.debug_bounds(chosen), Some(place));
    }
    // Its own file has a failure now, so all of that comes first.
    tell(&fake, &mut screen, vec![failed("test_bad", "")]);
    assert!(screen.sees(chosen));

    let scroll = |screen: &mut Screen, by| {
        let position = screen.place("tests").unwrap() + point(px(30.0), px(0.0));
        let delta = ScrollDelta::Pixels(point(px(0.0), by));
        screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
        screen.cx.debug_bounds(chosen)
    };
    // Only its lower half is in view.
    let above = screen.cx.debug_bounds(chosen).unwrap().top() - screen.cx.debug_bounds("tests").unwrap().top();
    let half = scroll(&mut screen, -above - px(12.0));
    assert_eq!(half.unwrap().top(), screen.cx.debug_bounds("tests").unwrap().top() - px(12.0));
    tell(&fake, &mut screen, vec![bad("half")]);
    assert_eq!(screen.cx.debug_bounds(chosen), half);

    scroll(&mut screen, px(-600.0));
    assert!(!screen.sees(chosen));
    tell(&fake, &mut screen, vec![bad("e")]);
    assert!(!screen.sees(chosen), "the user has scrolled away from it");
}

/// The debugger saves the file, which the tests have never seen.
#[test]
fn a_file_that_was_left_out_counts_once_a_program_has_saved_it() {
    let (fake, mut screen) = open();
    screen.double_click("tree:test_b.py");
    fake.work(&mut screen);
    screen.type_text("x").press(RUN).click("button:Run saved files");
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(1), passed("test_one"), TestNews::End]);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    assert!(screen.sees("why:1 passed after 0.0 s"));
    screen.press("shift-f9");
    // The news of the save comes only after the start.
    while fake.take_messages() | fake.do_file_work() | fake.tell(true) {
        screen.cx.run_until_parked();
    }
    assert!(matches!(fake.debugging()[..], [DebugRequest::Launch(_)]));
    fake.work(&mut screen);
    screen.press("alt-4");
    assert!(screen.sees("why:1 passed after 0.0 s, out of date"));
}

#[test]
fn something_has_the_keyboard_when_tests_or_a_program_take_the_place_below() {
    for panel in ["alt-4", "alt-5", "alt-6"] {
        for start in [RUN, "shift-f9"] {
            let (fake, mut screen) = open();
            screen.double_click("tree:test_a.py");
            fake.work(&mut screen);
            run_all(&fake, &mut screen, vec![TestNews::Found(1), passed("test_one"), TestNews::End], Some(0));
            screen.press(panel).press(start);
            fake.work(&mut screen);
            screen.check_keyboard();
            screen.press("escape").type_text("x");
            assert!(screen.text().contains('x'), "{panel} {start}");
        }
    }
}

/// An older Node may give no report, so the list that had the keyboard is gone.
#[test]
fn something_has_the_keyboard_when_the_next_tests_have_no_list() {
    let fake = Fake::with_files(&[("test_a.py", ""), ("package.json", "")]);
    let mut screen = fake.open(&empty_folder("test-results"));
    screen.press(RUN).click("button:Python: pytest");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(1), passed("test")]);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    screen.click("chosen test:All tests").press(RUN).click("button:JavaScript and TypeScript: node --test");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(8) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "node --test".into() }), &mut screen);
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    assert!(screen.sees("note:Tests are not counted. Look in the output for how many ran."));
    assert!(screen.sees("lower title:Tests") && !screen.sees("chosen test:All tests"));
    screen.check_keyboard();
}

fn with_cargo() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("Cargo.toml", "")]);
    let screen = fake.open(&empty_folder("test-results"));
    (fake, screen)
}

fn of_cargo(group: &str, name: &str, outcome: TestOutcome, message: &str) -> [TestNews; 2] {
    let (group, name, message) = (group.into(), name.into(), message.into());
    [
        TestNews::Found(1),
        TestNews::Result(TestResult {
            group,
            name,
            name_repaired: false,
            is_suite: false,
            around: Vec::new(),
            outcome,
            microseconds: 0,
            message,
            place: None,
        }),
    ]
}

/// Cargo tells of tests only when they are over, and neither how long each took nor where it is.
#[test]
fn the_list_of_cargo_promises_no_more_than_it_tells() {
    let (fake, mut screen) = with_cargo();
    runs(&fake, &mut screen);
    assert!(screen.sees("why:Running"));
    let mut news = of_cargo("first · lib first", "sums::wrong", TestOutcome::Failed, "left: 1").to_vec();
    news.extend(of_cargo("second · test api", "right", TestOutcome::Passed, ""));
    tell(&fake, &mut screen, news.clone());
    assert!(screen.sees("why:Running: 1 failed, 1 passed") && screen.sees("test:first · lib first: 1 failed"));
    screen.click("test:sums::wrong: failed");
    assert_eq!(beside(&mut screen), "left: 1");

    // It says so only while that line is the chosen one.
    let notice = "notice:It is not known where this is in the code.";
    for (row, is_said) in
        [("test:second · test api: 1 passed", true), ("test:All tests", false), ("test:right: passed", true)]
    {
        screen.click(row);
        assert!(!screen.sees(notice), "{row}");
        screen.press("enter");
        assert_eq!(screen.sees(notice), is_said, "{row}");
    }
    screen.click("button:Stop");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("why:Stopped: 1 failed, 1 passed") && screen.sees("cross before all"));

    news.push(TestNews::End);
    run_all(&fake, &mut screen, news, Some(101));
    assert!(!screen.sees(notice), "it was about the last run");
    assert!(screen.sees("why:1 failed, 1 passed after 3.2 s") && screen.sees("cross before all"));
}

#[test]
fn running_a_partial_cargo_group_again_keeps_the_same_tests() {
    use crate::test_signs::{HERE, asked_of, ends};
    use protocol::{TestRunner, TestScope};

    let (fake, mut screen) = with_cargo();
    let [_, right] = of_cargo("first · lib first", "right", TestOutcome::Passed, "");
    screen.press(RUN);
    assert_eq!(asked_of(TestRunner::Cargo, &fake, &mut screen), TestScope::All);
    ends(&fake, &mut screen, vec![right.clone()]);
    let one = TestScope::Cargo { features: vec![], group: "first · lib".into(), names: vec!["right".into()] };
    screen.click("test:right: passed").press(HERE);
    assert_eq!(asked_of(TestRunner::Cargo, &fake, &mut screen), one);
    ends(&fake, &mut screen, vec![right]);
    screen.click("test:first · lib first: 1 passed").press(HERE);
    assert_eq!(asked_of(TestRunner::Cargo, &fake, &mut screen), one);
    ends(&fake, &mut screen, vec![]);
    assert!(screen.sees("why:No tests ran, exit code 0 after 0.0 s · right"));
}

#[test]
fn cargo_has_a_tick_only_if_every_program_was_counted() {
    let (fake, mut screen) = with_cargo();
    run_all(&fake, &mut screen, vec![TestNews::End], Some(0));
    assert!(screen.sees("why:No tests found, exit code 0 after 3.2 s") && screen.sees("warning before all"));
    assert!(!screen.sees(OTHER_PACKAGES));

    let good = of_cargo("first · lib first", "right", TestOutcome::Passed, "");
    run_all(&fake, &mut screen, [&good[..], &[TestNews::End]].concat(), Some(0));
    assert!(screen.sees("why:1 passed after 3.2 s") && screen.sees("tick before all"));

    let other = of_cargo("first · test other", "", TestOutcome::NotCounted, "Nobody knows");
    run_all(&fake, &mut screen, [good, other].concat(), Some(0));
    assert!(screen.sees("why:1 passed, 1 not counted, exit code 0 after 3.2 s") && screen.sees("warning before all"));
    assert!(screen.sees("test:All of it: not counted") && screen.sees(NOT_ALL));

    // The build has failed, so there is only the output.
    run_all(&fake, &mut screen, vec![], Some(101));
    assert!(screen.sees("why:Exit code 101 after 3.2 s") && screen.sees("warning before all"));
    assert!(!screen.sees("chosen test:All tests"));
}

#[test]
fn cargo_reruns_an_uncounted_target_from_either_row() {
    let group = "first · test other";
    for row in ["test:first · test other: 1 not counted", "test:All of it: not counted"] {
        let (fake, mut screen) = with_cargo();
        let news = of_cargo(group, "", TestOutcome::NotCounted, "");
        run_all(&fake, &mut screen, news.to_vec(), Some(0));
        screen.click(row).click(&format!("button:Run again: {group}"));
        assert_eq!(
            fake.debugging(),
            [DebugRequest::RunTests(
                TestRunner::Cargo,
                TestScope::CargoTarget { group: group.into(), features: vec![] }
            )]
        );
    }
}

#[test]
fn cargo_keeps_the_listed_names_when_part_of_a_target_was_not_counted() {
    let (fake, mut screen) = with_cargo();
    let group = "first · test other";
    let good = of_cargo(group, "right", TestOutcome::Passed, "");
    let other = of_cargo(group, "", TestOutcome::NotCounted, "");
    run_all(&fake, &mut screen, [good, other].concat(), Some(0));
    screen.click("test:first · test other: 1 passed, 1 not counted").click(&format!("button:Run again: {group}"));
    let scope = TestScope::Cargo { features: vec![], group: group.into(), names: vec!["right".into()] };
    assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Cargo, scope)]);
}

#[test]
fn cargo_reruns_only_the_listed_tests_after_an_incomplete_report() {
    let (fake, mut screen) = with_cargo();
    let news = of_cargo("first · lib first", "right", TestOutcome::Passed, "");
    run_all(&fake, &mut screen, news.to_vec(), Some(101));
    screen.click("test:first · lib first: 1 passed");
    let scope = TestScope::Cargo { features: vec![], group: "first · lib".into(), names: vec!["right".into()] };
    for (button, exit, note) in [
        ("first · lib first", 0, OTHER_PACKAGES),
        ("right", 101, "note:A test in another package failed. See the output of all the tests."),
    ] {
        screen.click(&format!("button:Run again: {button}"));
        assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Cargo, scope.clone())]);
        fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
        fake.answer_debugging(
            Ok(Response::TestsStarted { command: "cargo test --workspace --lib".into() }),
            &mut screen,
        );
        tell(&fake, &mut screen, vec![TestNews::End]);
        fake.say(Event::DebugEnded { exit: Some(exit) }, &mut screen);
        assert!(screen.sees(&format!("why:No tests ran, exit code {exit} after 0.0 s · right")));
        assert!(screen.sees(note));
    }
}

#[test]
fn cargo_documentation_tests_can_only_run_with_all_tests() {
    let (fake, mut screen) = with_cargo();
    let mut news = of_cargo("first · doc first", "example", TestOutcome::Passed, "").to_vec();
    news.push(TestNews::End);
    run_all(&fake, &mut screen, news, Some(0));
    let why = "Run all tests to include Rust documentation tests.";
    screen.click("test:first · doc first: 1 passed").click(&format!("button:{why}"));
    assert!(screen.sees(&format!("notice:{why}")) && fake.debugging().is_empty());
    screen.press(RUN);
    assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Cargo, TestScope::All)]);
    assert!(!screen.sees(&format!("notice:{why}")));
}

/// This is what happens if pytest is missing. The output says it, and gets all of the room.
#[test]
fn tests_that_end_without_a_word_have_no_list() {
    let (fake, mut screen) = open();
    screen.press("alt-4").press(RUN);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), &mut screen);
    fake.say(Event::Output { text: "pytest is missing".into() }, &mut screen);
    assert!(screen.sees("chosen test:All tests") && screen.sees("note:python -m pytest"));
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    assert!(!screen.sees("chosen test:All tests") && screen.sees("note:python -m pytest"));
    screen.wait(100).press("ctrl-a ctrl-c");
    let copied = screen.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("pytest is missing"), "the output has the keyboard");
}

/// The first words are the most important ones, and the buttons must stay.
#[test]
fn a_long_result_pushes_nothing_out_of_the_bar() {
    let (fake, mut screen) = open();
    let mut news = vec![TestNews::Found(8)];
    news.extend(OUTCOMES.map(|outcome| result("test_a.py", "test", outcome, "")));
    run_all(&fake, &mut screen, news, Some(1));
    screen.press("alt-4 alt-4"); // The panel has a button with the same name.
    for width in [ui::LEAST_SIZE.width, px(520.0), px(1000.0)] {
        screen.cx.simulate_resize(size(width, px(400.0)));
        let stop = screen.cx.debug_bounds("button:Stop").unwrap();
        assert!(stop.right() < width, "{stop:?} in {width}");
    }
    let program = screen.cx.debug_bounds("program:Choose a program").unwrap();
    assert!(program.size.width > px(50.0) && screen.cx.debug_bounds("folder:project").unwrap().size.width > px(20.0));
}

/// The bar can cut it, so this may be the only place that has all of it.
#[test]
fn a_file_with_a_long_name_leaves_room_for_its_counts() {
    let (fake, mut screen) = open();
    let mut news = vec![TestNews::Found(4)];
    let outcomes = [TestOutcome::Failed, TestOutcome::Passed, TestOutcome::Skipped, TestOutcome::ExpectedFailure];
    news.extend(outcomes.map(|outcome| result("tests/test_with_a_long_name_for_a_file.py", "test", outcome, "")));
    run_all(&fake, &mut screen, news, Some(1));
    let counts = "state:1 failed, 1 passed, 1 skipped, 1 failed as expected";
    let mut width_in = |width| {
        screen.cx.simulate_resize(size(px(width), px(400.0)));
        screen.cx.debug_bounds(counts).unwrap().size.width
    };
    assert_eq!(width_in(1100.0), width_in(3000.0));
}

#[test]
fn a_narrow_window_shows_the_list_and_what_the_test_says() {
    let (fake, mut screen) = open();
    let name = "test_with_a_name_that_is_far_too_long_for_a_window_like_this";
    run_all(&fake, &mut screen, vec![TestNews::Found(1), failed(name, "no"), TestNews::End], Some(1));
    assert!(screen.sees("state:failed, 12 ms"));
    screen.cx.simulate_resize(size(px(480.0), px(400.0)));
    assert!(!screen.sees("state:failed, 12 ms"), "the name needs the room, and the cross is still there");
    let row = format!("test:{name}: failed, 12 ms").leak();
    let (row, printout) = (screen.cx.debug_bounds(row).unwrap(), screen.cx.debug_bounds("printout").unwrap());
    assert!(row.right() <= printout.left() && printout.right() <= px(480.0), "{row:?} {printout:?}");
    assert!(row.size.width > px(100.0) && printout.size.width > px(100.0), "{row:?} {printout:?}");
}

const OUTCOMES: [TestOutcome; 8] = [
    TestOutcome::Failed,
    TestOutcome::SetupFailed,
    TestOutcome::CleanupFailed,
    TestOutcome::Unreadable,
    TestOutcome::Passed,
    TestOutcome::Skipped,
    TestOutcome::ExpectedFailure,
    TestOutcome::NotCounted,
];

proptest! {
    #![proptest_config(ProptestConfig { cases: 30, failure_persistence: None, ..ProptestConfig::default() })]

    /// Files with a failure come first, and in each file its failed tests. Otherwise all stay in the order in which they came.
    #[test]
    fn what_has_failed_comes_first(tests in prop::collection::vec((0..3_usize, 0..OUTCOMES.len()), 0..9), cut in 0..9_usize) {
        let (fake, mut screen) = open();
        // Enough room for all lines.
        screen.cx.simulate_resize(size(px(1000.0), px(1400.0)));
        runs(&fake, &mut screen);
        let edge = screen.place("edge of the lower panel").unwrap();
        screen.cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::none());
        for y in [600.0, 500.0] {
            screen.cx.simulate_mouse_move(point(edge.x, px(y)), MouseButton::Left, Modifiers::none());
        }
        screen.cx.simulate_mouse_up(point(edge.x, px(500.0)), MouseButton::Left, Modifiers::none());
        let is_bad = |outcome: usize| outcome < 4;
        let news = tests.iter().enumerate();
        let news: Vec<_> = news.map(|(number, (file, outcome))| {
            result(&format!("file_{file}"), &format!("test_{number}"), OUTCOMES[*outcome], "")
        }).collect();
        let (first, second) = news.split_at(cut.min(news.len()));
        tell(&fake, &mut screen, vec![TestNews::Found(news.len() as u32)]);
        tell(&fake, &mut screen, first.to_vec());
        tell(&fake, &mut screen, second.to_vec());

        let when_bad = |file: usize| tests.iter().position(|(other, outcome)| *other == file && is_bad(*outcome));
        let when_there = |file: usize| tests.iter().position(|(other, _)| *other == file);
        let mut files: Vec<_> = (0..3).filter(|file| when_there(*file).is_some()).collect();
        files.sort_by_key(|file| (when_bad(*file).is_none(), when_bad(*file), when_there(*file)));
        let mut order = Vec::new();
        for file in files {
            let mut here: Vec<_> = (0..tests.len()).filter(|number| tests[*number].0 == file).collect();
            here.sort_by_key(|number| !is_bad(tests[*number].1));
            order.extend(here);
        }
        let words = ["failed", "failed in setup", "failed in cleanup", "could not be read", "passed", "skipped", "failed as expected", "not counted"];
        let mut last = px(0.0);
        for number in order {
            let outcome = tests[number].1;
            let row = format!("test_{number}: {}, 12 ms", words[outcome]);
            let sign = if is_bad(outcome) { "cross" } else if outcome == 4 { "tick" } else { "line" };
            prop_assert!(screen.sees(&format!("{sign} before {row}")), "{sign} before {row}");
            let row = format!("test:{row}");
            let row = screen.cx.debug_bounds(row.leak()).unwrap();
            prop_assert!(row.top() > last, "test_{number} of {tests:?}");
            last = row.top();
        }
        let sum = |here: &dyn Fn(usize) -> bool| {
            let count = |outcome| tests.iter().filter(|(file, other)| here(*file) && *other == outcome).count();
            let counts = words.iter().enumerate().map(|(outcome, words)| (count(outcome), words));
            counts.filter(|(count, _)| *count > 0).map(|(count, words)| format!("{count} {words}")).collect::<Vec<_>>().join(", ")
        };
        for (file, _) in &tests {
            let row = format!("test:file_{file}: {}", sum(&|other| other == *file));
            prop_assert!(screen.sees(&row), "{row}");
        }
        let all = format!("why:Running, {0} of {0}: {1}", tests.len(), sum(&|_| true));
        prop_assert!(tests.is_empty() || screen.sees(&all), "{all}");
    }
}

#[test]
fn node_tells_what_ran_and_where_without_promising_a_total() {
    let fake = Fake::with_files(&[("package.json", "{}"), ("a.test.js", "// line\n\ntest('one')")]);
    let mut screen = fake.open(&empty_folder("test-results"));
    runs(&fake, &mut screen);
    let one = result("a.test.js", "math > one", TestOutcome::Failed, "wrong");
    tell(&fake, &mut screen, vec![TestNews::Found(1), one]);
    assert!(screen.sees("why:Running: 1 failed") && screen.sees("test:a.test.js: 1 failed"));
    let helper = result("helper.js", "", TestOutcome::NoTests, "");
    tell(&fake, &mut screen, vec![TestNews::Found(1), helper, TestNews::End]);
    assert!(screen.sees("test:helper.js: no tests reported"));
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    screen.press("alt-4 down down");
    assert_eq!(beside(&mut screen), "wrong");
    screen.click("chosen test:math > one: failed, 12 ms").press("enter");
    fake.work(&mut screen);
    assert_eq!(screen.caret(), 9);
}
