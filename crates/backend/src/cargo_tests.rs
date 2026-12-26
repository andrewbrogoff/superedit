//! Reads the one pipe for both streams of `cargo test --workspace --no-fail-fast --color never --message-format=json`.
//! Cargo names the executables in JSON. Stable libtest speaks only to people, so check a whole target before counting it.

use protocol::line::{Line, read_line};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::str::Lines;

/// What libtest said about a single test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestOutcome {
    /// It ran and passed.
    Passed,
    /// It ran and failed.
    Failed,
    /// It was ignored.
    Skipped,
}

/// Stable libtest gives neither an individual duration nor a reliable location.
#[derive(Debug)]
pub struct TestResult {
    /// Package, kind of target and target name.
    pub group: String,
    /// Name as accepted by libtest.
    pub name: String,
    /// How the test ended.
    pub outcome: TestOutcome,
    /// Stable libtest does not give a time for each test.
    pub microseconds: u64,
    /// What the failed test printed, or why the test was skipped.
    pub message: String,
    /// The file and line are unknown without asking the language server.
    pub place: Option<(String, u32)>,
}

/// The part that could be checked, even if another target used a different harness.
#[derive(Debug, Default)]
pub struct Report {
    /// Tests with a matching summary.
    pub results: Vec<TestResult>,
    /// Targets without a reliable count.
    pub unchecked: Vec<String>,
    /// Cargo said that the build failed.
    pub build_failed: bool,
    /// The whole run, including the exit status, agrees with the results.
    pub complete: bool,
}

impl Report {
    /// Empty runs and runs with only ignored tests never pass.
    pub fn passed(&self) -> bool {
        self.complete
            && self.results.iter().any(|case| case.outcome == TestOutcome::Passed)
            && !self.results.iter().any(|case| case.outcome == TestOutcome::Failed)
    }
}

/// What is known before Cargo exits.
#[derive(Default)]
pub struct CargoTests {
    report: Report,
    built: Option<bool>,
    programs: HashMap<String, (PathBuf, String)>,
    docs: HashMap<String, Option<String>>,
    expected_docs: HashSet<String>,
    current: Option<Target>,
    checked: Vec<String>,
    bytes: usize,
    cut: bool,
}

struct Target {
    group: String,
    documentation: bool,
    in_failure: bool,
    text: String,
}

