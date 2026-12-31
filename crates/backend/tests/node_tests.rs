//! Run Node's own test runner through the backend, including files for which no test can answer.

mod support;

use proptest::prelude::*;
use protocol::{
    DebugRequest, Event, Failure, Request, Response, TestNews, TestOutcome::*, TestResult, TestRunner, TestScope,
};
use std::fs;
use std::path::Path;
use std::process::Command;
use support::{Interface, empty_folder, text_of};

fn ask(interface: &mut Interface, scope: TestScope) -> Result<Response, Failure> {
    interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Node, scope)))
}

fn start(interface: &mut Interface) {
    let answer = ask(interface, TestScope::All).unwrap();
    assert!(
        matches!(answer, Response::TestsStarted { command } if command.ends_with("node --test") || command.ends_with("node.exe --test"))
    );
}

fn run(interface: &mut Interface, exit: i32) -> (Vec<TestResult>, String) {
    let (results, output, complete) = collect(interface, exit);
    assert!(complete, "{results:?}\n{output}");
    (results, output)
}

/// Runs a part of the tests, and returns the names and the state of what ran.
fn run_part(interface: &mut Interface, scope: TestScope, exit: i32) -> Vec<(String, protocol::TestOutcome)> {
    let answer = ask(interface, scope);
    assert!(matches!(answer, Ok(Response::TestsStarted { .. })), "{answer:?}");
    let (results, output, complete) = follow(interface, exit);
    assert!(complete, "{results:?}\n{output}");
    results.into_iter().map(|result| (result.name, result.outcome)).collect()
}

fn named(file: &Path, name: &str) -> TestScope {
    TestScope::Named { path: text_of(file), name: name.into() }
}

fn collect(interface: &mut Interface, exit: i32) -> (Vec<TestResult>, String, bool) {
    start(interface);
    follow(interface, exit)
}

fn follow(interface: &mut Interface, exit: i32) -> (Vec<TestResult>, String, bool) {
    let mut results = Vec::new();
    let mut output = String::new();
    let mut found = 0;
    let mut complete = false;
    loop {
        match interface.next_news() {
            Event::Output { text } => output += &text,
            Event::Tests(items) => {
                for item in items {
                    assert!(!complete);
                    match item {
                        TestNews::UnknownCaller => panic!("isolated Node tests have a calling file"),
                        TestNews::Found(count) => found += count,
                        TestNews::Result(result) => results.push(result),
                        TestNews::End => complete = true,
                        TestNews::NoRoom => panic!("a small report should fit"),
                    }
                }
            }
            Event::DebugEnded { exit: code } => {
                assert_eq!(code, Some(exit), "{output}");
                assert_eq!(found as usize, results.len());
                return (results, output, complete);
            }
            _ => {}
        }
    }
}

fn version() -> (u64, u64) {
    let bytes = Command::new("node").arg("--version").output().unwrap().stdout;
    let version = semver::Version::parse(String::from_utf8(bytes).unwrap().trim().trim_start_matches('v')).unwrap();
    (version.major, version.minor)
}

