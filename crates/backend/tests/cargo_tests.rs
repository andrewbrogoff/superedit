//! Compare the reader with a real workspace, then change what the test program says one line at a time.

mod support;

use backend::cargo_tests::{Report, read, read_with_filter};
use proptest::prelude::*;
use protocol::{DebugRequest, Event, Request, TestNews, TestOutcome::*, TestRunner, TestScope};
use std::io::{self, BufReader};
use std::path::Path;
use std::process::Command;
use std::{fmt::Write, fs};
use support::{PATIENCE, empty_folder};

fn run(folder: &Path) -> (Report, String) {
    let (input, output) = io::pipe().unwrap();
    let mut cargo = Command::new("cargo")
        .current_dir(folder)
        .env("CARGO_TARGET_DIR", folder.join("target"))
        .env_remove("RUST_TEST_NOCAPTURE")
        .args(["test", "--workspace", "--no-fail-fast", "--color", "never", "--message-format=json-render-diagnostics"])
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    let mut shown = String::new();
    let tests = read(Some(folder), BufReader::new(input), |line| shown.push_str(line), |_| {});
    let report = tests.finish(cargo.wait().unwrap().code());
    assert!(!shown.contains("\"reason\":"), "{shown}");
    (report, shown)
}

#[test]
fn a_workspace() {
    let folder = empty_folder("cargo reader");
    fs::create_dir(folder.join("src")).unwrap();
    fs::create_dir_all(folder.join("second/src")).unwrap();
    fs::create_dir(folder.join("tests")).unwrap();
    let project = "[workspace]\nmembers=['second']\n[package]\nname='first-pkg'\nedition='2024'\n[dependencies]\nsecond={path='second'}\n[lib]\ncrate-type=['cdylib','rlib']\n";
    fs::write(folder.join("Cargo.toml"), project).unwrap();
    fs::write(folder.join("second/Cargo.toml"), "[package]\nname='second'\nedition='2024'\n").unwrap();
    let first = r#"
/// ```rust,no-run
/// assert!(true);
/// ```
/// ```compile_fail
/// does_not_exist();
/// ```
pub fn sample() {}
// A parallel result can be halfway through its line when this prints.
#[test] fn same() { println!("\ntest fake ... ok"); }
#[test] #[ignore = "later"] fn skipped() {}
#[test] #[should_panic] fn expected() { panic!(); }
"#;
    fs::write(folder.join("src/lib.rs"), first).unwrap();
    fs::write(folder.join("src/main.rs"), "fn main() {} #[test] fn same() {}").unwrap();
    fs::write(folder.join("tests/api.rs"), "#[test] fn same() {}").unwrap();
    let second = folder.join("second/src/lib.rs");
    fs::write(
        &second,
        r#"#[test] fn same() {
        println!("test fake ... ok");
        println!("{}", "x".repeat(24_000));
        assert_eq!(1, 2, "broken");
    }"#,
    )
    .unwrap();
    let (report, shown) = run(&folder);
    assert!(shown.contains("warning: unknown attribute `no-run`") && !shown.contains("$message_type"), "{shown}");
    assert!(report.complete && !report.passed(), "{report:?}\n{shown}");
    assert_eq!(report.results.len(), 8);
    let find = |group: &str, name: &str| {
        report.results.iter().find(|case| case.group == group && case.name.contains(name)).unwrap()
    };
    let failed = find("second · lib second", "same");
    assert_eq!(failed.outcome, Failed);
    assert_eq!(failed.place, Some((support::text_of(&second), 3)), "{}", failed.message);
    assert!(failed.message.contains("broken") && failed.message.contains("test fake ... ok"));
    assert_eq!(find("first-pkg · lib first_pkg", "same").outcome, Passed);
    assert_eq!(find("first-pkg · lib first_pkg", "skipped").outcome, Skipped);
    assert_eq!(find("first-pkg · lib first_pkg", "skipped").message, "later");
    let expected = find("first-pkg · lib first_pkg", "expected");
    assert_eq!(expected.outcome, Passed);
    assert_eq!(expected.name, "expected");
    assert_eq!((expected.microseconds, &expected.place), (0, &None));
    assert_eq!(find("first-pkg · bin first-pkg", "same").outcome, Passed);
    assert_eq!(find("first-pkg · test api", "same").outcome, Passed);
    assert_eq!(find("first-pkg · doc first_pkg", "sample").outcome, Passed);

    fs::write(&second, "#[test] fn same() {}").unwrap();
    let (report, shown) = run(&folder);
    assert!(report.passed(), "{report:?}\n{shown}");

    fs::create_dir(folder.join(".cargo")).unwrap();
    let config = folder.join(".cargo/config.toml");
    fs::write(&config, "[env]\nRUST_TEST_NOCAPTURE='1'\n").unwrap();
    let (report, shown) = run(&folder);
    assert!(!report.passed() && !report.complete, "{report:?}\n{shown}");
    assert!(report.unchecked.iter().any(|group| group == "first-pkg · lib first_pkg"), "{report:?}\n{shown}");
    assert!(report.results.iter().all(|case| case.name != "fake"));
    fs::remove_file(config).unwrap();

    fs::write(folder.join("Cargo.toml"), format!("{project}[[test]]\nname='other'\nharness=false\n")).unwrap();
    fs::write(folder.join("tests/other.rs"), r#"fn main() { println!("test fake ... ok"); }"#).unwrap();
    let (report, shown) = run(&folder);
    assert!(!report.passed() && !report.complete, "{report:?}\n{shown}");
    assert_eq!(report.unchecked, ["first-pkg · test other"]);
    assert_eq!(report.results.len(), 8);

    fs::write(&second, "compile_error!(\"a build error\");").unwrap();
    let (report, shown) = run(&folder);
    assert!(!report.complete && !report.passed() && report.results.is_empty());
    assert!(shown.contains("error: a build error") && shown.contains("src"), "{shown}");
}

