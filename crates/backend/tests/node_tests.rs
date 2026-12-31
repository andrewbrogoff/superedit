//! Run Node's own test runner through the backend, including files for which no test can answer.

mod support;

use protocol::{DebugRequest, Event, Request, Response, TestNews, TestOutcome::*, TestResult, TestRunner, TestScope};
use std::fs;
use std::process::Command;
use support::{Interface, empty_folder, text_of};

fn start(interface: &mut Interface) {
    let answer = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Node, TestScope::All))).unwrap();
    assert!(
        matches!(answer, Response::TestsStarted { command } if command.ends_with("node --test") || command.ends_with("node.exe --test"))
    );
}

fn run(interface: &mut Interface, exit: i32) -> (Vec<TestResult>, String) {
    let (results, output, complete) = collect(interface, exit);
    assert!(complete, "{results:?}\n{output}");
    (results, output)
}

fn collect(interface: &mut Interface, exit: i32) -> (Vec<TestResult>, String, bool) {
    start(interface);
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
