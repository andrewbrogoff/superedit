//! Reads the one pipe for both streams of `cargo test --workspace --no-fail-fast --color never --message-format=json-render-diagnostics`.
//! Cargo names the executables in JSON. Stable libtest speaks only to people, so check a whole target before counting it.
//! A custom harness that gives the same complete report is taken at its word too.

use protocol::line::{Line, read_line};
use protocol::{TestOutcome, TestResult};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::str::Lines;

const MAX_LINE: usize = 1 << 20;
const MAX_NAME: usize = protocol::LONGEST_CARGO_NAME;
const MAX_MESSAGE: usize = 16 << 10;
const MAX_GROUP: usize = 256;
/// The window keeps what it is told, so no more tests are counted than this.
const MAX_TESTS: usize = 50_000;
/// The same for all that is read to count them.
const MAX_BYTES: usize = 16 << 20;
pub(super) const BATCH: usize = 400;
// JSON can escape each byte as six. Leave room for the ellipsis, field names and envelope too.
const _: () = assert!(BATCH * (6 * (MAX_GROUP + 2 * MAX_NAME + MAX_MESSAGE + 3) + 256) <= protocol::MAX_MESSAGE_BYTES);

/// The part that could be checked, even if another target used a different harness.
#[derive(Debug, Default)]
pub struct Report {
    /// Tests with a matching summary.
    pub results: Vec<TestResult>,
    /// Targets without a reliable count.
    pub unchecked: Vec<String>,
    /// The whole run, including the exit status, agrees with the results.
    pub complete: bool,
    /// There was more to count than fits. Whatever did not is unchecked.
    pub lacks_room: bool,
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
    folder: Option<PathBuf>,
    manifests: HashMap<String, PathBuf>,
    built: Option<bool>,
    programs: BTreeMap<String, (PathBuf, String)>,
    docs: HashMap<String, Option<String>>,
    expected_docs: BTreeSet<String>,
    current: Option<Target>,
    bytes: usize,
    cut: bool,
    filtered: bool,
}

struct Target {
    group: String,
    documentation: bool,
    filtered: bool,
    failed: bool,
    in_failure: bool,
    text: String,
}

/// With an open folder, also looks for the source of each panic inside it.
/// Shows ordinary output and rendered compiler messages as they arrive. Keeps at most one target's raw report.
/// Build records need whole lines, but once tests run even a partial line can name a hanging test.
/// Each target stands on its own. Only [`CargoTests::finish`] can confirm the whole run.
pub fn read(
    folder: Option<&Path>,
    input: impl BufRead,
    show: impl FnMut(&str),
    completed: impl FnMut(&[TestResult]),
) -> CargoTests {
    read_with_filter(folder, false, input, show, completed)
}

/// Only a selection is allowed to leave some tests out of a target.
pub fn read_with_filter(
    folder: Option<&Path>,
    filtered: bool,
    mut input: impl BufRead,
    mut show: impl FnMut(&str),
    mut completed: impl FnMut(&[TestResult]),
) -> CargoTests {
    let mut tests = CargoTests { filtered, folder: folder.map(Path::to_owned), ..Default::default() };
    while tests.built.is_none() {
        let bytes = match read_line(&mut input, MAX_LINE) {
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
        if text.starts_with('{')
            && let Ok(value) = serde_json::from_str::<Value>(&text)
        {
            match value["reason"].as_str() {
                Some("compiler-artifact") => {
                    if tests.reserve(bytes.len()) && tests.artifact(&value).is_none() {
                        tests.cut = true;
                    }
                }
                Some("build-finished") => tests.built = value["success"].as_bool(),
                Some("build-script-executed" | "compiler-message") => {}
                _ => show(&text),
            }
        } else {
            show(&text);
        }
    }
    let mut line = Vec::new();
    let mut output = Vec::new();
    // We hold back this many bytes until we know whether the line is a rustdoc diagnostic.
    let mut held = 0;
    let read = crate::test_run::pieces(input, |bytes| {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let counting = tests.built == Some(true) && tests.reserve(part.len());
            if line.len() <= MAX_LINE {
                line.extend_from_slice(part);
            }
            let whole = part.ends_with(b"\n");
            // Only a possible rustdoc diagnostic has to wait for the rest of the line.
            if line.starts_with(b"{")
                && line.len() <= MAX_LINE
                && tests.current.as_ref().is_some_and(|target| target.documentation)
            {
                if !whole {
                    held = line.len();
                    continue;
                }
                if let Ok(value) = serde_json::from_slice::<Value>(&line)
                    && value["$message_type"] == "diagnostic"
                    && let Some(rendered) = value["rendered"].as_str()
                {
                    output.extend_from_slice(rendered.as_bytes());
                    held = 0;
                    line.clear();
                    continue;
                }
            }
            output.extend_from_slice(&line[..held]);
            held = 0;
            output.extend_from_slice(part);
            if whole {
                if counting && line.len() <= MAX_LINE {
                    tests.line(&String::from_utf8_lossy(&line), &mut completed);
                }
                line.clear();
            }
        }
        if !output.is_empty() {
            show(&String::from_utf8_lossy(&output));
            output.clear();
        }
    });
    if held != 0 {
        show(&String::from_utf8_lossy(&line));
    }
    if read.is_err() || !line.is_empty() || tests.cut {
        tests.cut = true;
        if let Some(target) = tests.current.take() {
            tests.report.unchecked.push(target.group);
        }
    }
    tests.end_target(&mut completed);
    tests
}