const ARTIFACT: &str = r#"{"reason":"compiler-artifact","package_id":"path+file:///some#my-package@1.0.0","target":{"kind":["test"],"name":"unit"},"profile":{"test":true},"executable":"/some/target/unit-123"}
{"reason":"build-finished","success":true}
     Running tests/one.rs (target/unit-123)
"#;
const PASS: &str = "running 1 test\ntest one ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
const FAIL: &str = "running 1 test\ntest one ... FAILED\n\nfailures:\n\n---- one stdout ----\nwhy\n\nfailures:\n    one\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";

fn library() -> String {
    ARTIFACT.replace("\"unit\"", "\"unit\",\"doctest\":true").replace("[\"test\"]", "[\"lib\"]")
}

fn parse(text: &str, exit: Option<i32>) -> Report {
    read(None, text.as_bytes(), |_| {}, |_| {}).finish(exit)
}

#[test]
fn no_green_for_no_tests_or_only_skips() {
    let empty = PASS.replace("1 test", "0 tests").replace("test one ... ok\n", "").replace("1 passed", "0 passed");
    let skipped =
        PASS.replace("... ok", "... ignored").replace("1 passed", "0 passed").replace("0 ignored", "1 ignored");
    for block in [empty, skipped] {
        let report = parse(&format!("{ARTIFACT}{block}"), Some(0));
        assert!(report.complete && !report.passed(), "{report:?}");
    }
}

#[test]
fn a_selection_still_needs_a_count_of_filtered_tests() {
    for (count, valid) in [("12", true), ("", false), ("1x", false)] {
        let text = format!("{ARTIFACT}{PASS}").replace("0 filtered", &format!("{count} filtered"));
        let report = read_with_filter(None, true, text.as_bytes(), |_| {}, |_| {}).finish(Some(0));
        assert_eq!(report.complete, valid, "{count:?}: {report:?}");
        assert_eq!(report.results.len(), usize::from(valid));
    }
}

#[test]
fn a_cut_report_another_harness_or_contradictions_are_not_counted() {
    let good = format!("{ARTIFACT}{PASS}");
    for end in 0..good.len() {
        let report = parse(&good[..end], Some(0));
        assert!(!report.complete && report.results.is_empty(), "{end}: {report:?}");
    }
    let failed = format!("{ARTIFACT}{FAIL}");
    assert!(parse(&failed, Some(101)).complete);
    for (text, exit) in [(&good, None), (&good, Some(1)), (&good, Some(101)), (&failed, Some(0)), (&failed, None)] {
        let report = parse(text, exit);
        assert!(!report.complete && report.results.len() == 1);
    }
    let longest = "x".repeat(256 - " · test unit".len());
    assert!(parse(&good.replace("my-package", &longest), Some(0)).passed());
    for (text, exit) in [
        (failed.replace("---- one", "---- two"), Some(101)),
        (failed.replacen("failures:", "missing:", 1), Some(101)),
        (failed.replace("---- one", "noise\n---- one"), Some(101)),
        (good.replace("1 passed", "0 passed"), Some(101)),
        (good.replace("target/unit-123)", "target/unit-123"), Some(0)),
        (failed.replace("    one", "    two"), Some(101)),
        (good.replace("target/unit-123)", "other/unit-123)"), Some(0)),
        (good.replace("build-finished", "something"), Some(0)),
        (good.replace("1 test", "2 tests"), Some(0)),
        (good.replace("1 passed", "0 passed"), Some(0)),
        (good.replace("0 ignored", "1 ignored"), Some(0)),
        (good.replace("0 failed", "1 failed"), Some(0)),
        (good.replace("ok.", "FAILED."), Some(0)),
        (good.replace("0 filtered", "1 filtered"), Some(0)),
        (good.replace("0.00s", ""), Some(0)),
        (good.replace("test one", "test fake ... ok\ntest one"), Some(0)),
        // Nothing but the word itself is wrong here.
        (
            good.replace("... ok", "... unknown").replace("1 passed", "0 passed").replace("0 ignored", "1 ignored"),
            Some(0),
        ),
        (good.replace("... ok", "... ok, really"), Some(0)),
        (good.replace("test one", "test "), Some(0)),
        (good.replace("1 test\n", "2 tests\ntest one ... ok\n").replace("1 passed", "2 passed"), Some(0)),
        (good.replace("my-package", &"x".repeat(260)), Some(0)),
        (good.replace("my-package", "two").replace("#two", ""), Some(0)),
        (good.replace("test one", "test one ... test fake"), Some(0)),
        (good.replace("test one", &"x".repeat(2 << 20)), Some(0)),
        (format!("{good}test fake ... ok\n"), Some(0)),
        (format!("{good}{PASS}"), Some(0)),
    ] {
        let report = parse(&text, exit);
        assert!(!report.complete && report.results.is_empty(), "{report:?} {exit:?} {}", text.len());
    }
}

