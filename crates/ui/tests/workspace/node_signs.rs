//! The signs beside the tests of Node, and running a part of them. What is the same as for Python is in `test_signs`.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use crate::test_results::{result, tell};
use crate::test_signs::{HERE, asked_of, ends, open, signs};
use gpui::{Modifiers, MouseButton, point, px, size};
use proptest::prelude::*;
use protocol::{Event, Response, TestNews, TestOutcome, TestResult, TestRunner, TestScope};

const TESTS: &str = r#"import { describe, it, suite, test } from 'node:test';
test('total', () => {
    test('inside of a test', () => {});
});
describe('prices', { concurrency: true }, () => {
    it.skip("total", async () => {});
    const helper = () => { it('from a helper', () => {}); };
    describe.only(`past's`, function () {
        it.todo('tells \'a\' from "b"\n\\');
    });
});
if (process.platform !== 'other') {
    await test.only('prices [1] > a::b', () => {});
}
suite('presents', () => it('to wrap', () => {}));
prices.test('of something else');
for (const count of [1, 2]) {
    test(`takes ${count}`, () => {});
}
describe('t' + 'wo', () => {
    it('plain', () => {});
});
test('\u0070rice', () => {});
"#;

fn told(news: TestNews) -> TestResult {
    let TestNews::Result(told) = news else { unreachable!() };
    told
}

fn named(name: &str) -> TestScope {
    TestScope::Named { path: path("a.test.js"), name: name.into() }
}

fn file() -> TestScope {
    TestScope::File(path("a.test.js"))
}

fn asked(fake: &Fake, screen: &mut Screen) -> TestScope {
    asked_of(TestRunner::Node, fake, screen)
}

/// The result of a test that stands in a line of `a.test.js`. Each ` > ` in its name is one between two names.
fn ran(line: u32, name: &str, outcome: TestOutcome) -> TestNews {
    ran_in(name.match_indices(" > ").map(|(end, _)| end as u32).collect(), line, name, outcome)
}

/// The same for a test at the top, whose name can have the sign too.
fn ran_at_the_top(line: u32, name: &str, outcome: TestOutcome) -> TestNews {
    ran_in(Vec::new(), line, name, outcome)
}

fn ran_in(around: Vec<u32>, line: u32, name: &str, outcome: TestOutcome) -> TestNews {
    let told = told(result("a.test.js", name, outcome, ""));
    TestNews::Result(TestResult { around, place: Some((path("a.test.js"), line)), ..told })
}

/// Runs what the caret stands in or what is chosen, and then goes back to the first line.
fn run_here(fake: &Fake, screen: &mut Screen, results: Vec<TestNews>) -> TestScope {
    screen.press(HERE);
    let scope = asked(fake, screen);
    ends(fake, screen, results);
    scope
}

#[test]
fn a_sign_stands_beside_each_test_and_each_suite_of_node() {
    let expected = [
        "total",
        "prices",
        "prices > total",
        "prices > past's",
        "prices > past's > tells 'a' from \"b\"\n\\",
        "prices [1] > a::b",
        "one of presents, presents > to wrap",
    ];
    let (_, mut screen) = open("a.test.js", TESTS);
    // The names of the last ones are only known when they run.
    assert_eq!(signs(&mut screen), expected);
    assert!(screen.sees("button:Run a.test.js"));

    let commonjs = "const { test } = require(\"node:test\");\ntest('total', () => {});\n";
    let jest = "import { test } from '@jest/globals';\ntest('total', () => {});\n";
    for (name, text, has_signs) in [
        ("a.cjs", commonjs, true),
        ("a.test.mjs", TESTS, true),
        ("a.test.js", jest, false),
        ("a.jsx", commonjs, false),
        // There is no grammar for it yet.
        ("a.test.ts", commonjs, false),
    ] {
        assert_eq!(!signs(&mut open(name, text).1).is_empty(), has_signs, "{name}");
    }
}