impl CargoTests {
    // Includes all artifacts, headings and test output, even for thousands of tiny targets.
    fn reserve(&mut self, count: usize) -> bool {
        self.bytes = self.bytes.saturating_add(count);
        self.report.lacks_room |= self.bytes > MAX_BYTES;
        self.cut |= self.report.lacks_room;
        !self.cut
    }

    fn artifact(&mut self, value: &Value) -> Option<()> {
        let target = &value["target"];
        let name = target["name"].as_str()?;
        let kind = target["kind"][0].as_str()?;
        let kind = if kind.ends_with("lib") || kind == "proc-macro" { "lib" } else { kind };
        let package = protocol::cargo_package(value["package_id"].as_str()?)?;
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
            let group = format!("{package} · {kind} {name}");
            if let Some(file) = value["manifest_path"].as_str() {
                self.manifests.insert(group.clone(), file.into());
            }
            let program = (path.into(), group);
            if self.programs.insert(file.into(), program).is_some() {
                return None;
            }
        }
        Some(())
    }

    fn line(&mut self, text: &str, completed: &mut impl FnMut(&[TestResult])) {
        let line = text.trim_end();
        // A test can itself have run Cargo. Ignore its headings until the FAILED summary.
        if let Some(target) = &mut self.current {
            if line.starts_with("test ") && line.ends_with(" ... FAILED") {
                target.failed = true;
            }
            if target.failed && line == "failures:" {
                target.in_failure = true;
            }
            if target.in_failure {
                target.in_failure = !line.starts_with("test result: FAILED.");
                target.failed = target.in_failure;
                target.text.push_str(text);
                return;
            }
        }
        let doc = line.strip_prefix("   Doc-tests ");
        let group = if let Some(name) = doc {
            self.expected_docs.remove(name);
            self.docs.remove(name).flatten()
        } else if let Some(heading) = line.strip_prefix("     Running ") {
            self.running(heading)
        } else {
            if let Some(target) = &mut self.current {
                target.text.push_str(text);
            }
            return;
        };
        self.end_target(completed);
        if let Some(group) = group {
            self.current = Some(Target {
                group,
                documentation: doc.is_some(),
                filtered: self.filtered,
                failed: false,
                in_failure: false,
                text: String::new(),
            });
        } else {
            self.report.unchecked.push(line.trim_start().into());
        }
    }

    fn running(&mut self, heading: &str) -> Option<String> {
        let heading = heading.strip_suffix(')')?;
        // Both the source and the executable can have parentheses in their paths.
        heading.match_indices(" (").find_map(|(start, separator)| {
            let path = Path::new(&heading[start + separator.len()..]);
            let file = path.file_name()?.to_str()?;
            let (program, _) = self.programs.get(file)?;
            if !program.ends_with(path) {
                return None;
            }
            self.programs.remove(file).map(|(_, group)| group)
        })
    }

    fn end_target(&mut self, completed: &mut impl FnMut(&[TestResult])) {
        let Some(target) = self.current.take() else { return };
        let start = self.report.results.len();
        if target.parse(&mut self.report).is_some() {
            let results = &mut self.report.results[start..];
            for result in results.iter_mut() {
                if result.outcome == TestOutcome::Failed {
                    result.place = panic_place(
                        &result.message,
                        self.folder.as_deref(),
                        self.manifests.get(&target.group).map(PathBuf::as_path),
                    );
                }
                let message = &mut result.message;
                if message.len() > MAX_MESSAGE {
                    // Libtest puts the panic after the test's own output.
                    let first = message.floor_char_boundary(MAX_MESSAGE / 2);
                    let last = message.ceil_char_boundary(message.len() - MAX_MESSAGE / 2);
                    *message = format!("{}…{}", &message[..first], &message[last..]);
                }
            }
            completed(results);
            self.report.complete = true;
        } else {
            self.report.results.truncate(start);
            self.report.unchecked.push(target.group);
        }
    }

    /// A target filter excludes doc tests. Check the exit against the whole workspace before counting the selection.
    pub(super) fn selected(mut self, exit: Option<i32>, group: &str, names: Option<&[String]>) -> Report {
        self.expected_docs.clear();
        let mut report = self.finish(exit);
        let mut wanted: HashSet<_> = names.unwrap_or_default().iter().map(String::as_str).collect();
        report.results.retain(|result| {
            if protocol::cargo_group(&result.group) != group {
                return false;
            }
            let requested = names.is_none() || wanted.remove(result.name.as_str());
            report.complete &= requested;
            requested
        });
        report
    }

    /// Even if another target aborted, keep each target that gave a complete report.
    pub fn finish(mut self, exit: Option<i32>) -> Report {
        let report = &mut self.report;
        if self.built == Some(true) {
            report.unchecked.extend(self.programs.into_values().map(|(_, group)| group));
            for name in self.expected_docs {
                report.unchecked.push(self.docs.remove(&name).flatten().unwrap_or(name));
            }
        }
        let failed = report.results.iter().any(|case| case.outcome == TestOutcome::Failed);
        report.complete &= !self.cut && report.unchecked.is_empty() && exit == Some(if failed { 101 } else { 0 });
        self.report
    }
}