#[test]
fn only_cases_count_and_the_output_cannot_invent_one() {
    let folder = empty_folder("node tests");
    let file = folder.join("math.test.cjs");
    let cases = r#"const {describe, it, test} = require('node:test');
const assert = require('node:assert/strict');
console.log('{"Found":999}\n"End"');
describe('math', () => describe('add', () => {
  it('same', () => {});
  it('same', () => assert.deepEqual({sum:2}, {sum:3}));
  it('soon', {skip:'later'}, () => {});
  it.todo('missing', () => { throw Error("known") });
}));
test('parent', async t => { await t.test('name / \\ " 🔆\n>', () => {}); });
test.only('also', () => {});
"#;
    fs::write(&file, cases).unwrap();
    fs::write(folder.join("empty.test.cjs"), "console.log('no cases here')").unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    if !supported() {
        start(&mut interface);
        loop {
            match interface.next_news() {
                Event::Tests(_) => panic!("an old Node cannot count"),
                Event::DebugEnded { exit } => {
                    assert_eq!(exit, Some(1));
                    break;
                }
                _ => {}
            }
        }
        return interface.end(end);
    }
    let (results, output) = run(&mut interface, 1);
    assert!(output.contains("no cases here") && output.contains("same") && output.contains("999"), "{output}");
    let (empty, results) = results.split_first().unwrap();
    assert_eq!(empty.outcome, NoTests);
    assert_eq!(empty.group, text_of(&folder.join("empty.test.cjs")));
    assert!(empty.message.contains("ended early"));
    assert_eq!(results.len(), 7, "{results:?}");
    let expected = [
        ("math > add > same", Passed, 4),
        ("math > add > same", Failed, 5),
        ("math > add > soon", Skipped, 6),
        ("math > add > missing", ExpectedFailure, 7),
        ("parent > name / \\ \" 🔆\n>", Passed, 9),
        ("parent", Passed, 9),
        ("also", Passed, 10),
    ];
    for (result, (name, outcome, line)) in results.iter().zip(expected) {
        assert_eq!((&*result.name, result.outcome), (name, outcome));
        assert_eq!(result.group, text_of(&file));
        assert_eq!(result.place, Some((text_of(&file), line)));
    }
    let failure = &results[1];
    assert!(failure.microseconds > 0);
    for part in ["sum: 2", "sum: 3", "math.test.cjs:6"] {
        assert!(failure.message.contains(part), "{}", failure.message);
    }
    assert_eq!(results[2].message, "later");
    assert!(results[3].message.contains("known"));
    interface.end(end);
}

fn supported() -> bool {
    matches!(version(), (22, 15..) | (23, 9..) | (24.., _))
}

#[test]
fn an_empty_file_a_crash_and_an_error_after_the_test() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-failures");
    let package = folder.join("package.json");
    let file = folder.join("a.test.cjs");
    fs::write(&file, "console.log('hello')").unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    for script in ["echo no test specified && exit 1", "node --import tsx --test"] {
        fs::write(&package, format!(r#"{{"scripts":{{"test":"{script}"}}}}"#)).unwrap();
        assert!(!run(&mut interface, 0).1.contains("superedit runs only"));
    }
    fs::write(&package, r#"{"scripts":{"test":"vitest run"}}"#).unwrap();
    let (results, output) = run(&mut interface, 0);
    assert_eq!(results[0].outcome, NoTests);
    assert!(output.contains("superedit runs only Node’s own test runner"), "{output}");
    fs::write(&package, r#"{"devDependencies":{"jest":"*"}}"#).unwrap();
    fs::write(&file, "describe('suite', () => {});").unwrap();
    assert!(run(&mut interface, 1).1.contains("superedit runs only"));
    fs::write(
        &file,
        "const test=require('node:test'); test('first', () => setImmediate(() => test('late', () => {})));",
    )
    .unwrap();
    let (results, output) = run(&mut interface, 1);
    assert!(!output.contains("superedit runs only"));
    assert_eq!(
        results.iter().map(|case| (case.name.as_str(), case.outcome)).collect::<Vec<_>>(),
        [("first", Passed), ("late", Failed)]
    );
    for (code, reason) in [
        ("const = ;", "SyntaxError"),
        ("process.exit(17)", "17"),
        ("require('node:test')('later', () => setImmediate(() => {throw Error('too late')}))", "too late"),
    ] {
        fs::write(&file, code).unwrap();
        let (results, _) = run(&mut interface, 1);
        let last = results.last().unwrap();
        assert_eq!((last.outcome, last.name.as_str()), (Unreadable, ""), "{results:?}");
        assert!(last.message.contains(reason), "{results:?}");
    }
    interface.end(end);
}

#[test]
fn stop_keeps_the_cases_already_told_without_an_end() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-stop");
    fs::write(
        folder.join("live.test.cjs"),
        r#"
const test = require('node:test');
test('fast', () => {});
test('endless', () => new Promise(() => setInterval(() => {}, 1000)));
"#,
    )
    .unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    start(&mut interface);
    let mut told = Vec::new();
    loop {
        match interface.next_news() {
            Event::Tests(items) => {
                told.extend(items);
                if matches!(told.last(), Some(TestNews::Result(_))) {
                    interface.ask(Request::Debug(DebugRequest::Stop)).unwrap();
                }
            }
            Event::DebugEnded { exit } => {
                assert_eq!(exit, None);
                break;
            }
            _ => {}
        }
    }
    assert!(
        matches!(told.as_slice(), [TestNews::Found(1), TestNews::Result(case)] if case.name == "fast" && case.outcome == Passed),
        "{told:?}"
    );
    interface.end(end);
}

#[test]
fn typescript_as_far_as_node_can_run_it() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-typescript");
    fs::write(
        folder.join("check.test.mts"),
        "import {test} from 'node:test';\nconst a: number = 1;\ntest('one', () => a);",
    )
    .unwrap();
    let plain = Command::new("node").arg("--test").current_dir(&folder).output().unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let (results, _) = run(&mut interface, 0);
    if String::from_utf8_lossy(&plain.stdout).contains("one") {
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "one");
        assert_eq!(results[0].outcome, Passed);
    } else {
        assert!(results.is_empty());
    }
    interface.end(end);
}

