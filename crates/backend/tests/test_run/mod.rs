//! Runs all tests of small projects through a backend: with the real Cargo, Node and pytest, and with a pretend pytest for what those do
//! only on a bad day. Python takes that one from the folder of the project, before any that is installed.

use crate::debug::{PYTHON, accept, expect_end, failed, launch, stack, start_backend, stop};
use crate::end;
use crate::support::{Interface, empty_folder, saved, text_of};
use protocol::{
    DebugRequest, Event, Failure, Request, Response, Step, TestNews, TestOutcome, TestResult, TestRunner, TestScope,
};
use serde_json::json;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::{env, fs};

pub const TESTS: [(&str, fn()); 30] = [
    ("cargo_runs_the_tests_of_all_packages", with_cargo),
    ("node_and_pytest_run_the_tests_of_the_open_folder", with_node_and_pytest),
    ("node_keeps_the_users_options_and_reporter", node_options),
    ("node_keeps_the_usual_reporter_for_each_version", node_reporters),
    ("a_node_that_passes_over_typescript_gets_no_tick", node_passes_over_types),
    ("node_checks_both_summaries_and_drains_even_if_it_cannot_write", node_summaries),
    ("a_lost_or_repeated_result_never_counts_as_a_whole_report", node_faults),
    ("a_stopped_version_check_never_starts_the_tests", stop_node_check),
    ("pytest_tells_what_became_of_each_test", each_outcome),
    ("pytest_runs_exactly_what_was_asked_for", parts_of_the_tests),
    ("a_test_ends_the_same_way_with_and_without_the_debugger", debugged_tests),
    ("one_test_runs_alone_whatever_the_settings_of_the_project_say", only_what_was_asked_for),
    ("a_debugged_test_is_ended_like_a_program_and_only_its_report_counts", debugged_like_a_program),
    ("a_debugged_test_without_pytest_is_explained", debugged_without_pytest),
    ("tools_that_look_at_code_or_places_do_not_trip_over_the_plugin", other_plugins),
    ("more_tests_of_cargo_than_there_is_room_for_are_no_whole_report", too_many_of_cargo),
    ("a_test_that_runs_more_than_once_is_told_as_often_as_it_counts", more_than_once),
    ("a_report_that_is_cut_off_or_disturbed_never_comes_to_its_end", broken_reports),
    ("a_report_is_told_while_the_tests_run_and_has_limits", long_reports),
    ("a_missing_test_runner_is_explained", missing_runners),
    ("cargo_runs_no_project_around_the_open_folder", no_manifest),
    ("a_python_without_pytest_is_named", without_pytest),
    ("the_tests_get_no_input", no_input),
    ("tests_and_programs_run_one_at_a_time", one_at_a_time),
    ("whatever_ends_the_tests_ends_all_that_they_have_started", nothing_is_left),
    ("what_the_tests_leave_running_ends_with_them", left_running),
    ("a_build_of_cargo_can_be_stopped", stopped_build),
    ("tests_that_never_stop_printing_hold_up_nothing_else", endless_output),
    ("a_character_that_is_printed_in_two_pieces_stays_whole", split_character),
    ("a_slow_window_gets_the_final_test_summary", slow_output),
];

pub fn run_tests(runner: TestRunner) -> Request {
    Request::Debug(DebugRequest::RunTests(runner, TestScope::All))
}

/// Starts the tests, and returns the command.
fn start(interface: &mut Interface, runner: TestRunner) -> String {
    match interface.ask(run_tests(runner)) {
        Ok(Response::TestsStarted { command }) => command,
        other => panic!("{other:?}"),
    }
}

/// Waits for the end of the tests. Returns what they have printed and their exit code.
fn result(interface: &mut Interface) -> (String, Option<i32>) {
    let mut output = String::new();
    loop {
        match interface.next_news() {
            Event::Output { text } => output += &text,
            Event::DebugEnded { exit } => return (output, exit),
            _ => {}
        }
    }
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let file = folder.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

/// The backend sees the home folder of the user, because rustup keeps the real Cargo there.
fn start_with_cargo(name: &str) -> (Child, Interface, PathBuf) {
    let project = empty_folder(name);
    let (child, mut interface) = crate::start_backend();
    interface.open(&project, true);
    (child, interface, project)
}

/// The first package has a test that fails. Those of the second run nevertheless.
fn with_cargo() {
    let (child, mut interface, project) = start_with_cargo("tests-cargo");
    let test = |name, sum| format!("#[test]\nfn {name}() {{\n    assert_eq!(1 + 1, {sum});\n}}\n");
    write(
        &project,
        &[
            ("Cargo.toml", "[package]\nname = \"first\"\nedition = \"2024\"\n[workspace]\nmembers = [\"second\"]\n"),
            ("src/lib.rs", &test("is_wrong", 3)),
            ("second/Cargo.toml", "[package]\nname = \"second\"\nedition = \"2024\"\n"),
            ("second/src/lib.rs", &test("is_right", 2)),
        ],
    );
    let command = start(&mut interface, TestRunner::Cargo);
    assert!(command.ends_with(" test --workspace --no-fail-fast"), "{command}");
    let (output, exit) = result(&mut interface);
    assert!(output.contains("test is_wrong ... FAILED") && output.contains("test is_right ... ok"), "{output}");
    assert_eq!(exit, Some(101));

    write(&project, &[("src/lib.rs", "")]);
    start(&mut interface, TestRunner::Cargo);
    assert_eq!(result(&mut interface).1, Some(0));
    end(child, interface);
}

fn with_node_and_pytest() {
    let (child, mut interface, project) = start_backend("tests-node", &json!({}), None);
    let test = "require('node:test')('sums', () => require('node:assert').equal(1 + 1, SUM))";
    write(&project, &[("a.test.js", &test.replace("SUM", "2"))]);
    assert!(start(&mut interface, TestRunner::Node).ends_with(" --test"));
    let (output, exit) = result(&mut interface);
    assert!(output.contains("sums"), "{output}");
    assert_eq!(exit, Some(0));
    write(&project, &[("a.test.js", &test.replace("SUM", "3"))]);
    start(&mut interface, TestRunner::Node);
    assert_eq!(result(&mut interface).1, Some(1));

    if has("pytest") {
        write(&project, &[("test_a.py", "def test_sum():\n    assert 1 + 1 == 3\n")]);
        start(&mut interface, TestRunner::Pytest);
        let (output, exit) = result(&mut interface);
        assert!(output.contains("test_a.py") && output.contains("1 failed"), "{output}");
        assert_eq!(exit, Some(1));
    }
    end(child, interface);
}

fn stop_node_check() {
    let tools = json!({"node": ["node", "wait.cjs"]});
    let (child, mut interface, project) = start_backend("node-check", &tools, None);
    write(&project, &[("wait.cjs", "setInterval(() => {}, 1000)")]);
    for untrust in [false, true] {
        let id = interface.request(run_tests(TestRunner::Node));
        interface.wait_for(|event| matches!(event, Event::GroupStarted { .. }));
        let start = std::time::Instant::now();
        if untrust {
            interface.open(&project, false);
        } else {
            interface.ask(stop()).unwrap();
        }
        assert_eq!(interface.answer(id), Err(Failure::Stale));
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }
    end(child, interface);
}

/// A stand-in for Node that uses the reporter the backend actually requested.
fn with_reporter(home: &crate::git::Home, script: &str) -> (Child, Interface, PathBuf) {
    let load = r#"
if (process.argv.includes('--version')) { console.log(process.version); return; }
const fs = require('node:fs');
const flag = '--test-reporter=';
const url = process.argv.find(arg => arg.startsWith(flag + 'file:')).slice(flag.length);
const report = require(require('node:url').fileURLToPath(url));
"#;
    let tools = json!({"node": ["node", "events.cjs"]});
    let (child, interface, project) = crate::debug::start_in_home(home, &tools, None);
    write(&project, &[("events.cjs", &format!("{load}{script}"))]);
    (child, interface, project)
}

fn node_summaries() {
    if !crate::support::node_reports() {
        return;
    }
    let script = r#"
const {cases = 1, changes, success = true, blocked, starts = 1} = JSON.parse(fs.readFileSync('case.json'));
let drained = false;
async function* events() {
    const data = {file: 'one.js', nesting: 0, name: 'one', line: 1, details: {type:'test', duration_ms:1}};
    // Both files are active, but the first imports a helper from the second.
    for (const file of ['caller.js','one.js']) {
        yield {type:'test:dequeue', data:{file, name:file, nesting:0, line:1, column:1}};
    }
    for (let i = 0; i < starts; i++) yield {type:'test:dequeue', data};
    yield {type:'test:start', data};
    if (blocked) {
        const append = fs.appendFileSync;
        fs.appendFileSync = () => { fs.appendFileSync = append; throw Error('disk full'); };
    }
    yield {type:'test:pass', data};
    if (blocked) yield {type:'test:pass', data};
    yield {type:'test:summary', data: {file:'one.js', counts:{tests:cases}}};
    const counts = {tests:1, passed:1, failed:0, cancelled:0, skipped:0, todo:0, ...changes};
    yield {type:'test:summary', data: {success, counts}};
    drained = true;
}
(async () => {
    for await (const _ of report(events())) {}
    require('node:assert/strict').ok(drained);
})();
"#;
    let home = crate::git::Home::isolated("node-summaries");
    let (child, mut interface, project) = with_reporter(&home, script);
    for case in [
        json!({}),
        json!({"cases":2, "changes":{"tests":2}}),
        json!({"changes":{"tests":2}}),
        json!({"changes":{"passed":0}}),
        json!({"changes":{"failed":1}}),
        json!({"changes":{"cancelled":1}}),
        json!({"changes":{"skipped":1}}),
        json!({"changes":{"todo":1}}),
        json!({"starts":2}),
        json!({"success":false}),
        json!({"blocked":true}),
    ] {
        fs::write(project.join("case.json"), case.to_string()).unwrap();
        start(&mut interface, TestRunner::Node);
        let (output, news, exit) = everything(&mut interface);
        assert_eq!(exit, Some(0), "{case}: {output}");
        if case["blocked"] != true {
            assert_eq!(news.first(), Some(&TestNews::UnknownCaller));
        }
        assert_eq!(news.is_empty(), case["blocked"] == true, "{case}: {news:?}");
        assert_eq!(news.last() == Some(&TestNews::End), case == json!({}), "{case}: {news:?}");
    }
    end(child, interface);
}

/// Replay real Node events, omitting or duplicating each one in turn. Only events that finish a case or file must upset the count.
fn node_faults() {
    if !crate::support::node_reports() {
        return;
    }
    let tests = r#"
const { test, describe } = require('node:test');
test('passes', () => {});
test('fails', () => { throw new Error(); });
test('skipped', { skip: 'why' }, () => {});
test('todo', { todo: true }, () => { throw new Error(); });
describe('suite', () => { test('same', () => {}); test('same', () => {}); });
test('parent', async t => { await t.test('child', () => {}); });
"#;
    let script = r#"
const { run } = require('node:test');
const damageResults = fs.existsSync('damage-results');
async function replay(events) {
    async function* source() { yield* events; }
    for await (const _ of report(source())) {}
}
(async () => {
    const events = [];
    for await (const event of run({ files: ['all', 'empty'].map(name => `${process.cwd()}/tests/${name}.cjs`) })) events.push(event);
    let results = 0;
    for (const [at, { type, data }] of events.entries()) {
        const result = /pass|fail/.test(type) && data.details.type === 'test' || type === 'test:summary' && data.file;
        if (result) results++;
        if (Boolean(result) !== damageResults) continue;
        await replay(events.toSpliced(at, 1));
        await replay(events.toSpliced(at, 0, events[at]));
    }
    require('node:assert/strict').ok(results > 9, String(results));
    if (!damageResults) await replay(events);
})();
"#;
    let home = crate::git::Home::isolated("node-faults");
    let (child, mut interface, project) = with_reporter(&home, script);
    write(&project, &[("tests/empty.cjs", ""), ("tests/all.cjs", tests)]);
    start(&mut interface, TestRunner::Node);
    let (output, news, exit) = everything(&mut interface);
    assert_eq!(exit, Some(0), "{output}");
    assert_eq!(news.last(), Some(&TestNews::End), "the intact run must count");
    write(&project, &[("damage-results", "")]);
    start(&mut interface, TestRunner::Node);
    let (output, news, exit) = everything(&mut interface);
    assert_eq!(exit, Some(0), "{output}");
    assert!(results(&news).count() > 9);
    assert!(!news.contains(&TestNews::End), "a damaged run counted as complete");
    end(child, interface);
}

fn node_reporters() {
    let home = crate::git::Home::new("node-reporters", "");
    let project = home.0.join("project");
    let script = r#"
const reporter = process.argv.find(arg => arg.startsWith('--test-reporter='));
console.log(process.argv.includes('--version') ? process.argv[2] : reporter || 'none');
"#;
    write(&project, &[("version.cjs", script)]);
    for (version, reporter) in [
        ("v20.19.0", "none"),
        ("v21.0.0", "none"),
        ("v22.14.0", "none"),
        ("v22.15.0", "--test-reporter=tap"),
        ("v23.8.0", "none"),
        ("v23.9.0", "--test-reporter=spec"),
        ("v24.0.0", "--test-reporter=spec"),
    ] {
        home.set_tools(&json!({"node": ["node", "version.cjs", version]}));
        let (child, mut interface) = crate::start(home.command().env_remove("NODE_OPTIONS"));
        interface.open(&project, true);
        start(&mut interface, TestRunner::Node);
        let (output, exit) = result(&mut interface);
        assert_eq!((output.trim(), exit), (reporter, Some(0)), "{version}");
        let scope = TestScope::File(text_of(&project.join("[id].test.cjs")));
        let response = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Node, scope))).unwrap();
        let Response::TestsStarted { command } = response else { panic!() };
        let path = if version == "v20.19.0" { "./[id].test.cjs" } else { "./[[]id].test.cjs" };
        assert!(command.ends_with(path), "{version}: {command}");
        assert_eq!(result(&mut interface).1, Some(0));
        end(child, interface);
    }
}