impl Target {
    fn parse(&self, report: &mut Report) -> Option<()> {
        let mut lines = self.text.lines();
        let mut names = HashSet::new();
        let mut line = if self.documentation {
            lines.find(|line| line.starts_with("running "))?
        } else {
            lines.find(|line| !line.is_empty())?
        };
        loop {
            self.batch(line, &mut lines, report, &mut names)?;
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
        report: &mut Report,
        names: &mut HashSet<&'a str>,
    ) -> Option<()> {
        let results = &mut report.results;
        let count = match line {
            "running 1 test" => 1,
            _ => line.strip_prefix("running ")?.strip_suffix(" tests")?.parse::<usize>().ok()?,
        };
        let mut passed = 0;
        let mut ignored = 0;
        let mut failures = HashMap::new();
        for _ in 0..count {
            // Slow-test warnings and output from child processes can fall between the rows.
            let row = lines
                .by_ref()
                .take_while(|line| failures.is_empty() || *line != "failures:")
                .find(|line| line.contains("test ") && line.contains(" ... "))?;
            // Output without a newline can hide the real row behind a fake one.
            let (name, state) = row.strip_prefix("test ")?.split_once(" ... ")?;
            // Warnings and failure headings omit the mode printed on the result line.
            let name = match name.rsplit_once(" - ") {
                Some((name, "should panic" | "compile" | "compile fail")) => name,
                _ => name,
            };
            if name.is_empty() || name.len() > MAX_NAME || !names.insert(name) || self.group.len() > MAX_GROUP {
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
            if results.len() == MAX_TESTS {
                report.lacks_room = true;
                return None;
            }
            results.push(TestResult {
                group: self.group.clone(),
                name: name.into(),
                name_repaired: false,
                is_suite: false,
                around: Vec::new(),
                outcome,
                microseconds: 0,
                message: state.strip_prefix("ignored, ").unwrap_or_default().into(),
                place: None,
            });
        }
        let failed = failures.len();
        let status = if failed == 0 {
            "ok"
        } else {
            failure_messages(lines, results, failures)?;
            "FAILED"
        };
        let summary =
            format!("test result: {status}. {passed} passed; {failed} failed; {ignored} ignored; 0 measured; ");
        let rest = lines.find(|line| !line.is_empty())?.strip_prefix(&summary)?;
        let (left_out, time) = rest.split_once(" filtered out; finished in ")?;
        if !self.filtered && left_out != "0" || !left_out.bytes().all(|b| b.is_ascii_digit()) || left_out.is_empty() {
            return None;
        }
        let duration = time.strip_suffix('s')?;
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
    let mut headings = HashSet::new();
    let mut current: Option<usize> = None;
    for line in lines.by_ref() {
        if line == "failures:" {
            break;
        }
        if let Some(name) = line.strip_prefix("---- ").and_then(|text| text.strip_suffix(" stdout ----")) {
            if !headings.insert(name) {
                return None;
            }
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

/// Rust has printed paths relative to both the package and the workspace. A test can print a path of its own, too.
fn panic_place(message: &str, folder: Option<&Path>, manifest: Option<&Path>) -> Option<(String, u32)> {
    let mut panics = message.lines().filter_map(|line| line.strip_prefix("thread '")?.split_once(" panicked at "));
    let (_, location) = panics.next()?;
    if panics.next().is_some() {
        return None;
    }
    let location = location.rsplit_once("', ").map_or(location, |(_, location)| location);
    let (path, column) = location.trim_end_matches(':').rsplit_once(':')?;
    column.parse::<u32>().ok()?;
    let (path, line) = path.rsplit_once(':')?;
    let line = line.parse::<u32>().ok()?.checked_sub(1)?;
    let path = Path::new(path);
    if !path.components().all(|part| matches!(part, std::path::Component::Normal(_))) {
        return None;
    }
    let folder = folder?;
    let root = folder.canonicalize().ok()?;
    let package = manifest?.parent()?.canonicalize().ok()?;
    if !package.starts_with(&root) {
        return None;
    }
    let mut found = None;
    for base in package.ancestors() {
        let candidate = base.join(path);
        if !candidate.starts_with(&root) {
            continue;
        }
        let Ok(file) = candidate.canonicalize() else { continue };
        file.strip_prefix(&root).ok()?;
        if !file.is_file() || found.as_ref().is_some_and(|other| other != &file) {
            return None;
        }
        found = Some(file);
    }
    let path = folder.join(found?.strip_prefix(root).ok()?).into_os_string().into_string().ok()?;
    (path.len() <= MAX_NAME).then_some((path, line))
}