#[test]
fn silent_files_are_named_and_an_interrupted_case_blocks_confirmation() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-early");
    fs::write(folder.join("good.test.cjs"), "require('node:test')('good', () => {});").unwrap();
    let file = folder.join("other.test.cjs");
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    for code in ["console.log('empty');", "process.exit(0);"] {
        fs::write(&file, code).unwrap();
        let (results, _) = run(&mut interface, 0);
        assert_eq!(results.iter().map(|case| case.outcome).collect::<Vec<_>>(), [Passed, NoTests]);
    }
    // The parent cancels the second child before it starts. Its result cannot finish another test.
    let cancelled = r#"const t = require('node:test');
        t.todo('parent', c => {
            c.test('one', {todo:true}, () => new Promise(done => setImmediate(done)));
            c.test('two', {todo:true}, () => {});
            throw Error('unfinished');
        });
        for (let i = 0; i < 2; i++) t('same', () => {});
    "#;
    fs::write(folder.join("cancel.test.cjs"), cancelled).unwrap();
    let (results, _) = run(&mut interface, 0);
    assert_eq!(results.iter().filter(|case| case.name == "same").count(), 2);
    // Waiting for a child gives Node time to report the start before the worker exits.
    let code = r#"if (!process.argv[2]) {
        const t = require('node:test');
        t('fork', async () => {
            await new Promise(done => require('node:child_process').fork(__filename, ['child']).once('exit', done));
            process.exit(0);
        });
        t('bad', () => { throw Error(); });
    }"#;
    // Node names the module when the test begins and the importing file when the worker exits.
    fs::write(folder.join("cases.cjs"), code).unwrap();
    fs::write(&file, "require('./cases.cjs')").unwrap();
    let (results, _, complete) = collect(&mut interface, 0);
    assert!(results.iter().any(|case| case.name == "good"));
    assert!(!complete);
    interface.end(end);
}

#[test]
fn failed_suite_hooks_explain_the_exit_code() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-hooks");
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    for (hook, expected) in [("before", SetupFailed), ("after", CleanupFailed)] {
        let code = r#"const t = require('node:test');
t.describe('suite', () => {
    t.HOOK(() => { throw Error('broken hook'); });
    t.it('case', () => {});
});
"#;
        fs::write(folder.join("hooks.test.cjs"), code.replace("HOOK", hook)).unwrap();
        // Some earlier Nodes exit successfully even when the suite's cleanup failed.
        let plain = Command::new("node").current_dir(&folder).arg("--test").output().unwrap();
        let (results, _) = run(&mut interface, plain.status.code().unwrap());
        assert_eq!(results.len(), 2);
        assert_eq!(results[1].outcome, expected);
        assert!(results[1].message.contains("broken hook"));
    }
    interface.end(end);
}

#[test]
fn arbitrary_messages_and_todos_do_not_stop_reporting() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-values");
    fs::write(
        folder.join("a.test.cjs"),
        r#"
const t = require('node:test');
t('note', context => context.diagnostic(123));
t('skip', context => context.skip(404));
t.todo('no body');
t.todo('passes', () => {});
t('object', () => { throw {stack: 5}; });
t('cause', () => { throw new Error('outer', {cause: new Error('inner')}); });
t(__filename, () => {});
t('a.test.cjs', () => {});
t('empty skip', context => context.skip(''));
t('empty todo', context => context.todo(''));
t('failing todo', context => { context.todo(''); throw Error('unfinished'); });
"#,
    )
    .unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let (results, _) = run(&mut interface, 1);
    assert_eq!(
        results.iter().map(|case| case.outcome).collect::<Vec<_>>(),
        [Passed, Skipped, Skipped, Skipped, Failed, Failed, Passed, Passed, Skipped, Skipped, ExpectedFailure]
    );
    assert_eq!(results[6].name, text_of(&folder.join("a.test.cjs")));
    assert_eq!(results[7].name, "a.test.cjs");
    assert_eq!(results[1].message, "404");
    assert!(results[4].message.contains('5'));
    assert!(results[5].message.contains("outer") && results[5].message.contains("inner"));
    assert!(results[10].message.contains("unfinished") && !results[10].message.starts_with('\n'));
    interface.end(end);
}

