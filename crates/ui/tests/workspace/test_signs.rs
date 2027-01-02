//! The signs beside Rust and Python tests, and running a part of the tests: from a sign, with the key, from the panel and from "Files".

use crate::buttons::hears;
use crate::fake::{Fake, path, stamp};
use crate::screen::{Screen, empty_folder, on_this_system};
use crate::test_results::{result, tell};
use gpui::{ClipboardItem, Keystroke, Modifiers, MouseButton, point, px, size};
use proptest::prelude::*;
use protocol::{DebugRequest, Event, Response, TestNews, TestOutcome, TestResult, TestRunner, TestScope};

pub const HERE: &str = "ctrl-shift-f10";
const NO_TEST: &str = "notice:There is no test of Python, JavaScript or TypeScript here. The names of Python’s files with tests are like test_prices.py. Alt+Shift+F10 runs all tests.";

const TESTS: &str = "\
import pytest

@pytest.mark.parametrize('count', [1, 2])
def test_total(count):
    assert count

def helper():
    def test_inside(): pass

class TestBasket:
    size = 1

    def test_empty(self):
        pass

    class TestInner:
        async def test_deep(self): pass

    def fill(self): pass

class Prices(unittest.TestCase):
    def test_sum(self): pass

class Basket:
    def test_of_no_test(self): pass

if True:
    def test_last(): pass
";

/// All that has a sign in there, from top to bottom.
const SIGNS: [&str; 8] = [
    "test_total",
    "TestBasket",
    "TestBasket::test_empty",
    "TestBasket::TestInner",
    "TestBasket::TestInner::test_deep",
    "Prices",
    "Prices::test_sum",
    "test_last",
];

pub fn open(name: &str, text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[(name, text), ("other.py", "one\n")]);
    let mut screen = fake.open(&empty_folder("test-signs"));
    screen.cx.simulate_resize(size(px(1200.0), px(1200.0))); // All signs are in view, also above the panel.
    screen.double_click(&format!("tree:{name}"));
    fake.work(&mut screen);
    (fake, screen)
}

/// The result of a test in a line of `test_a.py`.
fn ran_at(line: usize, name: &str, outcome: TestOutcome) -> TestNews {
    let TestNews::Result(told) = result("test_a.py", name, outcome, "") else { unreachable!() };
    TestNews::Result(TestResult { place: Some((path("test_a.py"), line as u32)), ..told })
}

/// The result of one of `TESTS`.
fn ran(name: &str, outcome: TestOutcome) -> TestNews {
    let function = name.split('[').next().unwrap().rsplit("::").next().unwrap();
    ran_at(TESTS.lines().position(|line| line.contains(&format!("def {function}("))).unwrap(), name, outcome)
}

fn passed(name: &str) -> TestNews {
    ran(name, TestOutcome::Passed)
}

fn named(name: &str) -> TestScope {
    TestScope::Named { path: path("test_a.py"), name: name.into() }
}

/// The part of the tests that was asked for last. The request is answered, so they run.
#[track_caller]
fn asked(fake: &Fake, screen: &mut Screen) -> TestScope {
    asked_of(TestRunner::Pytest, fake, screen)
}

#[track_caller]
pub fn asked_of(runner: TestRunner, fake: &Fake, screen: &mut Screen) -> TestScope {
    fake.work(screen);
    let [DebugRequest::RunTests(asked, scope)] = &fake.debugging()[..] else { panic!("{:?}", fake.debugging()) };
    assert_eq!(*asked, runner);
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), screen);
    scope.clone()
}

/// Tells how the tests ended that run now.
pub fn ends(fake: &Fake, screen: &mut Screen, results: Vec<TestNews>) {
    let mut news = vec![TestNews::Found(results.len() as u32)];
    news.extend(results);
    news.push(TestNews::End);
    tell(fake, screen, news);
    fake.say(Event::DebugEnded { exit: Some(0) }, screen);
}

/// The names of the signs, as screen readers say them, from top to bottom.
pub fn signs(screen: &mut Screen) -> Vec<String> {
    let panel = screen.cx.debug_bounds("lower panel");
    let mut signs: Vec<_> = hears(screen, "Button")
        .iter()
        .filter_map(|aria| {
            let label = aria["label"].as_str().unwrap();
            let name = label.strip_prefix("Run ")?;
            let place = screen.place(&format!("button:{label}")).unwrap();
            panel.is_none_or(|panel| !panel.contains(&place)).then(|| (place.y, name.to_owned()))
        })
        .collect();
    signs.sort_by_key(|(y, _)| *y);
    signs.into_iter().map(|(_, name)| name).collect()
}

#[test]
fn a_sign_stands_beside_each_test_and_each_class_of_tests() {
    for (file, has_signs) in [
        ("test_a.py", true),
        ("a_test.py", true),
        ("tests.py", true),
        ("shop_tests.py", true),
        ("latest.py", false),
        ("a.py", false),
        ("test_a.rs", false),
    ] {
        let (_, mut screen) = open(file, TESTS);
        assert_eq!(signs(&mut screen), if has_signs { SIGNS.to_vec() } else { vec![] }, "{file}");
    }
    // The last line in view can be one of them.
    let (_, mut screen) = open("test_a.py", "class TestA:\n    def test_b(self): pass");
    assert_eq!(signs(&mut screen), ["TestA", "TestA::test_b"]);
    let class = screen.cx.debug_bounds("button:Run TestA").unwrap();
    let method = screen.cx.debug_bounds("button:Run TestA::test_b").unwrap();
    assert_eq!(class.bottom(), method.top());
    // They follow what is typed.
    let (_, mut screen) = open("test_a.py", "def test_a(): pass\n");
    screen.press("enter up").type_text("def test_new(): pass");
    assert_eq!(signs(&mut screen), ["test_new", "test_a"]);

    let text = "def help_a(): pass\nclass Help: pass\nclass Basket(unittest.TestCase): pass";
    let (_, mut screen) = open("test_a.py", text);
    screen.press("alt-4");
    assert!(screen.sees("button:Run all tests"));
    assert_eq!(signs(&mut screen), ["Basket"]);
}

/// It has a place of its own, between the number and the text.
#[test]
fn a_click_on_a_sign_runs_its_test_and_does_nothing_else() {
    let (fake, mut screen) = open("test_a.py", TESTS);
    for (name, line) in [("test_total", 3), ("TestBasket::TestInner", 15)] {
        let sign = screen.cx.debug_bounds(format!("button:Run {name}").leak()).unwrap();
        for x in [sign.left() + px(1.0), sign.right() - px(1.0)] {
            screen.cx.simulate_click(point(x, sign.center().y), Modifiers::none());
            assert_eq!(asked(&fake, &mut screen), named(name));
            screen.press("ctrl-f2");
            fake.answer_debugging(Ok(Response::Done), &mut screen);
        }
        assert_eq!((screen.breakpoints(), screen.caret()), (vec![], 0));
        // A little to the left and to the right are the number and the text.
        for expected in [vec![line], vec![]] {
            screen.cx.simulate_click(point(sign.left() - px(2.0), sign.center().y), Modifiers::none());
            assert_eq!((screen.breakpoints(), screen.caret()), (expected, 0));
        }
        screen.cx.simulate_click(point(sign.right() + px(2.0), sign.center().y), Modifiers::none());
        assert_eq!((screen.breakpoints(), screen.text()[..screen.caret()].lines().count()), (vec![], line as usize));
        screen.press("ctrl-home");
        assert_eq!(fake.debugging(), []);
    }
}

#[test]
fn the_key_runs_the_smallest_test_around_the_caret() {
    let file = || TestScope::File(path("test_a.py"));
    let check = |text: &str, places: Vec<(usize, TestScope)>| {
        let (fake, mut screen) = open("test_a.py", text);
        let mut line = 0;
        for (next, expected) in places {
            (line..next).for_each(|_| _ = screen.press("down"));
            line = next;
            screen.press(HERE);
            assert_eq!(asked(&fake, &mut screen), expected, "line {next}");
            screen.press("ctrl-f2");
            fake.answer_debugging(Ok(Response::Done), &mut screen);
        }
        (fake, screen)
    };
    // All that is above the name of a test belongs to it.
    let decorated = "\
import pytest
@pytest.mark.slow
@pytest.mark.parametrize(
    'count',
    [1, 2],
)
def test_total(count): pass
class TestBasket:
    @pytest.mark.slow
    def test_empty(self): pass
    size = 1
@pytest.mark.slow
def helper(): pass
";
    let mut places = vec![(0, file())];
    places.extend((1..7).map(|line| (line, named("test_total"))));
    places.push((7, named("TestBasket")));
    places.extend([8, 9].map(|line| (line, named("TestBasket::test_empty"))));
    places.extend([(10, named("TestBasket")), (11, file())]);
    check(decorated, places);
    let places = vec![
        (0, file()),
        (2, named("test_total")),
        (4, named("test_total")),
        (5, file()),
        (7, file()),
        (9, named("TestBasket")),
        (11, named("TestBasket")),
        (13, named("TestBasket::test_empty")),
        (15, named("TestBasket::TestInner")),
        (16, named("TestBasket::TestInner::test_deep")),
        (18, named("TestBasket")),
        (19, file()),
        (24, file()),
        (27, named("test_last")),
        (28, file()),
    ];
    let (fake, mut screen) = check(TESTS, places);

    // Elsewhere it says so, and only until something runs.
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    screen.press(HERE);
    assert!(fake.debugging().is_empty() && screen.sees(NO_TEST));
    screen.press("alt-left").press(HERE);
    asked(&fake, &mut screen);
    assert!(!screen.sees(NO_TEST));
}