proptest! {
    #[test]
    fn invented_libtest(
        rows in prop::collection::vec((0..3usize, prop_oneof![Just(String::new()), Just("test fake ... ok".into()), ".{1,30}"]), 1..30),
        noise in any::<bool>(),
        size in 1..100usize,
    ) {
        let mut text = ARTIFACT.to_owned();
        let mut expected = Vec::new();
        let mut counts = [0; 3];
        writeln!(text, "running {} test{}", rows.len(), if rows.len() == 1 { "" } else { "s" }).unwrap();
        for (index, (kind, output)) in rows.iter().enumerate() {
            if noise && !output.is_empty() {
                writeln!(text, "{output}").unwrap();
            }
            counts[*kind] += 1;
            let name = format!("suite::test_{index}");
            writeln!(text, "test {name} ... {}", ["ok", "FAILED", "ignored"][*kind]).unwrap();
            expected.push((name, [Passed, Failed, Skipped][*kind]));
        }
        let [passed, failed, ignored] = counts;
        let status = if failed > 0 {
            text.push_str("\nfailures:\n");
            for (name, _) in expected.iter().filter(|(_, outcome)| *outcome == Failed) {
                writeln!(text, "\n---- {name} stdout ----\ntest fake ... ok\n").unwrap();
            }
            text.push_str("\nfailures:\n");
            for (name, _) in expected.iter().filter(|(_, outcome)| *outcome == Failed) {
                writeln!(text, "    {name}").unwrap();
            }
            "FAILED"
        } else {
            "ok"
        };
        writeln!(text, "\ntest result: {status}. {passed} passed; {failed} failed; {ignored} ignored; 0 measured; 0 filtered out; finished in 0.00s").unwrap();
        let mut shown = String::new();
        let input = BufReader::with_capacity(size, text.as_bytes());
        let report = read(None, input, |line| shown.push_str(line), |_| {}).finish(Some(if failed > 0 { 101 } else { 0 }));
        prop_assert_eq!(shown, &text[text.find("     Running").unwrap()..]);
        prop_assert!(noise || report.complete);
        if report.complete {
            prop_assert_eq!(report.passed(), failed == 0 && passed > 0);
            let actual: Vec<_> = report.results.into_iter().map(|case| (case.name, case.outcome)).collect();
            prop_assert_eq!(actual, expected);
        } else {
            prop_assert!(report.results.is_empty());
        }
    }
}

#[test]
fn a_limit_does_not_stop_the_output() {
    let mut text = format!("{ARTIFACT}running 50001 tests\n");
    for index in 0..50_001 {
        writeln!(text, "test name_{index} ... ok").unwrap();
    }
    text += "test result: ok. 50001 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s\n";
    let report = parse(&text, Some(0));
    assert!(!report.complete && report.lacks_room && report.unchecked.len() == 1);
    let short = text.replace("50001", "50000").replace("test name_50000 ... ok\n", "");
    let report = parse(&short, Some(0));
    assert!(report.complete && !report.lacks_room && report.results.len() == 50_000);
    let other = ARTIFACT.lines().next().unwrap().replace("unit", "other");
    let custom = format!("{other}\n{short}     Running tests/other.rs (target/other-123)\ncustom output\n");
    let report = parse(&custom, Some(0));
    assert!(!report.complete && !report.lacks_room && report.results.len() == 50_000);
    assert_eq!(report.unchecked, ["my-package · test other"]);

    let mut shown = String::new();
    let long = "x".repeat(1 << 20);
    let report = read(None, format!("{ARTIFACT}{PASS}{long}\nlast line\n").as_bytes(), |line| shown += line, |_| {})
        .finish(Some(0));
    assert!(!report.complete && !report.lacks_room && report.results.is_empty());
    assert!(shown.ends_with("last line\n"));
    // The newline that puts this line over the limit comes in the next read.
    let (heading, rows) = PASS.split_once('\n').unwrap();
    let start = format!("{ARTIFACT}{heading}\n{long}");
    let end = format!("\n{rows}");
    let input = io::Read::chain(start.as_bytes(), end.as_bytes());
    assert!(read(None, input, |_| {}, |_| {}).finish(Some(0)).passed());
    for (length, counted) in [(long.len() - 1, true), (long.len(), false)] {
        let row = format!("test one ... ignored, {}", &long["test one ... ignored, ".len()..length]);
        let block =
            PASS.replace("test one ... ok", &row).replace("1 passed", "0 passed").replace("0 ignored", "1 ignored");
        assert_eq!(parse(&format!("{ARTIFACT}{block}"), Some(0)).complete, counted);
    }
}