#[test]
fn a_root_hook_belongs_to_the_file_and_a_failed_suite_has_its_own_message() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-root-hook");
    let file = folder.join("a.test.cjs");
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    fs::write(
        &file,
        "const t = require('node:test'); t('last', () => {}); t.after(() => { throw Error('root failure'); });",
    )
    .unwrap();
    let (results, _) = run(&mut interface, 1);
    assert_eq!(results.len(), 2);
    assert_eq!(results[1].name, "");
    assert!(results[1].message.contains("root failure"));
    fs::write(&file, "const t = require('node:test'); t.describe.skip('absent', () => { throw Error(); }); t.describe('suite', () => { throw Error('broken'); });").unwrap();
    let plain = Command::new("node").current_dir(&folder).arg("--test").output().unwrap();
    let (results, _) = run(&mut interface, plain.status.code().unwrap());
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].name, "suite");
    assert_eq!(results[0].outcome, SetupFailed);
    interface.end(end);
}

#[test]
fn the_reporter_checks_both_summaries_and_drains_even_if_it_cannot_write() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-summaries");
    fs::write(folder.join("report.cjs"), include_bytes!("../src/node_tests.cjs")).unwrap();
    let script = r#"
const fs = require('node:fs');
const assert = require('node:assert/strict');
const report = require('./report.cjs');
async function check(cases, changes, complete, {success = true, blocked = false, starts = 1} = {}) {
    let drained = false;
    async function* events() {
        const data = {file: 'one.js', nesting: 0, name: 'one', line: 1, details: {type:'test', duration_ms:1}};
        for (let i = 0; i < starts; i++) yield {type:'test:dequeue', data};
        yield {type:'test:start', data};
        yield {type:'test:pass', data};
        if (blocked) {
            fs.rmdirSync('results');
            yield {type:'test:pass', data};
        }
        yield {type:'test:summary', data: {file:'one.js', counts:{tests:cases}}};
        const counts = {tests:1, passed:1, failed:0, cancelled:0, skipped:0, todo:0, ...changes};
        yield {type:'test:summary', data: {success, counts}};
        drained = true;
    }
    if (blocked) fs.mkdirSync('results');
    for await (const _ of report(events())) {}
    assert.ok(drained);
    if (blocked) assert.ok(!fs.existsSync('results'));
    else {
        assert.equal(fs.readFileSync('results', 'utf8').includes('"End"'), complete);
        fs.unlinkSync('results');
    }
}
(async () => {
    await check(1, {}, true);
    await check(2, {tests:2}, false);
    for (const bad of [{tests:2}, {passed:0}, {failed:1}, {cancelled:1}, {skipped:1}, {todo:1}]) {
        await check(1, bad, false);
    }
    await check(1, {}, false, {starts:2});
    await check(1, {}, false, {success:false});
    await check(1, {}, false, {blocked:true});
})();
"#;
    let output = Command::new("node").current_dir(&folder).args(["-e", script]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

/// cargo-fuzz does not see into JavaScript. So each event of a real run gets lost once and comes twice once. If it tells how a test or a
/// file has ended, the results do not add up any more, and must not count as all of them.
#[test]
fn a_lost_or_repeated_result_never_counts_as_a_whole_report() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-faults");
    let write = |name: &str, text: &str| fs::write(folder.join(name), text).unwrap();
    write("report.cjs", include_str!("../src/node_tests.cjs"));
    fs::create_dir(folder.join("tests")).unwrap();
    write("tests/empty.cjs", "");
    write(
        "tests/all.cjs",
        r#"
const { test, describe } = require('node:test');
test('passes', () => {});
test('fails', () => { throw new Error(); });
test('skipped', { skip: 'why' }, () => {});
test('todo', { todo: true }, () => { throw new Error(); });
describe('suite', () => { test('same', () => {}); test('same', () => {}); });
test('parent', async t => { await t.test('child', () => {}); });
"#,
    );
    // Node hands a script after `-e` on to the tests that it starts, so this is a file.
    write(
        "faults.cjs",
        r#"
const fs = require('node:fs');
const assert = require('node:assert/strict');
const { run } = require('node:test');
const report = require('./report.cjs');
async function isWhole(events) {
    fs.writeFileSync('results', '');
    async function* source() { yield* events; }
    for await (const _ of report(source())) {}
    return fs.readFileSync('results', 'utf8').endsWith('"End"\n');
}
(async () => {
    const events = [];
    for await (const event of run({ files: ['all', 'empty'].map(name => `${process.cwd()}/tests/${name}.cjs`) })) events.push(event);
    assert.ok(await isWhole(events));
    let results = 0;
    for (const [at, { type, data }] of events.entries()) {
        const isResult = /pass|fail/.test(type) && data.details.type === 'test' || type === 'test:summary' && data.file;
        const lost = await isWhole(events.toSpliced(at, 1));
        const twice = await isWhole(events.toSpliced(at, 0, events[at]));
        if (isResult) {
            results++;
            assert.ok(!lost && !twice, JSON.stringify(events[at]));
        }
    }
    assert.ok(results > 9, String(results));
})();
"#,
    );
    let output = Command::new("node").current_dir(&folder).arg("faults.cjs").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn node_trims_javascript_whitespace_only() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-whitespace");
    let file = folder.join("a.test.cjs");
    let code = r#"const {describe, test} = require('node:test');
test('total', () => {});
test('\u0085total\u0085', () => {});
describe('\ufeffcost', () => test('tax\ufeff', () => {}));
"#;
    fs::write(&file, code).unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    for name in ["\u{85}total\u{85}", "total"] {
        assert_eq!(run_part(&mut interface, named(&file, name), 0), [(name.into(), Passed)]);
    }
    let nested = named(&file, "\u{feff}cost tax\u{feff}");
    assert_eq!(run_part(&mut interface, nested, 0), [("\u{feff}cost > tax\u{feff}".into(), Passed)]);
    interface.end(end);
}