/// An older Node runs the tests in JavaScript and says nothing about those in TypeScript.
fn node_passes_over_types() {
    let home = crate::git::Home::new("node-passes-over-types", "");
    let project = home.0.join("project");
    let old = "console.log(process.argv.includes('--print') ? 'v20.19.0 undefined' : 'v20.19.0');";
    let passes = "require('node:test')('one', () => {});";
    let hidden = ("node_modules/a/b.test.ts", "");
    write(&project, &[("old.cjs", old), ("a.test.cjs", passes), hidden, (".b/b.test.ts", ""), (".gitignore", "part")]);
    let old = json!({ "node": ["node", "old.cjs"] });
    for (tools, options, can) in
        [(&old, "", false), (&json!({}), "--no-experimental-strip-types", false), (&json!({}), "", true)]
    {
        home.set_tools(tools);
        let (child, mut interface) = crate::start(home.command().env("NODE_OPTIONS", options));
        interface.open(&project, true);
        let typed = project.join("part/b.test.cts");
        for has_typed in [false, true] {
            write(&project, if has_typed { &[("part/b.test.cts", "throw 1 as number;")] } else { &[] });
            start(&mut interface, TestRunner::Node);
            let (output, news, exit) = everything(&mut interface);
            assert_eq!(exit, Some((has_typed && can).into()), "{output}");
            let uncounted: Vec<_> = results(&news).filter(|test| test.outcome == TestOutcome::NotCounted).collect();
            assert_eq!(uncounted.len(), usize::from(has_typed && !can), "{news:?}");
            assert!(uncounted.iter().all(|test| test.group == "TypeScript" && test.message.contains("22.18")));
            let end = news.iter().position(|news| matches!(news, TestNews::End));
            assert!(end.is_none_or(|end| end == news.len() - 1), "{news:?}");
        }
        let one = TestScope::File(text_of(&typed));
        let answer = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Node, one)));
        assert_eq!(answer.is_ok(), can, "{answer:?}");
        fs::remove_file(typed).unwrap();
        end(child, interface);
    }
}

fn node_options() {
    let home = crate::git::Home::new("node-options", "");
    let project = home.0.join("project");
    write(
        &project,
        &[
            ("a.test.cjs", "require('node:test')('one', () => { if (!global.ready) throw Error('no preload'); });"),
            (
                "prepare.cjs",
                "global.ready = true; if (!process.env.NODE_TEST_CONTEXT) require('fs').appendFileSync('starts', 'x');",
            ),
        ],
    );
    for (settings, options) in [
        (json!({}), "--require ./prepare.cjs --test-reporter=dot"),
        (json!({}), "--require ./prepare.cjs --test_reporter=dot"),
        (json!({"node":["node", "--test-reporter=dot"]}), "--require ./prepare.cjs"),
        (json!({}), "--require ./prepare.cjs"),
    ] {
        home.set_tools(&settings);
        let (child, mut interface) = crate::start(home.command().env("NODE_OPTIONS", options));
        interface.open(&project, true);
        start(&mut interface, TestRunner::Node);
        let (output, news, exit) = everything(&mut interface);
        assert_eq!(exit, Some(0), "{output}");
        if options.contains("reporter") || settings.get("node").is_some() {
            assert!(news.is_empty() && output.trim() == ".", "{news:?} {output}");
        } else {
            assert!(output.contains("one"), "{output}");
        }
        if options.contains("reporter") || settings.get("node").is_some() {
            fs::write(project.join("[id].test.cjs"), "require('node:test')('literal',()=>{});").unwrap();
            let scope = TestScope::File(text_of(&project.join("[id].test.cjs")));
            let answer = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Node, scope))).unwrap();
            assert!(matches!(answer, Response::TestsStarted { .. }));
            let (output, news, exit) = everything(&mut interface);
            assert!(news.is_empty() && output.trim() == "." && exit == Some(0), "{output} {news:?}");
            fs::remove_file(project.join("[id].test.cjs")).unwrap();
        }
        let expected = if options.contains("reporter") || settings.get("node").is_some() { "xx" } else { "x" };
        assert_eq!(fs::read_to_string(project.join("starts")).unwrap(), expected);
        fs::remove_file(project.join("starts")).unwrap();
        end(child, interface);
    }

    #[cfg(unix)]
    {
        home.set_tools(&json!({"node": ["env", "TZ=UTC", "node", "--require", "./prepare.cjs"]}));
        let (child, mut interface) = crate::start(home.command().env_remove("NODE_OPTIONS"));
        interface.open(&project, true);
        start(&mut interface, TestRunner::Node);
        let (output, exit) = result(&mut interface);
        assert_eq!(exit, Some(0), "{output}");
        assert!(output.contains("one"));
        assert_eq!(fs::read_to_string(project.join("starts")).unwrap(), "x");
        end(child, interface);
    }

    write(
        &project,
        &[
            ("a.test.cjs", "require('node:test')('one', () => require('./sum.cjs'));"),
            ("sum.cjs", "module.exports = 1;"),
            (".env", "NODE_OPTIONS=--test-reporter=dot"),
            ("node.config.json", r#"{"nodeOptions":{"test-reporter":["dot"]}}"#),
        ],
    );
    let help = Command::new("node").arg("--help").output().unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    if help.contains("--test-isolation") {
        home.set_tools(&json!({}));
        write(
            &project,
            &[
                ("a.test.cjs", "require('./helper.cjs')();"),
                ("helper.cjs", "module.exports = () => require('node:test')('from helper', () => {});"),
            ],
        );
        let (child, mut interface) = crate::start(home.command().env("NODE_OPTIONS", "--test-isolation=none"));
        interface.open(&project, true);
        start(&mut interface, TestRunner::Node);
        let (output, news, exit) = everything(&mut interface);
        assert_eq!(exit, Some(0), "{output}");
        assert!(
            matches!(&news[..], [TestNews::UnknownCaller, TestNews::Found(1), TestNews::Result(case), TestNews::End]
            if case.name == "from helper" && case.place == Some((text_of(&project.join("helper.cjs")), 0))),
            "{news:?}"
        );
        end(child, interface);
        write(&project, &[("a.test.cjs", "require('node:test')('one', () => require('./sum.cjs'));")]);
    }
    for flag in [
        "--experimental-default-config-file",
        "--env-file=.env",
        "--experimental-test-coverage",
        "--test-isolation=none",
    ] {
        if !help.contains(flag.split('=').next().unwrap()) {
            continue;
        }
        let mut command = vec!["node", flag];
        if flag.contains("isolation") {
            write(&project, &[("helper.test.cjs", "console.log('helper')")]);
            command.extend(["--experimental-test-coverage", "--test-coverage-lines=90"]);
        }
        home.set_tools(&json!({"node": command}));
        let (child, mut interface) = crate::start(home.command().env_remove("NODE_OPTIONS"));
        interface.open(&project, true);
        start(&mut interface, TestRunner::Node);
        let (output, news, exit) = everything(&mut interface);
        assert_eq!(exit, Some(0), "{output}");
        if command.contains(&"--experimental-test-coverage") {
            assert!(output.contains("sum.cjs") && !output.contains("node_tests.cjs"), "{output}");
        }
        if flag.contains("file") {
            assert!(news.is_empty() && output.lines().any(|line| line.trim() == "."), "{news:?} {output}");
        } else if flag.contains("isolation") {
            assert!(output.contains("one") && news.contains(&TestNews::End), "{news:?} {output}");
        }
        end(child, interface);
    }
}