#[test]
fn a_part_of_the_tests_is_started_like_all_of_them() {
    let (fake, mut screen) = open("test_a.py", TESTS);
    screen.press("down down down end").type_text(" ").click("button:Run TestBasket");
    assert!(screen.sees("question:test_a.py has changes that are not saved."));
    screen.click("button:Save all and run");
    assert_eq!(asked(&fake, &mut screen), named("TestBasket"));
    screen.press(HERE);
    assert!(screen.sees("question:The tests are still running."));
    screen.click("button:Stop and start again");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert_eq!(asked(&fake, &mut screen), named("test_total"));

    let fake = Fake::with_files(&[("test_a.py", TESTS)]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("test-signs"), crate::fake::FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:test_a.py");
    fake.work(&mut screen);
    screen.click("button:Run test_total");
    assert!(fake.debugging().is_empty() && screen.sees("button:Trust"));
}

/// The shape and the words of a sign say the same.
#[test]
fn a_sign_shows_what_became_of_its_test() {
    use TestOutcome::*;
    let (fake, mut screen) = open("test_a.py", TESTS);
    screen.press("alt-shift-f10");
    assert_eq!(asked(&fake, &mut screen), TestScope::All);
    // What is over cannot change any more, but of some cases the next one can still fail.
    tell(&fake, &mut screen, vec![TestNews::Found(7), passed("TestBasket::test_empty"), passed("test_total[1]")]);
    assert!(screen.sees("button:TestBasket::test_empty: passed. Run again"));
    assert!(screen.sees("tick before TestBasket::test_empty"));
    assert!(screen.sees("button:Run test_total") && screen.sees("triangle before test_total"));
    assert!(screen.sees("button:Run TestBasket") && screen.sees("triangle before TestBasket"));
    tell(
        &fake,
        &mut screen,
        vec![ran("test_total[a::b]", TestOutcome::Failed), ran("TestBasket::TestInner::test_deep", Skipped)],
    );
    assert!(screen.sees("button:test_total: 1 failed, 1 passed. Run again") && screen.sees("cross before test_total"));
    let others = [ran("Prices::test_sum", ExpectedFailure), ran("test_last[0]", SetupFailed), passed("test_last[1]")];
    tell(&fake, &mut screen, others.into_iter().chain([TestNews::End]).collect());
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    for (name, shape, words) in [
        ("TestBasket", "tick", "1 passed, 1 skipped"),
        ("TestBasket::TestInner", "line", "skipped"),
        ("TestBasket::TestInner::test_deep", "line", "skipped"),
        ("Prices", "line", "failed as expected"),
        ("test_last", "cross", "1 failed in setup, 1 passed"),
    ] {
        assert!(screen.sees(&format!("{shape} before {name}")), "{name}");
        let label = format!("button:{name}: {words}. Run again");
        assert!(screen.sees(&label), "{label}");
    }
    let place = screen.place("button:TestBasket: 1 passed, 1 skipped. Run again").unwrap();
    screen.cx.simulate_mouse_move(place, None::<MouseButton>, Modifiers::none());
    screen.wait(600);
    assert!(screen.sees("tooltip:TestBasket: 1 passed, 1 skipped. Run again"));
    screen.cx.simulate_click(place, Modifiers::none());
    assert_eq!(asked(&fake, &mut screen), named("TestBasket"));
}

/// The editor reads a changed text on another thread. Until then it does not know the test that was just pasted.
#[test]
fn a_text_that_is_not_read_yet_runs_nothing() {
    let (fake, mut screen) = open("test_a.py", "def test_a(): pass\n");
    screen.press("ctrl-end");
    let keys = ["ctrl-v", HERE].map(|key| Keystroke::parse(on_this_system(key).leak()).unwrap());
    screen.cx.update(|window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("def test_new(): pass".into()));
        for key in keys {
            window.dispatch_keystroke(key, cx);
        }
    });
    screen.cx.run_until_parked();
    let why = "notice:This file is still being read. Try again.";
    assert!(fake.debugging().is_empty() && screen.sees(why) && !screen.sees("button:Save all and run"));
    screen.press(HERE).click("button:Save all and run");
    assert_eq!(asked(&fake, &mut screen), named("test_new"));
    assert!(!screen.sees(why));
}

#[test]
fn a_test_name_is_never_cut_short_to_run_another_test() {
    let prefix = format!("test_{}", "a".repeat(995));
    let text = format!("def {prefix}(): pass\ndef {prefix}x(): pass");
    let (fake, mut screen) = open("test_a.py", &text);
    assert_eq!(signs(&mut screen), [prefix.as_str()]);
    screen.press("ctrl-end").press(HERE);
    let why = "notice:The name of this test is too long to run it alone. Run its file.";
    assert!(fake.debugging().is_empty() && screen.sees(why));
    screen.press("ctrl-home").click(&format!("button:Run {prefix}"));
    assert_eq!(asked(&fake, &mut screen), named(&prefix));

    // The limit counts characters, including the class and the separator.
    let method = format!("test_{}", "é".repeat(988));
    let text = format!("class TestA:\n    def {method}(self): pass\n    def {method}x(self): pass");
    let (fake, mut screen) = open("test_a.py", &text);
    let full = format!("TestA::{method}");
    assert_eq!(signs(&mut screen), ["TestA", &full]);
    screen.press("ctrl-end").press(HERE);
    assert!(fake.debugging().is_empty() && screen.sees(why));
    screen.press("ctrl-home").click(&format!("button:Run {full}"));
    assert_eq!(asked(&fake, &mut screen), named(&full));

    let text = format!("class Test{}:\n    def test_a(self): pass", "a".repeat(4000));
    let (fake, mut screen) = open("test_a.py", &text);
    assert!(signs(&mut screen).is_empty());
    screen.press("ctrl-end").press(HERE);
    assert!(fake.debugging().is_empty() && screen.sees(why));
}

/// It would run the later one, and the user would take that for this one.
#[test]
fn a_test_that_a_later_one_replaces_is_not_run() {
    let text = "\
def test_a(): pass
def test_a(): pass
class TestB:
    def test_c(self): pass
    def test_c(self): pass
class TestB:
    def test_a(self): pass
    def test_d(self): pass
if WINDOWS:
    def test_e(): pass
else:
    def test_e(): pass
";
    let why = "notice:A later one with the same name replaces this test, so Python never runs it.";
    let last = |line| match line {
        1 => Some("test_a"),
        5 => Some("TestB"),
        6 => Some("TestB::test_a"),
        7 => Some("TestB::test_d"),
        9 | 11 => Some("test_e"),
        _ => None,
    };
    for line in (0..12).filter(|line| ![8, 10].contains(line)) {
        let (fake, mut screen) = open("test_a.py", text);
        (0..line).for_each(|_| _ = screen.press("down"));
        screen.press(HERE);
        match last(line) {
            Some(name) => assert_eq!(asked(&fake, &mut screen), named(name), "line {line}"),
            None => assert!(fake.debugging().is_empty() && screen.sees(why), "line {line}"),
        }
    }
    // A branch does not give Python a new scope. The later definition is unconditional in the file or class.
    for (text, keys, name) in [
        ("if True:\n    def test_total(): pass\ndef test_total(): pass", "down", "test_total"),
        (
            "class TestA:\n    if WINDOWS:\n        def test_b(self): pass\n    @mark\n    def test_b(self): pass",
            "down down",
            "TestA::test_b",
        ),
    ] {
        let (fake, mut screen) = open("test_a.py", text);
        screen.press(keys).press(HERE);
        assert!(fake.debugging().is_empty() && screen.sees(why), "{text}");
        screen.press("ctrl-end").press(HERE);
        assert_eq!(asked(&fake, &mut screen), named(name));
    }
    // The same with a click on a method whose class is replaced.
    let text = "if WINDOWS:\n    class TestA:\n        def test_b(self): pass\nclass TestA: pass\n";
    let (fake, mut screen) = open("test_a.py", text);
    screen.click("button:Run TestA::test_b");
    assert!(fake.debugging().is_empty() && screen.sees(why));
}