#[test]
fn a_library_name_cannot_choose_between_packages() {
    let lib = r#"{"reason":"compiler-artifact","package_id":"path+file:///some#my-package@1.0.0","target":{"kind":["lib"],"name":"unit","doctest":true},"profile":{"test":false},"executable":null}"#;
    let other = lib.replace("my-package", "another");
    let doc = format!("{{\"reason\":\"build-finished\",\"success\":true}}\n   Doc-tests unit\n{PASS}");
    let dependency = other.replace("unit", "dependency");
    assert!(parse(&format!("{lib}\n{dependency}\n{doc}"), Some(0)).passed());
    let report = parse(&format!("{lib}\n{other}\n{doc}"), Some(0));
    assert!(!report.complete && report.results.is_empty());
    assert_eq!(report.unchecked, ["Doc-tests unit"]);
}

#[test]
fn a_failure_can_print_a_whole_run() {
    let printed = format!("     Running tests/inner.rs (target/fake)\n{PASS}");
    let failed = FAIL.replace("why", &printed);
    let report = parse(&format!("{ARTIFACT}{failed}"), Some(101));
    assert!(report.complete, "{report:?}");
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].message, printed.trim_end());
}

/// Its list of failures never comes, so what follows is not a part of that.
#[test]
fn a_program_that_aborts_after_a_failure_does_not_hide_the_next_one() {
    let (artifact, rest) = ARTIFACT.split_once('\n').unwrap();
    let other = artifact.replace("unit", "other");
    let aborted = "running 2 tests\ntest one ... FAILED\ntest two ... error: test failed\n";
    let next = format!("     Running tests/other.rs (target/other-123)\n{PASS}");
    let report = parse(&format!("{artifact}\n{other}\n{rest}{aborted}{next}"), Some(101));
    assert_eq!(report.unchecked, ["my-package · test unit"]);
    assert_eq!(report.results.len(), 1, "{report:?}");
}

#[test]
fn every_program_and_the_documentation_have_to_run() {
    let lib = library();
    let missing = parse(&format!("{lib}{PASS}"), Some(0));
    assert_eq!(missing.unchecked, ["my-package · doc unit"]);
    assert!(!missing.passed());
    let build = lib.split("     Running").next().unwrap();
    let missing = parse(&format!("{build}   Doc-tests unit\n{PASS}"), Some(0));
    assert_eq!(missing.unchecked, ["my-package · lib unit"]);
    assert!(!missing.passed());
    assert!(parse(&format!("{lib}{PASS}   Doc-tests unit\n{PASS}"), Some(0)).passed());
}

#[test]
fn incomplete_input_still_shows_what_could_be_read() {
    let good = format!("{ARTIFACT}{PASS}");
    assert!(parse(&good, Some(0)).passed());

    let broken = [good.as_bytes(), b"\xff\n"].concat();
    let mut shown = String::new();
    let report = read(None, &broken[..], |line| shown += line, |_| {}).finish(Some(0));
    assert!(!report.passed() && report.results.is_empty());
    assert!(shown.ends_with("\u{fffd}\n"));
    let cut = [good.as_bytes(), b"partial \xc3"].concat();
    let report = read(None, &cut[..], |line| shown += line, |_| {}).finish(Some(0));
    assert!(!report.complete && shown.ends_with("partial \u{fffd}"));

    struct Broken;
    impl io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("pipe broke"))
        }
    }
    let input = io::Read::chain(good.as_bytes(), BufReader::new(Broken));
    let report = read(None, input, |_| {}, |_| {}).finish(Some(0));
    assert!(!report.complete && report.results.is_empty());
}