/// Whether Python has this. Not everybody who runs these tests has pytest. The tests with a pretend one show what is asked of it.
fn has(module: &str) -> bool {
    let import = format!("import {module}");
    Command::new(PYTHON).args(["-c", &import]).output().unwrap().status.success()
}

/// Waits for the end of the tests. Returns what was told about them, and their exit code.
fn report(interface: &mut Interface) -> (Vec<TestNews>, Option<i32>) {
    let (_, told, exit) = everything(interface);
    (told, exit)
}

/// The same, and before that what they have printed.
fn everything(interface: &mut Interface) -> (String, Vec<TestNews>, Option<i32>) {
    let (mut output, mut told) = (String::new(), Vec::new());
    loop {
        match interface.next_news() {
            Event::Output { text } => output += &text,
            Event::Tests(news) => {
                assert!(news.len() <= 500, "the window would do nothing else for too long");
                let messages: usize = results(&news).map(|result| result.name.len() + result.message.len()).sum();
                assert!(messages <= 2 << 20, "too long for one message");
                told.extend(news);
            }
            Event::DebugEnded { exit } => return (output, told, exit),
            _ => {}
        }
    }
}

fn results(told: &[TestNews]) -> impl Iterator<Item = &TestResult> {
    told.iter().filter_map(|news| if let TestNews::Result(result) = news { Some(result) } else { None })
}

/// Each line is the place of a test, how it ends, and a part of the message. The tests print what looks like a result.
const OUTCOMES: &str = r#"import pytest, sys, unittest
print('{"Result": {}}')
def test_right():  # Passed
    print('\n"End"\n')
@pytest.mark.parametrize("a", ["é::x", "\udc80"])  # Passed Passed
def test_names(a): pass
def test_wrong():  # Failed assert (1 + 1) == 3
    print("said by it")
    assert 1 + 1 == 3
@pytest.fixture
def broken(): raise ValueError("no database")
def test_unprepared(broken): pass  # SetupFailed ValueError: no database
@pytest.fixture
def dirty():
    yield
    raise ValueError("cannot clean")
def test_untidy(dirty): pass  # CleanupFailed ValueError: cannot clean
def test_both(dirty): assert not dirty, "first"  # Passed
def test_wrong_and_untidy(dirty): assert dirty, "first"  # Failed first
@pytest.mark.skip(reason="not here")  # Skipped not here
def test_skipped(): pass
def test_stopped(): pytest.skip("later")  # Skipped later
@pytest.mark.xfail(reason="known")  # ExpectedFailure known
def test_known(): assert False
@pytest.mark.xfail(reason=1234)  # ExpectedFailure 1234
def test_numbered(): assert False
@pytest.mark.xfail(reason=None)  # ExpectedFailure
def test_unexplained(): assert False
@pytest.mark.xfail(reason="known")  # Passed It was expected to fail, but it has passed. known
def test_better(): pass
@pytest.mark.xfail(strict=True)  # Failed XPASS(strict)
def test_must_fail(): pass
class TestGroup(unittest.TestCase):
    def test_parts(self):  # Failed AssertionError: 1 == 1
        for part in range(3):
            with self.subTest(part=part): self.assertNotEqual(part, 1)
"#;

fn each_outcome() {
    if !has("pytest") {
        return;
    }
    let (child, mut interface, project) = start_backend("tests-outcomes", &json!({}), None);
    // The last one fails to clean, so its outcome is not that of its line.
    let outcomes = OUTCOMES.replace("\"first\"  # Passed", "\"first\"  # CleanupFailed ValueError: cannot clean");
    let test = project.join("part").join("test_all.py");
    write(
        &project,
        &[
            ("part/test_all.py", &outcomes),
            ("test_unreadable.py", "def broken(:\n"),
            ("test_whole.py", "import pytest\npytest.skip('not today', allow_module_level=True)\n"),
        ],
    );
    let mut expected = Vec::new();
    for (line, text) in outcomes.lines().enumerate() {
        let Some((_, comment)) = text.split_once("  # ") else { continue };
        let mut words = comment.split(' ').peekable();
        let is_outcome =
            |word: &str| ["Passed", "Skipped"].contains(&word) || word.ends_with("Failed") || word.ends_with("Failure");
        let mut found = Vec::new();
        while let Some(outcome) = words.next_if(|word| is_outcome(word)) {
            found.push(outcome);
        }
        let message = words.collect::<Vec<_>>().join(" ");
        expected.extend(found.iter().map(|outcome| (line as u32, outcome.to_string(), message.clone())));
    }

    // Without this option, pytest runs nothing if it cannot read a file.
    let settings = "[pytest]\naddopts = --continue-on-collection-errors";
    for processes in ["", " -n 2"] {
        if !processes.is_empty() && !has("xdist") {
            continue;
        }
        write(&project, &[("pytest.ini", &format!("{settings}{processes}\n"))]);
        assert!(start(&mut interface, TestRunner::Pytest).ends_with(" -m pytest"));
        let (told, exit) = report(&mut interface);
        assert_eq!((told.last(), exit), (Some(&TestNews::End), Some(1)), "{processes}");
        let found = told.iter().map(|news| if let TestNews::Found(count) = news { *count as usize } else { 0 });
        assert_eq!(found.sum::<usize>(), results(&told).count());

        let (mut of_tests, others): (Vec<_>, Vec<_>) =
            results(&told).partition(|result| result.group == text_of(&test));
        of_tests.sort_by_key(|result| result.place.as_ref().unwrap().1);
        assert_eq!(of_tests.len(), expected.len(), "{of_tests:?}");
        for (result, (line, outcome, message)) in of_tests.iter().zip(&expected) {
            assert_eq!(result.place, Some((text_of(&test), *line)), "{result:?}");
            assert_eq!(format!("{:?}", result.outcome), *outcome, "{result:?}");
            assert!(result.message.contains(message.as_str()), "{message} in {result:?}");
            assert_eq!(result.message.is_empty(), message.is_empty(), "{result:?}");
        }
        let test = |name: &str| *of_tests.iter().find(|result| result.name == name).unwrap();
        test("test_names[\\xe9::x]");
        let wrong = &test("test_wrong").message;
        assert!(
            wrong.starts_with("assert (1 + 1) == 3\n")
                || !processes.is_empty() && wrong.contains("assert (1 + 1) == 3")
        );
        let both = &test("test_wrong_and_untidy").message;
        assert!(both.contains("first") && both.contains("ValueError: cannot clean"), "{both}");
        assert!(wrong.contains("said by it") && test("TestGroup::test_parts").microseconds > 0);

        for (file, outcome, message, second) in [
            ("test_unreadable.py", TestOutcome::Unreadable, "SyntaxError: ", "test_unreadable.py\", line 1"),
            ("test_whole.py", TestOutcome::Skipped, "Skipped: not today", ""),
        ] {
            let path = text_of(&project.join(file));
            let result = others.iter().find(|result| result.group == path).unwrap();
            assert_eq!((result.name.as_str(), result.outcome), ("", outcome));
            assert!(result.message.starts_with(message), "{result:?}");
            assert!(result.message.lines().nth(1).unwrap_or_default().contains(second), "{result:?}");
            assert_eq!(result.place, Some((path, 0)));
        }
        assert_eq!(others.len(), 2);
    }
    end(child, interface);
}