/// Python only knows the last one of a name in the same place. pytest says in which line it is.
#[test]
fn of_tests_with_the_same_name_only_the_one_that_ran_has_a_result() {
    let text = "\
if WINDOWS:
    def test_a(): pass
else:
    def test_a(): pass
class TestB:
    def test_c(self): pass
class TestB:
    def test_c(self): pass
class TestD(TestB): pass
class TestE(Elsewhere): pass
";
    let (fake, mut screen) = open("test_a.py", text);
    screen.press("alt-shift-f10");
    asked(&fake, &mut screen);
    let TestNews::Result(of_another_file) = result("test_a.py", "TestE::test_f", TestOutcome::Skipped, "") else {
        unreachable!()
    };
    let of_another_file = TestResult { place: Some((path("other.py"), 0)), ..of_another_file };
    let results = vec![
        ran_at(1, "test_a", TestOutcome::Passed),
        ran_at(7, "TestB::test_c", TestOutcome::Failed),
        ran_at(7, "TestD::test_c", TestOutcome::Passed),
        TestNews::Result(of_another_file),
    ];
    ends(&fake, &mut screen, results);
    let mut buttons: Vec<_> =
        ["test_a: passed", "TestB: failed", "TestB::test_c: failed", "TestD: passed", "TestE: skipped"]
            .iter()
            .map(|name| (format!("button:{name}. Run again"), true))
            .collect();
    buttons.extend(["test_a", "TestB", "TestB::test_c"].map(|name| (format!("button:Run {name}"), false)));
    let mut lines: Vec<_> = buttons
        .iter()
        .map(|(name, has_result)| (screen.place(name).unwrap_or_else(|| panic!("no {name}")).y, *has_result))
        .collect();
    lines.sort_by_key(|(y, _)| *y);
    let has_result: Vec<_> = lines.into_iter().map(|(_, has_result)| has_result).collect();
    assert_eq!(has_result, [true, false, false, false, true, true, true, true]);
}

/// Neither the panel nor a sign may promise more than what ran.
#[test]
fn one_test_that_has_passed_is_not_taken_for_all() {
    let (fake, mut screen) = open("test_a.py", TESTS);
    for (scope, what, results, ticks) in [
        (named("test_total[1]"), "test_total[1]", vec!["test_total[1]"], vec![]),
        (
            named("TestBasket::test_empty"),
            "TestBasket::test_empty",
            vec!["TestBasket::test_empty"],
            vec!["TestBasket::test_empty"],
        ),
        (named("test_total"), "test_total", vec!["test_total[1]", "test_total[2]"], vec!["test_total"]),
        (
            TestScope::File(path("test_a.py")),
            "test_a.py",
            vec!["TestBasket::test_empty"],
            vec!["TestBasket", "TestBasket::test_empty"],
        ),
    ] {
        // Everything has a line in the list, from which it can run again.
        screen.press("alt-4").press("alt-shift-f10");
        asked(&fake, &mut screen);
        ends(&fake, &mut screen, ["test_total[1]", "test_total[2]", "TestBasket::test_empty"].map(passed).to_vec());
        match &scope {
            TestScope::Named { name, .. } if what == "test_total" => {
                screen.click(&format!("button:{name}: 2 passed. Run again"))
            }
            TestScope::Named { name, .. } => screen.click(&format!("test:{name}: passed, 12 ms")).press(HERE),
            _ => screen.click("test:test_a.py: 3 passed").press(HERE),
        };
        assert_eq!(asked(&fake, &mut screen), scope);
        assert!(
            screen.sees(&format!("program is:Tests: Running · {what}"))
                && screen.sees(&format!("why:Running · {what}"))
        );
        ends(&fake, &mut screen, results.iter().map(|name| passed(name)).collect());
        assert!(screen.sees(&format!("chosen test:{what}")) && screen.sees("tick before all"));
        // pytest runs only what was asked for.
        assert!(!screen.sees("note:This test did not run, only others in this file with the same name."));
        assert!(screen.sees(&format!("why:{} passed after 0.0 s · {what}", results.len())));
        let has_tick = |name: &&str| screen.sees(&format!("tick before {name}"));
        assert_eq!(SIGNS.into_iter().filter(has_tick).collect::<Vec<_>>(), ticks_in_order(&ticks), "{what}");
        screen.press("alt-4");
        if screen.sees("lower title:Tests") {
            screen.press("alt-4");
        }
    }
}