#[test]
fn an_oversized_report_cannot_pass_even_with_a_good_summary() {
    let (artifact, running) = ARTIFACT.split_once("     Running").unwrap();
    let mut text = artifact.to_owned();
    let first = artifact.lines().next().unwrap();
    let padding = (16 << 20) - (first.len() + 1 + "     Running".len() + running.len() + PASS.len());
    for _ in 0..padding / 1024 {
        text.push_str(&" ".repeat(1023));
        text.push('\n');
    }
    if !padding.is_multiple_of(1024) {
        text.push_str(&" ".repeat(padding % 1024 - 1));
        text.push('\n');
    }
    text += "     Running";
    text += running;
    text += PASS;
    let report = parse(&text, Some(0));
    assert!(report.passed() && !report.lacks_room);
    text.push('\n');
    let report = parse(&text, Some(0));
    assert!(!report.passed() && report.lacks_room);
}

#[test]
fn warnings_about_slow_tests_are_not_results() {
    let text = format!(
        "{ARTIFACT}running 3 tests
test quick ... ok
test slow has been running for over 60 seconds
test other has been running for over 60 seconds
test other ... ok
test slow - should panic ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 61.00s
"
    );
    let mut shown = String::new();
    let report = read(None, text.as_bytes(), |line| shown += line, |_| {}).finish(Some(0));
    assert!(report.passed(), "{report:?}");
    assert!(shown.contains("test slow has been running for over 60 seconds\n"));
    let names: Vec<_> = report.results.iter().map(|case| case.name.as_str()).collect();
    assert_eq!(names, ["quick", "other", "slow"]);

    for mode in ["compile", "compile fail"] {
        let documentation = text.replace("should panic", mode);
        assert!(parse(&documentation, Some(0)).passed());
    }
}

#[test]
fn failure_headings_must_be_unique() {
    let text = format!(
        "{ARTIFACT}running 2 tests
test one ... FAILED
test two ... FAILED

failures:

---- one stdout ----
first
---- two stdout ----
second

failures:
    one
    two

test result: FAILED. 0 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
"
    );
    let report = parse(&text, Some(101));
    assert!(report.complete);
    assert_eq!(report.results[0].message, "first");
    assert_eq!(report.results[1].message, "second");
    let fake = text.replace("first", "---- two stdout ----\nfirst");
    let report = parse(&fake, Some(101));
    assert!(!report.complete && report.results.is_empty());
}

#[test]
fn a_parenthesis_in_the_source_path_is_not_the_executable() {
    let header = ARTIFACT.replace("one.rs", "api (unix).rs");
    assert!(parse(&format!("{header}{PASS}"), Some(0)).passed());
}

#[test]
fn parentheses_in_the_executable_path_do_not_hide_the_target() {
    for shown in ["/some/target (shared)/unit-123", "target (shared)/unit-123"] {
        let header = ARTIFACT
            .replace("/some/target/", "/some/target (shared)/")
            .replace("one.rs (target/unit-123)", &format!("api (unix).rs ({shown})"));
        assert!(parse(&format!("{header}{PASS}"), Some(0)).passed(), "{shown}");
    }
}

#[test]
fn cargo_shows_the_whole_warning() {
    let folder = empty_folder("cargo-warnings");
    fs::create_dir(folder.join("src")).unwrap();
    fs::write(folder.join("Cargo.toml"), "[workspace]\n[package]\nname='warn'\nedition='2024'\n").unwrap();
    fs::write(folder.join("src/main.rs"), "fn main() { let mut unused = 1; }").unwrap();
    let (_, shown) = run(&folder);
    fs::remove_dir_all(folder.join("target")).unwrap();
    let plain = Command::new("cargo")
        .current_dir(&folder)
        .env("CARGO_TARGET_DIR", folder.join("target"))
        .args(["test", "--workspace", "--no-fail-fast", "--color", "never"])
        .output()
        .unwrap();
    let plain = String::from_utf8(plain.stderr).unwrap();
    let warnings =
        |text: &str| text.lines().filter(|line| line.starts_with("warning:")).map(str::to_owned).collect::<Vec<_>>();
    assert!(plain.contains("generated 2 warnings") && plain.contains("cargo fix"), "{plain}");
    assert_eq!(warnings(&shown), warnings(&plain));
}