/// Node takes a pattern, and tests it against the name alone and with the names around it.
#[test]
fn one_test_a_suite_or_a_file() {
    let folder = empty_folder("node-one");
    let file = folder.join("a.test.cjs");
    let code = r#"const {describe, it, test} = require('node:test');
test('a', () => {});
test('a b', () => { throw Error(); });
test('a > b', () => {});
test('ab', () => {});
describe('one', () => { it('same', () => {}); it('same too', () => {}); });
describe('two', () => {
    it('same', () => { throw Error(); });
    describe('three', () => { it.skip('same', () => {}); require('./helper.cjs')(); });
});
test('parent', async t => { await t.test('child', () => {}); });
describe.skip('off', () => { it('never', () => {}); });
"#;
    fs::write(&file, code).unwrap();
    fs::write(
        folder.join("helper.cjs"),
        "module.exports = () => require('node:test')('helped', () => { throw Error(); });",
    )
    .unwrap();
    fs::write(folder.join("b.test.cjs"), "require('node:test')('a', () => { throw Error(); });").unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    if !supported() {
        let answer = ask(&mut interface, named(&file, "a"));
        assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains("Node 22.15")), "{answer:?}");
        return interface.end(end);
    }
    for (name, expected) in [
        ("a", vec![("a", Passed)]),
        ("ab", vec![("ab", Passed)]),
        ("a > b", vec![("a > b", Passed)]),
        ("a b", vec![("a b", Failed)]),
        ("one same", vec![("one > same", Passed)]),
        ("one", vec![("one > same", Passed), ("one > same too", Passed)]),
        ("two same", vec![("two > same", Failed)]),
        ("two three", vec![("two > three > same", Skipped), ("two > three > helped", Failed)]),
        // It cannot tell a test further in from one at the top.
        ("three", vec![("two > three > same", Skipped), ("two > three > helped", Failed)]),
        ("parent", vec![("parent > child", Passed), ("parent", Passed)]),
        // It finds these only together with what is around them, or not at all.
        ("parent child", vec![("", NoTests)]),
        ("gone", vec![("", NoTests)]),
        ("off", vec![]),
    ] {
        let exit = expected.iter().any(|(_, outcome)| *outcome == Failed).into();
        let expected: Vec<_> = expected.into_iter().map(|(name, outcome)| (name.to_owned(), outcome)).collect();
        assert_eq!(run_part(&mut interface, named(&file, name), exit), expected, "{name}");
    }
    let whole = run_part(&mut interface, TestScope::File(text_of(&file)), 1);
    assert_eq!((whole.len(), &whole[4].0[..]), (11, "one > same"));

    // What a helper adds belongs to the suite in this file.
    ask(&mut interface, named(&file, "two three helped")).unwrap();
    let helped = follow(&mut interface, 1).0.remove(0);
    assert_eq!((helped.group, helped.place), (text_of(&file), Some((text_of(&folder.join("helper.cjs")), 0))));

    // The file fails as a whole, whatever was asked for.
    fs::write(&file, "require('node:test')('a', () => {});\nthrow Error();").unwrap();
    assert!(run_part(&mut interface, named(&file, "a"), 1).contains(&(String::new(), Unreadable)));
    interface.end(end);
}