fn ticks_in_order(ticks: &[&'static str]) -> Vec<&'static str> {
    SIGNS.into_iter().filter(|name| ticks.contains(name)).collect()
}

#[test]
fn a_rerun_waiting_for_a_save_uses_the_new_name() {
    for (choice, before_answer) in [("Save all and run", true), ("Save all and run", false), ("Run saved files", true)]
    {
        let (fake, mut screen) = open("test_a.py", TESTS);
        screen.press(HERE);
        assert_eq!(asked(&fake, &mut screen), TestScope::File(path("test_a.py")));
        ends(&fake, &mut screen, vec![passed("test_total")]);
        screen.press("ctrl-end enter");
        screen.click("tree:test_a.py").press("shift-f6").type_text("test_b").press("enter");
        screen.click("button:Run again: test_a.py");
        if before_answer {
            fake.work(&mut screen);
        }
        screen.click(&format!("button:{choice}"));
        assert_eq!(asked(&fake, &mut screen), TestScope::File(path("test_b.py")));
        assert!(screen.sees("chosen test:test_b.py"));
        if choice == "Run saved files" {
            ends(&fake, &mut screen, vec![result("test_b.py", "test_total", TestOutcome::Passed, "")]);
            assert!(screen.sees("note:Tested without what is not saved in test_b.py."));
        }
    }
}

#[test]
fn a_restart_follows_a_move_confirmed_while_asking_to_stop() {
    let (fake, mut screen) = open("test_a.py", TESTS);
    screen.click("button:Run test_total");
    assert_eq!(asked(&fake, &mut screen), named("test_total"));
    screen.click("tree:test_a.py").press("shift-f6").type_text("test_b").press("enter");
    screen.click("button:Run again: test_total");
    fake.work(&mut screen);
    screen.click("button:Stop and start again");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert_eq!(asked(&fake, &mut screen), TestScope::Named { path: path("test_b.py"), name: "test_total".into() });
}

#[test]
fn a_rerun_follows_successful_moves_but_the_report_keeps_the_original_name() {
    let file = TestScope::File(path("test_c.py"));
    let test = TestScope::Named { path: path("test_c.py"), name: "test_total".into() };
    for (row, label, scope) in [
        (None, "test_c.py", file.clone()),
        (Some("test:test_a.py: 1 passed"), "test_c.py", file),
        (Some("test:test_total: passed, 12 ms"), "test_total", test),
    ] {
        let (fake, mut screen) = open("test_a.py", TESTS);
        screen.press(HERE);
        assert_eq!(asked(&fake, &mut screen), TestScope::File(path("test_a.py")));
        ends(&fake, &mut screen, vec![passed("test_total")]);
        for (from, to) in [("test_a", "taken"), ("test_a", "test_b"), ("test_b", "test_c")] {
            screen.click(&format!("tree:{from}.py")).press("shift-f6").type_text(to).press("enter");
            if to == "taken" {
                fake.write("taken.py", Some(""));
            }
            fake.work(&mut screen);
            screen.press("escape");
        }
        assert!(screen.sees("test:test_a.py: 1 passed"));
        if let Some(row) = row {
            screen.press("ctrl-f4");
            assert!(screen.texts().is_empty());
            screen.click(row).press("enter");
            fake.work(&mut screen);
            assert!(screen.sees("front:test_c.py"));
        }
        screen.click(&format!("button:Run again: {label}"));
        assert_eq!(asked(&fake, &mut screen), scope);
    }
}

#[test]
fn the_panel_runs_again_what_is_chosen() {
    let (fake, mut screen) = open("test_a.py", TESTS);
    screen.press("alt-4");
    assert!(!screen.sees("tests again"));
    screen.press(HERE);
    assert_eq!(asked(&fake, &mut screen), TestScope::All, "nothing is there to choose from");
    let unreadable = result("test_b.py", "", TestOutcome::Unreadable, "");
    ends(&fake, &mut screen, vec![ran("test_total[a b]", TestOutcome::Failed), unreadable]);
    let all = TestScope::All;
    let second = TestScope::File(path("test_b.py"));
    for (row, name, scope) in [
        ("test:test_a.py: 1 failed", "test_a.py", TestScope::File(path("test_a.py"))),
        ("test:All of it: could not be read, 12 ms", "test_b.py", second),
        ("test:test_total[a b]: failed, 12 ms", "test_total[a b]", named("test_total[a b]")),
    ] {
        screen.press("alt-shift-f10");
        assert_eq!(asked(&fake, &mut screen), all);
        let unreadable = result("test_b.py", "", TestOutcome::Unreadable, "");
        ends(&fake, &mut screen, vec![ran("test_total[a b]", TestOutcome::Failed), unreadable]);
        assert!(screen.sees("button:Run again: All tests"));
        screen.click(row).click(&format!("button:Run again: {name}"));
        assert_eq!(asked(&fake, &mut screen), scope);
        ends(&fake, &mut screen, vec![passed("test_total[a b]")]);
        assert!(screen.sees(&format!("chosen test:{name}")));
    }
    // The first line stands for what ran, and not for all.
    screen.click(&format!("button:Run again: {}", "test_total[a b]"));
    assert_eq!(asked(&fake, &mut screen), named("test_total[a b]"));
}

#[test]
fn a_file_in_the_list_of_files_offers_to_run_its_tests() {
    for (file, has_tests) in [("other.py", false), ("test_a.py", true)] {
        let (fake, mut screen) = open("test_a.py", TESTS);
        let place = screen.place(&format!("tree:{file}")).unwrap();
        screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
        screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
        assert!(screen.sees("command:Rename"));
        assert_eq!(screen.sees("command:Run its tests"), has_tests);
        if has_tests {
            screen.click("command:Run its tests");
            assert_eq!(asked(&fake, &mut screen), TestScope::File(path(file)));
        }
    }
}

/// Whether a sign says what became of the first test in `test_a.py`.
fn has_result(screen: &mut Screen) -> bool {
    screen.sees("tick before test_total")
}

#[test]
fn a_result_goes_when_its_file_changes_and_fades_when_another_one_does() {
    let run = |fake: &Fake, screen: &mut Screen| {
        screen.press("alt-shift-f10");
        if screen.sees("button:Run saved files") {
            screen.click("button:Run saved files");
        }
        asked(fake, screen);
        ends(fake, screen, vec![passed("test_total")]);
    };
    let (fake, mut screen) = open("test_a.py", TESTS);
    run(&fake, &mut screen);
    assert!(has_result(&mut screen));
    fake.say(Event::FileChanged { path: path("test_a.py"), stamp: Some(stamp(TESTS)) }, &mut screen);
    assert!(has_result(&mut screen), "it has the same text");
    fake.say(Event::FileChanged { path: path("other.py"), stamp: Some(stamp("two")) }, &mut screen);
    assert!(has_result(&mut screen) && screen.sees("button:test_total: passed, out of date. Run again"));
    // Even far away from it, and also after Undo, because the result stays out of date too.
    screen.press("ctrl-end").type_text("x");
    assert!(!has_result(&mut screen) && screen.sees("button:Run test_total"));
    screen.press("ctrl-z");
    assert!(!has_result(&mut screen));

    // The next run has another chance. What it does not read has no result.
    run(&fake, &mut screen);
    assert!(has_result(&mut screen));
    screen.press("ctrl-end").type_text("x");
    run(&fake, &mut screen);
    assert!(!has_result(&mut screen) && screen.sees("tick before all"));

    // What is told while other files are saved for the tests comes before their start, so they read it.
    let (fake, mut screen) = open("test_a.py", TESTS);
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    screen.type_text("x").press("alt-left").press("alt-shift-f10").click("button:Save all and run");
    fake.say(Event::FileChanged { path: path("test_a.py"), stamp: Some(stamp(TESTS)) }, &mut screen);
    asked(&fake, &mut screen);
    ends(&fake, &mut screen, vec![passed("test_total")]);
    assert!(has_result(&mut screen));

    // A file that is opened later has not changed as far as anybody knows, or it has.
    for has_changed in [false, true] {
        let fake = Fake::with_files(&[("test_a.py", TESTS)]);
        let mut screen = fake.open(&empty_folder("test-signs"));
        run(&fake, &mut screen);
        if has_changed {
            fake.write("test_a.py", Some(&format!("# {TESTS}")));
            fake.say(
                Event::FileChanged { path: path("test_a.py"), stamp: Some(stamp(&format!("# {TESTS}"))) },
                &mut screen,
            );
        }
        screen.double_click("tree:test_a.py");
        fake.work(&mut screen);
        assert_eq!(has_result(&mut screen), !has_changed);
    }
}

/// A line of a file and what stands around it: a function or a class in the classes before it, or something else.
#[derive(Clone, Debug)]
enum Part {
    Function(bool),
    Class(bool),
    /// So many of the innermost classes end.
    End(usize),
    Noise(&'static str),
}

fn part() -> impl Strategy<Value = Part> {
    prop_oneof![
        any::<bool>().prop_map(Part::Function),
        any::<bool>().prop_map(Part::Class),
        (1..3_usize).prop_map(Part::End),
        prop::sample::select(vec![
            "x = '''\ndef test_text(): pass\n'''",
            "# def test_comment(): pass",
            "",
            "y = [\n1]"
        ])
        .prop_map(Part::Noise),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// Every test has a sign at its line and with its whole name, and nothing else has one.
    #[test]
    fn the_signs_are_those_of_the_tests(parts in prop::collection::vec(part(), 1..14)) {
        let (mut text, mut expected) = (String::new(), Vec::new());
        // The names of the classes around, and whether all of them are classes of tests.
        let mut around: Vec<(String, bool)> = Vec::new();
        for (number, part) in parts.iter().enumerate() {
            let indent = "    ".repeat(around.len());
            let is_in_tests = around.iter().all(|(_, is_test)| *is_test);
            let mut add = |name: &str, is_test: bool| {
                if is_test && is_in_tests {
                    let names: Vec<_> = around.iter().map(|(name, _)| name.as_str()).chain([name]).collect();
                    expected.push(names.join("::"));
                }
            };
            match part {
                Part::Function(is_test) => {
                    let name = format!("{}_{number}", if *is_test { "test" } else { "help" });
                    text += &format!("{indent}@mark\n{indent}def {name}(): pass\n");
                    add(&name, *is_test);
                }
                Part::Class(is_test) => {
                    let name = format!("{}{number}", if *is_test { "Test" } else { "Help" });
                    text += &format!("{indent}class {name}:\n{indent}    z = 1\n");
                    add(&name, *is_test);
                    around.push((name, *is_test));
                }
                Part::End(count) => around.truncate(around.len().saturating_sub(*count)),
                Part::Noise(line) => text += &format!("{indent}{line}\n"),
            }
        }
        let (_, mut screen) = open("test_a.py", &text);
        prop_assert_eq!(signs(&mut screen), expected, "{}", text);
    }
}

const RUST: &str = "fn helper() {}\nmod tests {\n    #[test]\n    fn one() {}\n    #[tokio::test]\n    async fn two() {}\n}\n#[test]\nfn third() {}\n";

fn rust_cases() -> Response {
    let case = |name: &str, line, utf16| protocol::RustTest {
        features: vec!["prices".into()],
        group: "shop · lib".into(),
        name: format!("tax::{name}"),
        at: text::Point { line, utf16 },
    };
    Response::RustTests(vec![case("tests::one", 3, 7), case("tests::two", 5, 13), case("third", 8, 3)])
}

#[test]
fn rust_modules_without_tests_have_no_sign_even_at_the_end_of_the_file() {
    let (_, mut screen) = open("lib.rs", "mod prelude {}\n#[test] fn parse() {}\nmod tools {}");
    assert_eq!(signs(&mut screen), ["parse"]);
}

/// Looking through all of it would hold up each letter.
#[test]
fn a_rust_file_with_very_many_declarations_has_no_signs() {
    for (others, is_marked) in [(19_997, true), (19_998, false)] {
        let (_, mut screen) =
            open("lib.rs", &format!("#[test] fn parse() {{}}\n{}", "const A: u8 = 0;\n".repeat(others)));
        assert_eq!(!signs(&mut screen).is_empty(), is_marked, "{others}");
    }
}

#[test]
fn rust_test_names_are_not_cut_at_the_highlighting_limit() {
    for name in ["a".repeat(1001), format!("{}é", "a".repeat(999)), "b".repeat(protocol::LONGEST_CARGO_NAME)] {
        let (fake, mut screen) = open("lib.rs", &format!("#[test] fn {name}() {{}}"));
        screen.press(HERE);
        fake.work(&mut screen);
        fake.answer(Ok(rust_answer(&[(name.clone(), 0)])), &mut screen);
        assert!(matches!(
            &fake.debugging()[..],
            [DebugRequest::RunTests(TestRunner::Cargo, TestScope::Cargo { names, .. })]
                if names == &[format!("root::{name}")]
        ));
    }
}

#[test]
fn rust_uses_exact_names_only_after_saving_and_asking_the_server() {
    for (key, count) in [("ctrl-home", 3), ("ctrl-home down", 2), ("ctrl-home down down", 1), ("", 1)] {
        let (fake, mut screen) = open("tax.rs", RUST);
        assert!(screen.sees("button:Run tests") && screen.sees("button:Run tests::two"));
        if key.is_empty() {
            screen.click("button:Run tests::one");
        } else {
            screen.press(key).press(HERE);
        }
        fake.work(&mut screen);
        assert!(fake.debugging().is_empty());
        assert!(screen.sees("why:Waiting for rust-analyzer… · tests::one") || count != 1);
        assert!(
            screen.sees("note:Tests with the same names in other packages run too. Only the chosen target counts.")
        );
        assert!(matches!(fake.questions().as_slice(), [(_, protocol::LanguageAsk::RustTests)]));
        fake.answer(Ok(rust_cases()), &mut screen);
        let names: Vec<String> =
            ["tax::tests::one", "tax::tests::two", "tax::third"][..count].iter().map(|s| s.to_string()).collect();
        let run = |names| {
            DebugRequest::RunTests(
                TestRunner::Cargo,
                TestScope::Cargo { features: vec!["prices".into()], group: "shop · lib".into(), names },
            )
        };
        assert_eq!(fake.debugging(), [run(names.clone())]);
        assert!(
            !screen.sees("note:Tests with the same names in other packages run too. Only the chosen target counts.")
        );
        fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
        fake.answer_debugging(
            Ok(Response::TestsStarted { command: "cargo test --workspace --lib".into() }),
            &mut screen,
        );
        let results = names
            .iter()
            .map(|name| {
                TestNews::Result(TestResult {
                    group: "shop · lib prices".into(),
                    name: name.clone(),
                    name_repaired: false,
                    is_suite: false,
                    around: Vec::new(),
                    outcome: TestOutcome::Passed,
                    microseconds: 0,
                    message: String::new(),
                    place: None,
                })
            })
            .collect();
        ends(&fake, &mut screen, results);
        assert!(screen.sees("tick before tests::one"));
        assert_eq!(screen.sees("tick before tests"), count >= 2);
        assert_eq!(screen.sees("tick before third"), count == 3);
        screen.click("test:tax::tests::one: passed").press(HERE);
        assert_eq!(fake.debugging(), [run(vec![names[0].clone()])]);
    }
}

#[test]
fn rust_does_not_widen_the_selection_when_a_test_is_missing_or_the_check_stopped() {
    for stop in [false, true] {
        let (fake, mut screen) = open("tax.rs", RUST);
        screen.click("button:Run tests::one");
        fake.work(&mut screen);
        if stop {
            screen.press("ctrl-f2");
        }
        fake.answer(Ok(if stop { rust_cases() } else { Response::RustTests(Vec::new()) }), &mut screen);
        assert!(fake.debugging().is_empty());
    }
}

#[test]
fn rust_reports_why_the_server_could_not_list_tests() {
    let (fake, mut screen) = open("tax.rs", RUST);
    screen.click("button:Run tests");
    fake.work(&mut screen);
    fake.answer(Err(protocol::Failure::Failed("Project is loading.".into())), &mut screen);
    assert!(screen.sees("notice:The tests were not started: rust-analyzer could not list tests. Project is loading."));
    assert!(fake.debugging().is_empty());
}

#[test]
fn renaming_while_waiting_for_rust_analyzer_repeats_the_check_at_the_new_path() {
    let (fake, mut screen) = open("tax.rs", RUST);
    screen.click("button:Run tests::one");
    fake.work(&mut screen);
    assert!(screen.sees("why:Waiting for rust-analyzer… · tests::one"));
    assert!(
        matches!(fake.questions().as_slice(), [(at, protocol::LanguageAsk::RustTests)] if at.path == path("tax.rs"))
    );
    screen.click("tree:tax.rs").press("shift-f6").type_text("cost").press("enter");
    fake.work(&mut screen);
    fake.answer(Ok(rust_cases()), &mut screen);
    assert!(fake.debugging().is_empty());
    assert!(
        matches!(fake.questions().as_slice(), [(at, protocol::LanguageAsk::RustTests)] if at.path == path("cost.rs"))
    );
    let case = protocol::RustTest {
        features: vec![],
        group: "shop · lib".into(),
        name: "cost::tests::one".into(),
        at: text::Point { line: 3, utf16: 7 },
    };
    fake.answer(Ok(Response::RustTests(vec![case])), &mut screen);
    let scope =
        TestScope::Cargo { features: vec![], group: "shop · lib".into(), names: vec!["cost::tests::one".into()] };
    assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Cargo, scope)]);
}

#[test]
fn closing_the_rust_file_while_waiting_for_its_tests_prevents_the_run() {
    let (fake, mut screen) = open("tax.rs", RUST);
    screen.click("button:Run tests");
    fake.work(&mut screen);
    screen.click("close:tax.rs");
    fake.answer(Ok(rust_cases()), &mut screen);
    assert!(screen.sees("notice:The tests were not started: the Rust file changed. Try again."));
    assert!(fake.debugging().is_empty());
}

#[test]
fn the_file_menu_can_ask_for_exact_tests_before_the_tab_is_open() {
    let fake = Fake::with_files(&[("tax.rs", RUST)]);
    let mut screen = fake.open(&empty_folder("test-signs"));
    let place = screen.place("tree:tax.rs").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
    screen.click("command:Run its tests");
    fake.work(&mut screen);
    fake.answer(Ok(rust_cases()), &mut screen);
    assert!(
        matches!(fake.debugging().as_slice(),[DebugRequest::RunTests(TestRunner::Cargo,TestScope::Cargo{names,..})] if names.len()==3)
    );
}

#[test]
fn rust_tests_that_share_a_line_share_a_sign_and_can_be_chosen() {
    let (fake, mut screen) = open("tax.rs", "#[test] fn one() {} #[test] fn two() {}\n");
    screen.click("button:Run one of one, two");
    assert!(fake.questions().is_empty());
    screen.click("choice:two:");
    let cases = [("one".into(), 0), ("two".into(), 0)];
    fake.work(&mut screen);
    let Response::RustTests(mut found) = rust_answer(&cases) else { unreachable!() };
    found[1].at.utf16 = 31;
    fake.answer(Ok(Response::RustTests(found)), &mut screen);
    assert!(
        matches!(&fake.debugging()[..], [DebugRequest::RunTests(TestRunner::Cargo, TestScope::Cargo { names, .. })] if names == &["root::two"])
    );
}

#[test]
fn rust_does_not_use_unsaved_or_stale_locations() {
    for save in [false, true] {
        let (fake, mut screen) = open("tax.rs", RUST);
        screen.type_text(" ").press(HERE);
        screen.click(if save { "button:Save all and run" } else { "button:Run saved files" });
        fake.work(&mut screen);
        if !save {
            assert!(fake.questions().is_empty());
        }
        if save {
            screen.type_text(" ");
            fake.answer(Ok(rust_cases()), &mut screen);
        }
        assert!(fake.debugging().is_empty());
    }
}

#[test]
fn a_rust_test_does_not_take_the_result_of_another_package() {
    let fake = Fake::with_files(&[("Cargo.toml", ""), ("tax.rs", RUST), ("other.rs", RUST)]);
    let mut screen = fake.open(&empty_folder("test-signs"));
    screen.double_click("tree:tax.rs");
    fake.work(&mut screen);
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    fake.answer(Ok(rust_cases()), &mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
    let other = TestNews::Result(TestResult {
        group: "other · lib other".into(),
        name: "tax::tests::one".into(),
        name_repaired: false,
        is_suite: false,
        around: Vec::new(),
        outcome: TestOutcome::Passed,
        microseconds: 0,
        message: String::new(),
        place: None,
    });
    ends(&fake, &mut screen, vec![other]);
    assert!(screen.sees("button:Run tests::one"));
    assert!(!screen.sees("tick before tests::one"));
    screen.double_click("tree:other.rs");
    fake.work(&mut screen);
    let Response::RustTests(mut cases) = rust_cases() else { unreachable!() };
    cases[0].group = "other · lib".into();
    fake.answer(Ok(Response::RustTests(cases)), &mut screen);
    assert!(screen.sees("tick before tests::one"));
    screen.press("ctrl-end").type_text(" ").wait(100);
    assert!(screen.sees("button:Run tests::one"));
    assert!(!screen.sees("tick before tests::one"));
    screen.press("ctrl-s");
    fake.work(&mut screen);
    screen.click("test:other · lib other: 1 passed").press(HERE);
    fake.work(&mut screen);
    assert_eq!(
        fake.debugging(),
        [DebugRequest::RunTests(
            TestRunner::Cargo,
            TestScope::CargoTarget { group: "other · lib".into(), features: vec![] }
        )]
    );
}

fn rust_answer(names: &[(String, u32)]) -> Response {
    Response::RustTests(
        names
            .iter()
            .map(|(name, line)| protocol::RustTest {
                features: vec![],
                group: "shop · lib".into(),
                name: format!("root::{name}"),
                at: text::Point { line: *line, utf16: 11 },
            })
            .collect(),
    )
}

fn rust_result(name: &str, outcome: TestOutcome) -> TestNews {
    TestNews::Result(TestResult {
        group: "shop · lib shop".into(),
        name: format!("root::{name}"),
        name_repaired: false,
        is_suite: false,
        around: Vec::new(),
        outcome,
        place: None,
        microseconds: 0,
        message: String::new(),
    })
}

fn generated_before_normal(first: &str) {
    let source = format!("mod tests {{\n{first}\n#[test] fn normal() {{}}\n}}");
    let (fake, mut screen) = open("tax.rs", &source);
    screen.click("button:Run tests");
    fake.work(&mut screen);
    let cases = [
        ("tests::generated".into(), first.lines().count() as u32),
        ("tests::normal".into(), first.lines().count() as u32 + 1),
    ];
    fake.answer(Ok(rust_answer(&cases)), &mut screen);
    assert!(matches!(
        &fake.debugging()[..],
        [DebugRequest::RunTests(TestRunner::Cargo, TestScope::Cargo { names, .. })]
            if names == &["root::tests::generated", "root::tests::normal"]
    ));
    fake.say(Event::DebugStarted { pid: Some(1) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
    let failed = rust_result("tests::generated", TestOutcome::Failed);
    let passed = rust_result("tests::normal", TestOutcome::Passed);
    tell(&fake, &mut screen, vec![TestNews::Found(2), failed, passed, TestNews::End]);
    fake.say(Event::DebugEnded { exit: Some(101) }, &mut screen);
    assert!(screen.sees("tick before tests::normal"));
    assert!(screen.sees("cross before tests"));
}

#[test]
fn a_module_counts_a_failure_from_a_macro_before_the_first_visible_test() {
    generated_before_normal("     make!(generated);");
}

#[test]
fn a_module_counts_a_failure_from_a_conditional_test_attribute() {
    generated_before_normal("#[cfg_attr(test, test)]\n        fn generated() {}");
}

fn pass_rust_tests(fake: &Fake, screen: &mut Screen, cases: &[(String, u32)], results: Vec<TestNews>) {
    fake.work(screen);
    fake.answer(Ok(rust_answer(cases)), screen);
    fake.say(Event::DebugStarted { pid: Some(1) }, screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), screen);
    ends(fake, screen, results);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 18, failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn a_module_never_takes_the_tick_of_its_namesake(
        parts in prop::collection::vec(prop_oneof![Just("parse"), Just("read")], 1..5),
        pick in 0..6usize,
        generated in any::<bool>(),
    ) {
        let mut source = String::new();
        let mut signs = vec![];
        for (depth, name) in parts.iter().enumerate() {
            source += &format!("mod {name} {{\n");
            signs.push(parts[..=depth].join("::"));
        }

        let function = parts.last().unwrap();
        let leaf = format!("{}::{function}", parts.join("::"));
        signs.push(leaf.clone());
        let mut cases = vec![];
        if generated {
            cases.push((format!("{}::generated", parts.join("::")), source.lines().count() as u32));
            source += "     make!(generated);\n";
        }
        cases.push((leaf, source.lines().count() as u32));
        source += &format!("#[test] fn {function}() {{}}\n");
        for depth in (1..=parts.len()).rev() {
            cases.push((format!("{}::other", parts[..depth].join("::")), source.lines().count() as u32));
            source += "#[test] fn other() {}\n}\n";
        }

        let (fake, mut screen) = open("tax.rs", &source);
        let selected = &signs[pick % signs.len()];
        screen.click(&format!("button:Run {selected}"));
        let below = |name: &str| name == selected || name.starts_with(&format!("{selected}::"));
        let results = cases.iter().filter(|(name, _)| below(name))
            .map(|(name, _)| rust_result(name, TestOutcome::Passed)).collect();
        pass_rust_tests(&fake, &mut screen, &cases, results);

        for name in &signs {
            prop_assert_eq!(screen.sees(&format!("tick before {name}")), below(name), "selected {}, sign {}", selected, name);
        }
    }
}

#[test]
fn a_module_in_another_file_never_gets_the_tick() {
    for sign in [None, Some("tests"), Some("tests::one")] {
        let fake = Fake::with_files(&[
            ("other.rs", RUST),
            ("tax.rs", "mod tests {\n#[test] fn one() {}\n}\n"),
            ("lib.rs", "mod tests {\n#[test] fn one() {}\n}"),
        ]);
        let mut screen = fake.open(&empty_folder("test-signs"));
        screen.double_click("tree:other.rs");
        fake.work(&mut screen);
        screen.double_click("tree:tax.rs");
        fake.work(&mut screen);
        if let Some(name) = sign {
            screen.click(&format!("button:Run {name}"));
        } else {
            screen.press("ctrl-end").press(HERE);
        }
        let passed = rust_result("tests::one", TestOutcome::Passed);
        pass_rust_tests(&fake, &mut screen, &[("tests::one".into(), 1)], vec![passed]);
        assert!(fake.questions().is_empty());
        assert!(screen.sees("tick before tests::one"));
        assert_eq!(screen.sees("tick before tests"), sign != Some("tests::one"));

        screen.double_click("tree:lib.rs");
        fake.work(&mut screen);
        assert!(matches!(&fake.questions()[..], [(at, protocol::LanguageAsk::RustTests)] if at.path == path("lib.rs")));
        // Even when the analyzer knows the very same test name at the same place in both files.
        fake.answer(Ok(rust_answer(&[("tests::one".into(), 1)])), &mut screen);
        assert!(screen.sees("button:Run tests"));
    }
}

#[test]
fn a_module_split_over_two_files_cannot_pass_without_its_child() {
    check_split_module("mod inner;");
    check_split_module(r#"include!("inner.rs");"#);
    check_split_module(r#"std::include!("inner.rs");"#);
    check_split_module(r#"std:: /* file */ include!("inner.rs");"#);
    check_split_module(r#"r#include!("inner.rs");"#);
}

fn check_split_module(child: &str) {
    let source = format!("mod tests {{\n#[test] fn ok() {{}}\n\n{child}\n}}");
    let (fake, mut screen) = open("tax.rs", &source);
    screen.press("down down").press(HERE);
    fake.work(&mut screen);
    assert!(fake.questions().is_empty() && fake.debugging().is_empty());
    assert!(
        screen.sees(
            "notice:This module spans several files. In Files, right-click each file and choose “Run its tests”."
        )
    );
    screen.press("ctrl-home down").press(HERE);
    fake.work(&mut screen);
    fake.answer(Ok(rust_answer(&[("tests::ok".into(), 1)])), &mut screen);
    assert!(
        matches!(&fake.debugging()[..],[DebugRequest::RunTests(_,TestScope::Cargo{names,..})] if names == &["root::tests::ok"])
    );
}

#[test]
fn an_inline_module_and_a_sibling_test_each_run_from_their_own_sign() {
    let (fake, mut screen) = open("lib.rs", "mod parse {\n#[test] fn inside() {}\n}\n#[test] fn parse() {}\n");
    let cases = [("parse::inside".into(), 1), ("parse".into(), 3)];
    // After the first run only the other declaration still has the plain triangle.
    for (button, name) in [
        (None, "parse::inside"),
        (Some("button:Run parse"), "parse"),
        (Some("button:Run parse"), "parse::inside"),
        (Some("button:Run again: parse"), "parse::inside"),
    ] {
        if let Some(button) = button {
            screen.click(button);
        } else {
            screen.press(HERE);
        }
        fake.work(&mut screen);
        fake.answer(Ok(rust_answer(&cases)), &mut screen);
        let scope =
            TestScope::Cargo { features: vec![], group: "shop · lib".into(), names: vec![format!("root::{name}")] };
        assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Cargo, scope)]);
        fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
        fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
        ends(&fake, &mut screen, vec![rust_result(name, TestOutcome::Passed)]);
    }
}

#[test]
fn two_unknown_rust_names_still_give_one_file_sign() {
    let name = "x".repeat(protocol::LONGEST_CARGO_NAME + 1);
    let source = format!("#[test] fn {name}() {{}} mod {name} {{\n#[test] fn inside() {{}}\n}}");
    let (fake, mut screen) = open("lib.rs", &source);
    assert!(!screen.sees("button:Run ::inside"));
    let before = signs(&mut screen);
    screen.click("button:Run lib.rs").click("button:Run the whole file");
    fake.work(&mut screen);
    assert!(screen.sees("why:Waiting for rust-analyzer… · lib.rs"));
    let child = format!("{name}::inside");
    // Cargo can report an outcome for a child even when the editor cannot name its module.
    let failed = rust_result(&child, TestOutcome::Failed);
    pass_rust_tests(&fake, &mut screen, &[(child, 1)], vec![failed]);
    assert!(screen.sees("button:Run lib.rs"));
    assert_eq!(signs(&mut screen), before);
}

#[test]
fn the_sign_says_there_is_a_choice_even_when_the_function_comes_first() {
    let (fake, mut screen) = open("lib.rs", "#[test] fn parse() {} mod parse {\n#[test] fn inside() {}\n}");
    screen.click("button:Run one of parse, parse (module)").click("choice:parse:module");
    fake.work(&mut screen);
    fake.answer(Ok(rust_answer(&[("parse".into(), 0), ("parse::inside".into(), 1)])), &mut screen);
    let scope =
        TestScope::Cargo { features: vec![], group: "shop · lib".into(), names: vec!["root::parse::inside".into()] };
    assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Cargo, scope)]);
}

#[test]
fn a_rust_module_and_a_function_on_one_line_are_two_choices() {
    let source = "mod parse { #[test] fn inside() {} } #[test] fn parse() {}";
    for (choice, expected) in [("chosen:parse:module", "parse::inside"), ("choice:parse:", "parse")] {
        let (fake, mut screen) = open("lib.rs", source);
        screen.click("button:Run one of parse (module), parse::inside, parse").click(choice);
        fake.work(&mut screen);
        let Response::RustTests(mut cases) = rust_answer(&[("parse::inside".into(), 0), ("parse".into(), 0)]) else {
            unreachable!()
        };
        cases[0].at.utf16 = source.find("inside").unwrap() as u32;
        cases[1].at.utf16 = source.rfind("parse").unwrap() as u32;
        fake.answer(Ok(Response::RustTests(cases)), &mut screen);
        let scope =
            TestScope::Cargo {
                features: vec![], group: "shop · lib".into(), names: vec![format!("root::{expected}")]
            };
        assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Cargo, scope)]);
    }
}