#[test]
fn the_key_runs_the_smallest_test_of_node_around_the_caret() {
    let (fake, mut screen) = open("a.test.js", TESTS);
    let mut line = 0;
    for (next, expected) in [
        (0, Some(file())),
        (1, Some(named("total"))),
        // Node runs this one only together with the test around it.
        (2, Some(named("total"))),
        (4, Some(named("prices"))),
        (5, Some(named("prices total"))),
        (6, Some(named("prices"))),
        (8, Some(named("prices past's tells 'a' from \"b\"\n\\"))),
        (9, Some(named("prices past's"))),
        (12, Some(named("prices [1] > a::b"))),
        (14, Some(named("presents"))),
        (15, Some(file())),
        (17, None),
        (19, None),
        (20, None),
        (22, None),
    ] {
        (line..next).for_each(|_| _ = screen.press("down"));
        line = next;
        screen.press(HERE);
        if expected.is_none() {
            assert!(fake.debugging().is_empty(), "line {next}");
            assert!(screen.sees("question:This test cannot run alone."), "line {next}");
            screen.click("button:Run the whole file");
        }
        assert_eq!(asked(&fake, &mut screen), expected.unwrap_or_else(file), "line {next}");
        screen.press("ctrl-f2");
        fake.answer_debugging(Ok(Response::Done), &mut screen);
    }
    screen.press(HERE).click("button:Cancel");
    fake.work(&mut screen);
    assert!(fake.debugging().is_empty());

    // A name that is put together in a suite, and one that is too long for a command.
    let long = "x".repeat(1001);
    let text = format!(
        "import {{ describe, it }} from 'node:test';\ndescribe('prices', () => {{\n  it(NAME);\n  it('{long}');\n}});\n"
    );
    let (fake, mut screen) = open("a.test.js", &text);
    screen.press("down");
    for _ in 0..2 {
        screen.press("down").press(HERE).click("button:Cancel");
        fake.work(&mut screen);
        assert!(fake.debugging().is_empty());
    }

    // Without signs, there is only the whole file, or nothing.
    let (fake, mut screen) = open("a.test.mts", "import { test } from 'node:test';\ntest('total', () => {});\n");
    // There is no room for signs. Only the four columns of the line number are before the text.
    let first = screen.cx.debug_bounds("text").unwrap().origin + point(px(7.8 * 8.5), px(11.0));
    screen.cx.simulate_click(first, Modifiers::none());
    assert_eq!(screen.caret(), 4);
    screen.press("down").press(HERE);
    assert_eq!(asked(&fake, &mut screen), TestScope::File(path("a.test.mts")));
    let (fake, mut screen) = open("a.test.js", "test('total', () => {});\n");
    screen.press(HERE);
    let why = "notice:This file does not import node:test. superedit runs only Node’s own test runner.";
    assert!(fake.debugging().is_empty() && screen.sees(why));
    screen.press("shift-f10");
    asked_of(TestRunner::Pytest, &fake, &mut screen);
    assert!(!screen.sees(why));
}

/// A tick stands only for what was asked for, and for all of it.
#[test]
fn a_sign_shows_what_became_of_a_test_of_node() {
    use TestOutcome::*;
    let (fake, mut screen) = open("a.test.js", TESTS);
    screen.click("button:Run prices > total");
    assert_eq!(asked(&fake, &mut screen), named("prices total"));
    ends(&fake, &mut screen, vec![ran(5, "prices > total", Passed)]);
    assert!(screen.sees("button:prices > total: passed. Run again") && screen.sees("tick before all"));
    assert!(screen.sees("button:Run total") && screen.sees("button:Run prices"), "no one asked for these");

    screen.press("down down down down");
    let results = || {
        // The helper is in the suite, and the test with nearly the same name is not.
        let [first, second] = [(5, "prices > total"), (6, "prices > from a helper")];
        vec![ran(first.0, first.1, Passed), ran(second.0, second.1, Passed)]
    };
    let skipped = vec![ran(5, "prices > total", Skipped)];
    assert_eq!(run_here(&fake, &mut screen, skipped), named("prices"));
    assert!(screen.sees("line before prices") && screen.sees("warning before all"));
    assert_eq!(run_here(&fake, &mut screen, results()), named("prices"));
    assert!(screen.sees("button:prices: 2 passed. Run again") && screen.sees("tick before all"));
    assert!(screen.sees("button:Run prices > past's") && screen.sees("button:Run total"));

    // Its name begins like that of a suite, but it has a place of its own.
    screen.press("ctrl-home");
    let results = vec![ran(12, "prices [1] > a::b", Failed), ran(1, "total > inside of a test", Failed)];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    assert!(
        screen.sees("button:prices [1] > a::b: failed. Run again") && screen.sees("button:total: failed. Run again")
    );
    assert!(screen.sees("button:Run prices"));

    // A test can be left out after one in it has passed.
    let results = vec![ran(1, "total > inside of a test", Passed), ran(1, "total", Skipped)];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    assert!(screen.sees("line before total"));

    let results = vec![ran(1, "total > inside of a test", Failed), ran(1, "total", Skipped)];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    assert!(screen.sees("cross before total"));
}

/// Node chooses by the name alone, so it can miss what was meant and still find something.
#[test]
fn only_what_was_meant_makes_a_run_of_node_good() {
    use TestOutcome::*;
    let (fake, mut screen) = open("a.test.js", TESTS);
    screen.press("down");
    let only_others = "note:This test did not run, only others in this file with the same name.";
    let others_too = "note:Others in this file with the same name ran too.";
    let nothing = || vec![ran(0, "", NoTests)];
    // As long as they run, the right one can still come.
    screen.press(HERE);
    asked(&fake, &mut screen);
    tell(&fake, &mut screen, vec![TestNews::Found(1), ran(5, "prices > total", Passed)]);
    assert!(!screen.sees(only_others));
    fake.say(Event::DebugEnded { exit: None }, &mut screen);
    for (results, sign, how, notes) in [
        (vec![ran(5, "prices > total", Passed)], "warning", "1 passed, exit code 0", [true, false]),
        (vec![ran(1, "total", Passed), ran(5, "prices > total", Passed)], "tick", "2 passed", [false, true]),
        (vec![ran(1, "total", Passed), ran(1, "total > more", Passed)], "tick", "2 passed", [false, false]),
        // Another one that has passed says nothing about the one that was meant.
        (
            vec![ran(1, "total", Skipped), ran(5, "prices > total", Passed)],
            "warning",
            "1 passed, 1 skipped, exit code 0",
            [false, true],
        ),
        // A test can be left out after one in it has passed.
        (
            vec![ran(1, "total > check", Passed), ran(1, "total", Skipped)],
            "warning",
            "1 passed, 1 skipped, exit code 0",
            [false; 2],
        ),
        // A second declaration cannot turn the skipped one green.
        (
            vec![ran(1, "total", Skipped), ran(2, "total", Passed)],
            "warning",
            "1 passed, 1 skipped, exit code 0",
            [false, true],
        ),
        (vec![ran(1, "total > check", Skipped), ran(1, "total", Passed)], "tick", "1 passed, 1 skipped", [false; 2]),
        // A broken suite is always told, and is no test with the same name.
        (
            vec![ran(1, "total", Passed), ran(4, "prices", SetupFailed)],
            "cross",
            "1 failed in setup, 1 passed",
            [false; 2],
        ),
        (
            vec![ran(1, "total", Passed), ran(4, "prices", CleanupFailed)],
            "cross",
            "1 failed in cleanup, 1 passed",
            [false; 2],
        ),
        (nothing(), "warning", "No tests ran, exit code 0", [false, false]),
        (vec![], "warning", "No tests ran, exit code 0", [false, false]),
        (vec![ran(0, "", Unreadable)], "cross", "1 could not be read", [false, false]),
    ] {
        assert_eq!(run_here(&fake, &mut screen, results), named("total"));
        assert!(screen.sees(&format!("why:{how} after 0.0 s · total")), "{how}");
        assert!(screen.sees(&format!("{sign} before all")), "{how}");
        assert_eq!([only_others, others_too].map(|note| screen.sees(note)), notes, "{how}");
    }
}