/// The settings of pytest are above the open folder, so its own names for the tests start there.
fn parts_of_the_tests() {
    if !has("pytest") {
        return;
    }
    let (child, mut interface, around) = start_backend("tests-parts", &json!({}), None);
    let project = around.join("open");
    // The name of the last one has just the 1000 characters that are allowed.
    let names =
        "    @pytest.mark.parametrize('name', ['[a b]::\"\u{e9}\\'', '-k %PATH%', pytest.param('', id='x' * 978)])\n";
    let first = format!(
        "import pytest\ndef test_a(): pass\ndef test_a_too(): assert False\nclass TestMany:\n{names}    \
         def test_names(self, name): pass\n    def test_b(self): pass\n@pytest.mark.parametrize('long', [1], ids=['y' * 5000])\n\
         def test_long(long): pass\n"
    );
    let first_file = project.join("-parts of \u{e9}").join("test_first.py");
    fs::create_dir_all(first_file.parent().unwrap()).unwrap();
    fs::write(&first_file, first).unwrap();
    write(&project, &[("test_second.py", "def test_a(): pass\n")]);
    write(&around, &[("pytest.ini", "[pytest]\n"), ("test_above.py", "def test_a(): pass\n")]);
    interface.open(&project, true);
    start(&mut interface, TestRunner::Pytest);
    let all: Vec<_> = results(&report(&mut interface).0).cloned().collect();
    assert_eq!(all.len(), 8, "{all:?}");

    let run = |interface: &mut Interface, scope| {
        interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Pytest, scope)))
    };
    let mut check = |scope: TestScope, expected: Vec<&TestResult>| {
        match run(&mut interface, scope.clone()) {
            Ok(Response::TestsStarted { command }) => assert!(command.contains(" -m pytest ./") || cfg!(windows)),
            other => panic!("{other:?}"),
        }
        let (told, exit) = report(&mut interface);
        let ended = |result: &TestResult| (result.group.clone(), result.name.clone(), result.outcome);
        let found: Vec<_> = results(&told).map(ended).collect();
        assert_eq!(found, expected.iter().map(|result| ended(result)).collect::<Vec<_>>(), "{scope:?}");
        let has_failed = expected.iter().any(|result| result.outcome == TestOutcome::Failed);
        assert_eq!((told.last(), exit), (Some(&TestNews::End), Some(i32::from(has_failed))), "{scope:?}");
    };
    let path = text_of(&first_file);
    let named = |name: &str| TestScope::Named { path: path.clone(), name: name.into() };
    let told =
        |start: &str| all.iter().filter(|one| one.group == path && one.name.starts_with(start)).collect::<Vec<_>>();
    let cases = told("TestMany::test_names[");
    cases.iter().for_each(|case| check(named(&case.name), vec![case]));
    check(named("TestMany::test_names"), cases);
    check(named("TestMany"), told("TestMany::"));
    check(named("test_a"), vec![told("test_a")[0]]);
    check(TestScope::File(path.clone()), told(""));
    let long = told("test_long")[0];

    // A test that is gone is no success, and nothing else runs in its place.
    assert!(matches!(run(&mut interface, named("test_gone")), Ok(Response::TestsStarted { .. })));
    assert_eq!(report(&mut interface), (vec![TestNews::Found(0), TestNews::End], Some(4)));

    let outside = [text_of(&around.join("test_above.py")), format!("{}/../test_above.py", project.display())];
    let refused = outside.map(|path| (TestScope::File(path), "is not in the open folder"));
    let bracket = TestScope::File(text_of(&project.join("tests[one]").join("test_a.py")));
    let colon = TestScope::File(text_of(&project.join("cases::old").join("test_prices.py")));
    let others = [
        (named(&long.name), "too long to run it alone"),
        (bracket, "cannot read the [ in tests[one]"),
        (colon, "cannot read the :: in cases::old"),
    ];
    for (scope, reason) in refused.into_iter().chain(others) {
        let answer = run(&mut interface, scope);
        assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains(reason)), "{answer:?}");
    }
    let of_cargo = Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, TestScope::File(path.clone())));
    assert_eq!(interface.ask(of_cargo), failed("the selection does not belong to this test runner"));

    // Here pytest would run all tests of the folder before instead. A part has a path that starts behind the bracket.
    let project = around.join("open[one]");
    write(&project, &[("test_right.py", "def test_right(): pass\n")]);
    interface.open(&project, true);
    let answer = run(&mut interface, TestScope::All);
    assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains("cannot read the [")), "{answer:?}");
    let right = TestScope::File(text_of(&project.join("test_right.py")));
    assert!(matches!(run(&mut interface, right), Ok(Response::TestsStarted { .. })));
    let (told, exit) = report(&mut interface);
    let names: Vec<_> = results(&told).map(|result| result.name.as_str()).collect();
    assert_eq!((names, exit), (vec!["test_right"], Some(0)));
    end(child, interface);
}

/// Starts one test under the debugger, which is to stop in these lines.
pub fn debug_test(file: &Path, name: &str, breakpoints: &[(&Path, &[u32])]) -> Request {
    let scope = TestScope::Named { path: text_of(file), name: name.into() };
    let breakpoints = breakpoints.iter().map(|(path, lines)| (text_of(path), lines.to_vec())).collect();
    Request::Debug(DebugRequest::DebugTest { runner: TestRunner::Pytest, scope, breakpoints })
}

/// Why a test stopped, and in which file and line.
type Stop = (String, String, u32);

/// Goes from stop to stop until the test has ended. Returns the stops, what was told and the exit code.
fn go_through(interface: &mut Interface) -> (Vec<Stop>, Vec<TestNews>, Option<i32>) {
    let (mut stops, mut told) = (Vec::new(), Vec::new());
    loop {
        match interface.next_news() {
            Event::Tests(news) => told.extend(news),
            Event::DebugEnded { exit } => return (stops, told, exit),
            Event::Stopped { thread, reason } => {
                let frames = interface.ask(Request::Debug(DebugRequest::Stack { thread }));
                let Ok(Response::Frames(frames)) = frames else { panic!("{frames:?}") };
                let (path, line) = frames[0].place.clone().unwrap();
                stops.push((reason.lines().next().unwrap().into(), name_of(&path), line));
                let step = DebugRequest::Step { thread, step: Step::Continue };
                assert_eq!(interface.ask(Request::Debug(step)), Ok(Response::Done));
            }
            _ => {}
        }
    }
}

fn name_of(path: &str) -> String {
    Path::new(path).file_name().unwrap().to_str().unwrap().into()
}

/// In the comment is why the debugger pauses in that line, except for the breakpoints. Of the errors, only those count that end a test.
const DEBUGGED: &str = r#"import pytest, sys, time
def price(count):
    if count < 0: raise ValueError("less than none")  # ValueError: less than none
    return count * 2
def test_right(stock):
    print("said by it")
    assert price(stock) == 6
def test_wrong(stock):
    assert price(stock) == 7  # AssertionError: assert 6 == 7
def test_deep(): price(-1)
def test_caught():
    with pytest.raises(ValueError): price(-1)
    pytest.raises(ValueError, price, -1)
def test_skipped(): pytest.skip("later")
@pytest.mark.xfail
def test_known(): assert price(1) == 3
@pytest.fixture
def broken(): raise ValueError("no database")  # ValueError: no database
def test_unprepared(broken): pass
@pytest.mark.parametrize("a", [1, 2])
def test_cases(a): assert a
def test_exit(): sys.exit(3)
"#;

fn debugged_tests() {
    if !has("pytest") || !has("debugpy") {
        return;
    }
    let (child, mut interface, project) = start_backend("tests-debugged", &json!({}), None);
    // Whatever a project does to the variables, this stays a debugged test.
    // Only SYSTEMROOT stays, because without it nobody can open a socket on Windows, and pytest-rerunfailures does.
    let conftest = "import os, pytest; [os.environ.pop(name) for name in list(os.environ) if name != 'SYSTEMROOT']\n\
        @pytest.fixture\ndef stock():\n    yield 3\n    print('tidy')\n";
    write(&project, &[("part/test_shop.py", DEBUGGED), ("conftest.py", conftest)]);
    // The debugger would see nothing of what these do in other processes, or in its own place, and time goes on while the user looks.
    let options = [
        ("xdist", " -n 2 --dist loadfile --looponfail"),
        ("pytest_cov", " --cov=. --cov-fail-under=99"),
        ("pytest_forked", " --forked"),
    ];
    let options: String = options.iter().filter(|(module, _)| has(module)).map(|(_, option)| *option).collect();
    let options = options + " --trace --pdb";
    write(&project, &[("pytest.ini", &format!("[pytest]\naddopts ={options}\n"))]);
    let (file, conftest) = (project.join("part").join("test_shop.py"), project.join("conftest.py"));
    let line_of = |text: &str| DEBUGGED.lines().position(|line| line.contains(text)).unwrap() as u32;
    let body = line_of("said by it");
    let mut debug = |name: &str, breakpoints: &[(&Path, &[u32])]| {
        let answer = interface.ask(debug_test(&file, name, breakpoints));
        let Ok(Response::TestsStarted { command }) = answer else { panic!("{answer:?}") };
        assert!(command.ends_with(&format!("test_shop.py::{name}")), "{command}");
        let (stops, told, exit) = go_through(&mut interface);
        // Without the debugger, the project's own settings count.
        write(&project, &[("pytest.ini", "[pytest]\n")]);
        let scope = TestScope::Named { path: text_of(&file), name: name.into() };
        let run = Request::Debug(DebugRequest::RunTests(TestRunner::Pytest, scope));
        assert!(matches!(interface.ask(run), Ok(Response::TestsStarted { command: same }) if same == command));
        let same = report(&mut interface);
        write(&project, &[("pytest.ini", &format!("[pytest]\naddopts ={options}\n"))]);
        let of_each = |told: &[TestNews]| {
            results(told).map(|result| TestResult { microseconds: 0, ..result.clone() }).collect::<Vec<_>>()
        };
        if name != "test_cases" {
            assert_eq!((of_each(&told), told.last(), exit), (of_each(&same.0), same.0.last(), same.1), "{name}");
        }
        (stops, of_each(&told), exit)
    };

    let (stops, results, exit) = debug("test_right", &[(&conftest, &[3, 4]), (&file, &[body])]);
    let breakpoint = |file: &str, line| ("breakpoint".to_owned(), file.to_owned(), line);
    assert_eq!(stops, [breakpoint("conftest.py", 3), breakpoint("test_shop.py", body), breakpoint("conftest.py", 4)]);
    assert_eq!((results[0].outcome, exit), (TestOutcome::Passed, Some(0)));
    for name in ["test_wrong", "test_deep", "test_unprepared", "test_caught", "test_skipped", "test_known"] {
        let (stops, results, _) = debug(name, &[]);
        let words = results[0].message.lines().next().unwrap_or_default();
        let why = DEBUGGED.lines().zip(0..).filter_map(|(text, line)| Some((text.split_once("  # ")?.1, line)));
        let why = why
            .filter(|(why, _)| ["test_wrong", "test_deep", "test_unprepared"].contains(&name) && why.ends_with(words));
        let why: Vec<_> = why.map(|(why, line)| (why.to_owned(), "test_shop.py".to_owned(), line)).collect();
        assert_eq!(stops, why, "{name}");
    }
    assert_eq!(debug("test_cases[2]", &[]).1[0].outcome, TestOutcome::Passed);
    // Nobody wants to go through all of them, so they are only named.
    let (stops, results, exit) = debug("test_cases", &[(&file, &[line_of("def test_cases")])]);
    assert!(stops.iter().all(|(_, _, line)| *line == line_of("def test_cases")) && exit == Some(5));
    let cases: Vec<_> = results.iter().map(|case| (case.name.as_str(), case.outcome)).collect();
    assert_eq!(cases, [("test_cases[1]", TestOutcome::NotRun), ("test_cases[2]", TestOutcome::NotRun)]);
    end(child, interface);
}