#[test]
fn a_module_checks_failures_that_only_cargo_knows_about() {
    for (visible, sign) in [
        ("#[test] fn inside() {}", "button:parse: 1 failed, 1 passed. Run again"),
        // Column 11 points to the attribute here. Only the function's name confirms the module's path.
        ("           #[test] fn inside() {}", "button:Run parse"),
        ("     make!(inside);", "button:Run parse"),
        ("#[cfg_attr(test, test)]\n        fn inside() {}", "button:Run parse"),
    ] {
        let source = format!("mod parse {{\n{visible}\n#[cfg(not(rust_analyzer))] #[test] fn hidden() {{}}\n}}");
        let fake = Fake::with_files(&[("Cargo.toml", ""), ("lib.rs", &source)]);
        let mut screen = fake.open(&empty_folder("test-signs"));
        screen.double_click("tree:lib.rs");
        fake.work(&mut screen);
        screen.press("alt-shift-f10");
        let inside = rust_result("parse::inside", TestOutcome::Passed);
        let hidden = rust_result("parse::hidden", TestOutcome::Failed);
        let cases = [("parse::inside".into(), visible.lines().count() as u32)];
        pass_rust_tests(&fake, &mut screen, &cases, vec![inside, hidden]);
        assert!(screen.sees(sign), "{visible}");
    }
}

