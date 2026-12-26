//! Run Node's own test runner through the backend, including files for which no test can answer.

mod support;

use protocol::{DebugRequest, Event, Request, Response, TestNews, TestOutcome::*, TestResult, TestRunner};
use std::fs;
use std::process::Command;
use support::{Interface, empty_folder, text_of};

fn start(interface: &mut Interface) {
    let answer = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Node))).unwrap();
    assert!(
        matches!(answer, Response::TestsStarted { command } if command.ends_with("node --test") || command.ends_with("node.exe --test"))
    );
}

fn run(interface: &mut Interface, exit: i32) -> (Vec<TestResult>, String) {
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
                assert!(complete, "{results:?}\n{output}");
                assert_eq!(found as usize, results.len());
                return (results, output);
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
    fs::write(folder.join("package.json"), r#"{"scripts":{"test":"vitest"}}"#).unwrap();
    let file = folder.join("a.test.cjs");
    fs::write(&file, "console.log('hello')").unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, true);
    let (results, output) = run(&mut interface, 0);
    assert!(results.is_empty());
    assert!(output.contains("superedit runs only Node’s own test runner"), "{output}");
    fs::write(
        &file,
        "const test=require('node:test'); test('first', () => setImmediate(() => test('late', () => {})));",
    )
    .unwrap();
    let (results, _) = run(&mut interface, 1);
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
        matches!(told.as_slice(), [TestNews::Found(1), TestNews::Result(case)] if case.name == "fast" && case.outcome == Passed)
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