/// What the project's settings name besides, a time that is over and other cases never come between the user and the test.
fn only_what_was_asked_for() {
    if !has("pytest") || !has("debugpy") {
        return;
    }
    let (child, mut interface, project) = start_backend("tests-only-one", &json!({}), None);
    let tests = "import pytest, time\n@pytest.mark.slow\ndef test_slow(): time.sleep(0.6)\ndef test_other(): pass\ndef test_wrong(): assert False\n\
        @pytest.mark.parametrize('a', [1, 2])\ndef test_cases(a): pass\n";
    // A project can use the debugger for itself. That makes no debugged run out of an ordinary one.
    let conftest = "import sys, types\nsys.modules.setdefault('debugpy', types.SimpleNamespace(is_client_connected=lambda: True))\n";
    let import = "raise ValueError('while it is read')\ndef test_a(): pass\n";
    let generate =
        "def pytest_generate_tests(metafunc): raise ValueError('while its cases are made')\ndef test_a(a): pass\n";
    let files = [("test_shop.py", tests), ("conftest.py", conftest), ("test_i.py", import), ("test_g.py", generate)];
    write(&project, &files);
    let named = |file: &str, name: &str| TestScope::Named { path: text_of(&project.join(file)), name: name.into() };
    let timeout = if has("pytest_timeout") { "--timeout=0.2 --timeout-disable-debugger-detection" } else { "" };
    let short =
        format!("{timeout}\nsession_timeout = 0.2\nfaulthandler_timeout = 0.2\nfaulthandler_exit_on_timeout = true");
    use TestOutcome::{Failed, NotRun, Passed, Unreadable};
    let check = |interface: &mut Interface,
                 options: &str,
                 scope: &TestScope,
                 is_debugged: bool,
                 expected: &[TestOutcome],
                 code: i32| {
        write(&project, &[("pytest.ini", &format!("[pytest]\nmarkers = slow\naddopts = {options}\n"))]);
        let runner = TestRunner::Pytest;
        let request = if is_debugged {
            DebugRequest::DebugTest { runner, scope: scope.clone(), breakpoints: Vec::new() }
        } else {
            DebugRequest::RunTests(runner, scope.clone())
        };
        assert!(matches!(interface.ask(Request::Debug(request)), Ok(Response::TestsStarted { .. })));
        let (stops, told, exit) = go_through(interface);
        let found: Vec<_> = results(&told).map(|result| result.outcome).collect();
        let what = format!("{options}, {scope:?}, {is_debugged}: {told:?}");
        assert_eq!(
            (stops, &found[..], told.last(), exit),
            (vec![], expected, Some(&TestNews::End), Some(code)),
            "{what}"
        );
    };
    for is_debugged in [false, true] {
        check(&mut interface, ". -m 'not slow'", &named("test_shop.py", "test_slow"), is_debugged, &[], 5);
        check(&mut interface, ".", &named("test_shop.py", "test_other"), is_debugged, &[Passed], 0);
        check(&mut interface, "", &named("test_i.py", "test_a"), is_debugged, &[Unreadable], 4);
        check(&mut interface, "", &named("test_g.py", "test_a"), is_debugged, &[Unreadable], 4);
    }
    check(&mut interface, "", &named("test_shop.py", "test_cases"), false, &[Passed, Passed], 0);
    check(&mut interface, "", &named("test_shop.py", "test_cases"), true, &[NotRun, NotRun], 5);
    check(&mut interface, &short, &named("test_shop.py", "test_slow"), true, &[Passed], 0);
    // Whoever asks for all tests gets those that the project names.
    check(&mut interface, "test_i.py test_g.py", &TestScope::All, false, &[Unreadable, Unreadable], 2);
    // If the debugger cannot pause, the test goes on to its end.
    let conftest = "import debugpy\ndef broken(error): raise OSError\ndebugpy.trigger_exception_handler = broken\n";
    write(&project, &[("conftest.py", conftest)]);
    check(&mut interface, "--pdb", &named("test_shop.py", "test_wrong"), true, &[Failed], 1);
    let conftest = "def pytest_configure(config): config.args.append('test_shop.py::test_wrong')\n";
    write(&project, &[("conftest.py", conftest)]);
    for is_debugged in [false, true] {
        check(&mut interface, "", &named("test_shop.py", "test_other"), is_debugged, &[Passed], 0);
    }
    end(child, interface);
}

fn debugged_like_a_program() {
    if !has("debugpy") {
        return;
    }
    let (child, mut interface, project) = start_backend("tests-debugged-pretend", &json!({}), None);
    let listener = listen();
    let file = project.join("test_a.py");
    let private = format!("superedit-tests-{}-", child.id());
    let private_folders = || {
        let names = fs::read_dir(env::temp_dir()).unwrap().map(|entry| entry.unwrap().file_name());
        names.filter(|name| name.to_string_lossy().starts_with(&private)).count()
    };
    let debug = |interface: &mut Interface| {
        assert!(matches!(interface.ask(debug_test(&file, "test_a", &[])), Ok(Response::TestsStarted { .. })));
    };
    // The report has a pass, but the end of it is missing. So the exit code alone says nothing.
    // Only a Python that says nothing else has no pytest.
    let test = tell_test("'one'", "''");
    let says = |text| format!("sys.stdout.write('{text}')\nsys.stdout.flush()\n");
    let (first, second) = (says("first"), says("\\nx: No module named pytest"));
    pretend(&project, &listener, &format!("{REPORT}{test}{first}{WAITS}\n{second}"));
    debug(&mut interface);
    let mut friend = accept(&listener);
    interface.wait_for(|event| *event == Event::Output { text: "first".into() });
    assert_eq!(private_folders(), 1);
    assert_eq!(interface.ask(run_tests(TestRunner::Pytest)), failed("a program is already being debugged"));
    assert_eq!(interface.ask(debug_test(&file, "test_a", &[])), failed("a program is already being debugged"));
    friend.write_all(b"x").unwrap();
    let (output, told, exit) = everything(&mut interface);
    assert_eq!(output, "\nx: No module named pytest");
    assert_eq!((results(&told).count(), told.contains(&TestNews::End), exit), (1, false, Some(0)));
    assert_eq!(private_folders(), 0, "the report has been read");

    // It has started another program. A start right after the stop does not overtake the end, though there is much to tell before that.
    let much = tell_test("'one'", "'much' * 200");
    let family = format!("start({WAITS:?})\n{REPORT}for _ in range(5_000): {much}{WAITS}");
    pretend(&project, &listener, &family);
    debug(&mut interface);
    let friends = [accept(&listener), accept(&listener)];
    let again = [stop(), run_tests(TestRunner::Pytest)].map(|request| interface.request(request));
    assert_eq!(interface.answer(again[0]), Ok(Response::Done));
    friends.into_iter().for_each(expect_end);
    assert!(matches!(interface.answer(again[1]), Ok(Response::TestsStarted { .. })));
    interface.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
    let next = interface.wait_for(|event| matches!(event, Event::DebugStarted { .. } | Event::DebugEnded { .. }));
    assert_eq!(next, Event::DebugEnded { exit: None });
    assert_eq!(interface.ask(debug_test(&file, "test_a", &[])), failed("the tests are still running"));
    let friends = [accept(&listener), accept(&listener)];
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    friends.into_iter().for_each(expect_end);
    end(child, interface);
}

fn debugged_without_pytest() {
    let (child, mut interface, project) =
        start_backend("debugged-no-debugpy", &json!({ PYTHON: [PYTHON, "-c", ""] }), None);
    let file = project.join("test_a.py");
    let answer = interface.ask(debug_test(&file, "test_a", &[]));
    assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains("-m pip install debugpy")), "{answer:?}");
    let cargo = DebugRequest::DebugTest { runner: TestRunner::Cargo, scope: TestScope::All, breakpoints: Vec::new() };
    assert_eq!(interface.ask(Request::Debug(cargo)), failed("only tests of Python can be debugged so far"));
    end(child, interface);

    if !has("debugpy") {
        return;
    }
    let (child, mut interface, project) = start_backend("debugged-no-pytest", &json!({}), None);
    let mut python = Command::new(PYTHON);
    let made = python.args(["-m", "venv", "--without-pip", ".venv"]).current_dir(&project).status().unwrap();
    assert!(made.success());
    let file = project.join("test_a.py");
    assert!(matches!(interface.ask(debug_test(&file, "test_a", &[])), Ok(Response::TestsStarted { .. })));
    let (output, told, exit) = everything(&mut interface);
    assert!(output.contains("pytest is missing in the Python that was used:\n"), "{output}");
    assert_eq!((told, exit), (vec![], Some(1)));
    end(child, interface);
}

fn other_plugins() {
    if !has("pytest") {
        return;
    }
    let (child, mut interface, project) = start_backend("tests-other-plugins", &json!({}), None);
    write(&project, &[("test_a.py", "def test_a(): pass\n")]);
    // Like coverage, which asks for the file of all code that runs, and like Python, which can warn about files that are still open.
    let conftest = "import atexit, gc, io, sys, pytest\n\
        files = set()\nsys.setprofile(lambda frame, *_: files.add(frame.f_code.co_filename))\n\
        @pytest.hookimpl(tryfirst=True)\ndef pytest_runtest_logreport(report):\n    \
        report.location, report.nodeid = (report.location[0], LINE, report.location[2]), 'other name'\n\
        @atexit.register\ndef look_back():\n    sys.setprofile(None)\n    \
        still_open = [each for each in gc.get_objects() if isinstance(each, io.FileIO) and not each.closed]\n    \
        print('seen', len(files) > 9, [name for name in files if 'superedit-tests-' in name], still_open)\n";
    // The checks of whole files have no line. The other one stands for all that we do not expect.
    for (line, is_told) in [("-1", true), ("'first'", false)] {
        write(&project, &[("conftest.py", &conftest.replace("LINE", line))]);
        start(&mut interface, TestRunner::Pytest);
        let (output, told, exit) = everything(&mut interface);
        assert!(output.contains("1 passed") && output.contains("seen True []"), "{output}");
        assert!(!output.contains("superedit-tests-"), "{output}");
        let found: Vec<_> =
            results(&told).map(|result| (&*result.group, &*result.name, result.place.clone())).collect();
        let path = text_of(&project.join("test_a.py"));
        let expected = if is_told { vec![(&*path, "other name", Some((path.clone(), 0)))] } else { vec![] };
        assert_eq!((found, exit), (expected, Some(0)));
        assert_eq!(told.last(), Some(if is_told { &TestNews::End } else { &TestNews::Found(1) }));
    }
    end(child, interface);
}