#[test]
fn a_module_shows_a_failure_even_when_another_target_has_not_reported() {
    let source = "mod tests {\n#[test] fn one() {}\n#[test] fn two() {}\n}";
    let fake = Fake::with_files(&[("Cargo.toml", ""), ("lib.rs", source)]);
    let mut screen = fake.open(&empty_folder("test-signs"));
    screen.double_click("tree:lib.rs");
    fake.work(&mut screen);
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    let Response::RustTests(mut cases) = rust_answer(&[("tests::one".into(), 1), ("tests::two".into(), 2)]) else {
        unreachable!()
    };
    cases[1].group = "other · lib".into();
    fake.answer(Ok(Response::RustTests(cases)), &mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(2), rust_result("tests::one", TestOutcome::Failed)]);
    assert!(screen.sees("cross before tests::one"));
    assert!(screen.sees("cross before tests"));
}

#[test]
fn a_module_counts_a_case_at_its_attribute_but_not_one_after_its_brace() {
    // rust_answer places each generated case at column 11, the start of the attribute and of the next macro.
    let source = "           #[generate]\nmod parse {\n#[test] fn inside() {}\n          }outside!();\n";
    let (fake, mut screen) = open("lib.rs", source);
    screen.press("ctrl-end").press(HERE);
    let cases = [("parse::generated".into(), 0), ("parse::inside".into(), 2), ("outside".into(), 3)];
    let results = vec![
        rust_result("parse::generated", TestOutcome::Passed),
        rust_result("parse::inside", TestOutcome::Passed),
        rust_result("outside", TestOutcome::Failed),
    ];
    pass_rust_tests(&fake, &mut screen, &cases, results);
    assert!(screen.sees("button:parse: 2 passed. Run again"));
}