#[test]
fn cargo_tells_each_target_in_order_and_captures_test_output() {
    let folder = empty_folder("cargo-news");
    for part in ["src", "tests", ".cargo"] {
        fs::create_dir(folder.join(part)).unwrap();
    }
    fs::write(folder.join("Cargo.toml"), "[workspace]\n[package]\nname='news'\nedition='2024'\n").unwrap();
    fs::write(
        folder.join(".cargo/config.toml"),
        "[term]\nverbose=true\n[env]\nRUST_TEST_NOCAPTURE='1'\nRUST_TEST_THREADS='2'",
    )
    .unwrap();
    fs::write(folder.join("src/lib.rs"), "#[test] fn first() {}").unwrap();
    let last = folder.join("tests/last.rs");
    let (mut interface, end) = support::Interface::with_backend();
    interface.open(&folder, true);
    let mut run = |source: &str| {
        fs::write(&last, source).unwrap();
        interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, TestScope::All))).unwrap();
        let mut shown = String::new();
        let mut news = Vec::new();
        loop {
            match interface.next_news() {
                Event::Tests(items) => news.extend(items),
                Event::Output { text } => {
                    if text.contains("test last ... ok") {
                        assert!(
                            matches!(news.as_slice(), [TestNews::Found(1), TestNews::Result(first), ..] if first.name == "first"),
                            "{shown} {news:?}"
                        );
                    }
                    shown += &text;
                }
                Event::DebugEnded { .. } => break,
                _ => {}
            }
        }
        assert!(!shown.contains("\"reason\":") && !shown.contains("test fake"), "{shown}");
        news
    };
    let fake = r#"#[test] fn last() {
        println!("test fake ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s");
        std::process::exit(0);
    }"#;
    for broken in [fake, "#[test] fn last() { std::process::exit(1); }"] {
        let news = run(broken);
        assert!(
            matches!(news.as_slice(), [TestNews::Found(1), TestNews::Result(first), TestNews::Found(1), TestNews::Result(last)] if first.name == "first" && last.name.is_empty() && last.outcome == NotCounted && last.group == "news · test last"),
            "{news:?}"
        );
    }
    fs::write(folder.join(".cargo/config.toml"), "[term]\nquiet=true").unwrap();
    let news = run("#[test] fn last() {}");
    assert!(
        matches!(news.as_slice(), [TestNews::Found(1), TestNews::Result(_), TestNews::Found(1), TestNews::Result(last), TestNews::End] if last.name == "last"),
        "{news:?}"
    );
    interface.end(end);
}

#[test]
fn child_output_does_not_hide_a_test() {
    let text = PASS.replace("test one", "hello\ntest one");
    assert!(parse(&format!("{ARTIFACT}{text}"), Some(0)).passed());
    for mode in ["compile", "compile fail"] {
        let failed = FAIL.replace("one ...", &format!("one - {mode} ..."));
        let report = parse(&format!("{ARTIFACT}{failed}"), Some(101));
        assert!(report.complete);
        assert_eq!(report.results[0].message, "why");
    }
}

#[test]
fn bad_bytes_or_an_unfinished_line_spoil_only_their_target() {
    let lib = library();
    for broken in [&b"bad \xff\n"[..], b"cut"] {
        let text = [format!("{lib}{PASS}   Doc-tests unit\n{PASS}").as_bytes(), broken].concat();
        let report = read(None, &text[..], |_| {}, |_| {}).finish(Some(0));
        assert!(!report.complete);
        assert_eq!(report.results.len(), 1);
        assert_eq!(report.unchecked, ["my-package · doc unit"]);
    }
}

/// A name in Latin-1 that a build prints says nothing about the tests. If the output ends during the build, nothing is known about them.
#[test]
fn bad_bytes_of_the_build_spoil_nothing_but_its_end_must_come() {
    let good = [b"warning: Ol\xe1\n", format!("{ARTIFACT}{PASS}").as_bytes()].concat();
    let mut shown = String::new();
    assert!(read(None, &good[..], |text| shown += text, |_| {}).finish(Some(0)).passed());
    assert!(shown.starts_with("warning: Ol\u{fffd}\n"), "{shown}");

    let (build, _) = ARTIFACT.split_once("build-finished").unwrap();
    for end in ["", "\n"] {
        let report = parse(&format!("{build}{end}"), Some(0));
        assert!(!report.complete && report.results.is_empty(), "{report:?}");
    }
}

#[test]
fn a_test_name_is_shown_before_the_test_ends() {
    use std::io::Write;
    use std::sync::mpsc;
    // Among the examples of the documentation, a line that starts with `{` has to wait, and no other.
    for before in [ARTIFACT.to_owned(), format!("{}{PASS}   Doc-tests unit\n", library())] {
        let (input, mut output) = io::pipe().unwrap();
        let (send, receive) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            read(None, BufReader::new(input), |text| send.send(text.to_owned()).unwrap(), |_| {}).finish(Some(0))
        });
        write!(output, "{before}running 1 test\ntest one ... ").unwrap();
        let mut shown = String::new();
        while !shown.ends_with("test one ... ") {
            shown += &receive.recv_timeout(PATIENCE).unwrap();
        }
        output.write_all(PASS.split_once(" ... ").unwrap().1.as_bytes()).unwrap();
        drop(output);
        assert!(thread.join().unwrap().passed());
    }
}