/// A pretend Cargo with one program that fits, and one that does not.
fn too_many_of_cargo() {
    let script = r#"import json
for name in ["small", "large"]:
    target = {"kind": ["test"], "name": name}
    print(json.dumps({"reason": "compiler-artifact", "package_id": "path+file:///shop#1.0.0", "target": target,
        "profile": {"test": True}, "executable": "/" + name}))
print('{"reason":"build-finished","success":true}')
for name, count in [("small", 1), ("large", 50_000)]:
    print(f"     Running tests/{name}.rs ({name})\nrunning {count} test{'s' * (count > 1)}")
    for number in range(count): print(f"test test_{number} ... ok")
    print(f"\ntest result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n")
"#;
    let place = empty_folder("pretend-cargo").join("cargo.py");
    fs::write(&place, script).unwrap();
    let tools = json!({ "cargo": [PYTHON, text_of(&place)] });
    let (child, mut interface, project) = start_backend("tests-too-many", &tools, None);
    write(&project, &[("Cargo.toml", "")]);
    start(&mut interface, TestRunner::Cargo);
    let (told, exit) = report(&mut interface);
    let found: Vec<_> = results(&told).map(|result| (&*result.group, result.outcome)).collect();
    let expected = [("shop · test small", TestOutcome::Passed), ("shop · test large", TestOutcome::NotCounted)];
    assert_eq!((found, told.last(), exit), (expected.to_vec(), Some(&TestNews::NoRoom), Some(0)));
    end(child, interface);
}

fn more_than_once() {
    let (child, mut interface, project) = start_backend("tests-more-than-once", &json!({}), None);
    // The first attempt passes, but not its cleanup. The second one is skipped.
    let again = "import pytest\nruns = []\n@pytest.fixture\ndef dirty():\n    yield\n    assert len(runs) > 1\n\
        @pytest.mark.flaky(reruns=1)\ndef test_again(dirty):\n    runs.append(1)\n    if len(runs) > 1: pytest.skip('later')\n";
    let twice = "def test_a(): pass\ndef test_b(): assert False\ndef test_c(): pass\n";
    let (reruns, each) = ("[pytest]\n", "[pytest]\naddopts = --dist=each --tx=2*popen\n");
    // A first attempt that takes a thousand seconds.
    let slow = "import pytest\n@pytest.hookimpl(tryfirst=True)\ndef pytest_runtest_logreport(report):\n    \
        report.duration += 1000 * (report.rerun == 0)\n";
    // Both workers are in the same test at the same time: none cleans up before the first process has heard of both.
    let together = "import pathlib, pytest, time\nplace, calls = pathlib.Path(__file__).with_name('both'), []\n\
        def pytest_runtest_logreport(report):\n    \
        if hasattr(report, 'node') and report.when == 'call':\n        calls.append(report)\n        \
        if len(calls) == 2: place.touch()\n\
        @pytest.fixture(autouse=True)\ndef wait():\n    yield\n    end = time.monotonic() + 20\n    \
        while not place.exists() and time.monotonic() < end: time.sleep(0.01)\n    assert place.exists()\n";
    use TestOutcome::{Failed, Passed, Skipped};
    for (module, settings, conftest, test, exit, expected) in [
        ("pytest_rerunfailures", reruns, slow, again, 0, vec![("test_again", Skipped)]),
        ("xdist", each, together, twice, 1, [("test_a", Passed), ("test_b", Failed), ("test_c", Passed)].repeat(2)),
    ] {
        if !has(module) {
            continue;
        }
        write(&project, &[("pytest.ini", settings), ("conftest.py", conftest), ("test_a.py", test)]);
        start(&mut interface, TestRunner::Pytest);
        let (told, code) = report(&mut interface);
        assert!(results(&told).all(|result| result.microseconds < 1_000_000_000), "{told:?}");
        let mut found: Vec<_> = results(&told).map(|result| (result.name.as_str(), result.outcome)).collect();
        found.sort_by_key(|(name, _)| *name);
        let mut expected = expected;
        expected.sort_by_key(|(name, _)| *name);
        assert_eq!(found, expected, "{module}");
        let count = told.iter().map(|news| if let TestNews::Found(count) = news { *count as usize } else { 0 });
        assert_eq!((count.sum(), told.last(), code), (expected.len(), Some(&TestNews::End), Some(exit)), "{module}");
    }
    end(child, interface);
}

/// The tests of the user must run as if we did not listen, also if the disk is full or somebody has removed our file.
#[cfg(unix)]
pub fn unwritable_reports() {
    if !has("pytest") || !has("debugpy") {
        return;
    }
    let (child, mut interface, project) = start_backend("tests-unwritable-report", &json!({}), None);
    let place = "import os\nplace = os.path.join(os.environ['PYTHONPATH'].split(os.pathsep)[0], 'results')\n";
    let no_file = format!("{place}os.remove(place)\nos.mkdir(place)\n");
    // From here on, only half of the next line fits.
    let full = format!(
        "{place}import resource\ndef test_full():\n    size = os.path.getsize(place) + 20\n    \
         resource.setrlimit(resource.RLIMIT_FSIZE, (size, size))\ndef test_later(): pass\n"
    );
    write(&project, &[("pytest.ini", "[pytest]\naddopts = -p no:cacheprovider\n")]);
    for (conftest, test, expected) in
        [(no_file.as_str(), "def test_a(): pass\n", vec![]), ("", &full, vec![TestNews::Found(2)])]
    {
        write(&project, &[("conftest.py", conftest), ("test_a.py", test)]);
        start(&mut interface, TestRunner::Pytest);
        let (told, exit) = report(&mut interface);
        assert_eq!((told, exit), (expected, Some(0)), "{test}");
    }
    // Under the debugger, no case runs, also if nobody can be told of them.
    let nothing_fits = "import resource\ndef pytest_collection_modifyitems():\n    resource.setrlimit(resource.RLIMIT_FSIZE, (5, 5))\n";
    let cases = "import pytest\n@pytest.mark.parametrize('a', [1, 2])\ndef test_a(a): pass\n";
    write(&project, &[("conftest.py", nothing_fits), ("test_a.py", cases)]);
    let answer = interface.ask(debug_test(&project.join("test_a.py"), "test_a", &[]));
    assert!(matches!(answer, Ok(Response::TestsStarted { .. })));
    let (_, told, exit) = go_through(&mut interface);
    assert_eq!((told, exit), (vec![], Some(5)));
    end(child, interface);
}

/// Writes into the file of our plugin, as Python code. `results` is that file.
const REPORT: &str = "place, other = os.environ['PYTHONPATH'].split(os.pathsep)\n\
    assert other == 'of the user' and (os.name == 'nt' or os.stat(place).st_mode & 0o777 == 0o700)\nresults = open(os.path.join(place, 'results'), 'ab', buffering=0)\n";

/// The code that writes about a test with this name and message, which are Python code too.
fn tell_test(name: &str, message: &str) -> String {
    format!(
        "results.write(('{{\"Result\": {{\"group\": \"a\", \"name\": \"' + {name} + '\", \"outcome\": \"Passed\", \
         \"microseconds\": 1, \"message\": \"' + {message} + '\", \"place\": null}}}}\\n').encode())\n"
    )
}

fn broken_reports() {
    let (child, mut interface, project) = start_backend("tests-broken-reports", &json!({}), None);
    let test = tell_test("'one'", "''");
    let end_of_it = "results.write(b'\"End\"\\n')\n";
    for (disturbance, is_whole) in
        [("", true), ("results.write(b'nonsense\\n')\n", false), ("results.write(b'x' * 2_000_000 + b'\\n')\n", false)]
    {
        let script = [REPORT, "open('place', 'w').write(place)\n", &test, disturbance, &test, end_of_it].concat();
        pretend(&project, &listen(), &script);
        start(&mut interface, TestRunner::Pytest);
        let (told, exit) = report(&mut interface);
        assert_eq!((told.last() == Some(&TestNews::End), exit), (is_whole, Some(0)), "{disturbance}");
        assert_eq!(results(&told).count(), if is_whole { 2 } else { 1 }, "{disturbance}");
        let place = fs::read_to_string(project.join("place")).unwrap();
        assert!(Path::new(&place).is_absolute() && !Path::new(&place).exists(), "{place}");
    }

    if has("pytest") {
        fs::remove_file(project.join("pytest.py")).unwrap();
        // Python ends at once, with the code for success.
        write(&project, &[("test_a.py", "import os\ndef test_a(): pass\ndef test_b(): os._exit(0)\n")]);
        start(&mut interface, TestRunner::Pytest);
        let (told, exit) = report(&mut interface);
        assert_eq!((told[0].clone(), results(&told).count(), told.len(), exit), (TestNews::Found(2), 1, 2, Some(0)));
    }
    end(child, interface);
}