#[test]
fn a_module_does_not_take_the_result_of_a_sibling_function() {
    let source = "mod parse {\n#[test] fn inside() {}\n}\n#[test] fn parse() {}\n";
    let (fake, mut screen) = open("lib.rs", source);
    let cases = [("parse::inside".into(), 1), ("parse".into(), 3)];
    screen.press("ctrl-end").press(HERE);
    let inside = rust_result("parse::inside", TestOutcome::Passed);
    let sibling = rust_result("parse", TestOutcome::Failed);
    fake.work(&mut screen);
    fake.answer(Ok(rust_answer(&cases)), &mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(2), inside, sibling]);
    assert!(screen.sees("button:Run parse"), "the module waits for the end of the report");
    tell(&fake, &mut screen, vec![TestNews::End]);
    fake.say(Event::DebugEnded { exit: Some(101) }, &mut screen);
    assert!(screen.place("tick before parse").unwrap().y < screen.place("cross before parse").unwrap().y);

    screen.click("test:root::parse: failed").press(HERE);
    fake.work(&mut screen);
    assert!(matches!(
        fake.debugging().as_slice(),
        [DebugRequest::RunTests(TestRunner::Cargo, TestScope::Cargo { names, .. })] if names == &["root::parse"]
    ));
    fake.answer(Ok(rust_answer(&cases)), &mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
    ends(&fake, &mut screen, vec![rust_result("parse", TestOutcome::Passed)]);
    assert!(screen.place("button:Run parse").unwrap().y < screen.place("tick before parse").unwrap().y);
}

#[test]
fn an_external_module_and_a_test_can_share_a_name() {
    let (fake, mut screen) = open("tax.rs", "mod parse;\n#[test] fn parse() {}");
    screen.click("button:Run parse");
    fake.work(&mut screen);
    fake.answer(Ok(rust_answer(&[("parse".into(), 1)])), &mut screen);
    assert!(
        matches!(&fake.debugging()[..], [DebugRequest::RunTests(_, TestScope::Cargo { names, .. })] if names == &["root::parse"])
    );
}