/// Node runs all of them together, and a sign for one could be wrong. A suite does not hear of tests with a similar name.
#[test]
fn tests_of_node_that_cannot_be_told_apart_have_no_result() {
    let text = "\
import { test, describe } from 'node:test';
test('total', () => {});
test('total', () => {});
test('present', () => {});
test('present > past', () => {});
function shared() { test('shared', () => {}); }
describe('prices', () => { shared(); });
describe('prices too', () => { shared(); });
describe('past', () => { test('due', () => {}); });
describe('past', () => {
    test('paid', () => {});
});
";
    let (fake, mut screen) = open("a.test.js", text);
    let passed = |line, name| ran(line, name, TestOutcome::Passed);
    let results = vec![
        passed(1, "total"),
        ran(2, "total", TestOutcome::Failed),
        ran_at_the_top(4, "present > past", TestOutcome::Failed),
        passed(5, "prices > shared"),
        passed(8, "past > due"),
        passed(10, "past > paid"),
    ];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    assert_eq!(signs(&mut screen), ["total", "total", "present", "prices too", "past"]);
    assert!(screen.sees("button:past, past > due: passed. Choose one to run"));
    assert!(screen.sees("button:present > past: failed. Run again"));
    assert!(screen.sees("button:prices: passed. Run again"));

    let results = || vec![passed(5, "prices > shared"), passed(5, "prices too > shared")];
    screen.press("down down down down down down");
    assert_eq!(run_here(&fake, &mut screen, results()), named("prices"));
    assert!(screen.sees("button:prices: passed. Run again") && screen.sees("button:Run prices too"));
}