#[test]
fn non_json_from_a_macro_stays_visible() {
    let text = format!("{{tokens here}}\n{ARTIFACT}{PASS}");
    let mut shown = String::new();
    let report = read(None, text.as_bytes(), |line| shown += line, |_| {}).finish(Some(0));
    assert!(shown.starts_with("{tokens here}\n") && report.passed(), "{shown}");
}

#[test]
fn json_from_a_macro_stays_visible_among_cargo_records() {
    let printed = "{\"progress\":1}\n{\"reason\":\"progress\"}\n";
    let records = "{\"reason\":\"compiler-message\"}\n{\"reason\":\"build-script-executed\"}\n";
    let text = format!("{records}{printed}{ARTIFACT}{PASS}");
    let mut shown = String::new();
    let report = read(None, text.as_bytes(), |line| shown += line, |_| {}).finish(Some(0));
    assert_eq!(shown, format!("{printed}     Running tests/one.rs (target/unit-123)\n{PASS}"));
    assert!(report.passed());
}

#[test]
fn two_lines_in_latin_1_do_not_hide_results() {
    let lib = library();
    let text = [
        lib.as_bytes(),
        b"running 1 test\nOl\xe1\nOl\xe1\n",
        PASS.split_once('\n').unwrap().1.as_bytes(),
        format!("   Doc-tests unit\n{PASS}").as_bytes(),
    ]
    .concat();
    let report = read(None, &text[..], |_| {}, |_| {}).finish(Some(0));
    assert!(report.passed() && report.results.len() == 2, "{report:?}");
}

fn custom_harness(stop: bool) -> Vec<TestNews> {
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path();
    fs::create_dir(folder.join("tests")).unwrap();
    if stop {
        fs::create_dir(folder.join("src")).unwrap();
        fs::write(folder.join("src/lib.rs"), "#[test] fn first() { panic!(); }").unwrap();
    }
    fs::write(
        folder.join("Cargo.toml"),
        "[workspace]\n[package]\nname='custom'\nedition='2024'\n[[test]]\nname='other'\nharness=false\n",
    )
    .unwrap();
    fs::write(
        folder.join("tests/other.rs"),
        if stop { "fn main() { loop { std::thread::park(); } }" } else { "fn main() {}" },
    )
    .unwrap();
    let (mut interface, end) = support::Interface::with_backend();
    interface.open(folder, true);
    interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, TestScope::All))).unwrap();
    let mut news = Vec::new();
    let mut output = String::new();
    loop {
        match interface.next_news() {
            Event::Tests(items) => {
                assert!(!items.contains(&TestNews::End), "a custom harness left the report incomplete");
                news.extend(items);
                if stop {
                    interface.ask(Request::Debug(DebugRequest::Stop)).unwrap();
                }
            }
            Event::Output { text } => output.push_str(&text),
            Event::DebugEnded { exit } => {
                assert_eq!(exit, (!stop).then_some(0), "{output}");
                break;
            }
            _ => {}
        }
    }
    interface.end(end);
    news
}

#[test]
fn stop_keeps_a_failure_without_reporting_unfinished_targets_or_end() {
    let news = custom_harness(true);
    assert!(
        matches!(news.as_slice(), [TestNews::Found(1), TestNews::Result(first)] if first.outcome == Failed),
        "{news:?}"
    );
}

#[test]
fn a_successful_custom_harness_did_not_fail() {
    let news = custom_harness(false);
    assert!(
        matches!(news.as_slice(), [TestNews::Found(1), TestNews::Result(row)] if row.outcome == NotCounted && row.name.is_empty()),
        "{news:?}"
    );
}

#[test]
fn a_result_joined_to_child_output_cannot_be_replaced_by_a_fake() {
    let text = format!(
        "{ARTIFACT}running 2 tests
test fake ... ok
progresstest actual ... ok
test other ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
"
    );
    let report = parse(&text, Some(0));
    assert!(!report.complete && report.results.is_empty(), "{report:?}");
}

#[test]
fn a_test_printing_failures_does_not_hide_the_rest_of_the_run() {
    let lib = library();
    let noisy = PASS
        .replace("1 test", "2 tests")
        .replace("1 passed", "2 passed")
        .replace("test one", "test quick ... ok\nfailures:\ntest one");
    let report = parse(&format!("{lib}{noisy}   Doc-tests unit\n{PASS}"), Some(0));
    assert!(report.passed() && report.results.len() == 3, "{report:?}");
}