#[test]
fn a_function_never_takes_a_failure_from_a_module_of_the_same_name() {
    let fake = Fake::with_files(&[("Cargo.toml", ""), ("lib.rs", "mod parse;\n#[test] fn parse() {}")]);
    let mut screen = fake.open(&empty_folder("test-signs"));
    screen.double_click("tree:lib.rs");
    fake.work(&mut screen);
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    fake.answer(Ok(rust_answer(&[("parse".into(), 1)])), &mut screen);
    fake.say(Event::DebugStarted { pid: Some(1) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);

    let failed = rust_result("parse::fails", TestOutcome::Failed);
    tell(&fake, &mut screen, vec![TestNews::Found(2), failed]);
    assert!(screen.sees("button:Run parse"));
    let passed = rust_result("parse", TestOutcome::Passed);
    tell(&fake, &mut screen, vec![passed, TestNews::End]);
    fake.say(Event::DebugEnded { exit: Some(101) }, &mut screen);
    assert!(screen.sees("tick before parse"));
}

#[test]
fn a_function_counts_only_the_exact_cases_found_at_its_declaration() {
    for (second, sign) in [
        (None, "button:Run parse"),
        (Some(TestOutcome::Failed), "cross before parse"),
        (Some(TestOutcome::Passed), "tick before parse"),
    ] {
        let (fake, mut screen) = open("lib.rs", "#[rstest]\n        fn parse() {}");
        let cases = [("parse::case_1".into(), 1), ("parse::case_2".into(), 1)];
        screen.click("button:Run parse");
        let mut results = vec![rust_result("parse::case_1", TestOutcome::Passed)];
        if let Some(outcome) = second {
            results.push(rust_result("parse::case_2", outcome));
        }
        pass_rust_tests(&fake, &mut screen, &cases, results);
        assert!(screen.sees(sign), "{second:?}");
    }
}

#[test]
fn documentation_on_a_test_runs_just_that_test() {
    for docs in ["/// About this test.", "/// ```\n/// assert!(false);\n/// ```", "#[doc = \"Test.\"]"] {
        let source = format!("{docs}\n#[test] fn one() {{}}\n#[test] fn other() {{}}");
        let (fake, mut screen) = open("lib.rs", &source);
        if docs.contains('\n') {
            screen.press("down");
        }
        screen.press(HERE);
        fake.work(&mut screen);
        let line = docs.lines().count() as u32;
        fake.answer(Ok(rust_answer(&[("one".into(), line), ("other".into(), line + 1)])), &mut screen);
        assert!(
            matches!(&fake.debugging()[..], [DebugRequest::RunTests(_, TestScope::Cargo { names, .. })] if names == &["root::one"]),
            "{docs}"
        );
    }
}

#[test]
fn the_blank_line_after_crate_documentation_runs_the_file() {
    let (fake, mut screen) = open("lib.rs", "//! Crate\n\n#[test] fn one() {}\n#[test] fn two() {}");
    screen.press("down").press(HERE);
    fake.work(&mut screen);
    fake.answer(Ok(rust_answer(&[("one".into(), 2), ("two".into(), 3)])), &mut screen);
    assert!(matches!(
        &fake.debugging()[..],
        [DebugRequest::RunTests(TestRunner::Cargo, TestScope::Cargo { names, .. })] if names == &["root::one", "root::two"]
    ));
}

#[test]
fn documentation_on_anything_else_never_starts_a_test() {
    for (source, keys) in [
        ("/// Module\nmod tests {\n#[test] fn one() {}\n}", "ctrl-home"),
        ("#[doc = \"Module.\"]\nmod tests {\n#[test] fn one() {}\n}", "ctrl-home"),
        ("#[doc = \"Module.\"]\nmod tests {\n#[test] fn one() {}\n}", "end"),
        ("mod tests {\n    #[doc = \"Helper.\"]\n    fn helper() {}\n}", "down end"),
        ("//! Crate\n#[test] fn one() {}", "ctrl-home"),
        ("/** Helper */\nfn helper() {}\n#[test] fn one() {}", "ctrl-home"),
        ("/** Module */\nmod inner;\n#[test] fn one() {}", "ctrl-home"),
        ("#[test] fn one() {\n/// Constant\nconst I: u8 = 1;\n}", "down"),
    ] {
        let (fake, mut screen) = open("lib.rs", source);
        screen.press(keys).press(HERE);
        fake.work(&mut screen);
        assert!(fake.questions().is_empty() && fake.debugging().is_empty(), "{source}");
        assert!(screen.sees("notice:Run all tests to include Rust documentation tests."), "{source}");
    }
}

#[test]
fn a_module_declaration_and_its_attributes_never_run_another_test() {
    for decl in
        ["pub mod inner;", "mod inner; // comment", "#[path=\"test.rs\"]\nmod inner;", "#[cfg(test)]\nmod inner;"]
    {
        let (fake, mut screen) = open("tax.rs", &format!("{decl}\n#[test] fn other() {{}}"));
        screen.press(HERE);
        fake.work(&mut screen);
        assert!(fake.questions().is_empty() && fake.debugging().is_empty(), "{decl}");
        assert!(screen.sees("notice:Open the file of module inner to run its tests."), "{decl}");
    }
}

#[test]
fn the_caret_picks_between_rust_tests_on_the_same_line() {
    for (indent, keys, name) in [("", "down", "one"), ("    ", "down right", "one"), ("    ", "down end left", "two")] {
        let source = format!("mod tests {{\n{indent}#[test] fn one() {{}} #[test] fn two() {{}}\n}}");
        let (fake, mut screen) = open("lib.rs", &source);
        screen.press(keys).press(HERE);
        fake.work(&mut screen);
        assert!(screen.sees(&format!("why:Waiting for rust-analyzer… · tests::{name}")));
    }
}

#[test]
fn the_caret_picks_the_item_that_begins_or_ends_on_the_line() {
    for (source, keys, chosen) in [
        ("mod tests { #[test] fn one() {}\n}", "ctrl-home", "tests"),
        ("#[test] fn one() {\n} #[test] fn two() {}", "down", "one"),
        ("mod tests {\n    const N: u8 = 1; #[test] fn one() {}\n}", "down", "tests::one"),
    ] {
        let (fake, mut screen) = open("lib.rs", source);
        screen.press(keys).press(HERE);
        fake.work(&mut screen);
        assert!(screen.sees(&format!("why:Waiting for rust-analyzer… · {chosen}")), "{source}");
    }
}

#[test]
fn the_blank_line_after_an_unfinished_rust_module_runs_the_file() {
    // The documentation ends with a newline. The missing brace is at the start of the next line.
    let (fake, mut screen) = open("lib.rs", "mod tests {\n#[test] fn two() {}\n//! In progress.\n");
    screen.press("ctrl-end").press(HERE);
    fake.work(&mut screen);
    assert!(screen.sees("why:Waiting for rust-analyzer… · lib.rs"));
}

#[test]
fn a_function_is_selected_at_its_own_place() {
    let source = "mod tests {\n#[test] fn third() {}\n}\n#[test] fn third() {}\n#[test] fn third_again() {}\n";
    // A macro can put another test at the same location. A suffix alone is not its full name.
    let Response::RustTests(cases) = rust_answer(&[
        ("tests::third".into(), 1),
        ("third".into(), 3),
        ("not_third".into(), 3),
        ("third_again".into(), 4),
    ]) else {
        unreachable!()
    };
    let (fake, mut screen) = open("tax.rs", source);
    screen.click("button:Run third");
    fake.work(&mut screen);
    fake.answer(Ok(Response::RustTests(cases)), &mut screen);
    assert!(
        matches!(&fake.debugging()[..],[DebugRequest::RunTests(_,TestScope::Cargo{names,..})] if names==&["root::third"])
    );
}

#[test]
fn a_file_needs_one_target() {
    let Response::RustTests(mut cases) = rust_cases() else { unreachable!() };
    let (fake, mut screen) = open("tax.rs", RUST);
    screen.press(HERE);
    fake.work(&mut screen);
    cases[0].group = "other · lib".into();
    fake.answer(Ok(Response::RustTests(cases)), &mut screen);
    assert!(fake.debugging().is_empty() && screen.sees("notice:The tests were not started: rust-analyzer found more than one target here. Run all tests instead."));
}

#[test]
fn opening_a_file_while_a_question_is_pending_does_not_ask_twice() {
    let fake = Fake::with_files(&[("Cargo.toml", ""), ("tax.rs", RUST), ("other.rs", RUST)]);
    let mut screen = fake.open(&empty_folder("test-signs"));
    screen.double_click("tree:Cargo.toml");
    fake.work(&mut screen);
    screen.double_click("tree:tax.rs");
    fake.work(&mut screen);
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
    screen.double_click("tree:other.rs");
    fake.work(&mut screen);
    assert_eq!(fake.questions().len(), 2);
}

#[test]
fn a_late_rust_answer_belongs_only_to_the_report_that_asked_for_it() {
    for restart in [false, true] {
        let fake = Fake::with_files(&[("Cargo.toml", ""), ("lib.rs", "#[test] fn one() {}")]);
        let mut screen = fake.open(&empty_folder("test-signs"));
        screen.double_click("tree:lib.rs");
        fake.work(&mut screen);
        let run = |screen: &mut Screen| {
            screen.press("alt-shift-f10");
            fake.work(screen);
            fake.say(Event::DebugStarted { pid: Some(7) }, screen);
            fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), screen);
            tell(&fake, screen, vec![TestNews::Found(1), rust_result("one", TestOutcome::Failed)]);
        };
        run(&mut screen);
        screen.press("ctrl-f2");
        fake.answer_debugging(Ok(Response::Done), &mut screen);
        if restart {
            run(&mut screen);
        }
        let answer = || Ok(rust_answer(&[("one".into(), 0)]));
        fake.answer(answer(), &mut screen);
        assert_eq!(screen.sees("cross before one"), !restart);
        if restart {
            fake.answer(answer(), &mut screen);
            assert!(screen.sees("cross before one"));
        }
    }
}

#[test]
fn a_loading_server_gets_one_more_chance_to_match_a_finished_cargo_run() {
    for (late, still_loading) in [(false, false), (true, false), (true, true)] {
        let fake = Fake::with_files(&[("Cargo.toml", ""), ("tax.rs", "mod tests {\n#[test] fn one() {}\n}\n")]);
        let mut screen = fake.open(&empty_folder("test-signs"));
        screen.double_click("tree:tax.rs");
        fake.work(&mut screen);
        screen.press("alt-shift-f10");
        fake.work(&mut screen);
        fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
        fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), &mut screen);
        let loading = || {
            Err(protocol::Failure::Failed("rust-analyzer is still loading the project. Try again in a moment.".into()))
        };
        if !late {
            fake.answer(loading(), &mut screen);
        }
        tell(&fake, &mut screen, vec![TestNews::Found(1), rust_result("tests::one", TestOutcome::Passed)]);
        tell(&fake, &mut screen, vec![TestNews::End]);
        assert_eq!(fake.questions().len(), usize::from(late));
        fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
        if late {
            fake.answer(loading(), &mut screen);
        }
        assert_eq!(fake.questions().len(), 1);
        if still_loading {
            fake.answer(loading(), &mut screen);
        } else {
            fake.answer(Ok(rust_answer(&[("tests::one".into(), 1)])), &mut screen);
            assert!(screen.sees("tick before tests::one"));
        }
        assert!(fake.questions().is_empty());
    }
}

#[test]
fn a_file_created_while_waiting_for_rust_analyzer_counts_when_deleted() {
    for file in ["fixture.txt", "new/fixture.txt"] {
        let (fake, mut screen) = open("tax.rs", RUST);
        screen.click("button:Run tests::one");
        fake.work(&mut screen);
        assert!(screen.sees("why:Waiting for rust-analyzer… · tests::one"));
        fake.say(Event::FileChanged { path: path(file), stamp: Some(stamp("data")) }, &mut screen);
        fake.answer(Ok(rust_cases()), &mut screen);
        fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
        fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test --lib".into() }), &mut screen);
        assert!(screen.sees("program is:Tests: Running · tests::one"));
        fake.say(Event::FileChanged { path: path(file), stamp: None }, &mut screen);
        assert!(screen.sees("program is:Tests, out of date: Running · tests::one"), "{file}");
    }
}