/// A helper can make the suite or the test itself. Node tells only where that was written.
#[test]
fn what_a_helper_makes_belongs_to_the_file_that_calls_it() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-helpers");
    fs::create_dir(folder.join("lib")).unwrap();
    // Waiting for a program gives Node time to tell about the earlier tests before the end.
    let helper = r#"const {describe, test} = require('node:test');
exports.describeWithDb = (name, body) => describe(name, body);
exports.check = (name, body) => test(name, body);
exports.leave = code => new Promise(() => {
    require('node:child_process').execFile(process.execPath, ['-v'], () => process.exit(code));
});"#;
    fs::write(folder.join("lib/db.js"), helper).unwrap();
    let calls = "const {it} = require('node:test');\nconst {describeWithDb, check, leave} = require('./lib/db.js');\n";
    // The others are over long before the first one. Two of them end early, and one of those says nothing about it.
    let suite = "describeWithDb('orders', () => { it('creates', () => { throw Error(); }); });";
    let files = [
        ("a", format!("{suite} check('slow', () => new Promise(done => setTimeout(done, 300)));")),
        ("b", format!("{suite} check('one', () => {{}}); check('two', () => leave(0));")),
        ("c", suite.into()),
        ("d", "check('one', () => {}); check('two', () => leave(3));".into()),
        ("e", format!("check('one', () => {{}}); {suite}")),
    ];
    for (name, tests) in files {
        fs::write(folder.join(format!("{name}.test.cjs")), format!("{calls}{tests}")).unwrap();
    }
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let (results, _, complete) = collect(&mut interface, 1);
    assert!(!complete);
    let told: Vec<_> = results.iter().map(|result| (result.group.clone(), &*result.name, result.outcome)).collect();
    let creates = ("orders > creates", Failed);
    let expected = [
        ("a", creates),
        ("a", ("slow", Passed)),
        ("b", creates),
        ("b", ("one", Passed)),
        ("c", creates),
        ("d", ("one", Passed)),
        ("d", ("", Unreadable)),
        ("e", ("one", Passed)),
        ("e", creates),
    ];
    let expected =
        expected.map(|(file, (name, outcome))| (text_of(&folder.join(format!("{file}.test.cjs"))), name, outcome));
    assert_eq!(told, expected);
    interface.end(end);
}

/// By default, Node starts every file in a folder `test`, also those that only help the others.
#[test]
fn a_helper_that_node_starts_too_keeps_no_test_of_another_file() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-started-helpers");
    fs::create_dir(folder.join("test")).unwrap();
    for (name, code) in [
        (
            "basket.test.js",
            "require('node:test').describe('basket', () => {
                require('node:test').it('adds', () => {});
                require('./shared.js').behaves(() => ['oops']);
            });",
        ),
        ("helper.cjs", "exports.check = (name, body) => require('node:test')(name, body);"),
        (
            "shared.js",
            "exports.behaves = make => require('node:test')('is empty', () => { if (make().length) throw Error(); });",
        ),
        ("total.test.js", "require('./helper.cjs').check('total', () => {}); require('node:test')('tax', () => {});"),
    ] {
        fs::write(folder.join("test").join(name), code).unwrap();
    }
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let (results, _) = run(&mut interface, 1);
    let told: Vec<_> = results.iter().map(|result| (result.group.clone(), &*result.name, result.outcome)).collect();
    let expected = [
        ("basket.test.js", "basket > adds", Passed),
        ("basket.test.js", "basket > is empty", Failed),
        ("helper.cjs", "", NoTests),
        ("shared.js", "", NoTests),
        // This one works only because the helper is over by now.
        ("total.test.js", "total", Passed),
        ("total.test.js", "tax", Passed),
    ];
    assert_eq!(told, expected.map(|(file, name, outcome)| (text_of(&folder.join("test").join(file)), name, outcome)));
    interface.end(end);
}