/// Shows ordinary output and rendered compiler messages as they arrive. Keeps at most one target's raw report.
/// Call [`CargoTests::finish`] after the pipe has closed and Cargo has exited.
pub fn read(mut input: impl BufRead, mut show: impl FnMut(&str)) -> CargoTests {
    let mut tests = CargoTests::default();
    loop {
        let bytes = match read_line(&mut input, 1 << 20) {
            Ok(Some(Line::Whole(bytes))) => bytes,
            Ok(Some(Line::TooLong)) => {
                tests.cut = true;
                show("[Long line omitted]\n");
                continue;
            }
            Ok(None) => break,
            Err(_) => {
                tests.cut = true;
                break;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        if !text.ends_with('\n') || matches!(text, std::borrow::Cow::Owned(_)) {
            tests.cut = true;
        }
        if tests.built.is_none() && text.starts_with('{') {
            let Ok(value) = serde_json::from_str::<Value>(&text) else {
                tests.cut = true;
                continue;
            };
            match value["reason"].as_str() {
                Some("compiler-artifact") => {
                    if tests.reserve(bytes.len()) && tests.artifact(&value).is_none() {
                        tests.cut = true;
                    }
                }
                Some("compiler-message") => {
                    if let Some(rendered) = value["message"]["rendered"].as_str() {
                        show(rendered);
                    }
                }
                Some("build-finished") => tests.built = value["success"].as_bool(),
                _ => {}
            }
        } else {
            show(&text);
            if tests.built == Some(true) && tests.reserve(bytes.len()) {
                tests.line(&text);
            }
        }
    }
    tests
}

impl CargoTests {
    // Includes all artifacts, headings and test output, even for thousands of tiny targets.
    fn reserve(&mut self, count: usize) -> bool {
        self.bytes = self.bytes.saturating_add(count);
        self.cut |= self.bytes > 16 << 20;
        !self.cut
    }

    fn artifact(&mut self, value: &Value) -> Option<()> {
        let target = &value["target"];
        let name = target["name"].as_str()?;
        let kind = target["kind"][0].as_str()?;
        let (path, version) = value["package_id"].as_str()?.rsplit_once('#')?;
        let package = match version.split_once('@') {
            Some((name, _)) => name,
            None => path.rsplit('/').next()?,
        };
        if target["doctest"] == true {
            if value["profile"]["test"] == true {
                self.expected_docs.insert(name.into());
            }
            let group = format!("{package} · doc {name}");
            // Different packages can have the same library name. The heading alone cannot tell them apart.
            let entry = self.docs.entry(name.into()).or_insert_with(|| Some(group.clone()));
            if entry.as_ref() != Some(&group) {
                *entry = None;
            }
        }
        if value["profile"]["test"] == true
            && let Some(path) = value["executable"].as_str()
        {
            let file = Path::new(path).file_name()?.to_str()?;
            let program = (path.into(), format!("{package} · {kind} {name}"));
            if self.programs.insert(file.into(), program).is_some() {
                return None;
            }
        }
        Some(())
    }

    fn line(&mut self, text: &str) {
        let line = text.trim_end();
        // A test can itself have run Cargo and printed its headings.
        if let Some(target) = &mut self.current {
            if line == "failures:" {
                target.in_failure = true;
            }
            if target.in_failure {
                target.in_failure = !line.starts_with("test result: FAILED.");
                target.text.push_str(text);
                return;
            }
        }
        let doc = line.strip_prefix("   Doc-tests ");
        let group = if let Some(name) = doc {
            self.expected_docs.remove(name);
            self.docs.remove(name).flatten()
        } else if let Some(heading) = line.strip_prefix("     Running ") {
            let path = heading.strip_suffix(')').and_then(|heading| heading.split_once(" ("));
            path.and_then(|(_, path)| {
                let path = Path::new(path);
                let file = path.file_name()?.to_str()?;
                let (program, group) = self.programs.remove(file)?;
                program.ends_with(path).then_some(group)
            })
        } else {
            if let Some(target) = &mut self.current {
                target.text.push_str(text);
            }
            return;
        };
        self.end_target();
        if let Some(group) = group {
            self.current = Some(Target { group, documentation: doc.is_some(), in_failure: false, text: String::new() });
        } else {
            self.report.unchecked.push(line.trim_start().into());
        }
    }

    fn end_target(&mut self) {
        let Some(target) = self.current.take() else { return };
        let start = self.report.results.len();
        if target.parse(&mut self.report.results).is_some() {
            self.checked.push(target.group);
        } else {
            self.report.results.truncate(start);
            self.report.unchecked.push(target.group);
        }
    }

    /// A stopped run has no exit code. A contradiction with Cargo cannot be assigned to any one target.
    pub fn finish(mut self, exit: Option<i32>) -> Report {
        self.end_target();
        let report = &mut self.report;
        report.build_failed = self.built == Some(false);
        if self.built == Some(true) {
            report.unchecked.extend(self.programs.into_values().map(|(_, group)| group));
            for name in self.expected_docs {
                report.unchecked.push(self.docs.remove(&name).flatten().unwrap_or(name));
            }
        }
        let failed = report.results.iter().any(|case| case.outcome == TestOutcome::Failed);
        if self.cut || exit != Some(if failed { 101 } else { 0 }) {
            report.unchecked.extend(self.checked);
            report.results.clear();
        } else {
            report.complete = !self.checked.is_empty() && report.unchecked.is_empty();
        }
        self.report
    }
}

impl Target {
    fn parse(&self, results: &mut Vec<TestResult>) -> Option<()> {
        let mut lines = self.text.lines();
        let mut names = HashSet::new();
        let mut line = lines.find(|line| !line.is_empty())?;
        loop {
            self.batch(line, &mut lines, results, &mut names)?;
            let Some(next) = lines.find(|line| !line.is_empty()) else { return Some(()) };
            if self.documentation && next.starts_with("running ") {
                line = next;
                continue;
            }
            return std::iter::once(next)
                .chain(lines)
                .all(|line| {
                    line.is_empty()
                        || line.starts_with("error: ")
                        || line.starts_with("    `")
                        || line.starts_with("all doctests ran in ")
                })
                .then_some(());
        }
    }

    // Rustdoc can put the tests that must fail to compile in a batch of their own.
    fn batch<'a>(
        &self,
        line: &str,
        lines: &mut Lines<'a>,
        results: &mut Vec<TestResult>,
        names: &mut HashSet<&'a str>,
    ) -> Option<()> {
        let count = match line {
            "running 1 test" => 1,
            _ => line.strip_prefix("running ")?.strip_suffix(" tests")?.parse::<usize>().ok()?,
        };
        let mut passed = 0;
        let mut ignored = 0;
        let mut failures = HashMap::new();
        let mut slow = HashSet::new();
        for _ in 0..count {
            let (name, state) = loop {
                let line = lines.next()?.strip_prefix("test ")?;
                if let Some(result) = line.split_once(" ... ") {
                    break result;
                }
                if !slow.insert(line.strip_suffix(" has been running for over 60 seconds")?) {
                    return None;
                }
            };
            // Warnings and failure headings omit the mode printed on the result line.
            let name = match name.rsplit_once(" - ") {
                Some((name, "should panic" | "compile" | "compile fail")) => name,
                _ => name,
            };
            slow.remove(name);
            if name.is_empty() || !names.insert(name) || results.len() == 50_000 || self.group.len() > 256 {
                return None;
            }
            let outcome = match state {
                "ok" => {
                    passed += 1;
                    TestOutcome::Passed
                }
                "FAILED" => {
                    failures.insert(name, results.len());
                    TestOutcome::Failed
                }
                reason if reason == "ignored" || reason.starts_with("ignored, ") => {
                    ignored += 1;
                    TestOutcome::Skipped
                }
                _ => return None,
            };
            results.push(TestResult {
                group: self.group.clone(),
                name: name.into(),
                outcome,
                microseconds: 0,
                message: state.strip_prefix("ignored, ").unwrap_or_default().into(),
                place: None,
            });
        }
        if !slow.is_empty() {
            return None;
        }
        let failed = failures.len();
        let status = if failed == 0 {
            "ok"
        } else {
            failure_messages(lines, results, failures)?;
            "FAILED"
        };
        let summary = format!(
            "test result: {status}. {passed} passed; {failed} failed; {ignored} ignored; 0 measured; 0 filtered out; finished in "
        );
        let duration = lines.find(|line| !line.is_empty())?.strip_prefix(&summary)?.strip_suffix('s')?;
        let (seconds, fraction) = duration.split_once('.')?;
        seconds.parse::<u64>().ok()?;
        fraction.parse::<u32>().ok()?;
        Some(())
    }
}

/// The two "failures:" headings surround the output of the failed tests. Even another libtest can be in there.
fn failure_messages<'a>(
    lines: &mut Lines<'a>,
    results: &mut [TestResult],
    mut failed: HashMap<&'a str, usize>,
) -> Option<()> {
    if lines.find(|line| !line.is_empty())? != "failures:" {
        return None;
    }
    let mut current: Option<usize> = None;
    for line in lines.by_ref() {
        if line == "failures:" {
            break;
        }
        if let Some(name) = line.strip_prefix("---- ").and_then(|text| text.strip_suffix(" stdout ----")) {
            current = Some(*failed.get(name)?);
        } else if let Some(index) = current {
            let message = &mut results[index].message;
            message.push_str(line);
            message.push('\n');
        } else if !line.is_empty() {
            return None;
        }
    }
    for _ in 0..failed.len() {
        let index = failed.remove(lines.next()?.strip_prefix("    ")?)?;
        let message = &mut results[index].message;
        message.truncate(message.trim_end().len());
    }
    Some(())
}