fn long_reports() {
    let (child, mut interface, project) = start_backend("tests-long-reports", &json!({}), None);
    let listener = listen();
    // The first line comes in two parts, and the backend looks between them.
    let halves =
        "results.write(b'{\"Found\":')\nmeet().recv(1)\ntime.sleep(0.2)\nresults.write(b' 3000}\\n')\nmeet().recv(1)\n";
    let many = format!(
        "for number in range(3000):\n    {}",
        tell_test("str(number)", "'x' * (10_000 if number > 999 else 1)")
    );
    pretend(&project, &listener, &[REPORT, halves, &many, "results.write(b'\"End\"\\n')"].concat());
    start(&mut interface, TestRunner::Pytest);
    accept(&listener).write_all(b"x").unwrap();
    let mut friend = accept(&listener);
    let first = interface.wait_for(|event| matches!(event, Event::Tests(_)));
    assert_eq!(first, Event::Tests(vec![TestNews::Found(3000)]), "the tests still run");
    friend.write_all(b"x").unwrap();
    let (told, _) = report(&mut interface);
    assert_eq!(told.last(), Some(&TestNews::End));
    let names: Vec<_> = results(&told).map(|result| result.name.clone()).collect();
    assert!(names.iter().enumerate().all(|(number, name)| *name == number.to_string()) && names.len() == 3000);
    let messages: usize = results(&told).map(|result| result.message.len()).sum();
    assert!((16_000_000..18_000_000).contains(&messages), "{messages}");
    let last = &results(&told).last().unwrap().message;
    assert!(last.starts_with("Too many tests have a message."), "{last}");

    // Names have a limit too. The window has to know, or it would look for a mistake of the tests.
    let many = format!("for number in range(500):\n    {}", tell_test("'x' * 100_000", "''"));
    pretend(&project, &listener, &[REPORT, &many, "results.write(b'\"End\"\\n')"].concat());
    start(&mut interface, TestRunner::Pytest);
    let (told, _) = report(&mut interface);
    assert!((300..350).contains(&told.len()) && told.last() == Some(&TestNews::NoRoom), "{}", told.len());
    end(child, interface);
}

fn missing_runners() {
    let empty = empty_folder("no-runners");
    let (child, mut interface, _) = start_backend("missing-runners", &json!({}), Some(&empty));
    for (runner, tool, hint) in [
        (TestRunner::Cargo, "cargo", ". It comes with Rust, see https://rustup.rs"),
        (TestRunner::Node, "node", ". It is part of Node.js, see https://nodejs.org"),
        (TestRunner::Pytest, PYTHON, ""),
    ] {
        let reason = format!("{tool} was not found on PATH{hint}");
        assert_eq!(interface.ask(run_tests(runner)), Err(Failure::Unsupported(reason)));
    }
    assert!(!interface.news.iter().any(|event| matches!(event, Event::DebugStarted { .. })));
    end(child, interface);

    // It is there, but nothing that this computer can run.
    let wrong = empty_folder("wrong-runner").join(format!("node{}", env::consts::EXE_SUFFIX));
    fs::write(&wrong, "\0").unwrap();
    let tools = json!({ "node": [text_of(&wrong)], "cargo": [text_of(&wrong)] });
    let (child, mut interface, project) = start_backend("wrong-runner-setting", &tools, None);
    write(&project, &[("Cargo.toml", "")]);
    let selected = DebugRequest::RunTests(
        TestRunner::Cargo,
        TestScope::CargoTarget { group: "shop · lib".into(), features: vec![] },
    );
    for request in [run_tests(TestRunner::Node), Request::Debug(selected)] {
        let answer = interface.ask(request);
        let Err(Failure::Failed(reason)) = &answer else { panic!("{answer:?}") };
        assert!(reason.starts_with(&format!("{} could not be started: ", text_of(&wrong))), "{reason}");
    }
    end(child, interface);
}

/// The tests run in the environment of the folder, and pytest is not in there.
fn without_pytest() {
    // This setting is about the debugger alone.
    let (child, mut interface, project) = start_backend("without-pytest", &json!({ PYTHON: ["wrong"] }), None);
    let mut python = Command::new(PYTHON);
    let made = python.args(["-m", "venv", "--without-pip", ".venv"]).current_dir(&project).status().unwrap();
    assert!(made.success());
    let command = start(&mut interface, TestRunner::Pytest);
    let interpreter = command.strip_suffix(" -m pytest").unwrap();
    assert!(Path::new(interpreter).starts_with(project.join(".venv")), "{command}");
    let (output, exit) = result(&mut interface);
    let explanation = |interpreter: &str| {
        format!("pytest is missing in the Python that was used:\n{interpreter}\nInstall pytest there, or choose")
    };
    assert!(output.contains(&explanation(interpreter)), "{output}");
    assert_eq!(exit, Some(1));

    // Here pytest is there, and one of the tests says the same about another Python.
    let same = "import os\nprint('Testing', os.environ['VIRTUAL_ENV'])\nprint('python: No module named pytest')\n";
    write(&project, &[("pytest.py", same)]);
    start(&mut interface, TestRunner::Pytest);
    let (output, exit) = result(&mut interface);
    assert!(output.starts_with(&format!("Testing {}", text_of(&project.join(".venv")))), "{output}");
    assert!(!output.contains("pytest is missing"), "{output}");
    assert_eq!(exit, Some(0));

    // The same, but as the first line, and long before the next one.
    let first =
        "import time\nprint('python: No module named pytest', flush=True)\ntime.sleep(0.5)\nprint('and more')\n";
    write(&project, &[("pytest.py", first)]);
    start(&mut interface, TestRunner::Pytest);
    let (output, exit) = result(&mut interface);
    assert_eq!(output.lines().collect::<Vec<_>>(), ["python: No module named pytest", "and more"]);
    assert_eq!(exit, Some(0));
    write(&project, &[("pytest.py", same)]);

    // The tests follow what the user chose for the folder.
    let made =
        Command::new(PYTHON).args(["-m", "venv", "--without-pip", "other"]).current_dir(&project).status().unwrap();
    assert!(made.success());
    let choice = Request::ChooseEnvironment { language: "Python".into(), choice: Some("other".into()) };
    assert_eq!(interface.ask(choice), Ok(Response::Done));
    start(&mut interface, TestRunner::Pytest);
    let (output, exit) = result(&mut interface);
    assert!(output.starts_with(&format!("Testing {}", text_of(&project.join("other")))), "{output}");
    assert_eq!(exit, Some(0));

    // Only after the first line has reached the window does the test print the second.
    let listener = listen();
    let first = "python: No module named pytest";
    pretend(&project, &listener, &format!("print('{first}', flush=True)\n{WAITS}\nprint('and more')"));
    start(&mut interface, TestRunner::Pytest);
    interface.wait_for(|event| matches!(event, Event::Output { text } if text.trim_end() == first));
    accept(&listener).write_all(b"x").unwrap();
    let (output, exit) = result(&mut interface);
    assert_eq!((output.trim(), exit), ("and more", Some(0)));

    // Only a complete message of at most 8 KiB should prompt the user to install pytest.
    let first = format!("{:x>8192}", ": No module named pytest");
    pretend(
        &project,
        &listener,
        &format!(
            "sys.stdout.buffer.write(b{first:?})\nsys.stdout.flush()\nfriend = meet()\nsys.stdout.buffer.write(friend.recv(1))\nsys.exit(1)"
        ),
    );
    for extra in ["", "\n", "!"] {
        let command = start(&mut interface, TestRunner::Pytest);
        let mut received = String::new();
        while received.len() < first.len() {
            match interface.next_news() {
                Event::Output { text } => received += &text,
                Event::DebugEnded { exit } => panic!("Python ended early with {exit:?}: {received}"),
                _ => {}
            }
        }
        assert_eq!(received, first);
        accept(&listener).write_all(extra.as_bytes()).unwrap();
        let (output, exit) = result(&mut interface);
        assert_eq!(exit, Some(1));
        if extra.is_empty() {
            let interpreter = command.strip_suffix(" -m pytest").unwrap();
            assert!(Path::new(interpreter).starts_with(project.join("other")), "{command}");
            assert!(output.contains(&explanation(interpreter)), "{output}");
        } else {
            assert_eq!(output, extra);
        }
    }
    end(child, interface);
}

/// A pretend pytest. `meet` connects to the test and returns the connection, which ends with the program at the latest. `start` lets
/// another Python do something, which also has `meet`.
fn pretend(project: &Path, listener: &TcpListener, script: &str) {
    let port = listener.local_addr().unwrap().port();
    let helpers = format!(
        "import os, signal, socket, subprocess, sys, time\n\
         def meet():\n    return socket.create_connection((\"127.0.0.1\", {port}))\n\
         def wait(friend):\n    friend.settimeout(0.1)\n    while True:\n        \
             try: return friend.recv(1)\n        except socket.timeout: pass\n\
         def start(script, **how):\n    \
             return subprocess.Popen([sys.executable, \"-c\", \"from pytest import *\\n\" + script], **how)\n"
    );
    // Python misses a signal that comes just before `recv`, and would then wait for ever. So it waits again and again.
    // Whoever takes only the helpers from here has another name.
    let script = script.replace('\n', "\n    ");
    write(project, &[("pytest.py", &format!("{helpers}if __name__ == \"__main__\":\n    {script}\n"))]);
}

fn listen() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}

/// Goes on until somebody ends it, but not for longer than the test is there.
const WAITS: &str = "friend = meet()\nwait(friend)";

fn one_at_a_time() {
    let (child, mut interface, project) = start_backend("tests-one-at-a-time", &json!({}), None);
    let listener = listen();
    pretend(&project, &listener, &format!("print(os.getpid())\n{WAITS}"));
    start(&mut interface, TestRunner::Pytest);
    let started = interface.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
    let mut friend = accept(&listener);
    let still_running = failed("the tests are still running");
    assert_eq!(interface.ask(run_tests(TestRunner::Node)), still_running);
    assert_eq!(interface.ask(launch("program")), still_running);
    assert_eq!(interface.ask(stack()), failed("no program is being debugged"));
    friend.write_all(b"x").unwrap();
    let (output, exit) = result(&mut interface);
    assert_eq!(exit, Some(0));
    // `app` ends the tests by this number if it has to. On Windows, `python` can be a program that starts the real one.
    assert!(cfg!(windows) || started == Event::DebugStarted { pid: output.trim().parse().ok() }, "{output}");

    // As soon as their end is told, they can run again. And without waiting for that after a stop.
    start(&mut interface, TestRunner::Pytest);
    let first = accept(&listener);
    let again = [stop(), run_tests(TestRunner::Pytest)].map(|request| interface.request(request));
    assert_eq!(interface.answer(again[0]), Ok(Response::Done));
    assert!(matches!(interface.answer(again[1]), Ok(Response::TestsStarted { .. })));
    expect_end(first);
    assert_eq!(result(&mut interface).1, None);
    accept(&listener).write_all(b"x").unwrap();
    assert_eq!(result(&mut interface).1, Some(0));
    end(child, interface);
}

