//! The signs beside the tests of a Python file, and running a part of the tests: from a sign, with the key, from the panel and from "Files".

use crate::buttons::hears;
use crate::fake::{Fake, path, stamp};
use crate::screen::{Screen, empty_folder, on_this_system};
use crate::test_results::{result, tell};
use gpui::{ClipboardItem, Keystroke, Modifiers, MouseButton, point, px, size};
use proptest::prelude::*;
use protocol::{DebugRequest, Event, Response, TestNews, TestOutcome, TestResult, TestRunner, TestScope};

const HERE: &str = "ctrl-shift-f10";
const NO_TEST: &str = "notice:There is no test of Python here. The names of files with tests are like test_prices.py. Shift+F10 runs all tests.";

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

fn open(name: &str, text: &str) -> (Fake, Screen) {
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
    fake.work(screen);
    let [DebugRequest::RunTests(TestRunner::Pytest, scope)] = &fake.debugging()[..] else {
        panic!("{:?}", fake.debugging())
    };
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "python -m pytest".into() }), screen);
    scope.clone()
}

/// Tells how the tests ended that run now.
fn ends(fake: &Fake, screen: &mut Screen, results: Vec<TestNews>) {
    let mut news = vec![TestNews::Found(results.len() as u32)];
    news.extend(results);
    news.push(TestNews::End);
    tell(fake, screen, news);
    fake.say(Event::DebugEnded { exit: Some(0) }, screen);
}

/// The names of the signs, as screen readers say them, from top to bottom.
fn signs(screen: &mut Screen) -> Vec<String> {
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
    screen.press("shift-f10");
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
    screen.press("shift-f10");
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
        screen.press("alt-4").press("shift-f10");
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
        screen.press("shift-f10");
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

    // The names of Cargo are none that it could be asked for.
    let fake = Fake::with_files(&[("Cargo.toml", "")]);
    let mut screen = fake.open(&empty_folder("test-signs"));
    let start = |screen: &mut Screen| {
        fake.say(Event::DebugStarted { pid: Some(7) }, screen);
        fake.answer_debugging(Ok(Response::TestsStarted { command: "cargo test".into() }), screen);
        ends(&fake, screen, vec![result("a", "right", TestOutcome::Passed, "")]);
    };
    screen.press("shift-f10");
    start(&mut screen);
    screen.click("button:Run again: All tests");
    start(&mut screen);
    screen.click("test:right: passed, 12 ms").press(HERE);
    assert!(
        fake.debugging().is_empty()
            && screen.sees("notice:For Cargo and Node, superedit can only run all tests so far.")
    );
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
        screen.press("shift-f10");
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
    screen.type_text("x").press("alt-left").press("shift-f10").click("button:Save all and run");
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