#[test]
fn even_a_failure_full_of_nuls_fits_on_the_pipe() {
    let output = format!("{}\n", "\0".repeat(1_000_000)).repeat(12);
    let text = format!("{ARTIFACT}{}", FAIL.replace("why", &output));
    let mut sent = Vec::new();
    let report = read(
        None,
        text.as_bytes(),
        |_| {},
        |results| {
            let news = results.iter().cloned().map(TestNews::Result).collect();
            protocol::frame::write_frame(&mut sent, &protocol::ToUi::Event(Event::Tests(news))).unwrap();
        },
    )
    .finish(Some(101));
    assert!(report.complete);
    let case = &report.results[0];
    assert_eq!(case.outcome, Failed);
    let half = "\0".repeat(8 << 10);
    assert_eq!(case.message, format!("{half}…{half}"));
    let frame = protocol::frame::read_frame(&mut &sent[..]).unwrap();
    assert_eq!(frame, Some(protocol::ToUi::Event(Event::Tests(vec![TestNews::Result(case.clone())]))));
}

#[test]
fn names_stay_whole_and_long_messages_end_on_a_character_boundary() {
    let name = "x".repeat(4 << 10);
    let long = format!("{name}x");
    assert!(!parse(&format!("{ARTIFACT}{}", PASS.replace("one", &long)), Some(0)).complete);
    let message = "a".repeat(16 << 10);
    let exact = FAIL.replace("why", &message).replace("one", &name);
    assert_eq!(parse(&format!("{ARTIFACT}{exact}"), Some(101)).results[0].message, message);
    let edge = "a".repeat((8 << 10) - 1);
    let split = FAIL.replace("why", &format!("{edge}éé{edge}"));
    assert_eq!(parse(&format!("{ARTIFACT}{split}"), Some(101)).results[0].message, format!("{edge}…{edge}"));
}

#[test]
fn oversized_assertion_lines_do_not_lose_a_failure_or_the_next_target() {
    let lib = library();
    let vector = "123, ".repeat(300_000);
    let failed = FAIL.replace("why", &format!("assertion failed\n left: [{vector}]\nright: [{vector}]"));
    let report = parse(&format!("{lib}{failed}   Doc-tests unit\n{PASS}"), Some(101));
    assert!(report.complete);
    assert_eq!(report.results[0].outcome, Failed);
    assert_eq!(report.results[1].outcome, Passed);
}

#[test]
fn a_rustdoc_diagnostic_can_span_several_reads() {
    let lib = library();
    let json = serde_json::json!({"$message_type":"diagnostic", "message": "a".repeat(100_000), "rendered":"warning: misspelled attribute\n"});
    let ordinary =
        serde_json::json!({"$message_type":"other", "rendered":"not a warning", "text": "b".repeat(100_000)});
    let tests = PASS.replace("test one", &format!("{ordinary}\ntest one"));
    let text = format!("{lib}{PASS}   Doc-tests unit\nmacro output\n{json}\n{tests}");
    let mut shown = String::new();
    let report = read(None, text.as_bytes(), |line| shown += line, |_| {}).finish(Some(0));
    assert!(report.passed() && report.results.len() == 2);
    assert!(shown.ends_with(&format!("   Doc-tests unit\nmacro output\nwarning: misspelled attribute\n{tests}")));
    shown.clear();
    let cut = format!("{text}{{partial");
    let report = read(None, cut.as_bytes(), |line| shown += line, |_| {}).finish(Some(0));
    assert!(!report.complete && shown.ends_with("{partial"));
}

#[test]
fn a_panic_needs_one_file_inside_the_open_folder() {
    let parent = empty_folder("panic-place");
    let root = parent.join("project");
    let member = root.join("member");
    fs::create_dir_all(&member).unwrap();
    let source = member.join("source.rs");
    fs::write(&source, "").unwrap();
    fs::write(parent.join("outside.rs"), "").unwrap();
    let manifest = serde_json::to_string(&member.join("Cargo.toml")).unwrap();
    let header = ARTIFACT.replace("\"profile\"", &format!("\"manifest_path\":{manifest},\"profile\""));
    let place = |location: &str| {
        let output = FAIL.replace("why", &format!("thread 'one' panicked at {location}"));
        read(Some(&root), format!("{header}{output}").as_bytes(), |_| {}, |_| {})
            .finish(Some(101))
            .results
            .remove(0)
            .place
    };
    assert_eq!(place("'bad', source.rs:7:3"), Some((support::text_of(&source), 6)));
    assert_eq!(place("member/source.rs:1:2:"), Some((support::text_of(&source), 0)));
    for name in [
        "../../outside.rs:3:2",
        "member:7:3",
        "source.rs:0:1",
        "source.rs:1:2:\nthread 'other' panicked at source.rs:2:3:",
    ] {
        assert_eq!(place(name), None);
    }
    fs::write(root.join("source.rs"), "").unwrap();
    assert_eq!(place("source.rs:1:2:"), None);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(parent.join("outside.rs"), member.join("link.rs")).unwrap();
        assert_eq!(place("link.rs:1:2:"), None);
    }
}