/// Node starts the link, but its tests say where the file really is.
#[cfg(unix)]
#[test]
fn a_file_behind_a_link_keeps_the_path_that_the_user_sees() {
    if !supported() {
        return;
    }
    let (folder, link) = (empty_folder("node-links"), empty_folder("node-linked").join("a.test.cjs"));
    fs::write(folder.join("real.cjs"), "require('node:test')('a', () => {});").unwrap();
    std::os::unix::fs::symlink(folder.join("real.cjs"), &link).unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(link.parent().unwrap(), true);
    let (results, _) = run(&mut interface, 0);
    let [a] = &results[..] else { panic!("{results:?}") };
    assert_eq!((&a.group, &a.place), (&text_of(&link), &Some((text_of(&link), 0))));
    interface.end(end);
}

/// A name can look like that of a test in a suite. Only the reporter knows what is around a test.
#[test]
fn a_result_says_what_is_around_the_test() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-around");
    let code = "const {describe, test} = require('node:test');
test('a', () => {});
test('a > b', () => {});
describe('é > 🎉', () => { describe('c', () => { test('d > e', () => {}); }); });
test('f', async t => { await t.test('g', () => {}); });
";
    fs::write(folder.join("a.test.cjs"), code).unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let (results, _) = run(&mut interface, 0);
    let around = |result: &TestResult| {
        result.around.iter().map(|end| result.name[..*end as usize].to_owned()).collect::<Vec<_>>()
    };
    let told: Vec<_> = results.iter().map(|result| (&*result.name, around(result))).collect();
    let expected: [(_, &[&str]); 5] =
        [("a", &[]), ("a > b", &[]), ("é > 🎉 > c > d > e", &["é > 🎉", "é > 🎉 > c"]), ("f > g", &["f"]), ("f", &[])];
    assert_eq!(told, expected.map(|(name, around)| (name, around.iter().map(|name| name.to_string()).collect())));
    interface.end(end);
}

#[test]
fn node_distinguishes_a_repaired_name_from_a_literal_replacement_character() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-unicode");
    let code = r"const {describe, test} = require('node:test');
test('x\ud800', () => {});
test('x\ufffd', () => {});
describe('y\udfff', () => test('child', () => {}));";
    fs::write(folder.join("a.test.cjs"), code).unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let (results, _) = run(&mut interface, 0);
    let names: Vec<_> = results.iter().map(|case| (&*case.name, case.name_repaired)).collect();
    assert_eq!(names, [("x�", true), ("x�", false), ("y� > child", true)]);
    assert_eq!(results[2].around, ["y�".len() as u32]);
    interface.end(end);
}

/// A suite can run alone even when the names of the tests inside it have to be shortened.
#[test]
fn a_long_node_name_keeps_the_suites_that_can_run_alone() {
    if !supported() {
        return;
    }
    let folder = empty_folder("node-long-suite");
    let file = folder.join("a.test.cjs");
    let suite = "é > 🎉".repeat(100); // 600 UTF-16 units. The separator is part of this name.
    let code = format!(
        "const {{describe, test}} = require('node:test');
describe('{suite}', () => {{
    test('a'.repeat(600));
    test('b'.repeat(397));
    describe('c'.repeat(397), () => test('child'));
    describe('d'.repeat(398), () => test('child'));
}});"
    );
    fs::write(&file, code).unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    ask(&mut interface, named(&file, &suite)).unwrap();
    let (results, output, complete) = follow(&mut interface, 0);
    assert!(complete, "{results:?}\n{output}");
    let [long, exact, nested, deeper] = &results[..] else { panic!("{results:?}") };
    let inner = format!("{suite} > {}", "c".repeat(397));
    assert!(long.name.starts_with(&format!("{suite} > ")) && long.name.contains('…'));
    assert!(long.name.ends_with('a') && long.name.encode_utf16().count() > protocol::LONGEST_NODE_NAME);
    assert_eq!(exact.name, format!("{suite} > {}", "b".repeat(397)));
    assert_eq!(nested.name, format!("{inner} > child"));
    assert_eq!(nested.around, [suite.len() as u32, inner.len() as u32]);
    for case in [long, exact, deeper] {
        assert_eq!(case.around, [suite.len() as u32]);
    }
    interface.end(end);
}