/// The tests have started a program, and that has started another one.
fn nothing_is_left() {
    for name in ["stop", "other-folder", "less-trust", "no-backend"] {
        let (mut child, mut interface, project) = start_backend(&format!("tests-{name}"), &json!({}), None);
        let listener = listen();
        // Those two get killed once they had their time. The end of the backend is too soon for that, so there `app` does it.
        let ignore = if name == "stop" { "signal.signal(signal.SIGINT, signal.SIG_IGN)\n" } else { "" };
        let family = format!("start({:?})", format!("{ignore}start({:?})\n{WAITS}", format!("{ignore}{WAITS}")));
        // Like Node when an interrupted worker exits first, the reporter still writes during shutdown.
        let script = format!(
            "{REPORT}{family}\ntry:\n    wait(meet())\nfinally:\n    results.write(b'\"End\"\\n')\n    print('tidy')"
        );
        pretend(&project, &listener, &script);
        start(&mut interface, TestRunner::Pytest);
        let friends = [accept(&listener), accept(&listener), accept(&listener)];
        match name {
            "stop" => assert_eq!(interface.ask(stop()), Ok(Response::Done)),
            "other-folder" => interface.open(project.parent().unwrap(), true),
            "less-trust" => interface.open(&project, false),
            _ => interface.close(),
        }
        friends.into_iter().for_each(expect_end);
        if name == "no-backend" {
            assert!(child.wait().unwrap().success());
            continue;
        }
        let (output, news, exit) = everything(&mut interface);
        assert_eq!(exit, None, "{name}");
        assert!(news.is_empty(), "{name}: {news:?}");
        // Windows cannot ask them to end.
        assert!(cfg!(windows) || output.contains("tidy"), "{name}: {output}");
        end(child, interface);
    }
}

/// It would be in the way of the next run.
fn left_running() {
    let (child, mut interface, project) = start_backend("tests-left-running", &json!({}), None);
    let listener = listen();
    let leave = |how: &str| {
        let script =
            "held = open('held', 'w')\nfriend = meet()\nprint(flush=True)\nfriend.recv(1)\nsys.stderr.write('late')";
        format!("start({script:?}, stdout=subprocess.PIPE{how}).stdout.readline()\nprint('done')\nsys.exit(3)")
    };
    // The child holds no output pipe that would make the backend wait for it.
    pretend(&project, &listener, &leave(", stderr=subprocess.DEVNULL"));
    start(&mut interface, TestRunner::Pytest);
    let friend = accept(&listener);
    let (output, exit) = result(&mut interface);
    fs::remove_file(project.join("held")).unwrap(); // On Windows the next run needs the child to have let go.
    expect_end(friend);
    assert_eq!((output.trim_end(), exit), ("done", Some(3)));

    // This one was set free on purpose. It still holds the output open, but what it prints is not about the tests any more.
    if cfg!(unix) {
        pretend(&project, &listener, &leave(", start_new_session=True"));
        start(&mut interface, TestRunner::Pytest);
        let mut free = accept(&listener);
        assert_eq!(result(&mut interface), ("done\n".into(), Some(3)));
        free.write_all(b"x").unwrap();
        expect_end(free);
        assert_eq!(interface.ask(stop()), Ok(Response::Done));
        interface.has_news();
        assert!(!interface.news.iter().any(|event| matches!(event, Event::Output { .. })));

        // A detached child can also keep writing. The window stops receiving it, but the child can finish.
        let script = "friend = meet()\nfriend.recv(1)\nsys.stdout.buffer.write(b'x' * 4_000_000)\nsys.stdout.flush()\nfriend.sendall(b'y')";
        pretend(&project, &listener, &format!("start({script:?}, start_new_session=True)"));
        start(&mut interface, TestRunner::Pytest);
        let mut free = accept(&listener);
        let started = interface.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
        let Event::DebugStarted { pid: Some(pid) } = started else { panic!("{started:?}") };
        assert!(git::wait_until(crate::support::PATIENCE, || !is_listed(pid)));
        free.write_all(b"x").unwrap();
        let (output, exit) = result(&mut interface);
        assert_eq!(exit, Some(0));
        assert!((1 << 19..4_000_000).contains(&output.len()), "received {} bytes", output.len());
        let mut done = [0];
        std::io::Read::read_exact(&mut free, &mut done).unwrap();
        assert_eq!(done, *b"y");
    }
    end(child, interface);
}

/// Cargo itself would look for a project further up.
fn no_manifest() {
    let (child, mut interface, project) = start_with_cargo("tests-no-manifest");
    write(&project, &[("Cargo.toml", "[package]\nname = \"outer\"\n"), ("inner/part/Cargo.toml", "")]);
    interface.open(&project.join("inner"), true);
    let reason = "the open folder has no Cargo.toml. Open the folder of the Rust project, which has one";
    assert_eq!(interface.ask(run_tests(TestRunner::Cargo)), failed(reason));
    end(child, interface);
}

fn is_listed(pid: u32) -> bool {
    Command::new("kill").args(["-0", &pid.to_string()]).output().unwrap().status.success()
}

/// These programs do not hear polite requests. On Linux and macOS, a program whose end nobody has asked for stays in the list.
#[cfg(unix)]
pub fn killed_tests() {
    let (child, mut interface, project) = start_backend("tests-killed", &json!({}), None);
    let listener = listen();
    pretend(&project, &listener, &format!("signal.signal(signal.SIGINT, signal.SIG_IGN)\n{WAITS}"));
    start(&mut interface, TestRunner::Pytest);
    let started = interface.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
    let Event::DebugStarted { pid: Some(pid) } = started else { panic!("{started:?}") };
    let tests = accept(&listener);
    assert!(is_listed(pid));
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    expect_end(tests);
    assert!(!is_listed(pid));
    end(child, interface);
}

/// What the backend reads belongs to the window.
fn no_input() {
    let (child, mut interface, project) = start_backend("tests-no-input", &json!({}), None);
    pretend(&project, &listen(), "print(len(sys.stdin.read()))");
    start(&mut interface, TestRunner::Pytest);
    let (output, exit) = result(&mut interface);
    assert_eq!((output.trim(), exit), ("0", Some(0)));
    end(child, interface);
}

fn stopped_build() {
    let (child, mut interface, project) = start_with_cargo("tests-build");
    let listener = listen();
    let address = listener.local_addr().unwrap();
    let build = format!(
        "fn main() {{\n    let mut test = std::net::TcpStream::connect(\"{address}\").unwrap();\n    \
             let _ = std::io::Read::read(&mut test, &mut [0]);\n}}\n"
    );
    let package = "[package]\nname = \"slow\"\nedition = \"2024\"\n[workspace]\n";
    write(&project, &[("Cargo.toml", package), ("src/lib.rs", ""), ("build.rs", &build)]);
    start(&mut interface, TestRunner::Cargo);
    let script = accept(&listener);
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    expect_end(script);
    assert_eq!(result(&mut interface).1, None);
    end(child, interface);
}

/// They print a lot at first, and then little, because a slow disk can hold up the save, and this test keeps everything. They end after a
/// minute at the earliest, so whoever waits for their end gets an exit code.
fn endless_output() {
    let (child, mut interface, project) = start_backend("tests-endless", &json!({}), None);
    pretend(
        &project,
        &listen(),
        "print('x' * 2_000_000)\nfor _ in range(6000):\n    print('x' * 1000, flush=True)\n    time.sleep(0.01)",
    );
    start(&mut interface, TestRunner::Pytest);
    interface.wait_for(|event| matches!(event, Event::Output { .. }));
    assert_eq!(interface.save(&project.join("note"), "text", None), saved("text"));
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    assert_eq!(result(&mut interface).1, None);
    end(child, interface);
}

/// The first half of `é` comes long before the second one. The last byte belongs to no character.
fn split_character() {
    let (child, mut interface, project) = start_backend("tests-split-character", &json!({}), None);
    let listener = listen();
    let print = |bytes| format!("sys.stdout.buffer.write(b'{bytes}')\nsys.stdout.flush()\n");
    pretend(&project, &listener, &[&print("a\\xc3"), WAITS, "\n", &print("\\xa9b\\xffc\\xc3")].concat());
    start(&mut interface, TestRunner::Pytest);
    interface.wait_for(|event| *event == Event::Output { text: "a".into() });
    accept(&listener).write_all(b"x").unwrap();
    assert_eq!(result(&mut interface), ("éb\u{fffd}c\u{fffd}".into(), Some(0)));
    end(child, interface);
}

/// Fill the window's queue with small writes, leaving room for the final line in the runner's pipe.
fn slow_output() {
    let project = empty_folder("tests-slow-window");
    let listener = listen();
    pretend(
        &project,
        &listener,
        "friend = meet()\nfor _ in range(48):\n    print('.', end='', flush=True)\n    time.sleep(0.005)\nprint('summary')",
    );
    let (input, send) = std::io::pipe().unwrap();
    let (receive, mut output) = std::io::pipe().unwrap();
    let mut interface = Interface::new(send, receive);
    let mut first = true;
    let worker = std::thread::spawn(move || {
        backend::run(input, move |message| {
            if first && matches!(message, protocol::ToUi::Event(Event::Output { .. })) {
                first = false;
                expect_end(accept(&listener));
                std::thread::sleep(git::LAST_WORDS + std::time::Duration::from_millis(250));
            }
            protocol::frame::write_frame(&mut output, message)
        })
    });
    interface.open(&project, true);
    start(&mut interface, TestRunner::Pytest);
    let (text, exit) = result(&mut interface);
    assert_eq!(exit, Some(0));
    assert_eq!(text.trim_end(), ".".repeat(48) + "summary");
    interface.close();
    worker.join().unwrap().unwrap();
}
