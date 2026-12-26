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

fn named(name: &str) -> TestScope {
    TestScope::Named { path: path("a.test.js"), name: name.into() }
}

fn file() -> TestScope {
    TestScope::File(path("a.test.js"))
}

fn asked(fake: &Fake, screen: &mut Screen) -> TestScope {
    asked_of(TestRunner::Node, fake, screen)
}

/// The result of a test that stands in a line of `a.test.js`.
fn ran(line: u32, name: &str, outcome: TestOutcome) -> TestNews {
    let TestNews::Result(told) = result("a.test.js", name, outcome, "") else { unreachable!() };
    TestNews::Result(TestResult { place: Some((path("a.test.js"), line)), ..told })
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
        "presents",
    ];
    let whole = [expected.to_vec(), vec!["presents > to wrap"], vec![]].concat();
    let (_, mut screen) = open("a.test.js", TESTS);
    // The names of the last ones are only known when they run.
    let found = signs(&mut screen);
    assert_eq!(found, whole);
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
        (5, Some(named("prices > total"))),
        (6, Some(named("prices"))),
        (8, Some(named("prices > past's > tells 'a' from \"b\"\n\\"))),
        (9, Some(named("prices > past's"))),
        (12, Some(named("prices [1] > a::b"))),
        (14, Some(named("presents > to wrap"))),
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
    assert_eq!(asked(&fake, &mut screen), named("prices > total"));
    ends(&fake, &mut screen, vec![ran(5, "prices > total", Passed)]);
    assert!(screen.sees("button:prices > total: passed. Run again") && screen.sees("tick before all"));
    assert!(screen.sees("button:Run total") && screen.sees("button:Run prices"), "no one asked for these");

    screen.press("down down down down");
    let results = || {
        // The helper is in the suite, and the test with nearly the same name is not.
        let [first, second] = [(5, "prices > total"), (6, "prices > from a helper")];
        vec![ran(first.0, first.1, Passed), ran(second.0, second.1, Passed)]
    };
    assert_eq!(run_here(&fake, &mut screen, results()), named("prices"));
    assert!(screen.sees("button:prices: 2 passed. Run again"));
    assert!(screen.sees("button:Run prices > past's") && screen.sees("button:Run total"));

    // Its name begins like that of a suite, but it has a place of its own.
    screen.press("ctrl-home");
    let results = vec![ran(12, "prices [1] > a::b", Failed), ran(1, "total > inside of a test", Failed)];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    assert!(
        screen.sees("button:prices [1] > a::b: failed. Run again") && screen.sees("button:total: failed. Run again")
    );
    assert!(screen.sees("button:Run prices"));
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
";
    let (fake, mut screen) = open("a.test.js", text);
    let passed = |line, name| ran(line, name, TestOutcome::Passed);
    let results = vec![
        passed(1, "total"),
        ran(2, "total", TestOutcome::Failed),
        ran(4, "present > past", TestOutcome::Failed),
        passed(5, "prices > shared"),
    ];
    assert_eq!(run_here(&fake, &mut screen, results), file());
    assert_eq!(signs(&mut screen), ["total", "total", "present", "prices too"]);
    assert!(screen.sees("button:present > past: failed. Run again"));
    assert!(screen.sees("button:prices: passed. Run again"));

    let results = || vec![passed(5, "prices > shared"), passed(5, "prices too > shared")];
    screen.press("down down down down down down");
    assert_eq!(run_here(&fake, &mut screen, results()), named("prices"));
    assert!(screen.sees("button:prices: passed. Run again") && screen.sees("button:Run prices too"));
}

#[test]
fn the_panel_runs_a_part_of_the_tests_of_node_again() {
    use TestOutcome::*;
    let (fake, mut screen) = open("a.test.js", TESTS);
    let results = || {
        vec![
            ran(1, "total > first > second", Failed),
            ran(1, "total", Failed),
            ran(5, "prices > total", Passed),
            ran(0, "", Unreadable),
        ]
    };
    for (row, name, scope) in [
        ("test:prices > total: passed, 12 ms", "prices > total", named("prices > total")),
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