/// Node takes a path for a pattern too.
#[test]
fn a_path_with_signs_of_a_pattern_is_that_file_or_refused() {
    let folder = empty_folder("node-paths");
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let paths = ["[id].test.cjs", "i.test.cjs", "(app)/[a-z]/+(x).test.cjs", "(app)/x/x.test.cjs", "a b.cjs"];
    for path in paths {
        let file = folder.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, format!("require('node:test')('{path}', () => {{}});")).unwrap();
    }
    for path in paths {
        let file = folder.join(path);
        if supported() {
            let expected = vec![(path.to_owned(), Passed)];
            assert_eq!(run_part(&mut interface, TestScope::File(text_of(&file)), 0), expected);
            assert_eq!(run_part(&mut interface, named(&file, path), 0), expected);
        }
    }
    // The longest name that is sent whole runs, and here it finds nothing.
    let mut long = "🎉".repeat(500);
    if supported() {
        assert_eq!(run_part(&mut interface, named(&folder.join("i.test.cjs"), &long), 0), [(String::new(), NoTests)]);
    }
    long += "!";
    for (scope, reason) in [
        (TestScope::File(text_of(&folder.join("{a,b}.test.cjs"))), "cannot read the {"),
        (TestScope::File(text_of(&folder.with_file_name("b.test.cjs"))), "is not in the open folder"),
        (named(&folder.join("i.test.cjs"), &long), "too long to run it alone"),
    ] {
        let answer = ask(&mut interface, scope);
        assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains(reason)), "{answer:?}");
    }
    interface.end(end);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, failure_persistence: None, ..ProptestConfig::default() })]

    /// Whatever its name is, the test runs, and no other one that is called differently.
    #[test]
    fn a_name_is_never_taken_for_a_pattern(
        names in prop::collection::vec("[a-c .*+?()\\[\\]{}|^$/\\\\\"'`<>=&%!~,;:#@0-9\n\r\t\u{0}äß日🎉-]{1,8}", 1..6),
        // With the name of a test, all that is in it would run too.
        suite in "S[ab.(\\\\]{0,2}",
    ) {
        prop_assume!(names.iter().all(|name| !name.trim().is_empty()));
        if !supported() {
            return Ok(());
        }
        let folder = empty_folder("node-names");
        let file = folder.join("a.test.cjs");
        let tests = |names: &[String]| {
            names.iter().map(|name| format!("test({}, () => {{}});\n", serde_json::json!(name))).collect::<String>()
        };
        let (outer, inner) = names.split_at(names.len() / 2);
        let suite_name = serde_json::json!(suite);
        let code = format!(
            "const {{test, describe}} = require('node:test');\n{}describe({suite_name}, () => {{\n{}}});",
            tests(outer),
            tests(inner),
        );
        fs::write(&file, code).unwrap();
        let (mut interface, end) = Interface::with_backend();
        interface.open(&folder, true);
        let top = outer.iter().map(|name| (name.clone(), name.clone()));
        let nested = inner.iter().map(|name| (format!("{suite} {name}"), format!("{suite} > {name}")));
        for (name, shown) in top.chain(nested) {
            let ran = run_part(&mut interface, named(&file, &name), 0);
            prop_assert!(ran.iter().any(|(other, _)| *other == shown), "{name:?}: {ran:?}");
            for (other, _) in ran {
                let own = other.strip_prefix(&format!("{suite} > ")).unwrap_or(&other);
                prop_assert!(own.trim() == name.trim() || format!("{suite} {own}").trim() == name.trim(), "{name:?}: {other:?}");
            }
        }
        interface.end(end);
    }
}