/// superedit knows only the names that Node gives. A function with another one can make a test with the same name.
#[test]
fn a_test_of_node_has_only_a_result_from_its_own_place() {
    let text = "\
import { test, test as check } from 'node:test';
if (process.platform === 'win32') {
    test('total', () => {});
} else {
    check('total', () => {});
}
test('past', t => { helper(t); });
function helper(t) { t.test('inside', () => {}); }
";
    let (fake, mut screen) = open("a.test.js", text);
    let passed = |line, name| ran(line, name, TestOutcome::Passed);
    // A helper can add to a test, but that stays where it is.
    let results = vec![passed(4, "total"), passed(7, "past > inside"), passed(6, "past")];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    assert_eq!(signs(&mut screen), ["total"]);
    assert!(screen.sees("button:past: 2 passed. Run again"));
    // Both run if a test from another file has the same name.
    let elsewhere = TestNews::Result(TestResult { place: Some((path("other.js"), 2)), ..told(passed(2, "total")) });
    assert_eq!(run_here(&fake, &mut screen, vec![elsewhere]), file());
    assert_eq!(signs(&mut screen), ["total", "past"]);
    assert_eq!(run_here(&fake, &mut screen, vec![passed(4, "past"), passed(6, "past")]), file());
    assert_eq!(signs(&mut screen), ["total", "past"]);
    assert_eq!(run_here(&fake, &mut screen, vec![passed(2, "total")]), file());
    assert_eq!(signs(&mut screen), ["past"]);

    screen.click("button:total: passed. Run again");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![passed(4, "total")]);
    assert!(screen.sees("warning before all") && screen.sees("button:Run total"));
    screen.click("button:Run again: total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![passed(2, "total")]);
    assert!(screen.sees("tick before all"));

    let (fake, mut screen) = open("a.test.js", "const test = require('node:test'); if (WINDOWS) test('total');\n");
    let elsewhere = TestNews::Result(TestResult { place: Some((path("other.js"), 0)), ..told(passed(0, "total")) });
    screen.click("button:Run total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    for _ in 0..2 {
        ends(&fake, &mut screen, vec![elsewhere.clone()]);
        assert_eq!(signs(&mut screen), ["total"]);
        assert!(screen.sees("warning before all"));
        assert!(screen.sees("note:This test did not run, only others in this file with the same name."));
        screen.click("button:Run again: total");
        assert_eq!(asked(&fake, &mut screen), named("total"));
    }
    ends(&fake, &mut screen, vec![passed(0, "total")]);
    assert!(screen.sees("tick before all"));
    screen.click("test:total: passed, 12 ms").click("button:Run again: total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![elsewhere]);
    assert!(screen.sees("warning before all"));
}

/// In a test at the top, ` > ` is only a part of its name.
#[test]
fn a_test_of_node_is_not_taken_for_one_inside_of_another() {
    use TestOutcome::*;
    let text = "\
import { test } from 'node:test';
test('total', () => {});
test('total > tax', () => {});
";
    let (fake, mut screen) = open("a.test.js", text);
    let results = || vec![ran(1, "total", Passed), ran_at_the_top(2, "total > tax", Failed)];
    assert_eq!(run_here(&fake, &mut screen, results()), file());
    assert!(screen.sees("button:total: passed. Run again") && screen.sees("button:total > tax: failed. Run again"));
    screen.click("test:total > tax: failed, 12 ms").click("button:Run again: total > tax");
    assert_eq!(asked(&fake, &mut screen), named("total > tax"));
}

/// Only the separator between the suite and its test becomes a space, including after picking a result.
#[test]
fn node_keeps_literal_separators_in_a_suite_and_its_test() {
    let text = "import { describe, test } from 'node:test';\ndescribe('é > a', () => { test('b > c', () => {}); });\n";
    let (fake, mut screen) = open("a.test.js", text);
    let shown = "é > a > b > c";
    screen.click("button:Run one of é > a, é > a > b > c").click("choice:é > a > b > c:");
    assert_eq!(asked(&fake, &mut screen), named("é > a b > c"));
    ends(&fake, &mut screen, vec![ran_in(vec!["é > a".len() as u32], 1, shown, TestOutcome::Passed)]);
    assert!(screen.sees("tick before all"));
    screen.click("test:é > a > b > c: passed, 12 ms").click("button:Run again: é > a > b > c");
    assert_eq!(asked(&fake, &mut screen), named("é > a b > c"));
}

/// A name the reporter would shorten must still reach the backend's length check.
#[test]
fn a_suite_separator_cannot_make_an_overlong_name_fit() {
    let name = "x".repeat(997);
    let text = format!("import {{ describe, it }} from 'node:test';\ndescribe('a', () => {{\n  it('{name}');\n}});");
    let (fake, mut screen) = open("a.test.js", &text);
    screen.press("down down").press(HERE);
    assert_eq!(asked(&fake, &mut screen), named(&format!("a > {name}")));
}

/// JavaScript normalizes literal CR and CRLF in a template to LF.
#[test]
fn a_name_of_two_lines_is_the_same_on_every_system() {
    for ending in ["\r\n", "\r", "\n"] {
        let text = format!("import {{ test }} from 'node:test';\r\ntest(`total{ending}\\ttax`, () => {{}});\r\n");
        let (fake, mut screen) = open("a.test.js", &text);
        screen.click("button:Run total\n\ttax");
        assert_eq!(asked(&fake, &mut screen), named("total\n\ttax"), "{ending:?}");
    }
}

/// Their signs would lie on each other, so they share one, and the user chooses.
#[test]
fn tests_that_share_a_line_can_be_chosen() {
    use TestOutcome::*;
    let text = "\
import { test, describe } from 'node:test';
test('total', () => {}); test('tax', () => {}); test('t' + 1, () => {});
describe('prices', () => { test('paid', () => {
    }); test('owed', () => {});
});
test('t' + 1, () => {}); test('t' + 2, () => {});
";
    let (fake, mut screen) = open("a.test.js", text);
    assert_eq!(signs(&mut screen), ["one of total, tax, a.test.js", "one of prices, prices > paid", "prices > owed"]);
    // Inside of one of them, the caret says which one.
    for (keys, expected) in [
        ("down", named("total")),
        ("down ctrl-right ctrl-right ctrl-right", named("total")),
        (&format!("down{}", " right".repeat(30)), named("tax")),
        ("down down", named("prices")),
        ("down down end", named("prices paid")),
        // The end of a test, and the space before that. After the last one, that one is the nearest.
        ("down down down home", named("prices paid")),
        ("down down down home right", named("prices paid")),
        ("down down down end", named("prices owed")),
    ] {
        screen.press("ctrl-home").press(keys);
        assert_eq!(run_here(&fake, &mut screen, vec![]), expected, "{keys}");
    }
    // Behind them, it does not. Nor does a click.
    screen.press("ctrl-home").press("down end").press(HERE);
    fake.work(&mut screen);
    assert!(fake.debugging().is_empty());
    assert!(["chosen:total:", "choice:tax:"].iter().all(|row| screen.sees(row)));
    screen.type_text("TAX");
    assert!(screen.sees("chosen:tax:"));
    screen.press("enter");
    assert_eq!(asked(&fake, &mut screen), named("tax"));
    ends(&fake, &mut screen, vec![ran(1, "tax", Passed)]);
    assert!(!screen.sees("picker"));

    // What is not known is not hidden behind a good result, and a failure shows at once.
    assert!(screen.sees("triangle before total, tax, a.test.js"));
    screen.click("button:total, tax: passed, a.test.js. Choose one to run");
    let why = "choice:a.test.js:the whole file, because only a run can tell the name of the test";
    screen.click(why);
    assert_eq!(asked(&fake, &mut screen), file());
    let results = [("total", Passed), ("tax", Failed)].map(|(name, outcome)| ran(1, name, outcome));
    ends(&fake, &mut screen, [&results[..], &[ran(2, "prices > paid", Passed)]].concat());
    assert!(screen.sees("cross before total, tax, a.test.js"));
    assert!(screen.sees("tick before prices, prices > paid"));
    screen.press("ctrl-home").press("down end").press(HERE).press("escape");
    fake.work(&mut screen);
    assert!(fake.debugging().is_empty() && !screen.sees("picker"));
    // There is nothing to choose if only the file can run.
    screen.press("ctrl-end up end").press(HERE);
    assert!(screen.sees("question:This test cannot run alone.") && !screen.sees("picker"));
}

#[test]
fn the_panel_runs_a_part_of_the_tests_of_node_again() {
    use TestOutcome::*;
    // The parent shares its opening line with another test. The child has its own line.
    let text = "import { test, describe } from 'node:test';
test('extra'); test('total', async t => {
    await t.test('first', async t => t.test('second', () => { throw Error('failed'); }));
});
describe('prices', () => {
    test('total');
});";
    let (fake, mut screen) = open("a.test.js", text);
    let results = || {
        vec![
            ran(2, "total > first > second", Failed),
            ran(1, "total", Failed),
            ran(5, "prices > total", Passed),
            ran(0, "", Unreadable),
        ]
    };
    for (row, name, scope) in [
        ("test:prices > total: passed, 12 ms", "prices > total", named("prices total")),
        // Node does not find this one alone.
        ("test:total > first > second: failed, 12 ms", "total", named("total")),
        ("test:All of it: could not be read, 12 ms", "a.test.js", file()),
        ("test:a.test.js: 2 failed, 1 could not be read, 1 passed", "a.test.js", file()),
    ] {
        screen.press("ctrl-home");
        assert_eq!(run_here(&fake, &mut screen, results()), file());
        screen.click(row).click(&format!("button:Run again: {name}"));
        assert_eq!(asked(&fake, &mut screen), scope);
        ends(&fake, &mut screen, results());
        screen.press("escape");
    }
}

#[test]
fn rerun_when_two_parents_have_the_same_name() {
    use TestOutcome::Passed;
    let text = "import { test } from 'node:test';\ntest('parent', async t => t.test('first'));\ntest('parent', async t => t.test('second'));\n";
    let (fake, mut screen) = open("a.test.js", text);
    let results = vec![
        ran(1, "parent > first", Passed),
        ran(1, "parent", Passed),
        ran(2, "parent > second", Passed),
        ran(2, "parent", Passed),
    ];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    screen.click("test:parent > first: passed, 12 ms");
    screen.click("button:Run again: a.test.js");
    assert_eq!(asked(&fake, &mut screen), file());
}

#[test]
fn rerun_after_repair_of_a_suite() {
    use TestOutcome::*;
    let text = "import { test, describe, after } from 'node:test';
describe('shop', () => {
    describe('prices', () => {
        after(() => {});
        test('total');
    });
});";
    let child = || ran(4, "shop > prices > total", Passed);
    let suite = |outcome| ran(2, "shop > prices", outcome);
    for (results, row) in [
        (vec![suite(SetupFailed)], "test:shop > prices: failed in setup, 12 ms"),
        (vec![suite(CleanupFailed)], "test:shop > prices: failed in cleanup, 12 ms"),
        (vec![child(), suite(CleanupFailed)], "test:shop > prices > total: passed, 12 ms"),
    ] {
        let (fake, mut screen) = open("a.test.js", text);
        assert_eq!(run_here(&fake, &mut screen, results), file());
        screen.click(row).click("button:Run again: shop > prices");
        assert_eq!(asked(&fake, &mut screen), named("shop prices"));
        ends(&fake, &mut screen, vec![child()]);
        assert!(screen.sees("tick before all"), "a repaired suite got no tick");
    }
}

#[test]
fn rerun_after_inserting_a_line() {
    let (fake, mut screen) = open("a.test.js", TESTS);
    screen.click("button:Run total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![ran(1, "total", TestOutcome::Passed)]);
    screen.press("ctrl-home enter ctrl-s");
    fake.work(&mut screen);
    assert!(fake.read("a.test.js").unwrap().starts_with('\n'));
    screen.click("button:Run again: total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![ran(2, "total", TestOutcome::Passed)]);
    assert!(screen.sees("tick before all"), "same test moved to line 3");
}

#[test]
fn rerun_with_an_unsaved_line_above_the_test() {
    let (fake, mut screen) = open("a.test.js", TESTS);
    screen.press("ctrl-home enter");
    screen.click("button:Run total").click("button:Run saved files");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![ran(1, "total", TestOutcome::Passed)]);
    assert!(screen.sees("tick before all"), "on disk the test remains on line 2");
}

#[test]
fn a_moved_node_test_cannot_claim_the_other_branch() {
    let text = "import { test, test as check } from 'node:test';\nif (WINDOWS) {\n test('total');\n} else {\n check('total');\n}\n";
    let (fake, mut screen) = open("a.test.js", text);
    screen.click("button:Run total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![ran(4, "total", TestOutcome::Passed)]);
    assert!(screen.sees("warning before all"));
    screen.press("ctrl-home enter ctrl-s");
    fake.work(&mut screen);
    screen.click("button:Run again: total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![ran(5, "total", TestOutcome::Passed)]);
    assert!(screen.sees("warning before all"), "a different declaration took the credit");
}

#[test]
fn a_suite_is_not_a_standalone_test_with_the_same_name() {
    use TestOutcome::*;
    let text =
        "import { test, describe } from 'node:test';\ntest('parent');\ndescribe('parent', () => { test('child'); });\n";
    let (fake, mut screen) = open("a.test.js", text);
    let results = vec![ran(1, "parent", Passed), ran(2, "parent > child", Skipped)];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    screen.click("test:parent > child: skipped, 12 ms");
    screen.click("button:Run again: a.test.js");
    assert_eq!(asked(&fake, &mut screen), file());
}

#[test]
fn a_later_skip_is_visible_beside_the_test() {
    use TestOutcome::*;
    let text = "import { test } from 'node:test';\nfor (const skip of [false,true]) test('total', {skip});\n";
    let (fake, mut screen) = open("a.test.js", text);
    assert_eq!(run_here(&fake, &mut screen, vec![ran(1, "total", Passed), ran(1, "total", Skipped)]), file());
    assert!(screen.sees("line before total"), "a skipped test has a tick");
}

#[test]
fn splitting_a_line_does_not_borrow_the_saved_test() {
    let text = "import { test, test as check } from 'node:test';\nif (true) check('total');\n";
    let (fake, mut screen) = open("a.test.js", text);
    screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string("false) test('total');\nif (".into()));
    screen.press("ctrl-home down right right right right ctrl-v");
    assert!(screen.text().contains("if (false) test('total');\nif (true) check('total');"), "{}", screen.text());
    screen.click("button:Run total").click("button:Run saved files");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![ran(1, "total", TestOutcome::Passed)]);
    assert!(screen.sees("warning before all"));
    assert!(screen.sees("note:The test could not be traced through the edits. Run it again from the file."));
}

#[test]
fn a_line_can_hold_the_end_of_one_parent_and_the_start_of_another() {
    use TestOutcome::*;
    for (source, line, target) in [
        ("test('parent', async t => {\nawait t.test('child', {skip: true}); }); // done", 1, "parent"),
        ("test('parent',\n  describe('parent', () => { test.skip('child'); }),\n  () => {});", 1, "a.test.js"),
        ("test('parent', () => {\n}); describe('parent', () => { test.skip('child'); });", 1, "a.test.js"),
        ("describe('parent', () => {\ntest.skip('child'); }); test('parent', async t => {\n});", 2, "a.test.js"),
        ("test('parent', () => {\n}); group('parent', () => { test.skip('child'); });", 1, "a.test.js"),
        ("group('parent', () => {\ntest.skip('child'); }); test('parent', () => {});", 2, "a.test.js"),
        ("function make() {\ntest.skip('child'); } test('parent');\ndescribe('parent', make);", 2, "a.test.js"),
        (
            "const p = test('parent', () => {\n}); const f = () => test.skip('child');\ndescribe('parent', f);",
            1,
            "a.test.js",
        ),
        ("test('parent', () => {\n}); describe('par' + 'ent', () => { test.skip('child'); });", 1, "a.test.js"),
        ("test('parent', () => {\n}); const s = describe('parent', () => { test.skip('child'); });", 1, "a.test.js"),
    ] {
        let text = format!("import {{ test, describe, describe as group }} from 'node:test';\n{source}\n");
        let (fake, mut screen) = open("a.test.js", &text);
        let results = vec![ran(line, "parent", Passed), ran(2, "parent > child", Skipped)];
        assert_eq!(run_here(&fake, &mut screen, results), file());
        screen.click("test:parent > child: skipped, 12 ms");
        assert!(screen.sees(&format!("button:Run again: {target}")), "{source}");
    }
}

#[test]
fn a_suite_in_an_argument_inherits_only_the_surrounding_callback() {
    let text = "import { describe, suite, test } from 'node:test';
suite('grand > é', () => {
    describe('outer',
        describe('inner', function () {
            test('child', () => {});
        }),
        () => {
            test('inside', () => {});
        });
});";
    let (fake, mut screen) = open("a.test.js", text);
    screen.click("button:Run grand > é > inner");
    assert_eq!(asked(&fake, &mut screen), named("grand > é inner"));
    ends(&fake, &mut screen, vec![]);
    screen.press("ctrl-home down down down down").press(HERE);
    assert_eq!(asked(&fake, &mut screen), named("grand > é inner child"));
    ends(&fake, &mut screen, vec![]);
    screen.click("button:Run grand > é > outer > inside");
    assert_eq!(asked(&fake, &mut screen), named("grand > é outer inside"));
}

#[test]
fn calls_before_and_after_a_callback_register_at_the_top_level() {
    let text = "import { describe, test } from 'node:test';
test('first',
    describe('before', () => {}),
    () => {});
describe('last', () => {},
    test('after', () => {}));";
    let (fake, mut screen) = open("a.test.js", text);
    screen.click("button:Run before");
    assert_eq!(asked(&fake, &mut screen), named("before"));
    ends(&fake, &mut screen, vec![]);
    screen.click("button:Run after");
    assert_eq!(asked(&fake, &mut screen), named("after"));
}

#[test]
fn a_suite_in_the_arguments_of_another_is_its_sibling() {
    use TestOutcome::*;
    let text = "import { describe, test, after } from 'node:test';
describe('parent',
    describe('parent', () => { test.skip('child'); }),
    () => { after(() => { throw Error('cleanup'); }); test('other'); });";
    let (fake, mut screen) = open("a.test.js", text);
    let results =
        vec![ran(2, "parent > child", Skipped), ran(3, "parent > other", Passed), ran(1, "parent", CleanupFailed)];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    screen.click("test:parent > child: skipped, 12 ms").click("button:Run again: a.test.js");
    assert_eq!(asked(&fake, &mut screen), file());
}

#[test]
fn typing_during_save_all_keeps_the_saved_line_for_rerun() {
    let text = "import { test } from 'node:test';\ntest('total');\n";
    let (fake, mut screen) = open("a.test.js", text);
    screen.press("ctrl-home enter");
    screen.click("button:Run total").click("button:Save all and run");
    screen.press("enter");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    assert_eq!(fake.read("a.test.js").unwrap(), format!("\n{text}"));
    ends(&fake, &mut screen, vec![ran(2, "total", TestOutcome::Passed)]);
    assert!(screen.sees("tick before all"), "the first run read the saved file");
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.test.js").unwrap(), format!("\n\n{text}"));
    screen.click("button:Run again: total");
    assert_eq!(asked(&fake, &mut screen), named("total"));
    ends(&fake, &mut screen, vec![ran(3, "total", TestOutcome::Passed)]);
    assert!(screen.sees("tick before all"), "the second run lost the test on line four");
}

#[test]
fn panel_reruns_a_test_fixed_after_opening_its_file() {
    let text = "import { test } from 'node:test';\ntest('total', () => {\n    throw Error();\n});\n";
    for replaced in [false, true] {
        let fake = Fake::with_files(&[("package.json", "{}"), ("a.test.js", text)]);
        let mut screen = fake.open(&empty_folder("node-signs"));
        screen.press("shift-f10");
        assert_eq!(asked(&fake, &mut screen), TestScope::All);
        ends(&fake, &mut screen, vec![ran(1, "total", TestOutcome::Failed)]);
        if replaced {
            // The editor never saw the version Node read.
            let other = text.replace("Error", "TypeError");
            fake.write("a.test.js", Some(&other));
            fake.say(
                Event::FileChanged { path: path("a.test.js"), stamp: Some(crate::fake::stamp(&other)) },
                &mut screen,
            );
        }
        screen.double_click("test:total: failed, 12 ms");
        fake.work(&mut screen);
        assert_eq!(screen.text().contains("TypeError"), replaced);
        screen.press("ctrl-home down down home shift-end backspace ctrl-s");
        fake.work(&mut screen);
        assert!(!screen.text().contains("throw"));
        screen.click("button:Run again: total");
        assert_eq!(asked(&fake, &mut screen), named("total"));
        ends(&fake, &mut screen, vec![ran(1, "total", TestOutcome::Passed)]);
        assert_eq!(screen.sees("tick before all"), !replaced);
        assert_eq!(screen.sees("warning before all"), replaced);
    }
}

#[test]
fn panel_reruns_after_an_external_change() {
    let old = "import { test } from 'node:test';\ntest('total');\n";
    let new = "import { test } from 'node:test';\ntest('new');\ntest('total');\n";
    let below = "import { test } from 'node:test';\ntest('total');\ntest('new');\n";
    let body = "import { test } from 'node:test';\ntest('total', () => {});\n";
    for (before, after, moved) in
        [(old, new, 2), (old, below, 1), (old, body, 1), (old.trim_end(), below.trim_end(), 1)]
    {
        let (fake, mut screen) = open("a.test.js", before);
        screen.click("button:Run total");
        assert_eq!(asked(&fake, &mut screen), named("total"));
        ends(&fake, &mut screen, vec![ran(1, "total", TestOutcome::Passed)]);
        for (text, line) in [(after, moved), (before, 1)] {
            fake.write("a.test.js", Some(text));
            fake.work(&mut screen);
            assert_eq!(screen.text(), text);
            screen.click("button:Run again: total");
            assert_eq!(asked(&fake, &mut screen), named("total"));
            ends(&fake, &mut screen, vec![ran(line, "total", TestOutcome::Passed)]);
            assert!(screen.sees("tick before all"), "the test moved or changed: {text:?}");
        }
    }
}

#[test]
fn without_a_caller_both_helper_rows_repeat_the_original_selection() {
    let (fake, mut screen) = open("a.test.js", TESTS);
    screen.press("ctrl-home").press(HERE);
    for row in ["test:from helper: passed, 12 ms", "test:helper.js: 1 passed"] {
        assert_eq!(asked(&fake, &mut screen), file());
        tell(&fake, &mut screen, vec![TestNews::UnknownCaller]);
        ends(&fake, &mut screen, vec![result("helper.js", "from helper", TestOutcome::Passed, "")]);
        screen.click(row).press(HERE);
    }
    assert_eq!(asked(&fake, &mut screen), file());
}

/// Node takes every file in a folder `test` for one with tests.
#[test]
fn a_helper_is_not_run_again_alone() {
    use TestOutcome::*;
    let fake = Fake::with_files(&[("package.json", "{}")]);
    let mut screen = fake.open(&empty_folder("node-signs"));
    let of_helper = |name, outcome| result("test/helper.js", name, outcome, "");
    let empty = || result("empty.js", "", NoTests, "");
    let results = || vec![ran(1, "total", Passed), of_helper("", NoTests), of_helper("check", Passed), empty()];
    screen.press("shift-f10");
    assert_eq!(asked(&fake, &mut screen), TestScope::All);
    for (row, name, scope) in [
        ("test:check: passed, 12 ms", "All tests", TestScope::All),
        ("test:test/helper.js: 1 passed, 1 file without tests", "All tests", TestScope::All),
        ("test:empty.js: no tests reported", "empty.js", TestScope::File(path("empty.js"))),
        ("test:total: passed, 12 ms", "total", named("total")),
    ] {
        ends(&fake, &mut screen, results());
        let row = row.replace('/', std::path::MAIN_SEPARATOR_STR);
        screen.click(&row).click(&format!("button:Run again: {name}"));
        assert_eq!(asked(&fake, &mut screen), scope, "{row}");
    }
}

#[test]
fn a_file_that_node_looks_into_offers_to_run_its_tests() {
    let names = ["a.test.js", "b-test.mjs", "c_test.cts", "test-d.js", "test.js", "test/e/f.ts"];
    let others = ["latest.js", "a.test.jsx", "test.json", "tests/g.js"];
    let files: Vec<_> = names.iter().chain(&others).map(|name| (*name, "x")).collect();
    let fake = Fake::with_files(&files);
    let mut screen = fake.open(&empty_folder("node-signs"));
    screen.cx.simulate_resize(size(px(1200.0), px(1200.0))); // All files are in view, also above the panel.
    for folder in ["test", "e", "tests"] {
        screen.double_click(&format!("tree:{folder}"));
        fake.work(&mut screen);
    }
    for (name, _) in files {
        let label = format!("tree:{}", name.rsplit('/').next().unwrap());
        let place = screen.place(&label).expect(name);
        screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
        screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
        assert_eq!(screen.sees("command:Run its tests"), names.contains(&name), "{name}");
        if names.contains(&name) {
            screen.click("command:Run its tests");
            assert_eq!(asked(&fake, &mut screen), TestScope::File(path(name)));
            tell(&fake, &mut screen, vec![TestNews::End]);
            fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
        }
    }
}

/// Where the folder itself lies says nothing about what is in it.
#[test]
fn a_folder_with_the_name_of_tests_is_not_full_of_them() {
    let fake = Fake::with_files(&[("test/shop.js", "x")]);
    let mut screen = fake.open(&empty_folder("node-signs"));
    screen.open_folder(path("test"));
    screen.click("button:Trust");
    fake.work(&mut screen);
    let place = screen.place("tree:shop.js").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
    assert!(screen.sees("command:Rename") && !screen.sees("command:Run its tests"));
}

/// A line of a file, or some of the innermost suites end.
#[derive(Clone, Debug)]
enum Part {
    Test(&'static str, String),
    Suite(&'static str, String),
    End(usize),
    Noise(&'static str),
}

fn part() -> impl Strategy<Value = Part> {
    let name = || "[a-z.'\"`$\\\\ >\\[(:é🎉-]{0,6}";
    prop_oneof![
        (prop::sample::select(vec!["test", "it.only", "await test.skip", "it.todo"]), name())
            .prop_map(|(call, name)| Part::Test(call, name)),
        (prop::sample::select(vec!["describe", "suite.skip"]), name()).prop_map(|(call, name)| Part::Suite(call, name)),
        (1..3_usize).prop_map(Part::End),
        prop::sample::select(vec![
            "const x = `\ntest('text', () => {});\n`;",
            "// test('comment', () => {});",
            "call(() => { test('call', () => {}); });",
            "pattern.test('text');",
            "test.before('text');",
            "",
        ])
        .prop_map(Part::Noise),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]

    /// Every test has a sign with its whole name, and nothing else has one.
    #[test]
    fn the_signs_are_those_of_the_tests_of_node(parts in prop::collection::vec(part(), 1..14)) {
        let mut text = String::from("import { describe, it, suite, test } from 'node:test';\n");
        let (mut around, mut expected): (Vec<String>, _) = (Vec::new(), Vec::new());
        for (number, part) in parts.iter().enumerate() {
            // Each of the three ways to write a text, with what must be escaped there.
            let quote = ['\'', '"', '`'][number % 3];
            let written = |name: &str| {
                let name = name.replace('\\', "\\\\").replace(quote, &format!("\\{quote}"));
                format!("{quote}{name}{quote}")
            };
            // Equal names would be hard to tell apart on the screen.
            let whole = |name: &str| format!("t{number}{name}");
            match part {
                Part::Test(call, name) => {
                    let name = whole(name);
                    text += &format!("{call}({}, () => {{ it('inside', () => {{}}); }});\n", written(&name));
                    expected.push([&around[..], &[name]].concat().join(" > "));
                }
                Part::Suite(call, name) => {
                    let name = whole(name);
                    text += &format!("{call}({}, async () => {{\n", written(&name));
                    around.push(name);
                    expected.push(around.join(" > "));
                }
                Part::End(count) => for _ in 0..*count {
                    if around.pop().is_some() {
                        text += "});\n";
                    }
                },
                Part::Noise(line) => text += &format!("{line}\n"),
            }
        }
        text += &"});\n".repeat(around.len());
        let (_, mut screen) = open("a.test.js", &text);
        prop_assert_eq!(signs(&mut screen), expected, "{}", text);
    }
}
