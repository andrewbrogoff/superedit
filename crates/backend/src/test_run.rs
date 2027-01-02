//! Runs the tests of the project, with the tool that its language has for that: all of them, or a part. What the tests
//! print is passed on as it comes.
//!
//! Pytest and Node give their results to `test_report`. For Cargo `cargo_tests` reads them from the output.
//! Each tool can exit with 0 when no test ran.

use crate::cargo_tests;
use crate::environment::{self, Environment, PYTHON};
use crate::test_report::{LOAD_PLUGIN, TestReport};
use crate::tools::{find_on_path, find_or_explain};
use crate::walk::file_in;
use git::{Group, LAST_WORDS, LOOK_AGAIN};
use ignore::WalkBuilder;
use protocol::{
    Dialect, Event, Failure, TestNews, TestOutcome, TestResult, TestRunner, TestScope, ToUi, ToolCommand, Variables,
    is_node_test,
};
use std::io::{BufReader, Cursor, Read};
use std::path::{Component, Path};
use std::process::{Command, ExitStatus, Stdio};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How long results are collected before they are passed on. The window is drawn again each time.
const PAUSE: Duration = Duration::from_millis(60);

const TOO_LONG: &str = "The names are too long for one command. Run a smaller selection or all tests.";

/// The tests, or a program without a debugger, and all that they have started. Dropping it ends that, and waits until it is told.
pub struct Run {
    pub stop: Arc<AtomicBool>,
    pub has_ended: Arc<AtomicBool>,
    pub thread: Option<JoinHandle<()>>,
}

impl Run {
    /// Starts the tests, and returns the command too, for the user to read. Tells that they have started, what they print, what becomes of
    /// each if that is known, and their end.
    pub fn start_tests(
        folder: &Path,
        runner: TestRunner,
        scope: &TestScope,
        python: Option<&str>,
        cancelled: &dyn Fn() -> bool,
        send: &SyncSender<ToUi>,
    ) -> Result<(Self, String), Failure> {
        let (mut tool, variables) = find_runner(folder, runner, scope, python)?;
        let mut skipped = None;
        let (reporter, patterns) = if runner == TestRunner::Node {
            let runs_types = || environment::node_runs_typescript(folder, &tool, cancelled, &|event| tell(send, event));
            match scope {
                TestScope::File(path) | TestScope::Named { path, .. } if is_typed(path) => runs_types()?,
                // The user's own options can make each start of Node do something, so it is only asked if it matters.
                TestScope::All if has_typed_tests(folder, cancelled) => skipped = runs_types().err(),
                _ => {}
            }
            let reporter =
                environment::node_reporter(folder, &tool, !matches!(scope, TestScope::All), cancelled, &|event| {
                    tell(send, event)
                });
            tool.args.push("--test".into());
            reporter
        } else {
            (None, false)
        };
        let ToolCommand { program, args } = tool;
        let mut shown = [slice::from_ref(&program), &args].concat().join(" ");
        let mut command = Command::new(&program);
        command.args(args).envs(variables).current_dir(folder).stdin(Stdio::null());
        let report = (runner == TestRunner::Pytest || reporter.is_some())
            .then(|| TestReport::new(reporter.map(|usual| (&mut command, usual))))
            .transpose()?;
        if let Some(report) = &report
            && runner == TestRunner::Pytest
        {
            command.args(LOAD_PLUGIN).envs([report.python_path()]);
        }
        if runner == TestRunner::Cargo {
            // A project can still force its own environment or runner. Only complete libtest reports count.
            command
                .args(["--color", "never", "--message-format=json-render-diagnostics"])
                .env("RUST_TEST_NOCAPTURE", "0")
                .env("CARGO_TERM_VERBOSE", "false")
                .env("CARGO_TERM_QUIET", "false");
        }
        let cargo = match scope {
            TestScope::CargoTarget { group, features } => Some((group.clone(), None, features)),
            TestScope::Cargo { group, names, features } => Some((group.clone(), Some(names.clone()), features)),
            _ => None,
        };
        if let Some((group, names, features)) = &cargo {
            let root = if features.is_empty() {
                None
            } else {
                let bytes = crate::files::read_start(&folder.join("Cargo.toml"))
                    .map_err(|error| Failure::Failed(error.to_string()))?;
                let manifest: toml::Table =
                    toml::from_slice(&bytes).map_err(|error| Failure::Failed(error.to_string()))?;
                manifest.get("package").and_then(|p| p.get("name")).and_then(toml::Value::as_str).map(str::to_owned)
            };
            let selection = cargo_selection(group, names.as_deref(), features, root.as_deref(), cfg!(windows))?;
            shown += &format!(" {}", selection.join(" "));
            command.args(selection);
        }
        let cargo = cargo.map(|(group, names, _)| (group, names));
        if cancelled() {
            return Err(Failure::Stale);
        }
        if runner == TestRunner::Node && *scope != TestScope::All {
            // Behind a file, Node would take the options of the reporter for those of the file.
            let selection = node_selection(folder, scope, reporter.is_some(), patterns)?;
            shown = format!("{shown} {}", selection.join(" "));
            command.args(selection);
        }
        let (group, output) = Group::start(command).map_err(|error| {
            if cargo.is_some() && error.kind() == std::io::ErrorKind::ArgumentListTooLong {
                Failure::Failed(TOO_LONG.into())
            } else {
                Failure::Failed(format!("{program} could not be started: {error}"))
            }
        })?;
        tell(send, Event::DebugStarted { pid: Some(group.id()) });
        if let Some(Failure::Failed(reason)) = skipped {
            tell_uncounted("TypeScript".into(), reason, send);
        }
        // This part is empty. It is there as long as the output is being read, and not while a long report is sorted after that.
        let open: Arc<[u8]> = Arc::new([]);
        let is_open = Arc::downgrade(&open);
        let output = output.chain(Cursor::new(open));

        let stop = Arc::<AtomicBool>::default();
        let has_ended = Arc::<AtomicBool>::default();
        let folder = folder.to_owned();
        let python = (runner == TestRunner::Pytest).then_some(program);
        let (is_stopped, is_over, send) = (Arc::clone(&stop), Arc::clone(&has_ended), send.clone());
        let thread = thread::spawn(move || {
            let all = cargo.is_none();
            let forwarding = Arc::new(Mutex::new(Forwarding::to(send.clone())));
            let to_window = Arc::clone(&forwarding);
            let reader = thread::spawn(move || {
                let forward = |event| to_window.lock().expect(NEVER_POISONED).forward(event);
                if runner == TestRunner::Cargo {
                    let tests = read_cargo(&folder, output, forward, all);
                    (String::new(), Some(tests))
                } else {
                    (pass_on(output, forward), None)
                }
            });
            let (is_running, end) = mpsc::channel();
            let results = report.map(|report| {
                let send = send.clone();
                let stopped = Arc::clone(&is_stopped);
                thread::spawn(move || follow(report, &send, &end, &stopped))
            });
            // What the tests have left running would be in the way of the next run, and nobody could stop it any more.
            let exit = wait_for_end(group, &is_stopped, Group::kill).and_then(|status| status.code());
            drop(is_running);
            // It fails only if the thread has panicked. Then the end of the report is missing, and the window says so.
            let _ = results.map(JoinHandle::join);
            let (start, tests) = wait_for_output(&forwarding, &is_stopped, || is_open.strong_count() == 0)
                .then(|| reader.join().ok())
                .flatten()
                .unwrap_or_default();
            // The window also ignores late news, but Stop must not report unfinished targets as uncounted.
            if let Some(tests) = tests.filter(|_| exit.is_some()) {
                if let Some((group, names)) = cargo {
                    let report = tests.selected(exit, &group, names.as_deref());
                    send_results(&report.results, |event| tell(&send, event));
                    if let Some(names) = names
                        && report.complete
                        && !report.results.is_empty()
                        && names.len() > report.results.len()
                    {
                        tell(&send, Event::Tests(vec![TestNews::Found((names.len() - report.results.len()) as u32)]));
                    }
                    tell_the_end(report, &send);
                } else {
                    tell_the_end(tests.finish(exit), &send);
                }
            }
            if let Some(text) = python.and_then(|python| explain_missing_pytest(&python, &start)) {
                tell(&send, Event::Output { text });
            }
            is_over.store(true, SeqCst);
            tell(&send, Event::DebugEnded { exit });
        });
        Ok((Self { stop, has_ended, thread: Some(thread) }, shown))
    }

    /// Whether they have ended. This is true at the latest when the interface is told.
    pub fn has_ended(&self) -> bool {
        self.has_ended.load(SeqCst)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        // It fails only if the thread has panicked, and then there is nothing left to stop.
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

/// The command before any options for Node, and what it gets besides the variables of superedit itself.
pub fn find_runner(
    folder: &Path,
    runner: TestRunner,
    scope: &TestScope,
    python: Option<&str>,
) -> Result<(ToolCommand, Variables), Failure> {
    if !matches!(
        (runner, scope),
        (_, TestScope::All)
            | (TestRunner::Pytest | TestRunner::Node, TestScope::Named { .. } | TestScope::File(_))
            | (TestRunner::Cargo, TestScope::Cargo { .. } | TestScope::CargoTarget { .. })
    ) {
        return Err(Failure::Failed("the selection does not belong to this test runner".into()));
    }
    let (mut tool, args, variables): (_, &[&str], _) = match runner {
        TestRunner::Cargo => {
            let hint = "It comes with Rust, see https://rustup.rs";
            let cargo = find_or_explain("cargo", &[], hint)?;
            // Cargo would look for one further up, and run the tests of a project that is not open.
            if !folder.join("Cargo.toml").is_file() {
                let reason = "the open folder has no Cargo.toml. Open the folder of the Rust project, which has one";
                return Err(Failure::Failed(reason.into()));
            }
            let args: &[&str] = match scope {
                TestScope::Cargo { features, .. } | TestScope::CargoTarget { features, .. } if !features.is_empty() => {
                    &["test", "--no-fail-fast"]
                }
                _ => &["test", "--workspace", "--no-fail-fast"],
            };
            (cargo, args, Variables::default())
        }
        TestRunner::Node => {
            let hint = "It is part of Node.js, see https://nodejs.org";
            (find_or_explain("node", &[], hint)?, &[], Variables::default())
        }
        TestRunner::Pytest => {
            let Environment { interpreter, variables, .. } = environment::python(folder, python)?;
            // The user's setting for Python is about the debugger, and names a whole command for that.
            let program = interpreter.map_or_else(|| find_on_path(PYTHON), Ok)?;
            let args = ["-m", "pytest"].into_iter().map(String::from).chain(selection(folder, scope)?).collect();
            (ToolCommand { program, args }, &[], variables)
        }
    };
    tool.args.extend(args.iter().map(|arg| String::from(*arg)));
    Ok((tool, variables))
}

/// Cargo accepts globs for targets, and libtest reads options even after a name. Accept only literal names.
pub fn cargo_selection(
    group: &str,
    names: Option<&[String]>,
    features: &[String],
    root: Option<&str>,
    windows: bool,
) -> Result<Vec<String>, Failure> {
    let invalid = || Failure::Failed("Cargo needs a target and exact test names. Run all tests instead.".into());
    let (package, target) = group.split_once(" · ").ok_or_else(invalid)?;
    let mut args = match target.split_once(' ') {
        None if target == "lib" => vec!["--lib".into()],
        Some((kind @ ("test" | "bin" | "example"), name))
            if !matches!(name, "" | "." | "..")
                && !name.starts_with('-')
                && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')) =>
        {
            vec![format!("--{kind}"), name.into()]
        }
        _ => return Err(invalid()),
    };
    let target_len = args.len();
    if !features.is_empty() {
        if package.is_empty() || !package.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-')) {
            return Err(invalid());
        }
        args.push(format!("--package={package}"));
    }
    for value in features {
        if value.contains(char::is_control) {
            return Err(invalid());
        }
        // Cargo resolver 1 reads bare features against the root package, even with --package.
        let mut values = value.split([',', ' ']).filter(|name| !name.is_empty()).peekable();
        if values.peek().is_none() {
            return Err(invalid());
        }
        for name in values {
            let feature =
                if root == Some(package) || name.contains('/') { name.to_owned() } else { format!("{package}/{name}") };
            args.push(format!("--features={feature}"));
        }
    }
    if windows
        && names
            .unwrap_or_default()
            .iter()
            .chain(&args[target_len..])
            .map(|name| name.encode_utf16().count() + 1)
            .sum::<usize>()
            > 32_000
    {
        return Err(Failure::Failed(TOO_LONG.into()));
    }
    let Some(names) = names else { return Ok(args) };
    if names.is_empty()
        || names
            .iter()
            .any(|name| name.is_empty() || name.starts_with(['-', '@']) || name.chars().any(char::is_control))
    {
        return Err(invalid());
    }
    args.extend(["--".into(), "--exact".into()]);
    args.extend_from_slice(names);
    Ok(args)
}

/// How pytest is told to run only a part of the tests, such as `./tests/test_prices.py::test_total`. `None` stands for all of them.
fn selection(folder: &Path, scope: &TestScope) -> Result<Option<String>, Failure> {
    let Some((inside, name)) = file_and_name(folder, scope)? else { return is_read_well(folder).map(|()| None) };
    is_read_well(inside)?;
    if name.is_some_and(|name| name.chars().count() > protocol::LONGEST_PYTEST_NAME) {
        return Err(Failure::Failed("the name of this test is too long to run it alone. Run its file".into()));
    }
    // With the dot, a name that starts with `-` is no option.
    let mut selection = Path::new(".").join(inside).display().to_string();
    if let Some(name) = name {
        selection += "::";
        selection += name;
    }
    Ok(Some(selection))
}

/// The file in the open folder and the name that a part of the tests has. `None` stands for all of them.
fn file_and_name<'scope>(
    folder: &Path,
    scope: &'scope TestScope,
) -> Result<Option<(&'scope Path, Option<&'scope str>)>, Failure> {
    let (path, name) = match scope {
        TestScope::All => return Ok(None),
        TestScope::File(path) => (path, None),
        TestScope::Cargo { .. } | TestScope::CargoTarget { .. } => unreachable!("checked by find_runner"),
        TestScope::Named { path, name } => (path, Some(name.as_str())),
    };
    let is_below = |inside: &&Path| inside.components().all(|part| matches!(part, Component::Normal(_)));
    let Some(inside) = Path::new(path).strip_prefix(folder).ok().filter(is_below) else {
        return Err(Failure::Failed(format!("{path} is not in the open folder")));
    };
    Ok(Some((inside, name)))
}

/// How Node is told the same, such as `--test-name-pattern=^prices total$ ./prices.test.js`. All tests that have this name in the file
/// run, also those further in. The window looks for the one that was meant.
fn node_selection(folder: &Path, scope: &TestScope, has_report: bool, patterns: bool) -> Result<Vec<String>, Failure> {
    let Some((inside, name)) = file_and_name(folder, scope)? else { return Ok(Vec::new()) };
    // Node counts as JavaScript does, where some characters count twice.
    if name.is_some_and(|name| name.encode_utf16().count() > protocol::LONGEST_NODE_NAME) {
        return Err(Failure::Failed("the name of this test is too long to run it alone. Run its file".into()));
    }
    if name.is_some() && !has_report {
        let reason = "superedit can only check the result of a single test with Node 22.15, 23.9 or newer, and without other \
            reporters in NODE_OPTIONS. Run its file";
        return Err(Failure::Failed(reason.into()));
    }
    let path: Vec<_> = inside.iter().map(|part| part.to_string_lossy()).collect();
    let mut path = format!("./{}", path.join("/"));
    if !patterns {
        return Ok(vec![path]);
    }
    // Node takes the path for a pattern. It knows no way to write these two as themselves.
    if let Some(sign) = path.chars().find(|sign| ['{', '\\'].contains(sign)) {
        return Err(Failure::Failed(format!("Node cannot read the {sign} in {path} and could run other tests")));
    }
    path = path.chars().map(|sign| if "*?[(".contains(sign) { format!("[{sign}]") } else { sign.into() }).collect();
    let name = name.map(|name| format!("--test-name-pattern={}", exactly(name)));
    Ok(name.into_iter().chain([path]).collect())
}

/// A regular expression for exactly this name, including any literal ` > `.
fn exactly(name: &str) -> String {
    let mut pattern = String::from("^");
    // JavaScript trims the byte order mark but keeps NEXT LINE, unlike Rust.
    let space = |c: char| match c {
        '\u{feff}' => true,
        '\u{85}' => false,
        _ => c.is_whitespace(),
    };
    for sign in name.trim_matches(space).chars() {
        match sign {
            '\\' | '^' | '$' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' => {
                pattern.extend(['\\', sign])
            }
            // No system lets a zero byte into a command, and a line break would be hard to read there.
            _ if sign.is_control() => pattern += &format!("\\u{:04x}", u32::from(sign)),
            _ => pattern.push(sign),
        }
    }
    pattern + "$"
}

/// In a path pytest takes `::` for the start of a test name and `[` for its parameters.
/// Without a path of ours, pytest takes the one of the open folder.
fn is_read_well(path: &Path) -> Result<(), Failure> {
    let path = path.display().to_string();
    if let Some(sign) = ["[", "::"].into_iter().find(|sign| path.contains(sign)) {
        return Err(Failure::Failed(format!("pytest cannot read the {sign} in {path} and could run other tests")));
    }
    Ok(())
}

pub fn tell(send: &SyncSender<ToUi>, event: Event) {
    // It fails only while the backend ends.
    let _ = send.send(ToUi::Event(event));
}

/// Waits until the first program has ended, and then does `after` with the rest. Returns how it has ended. If it is to be stopped,
/// all of them end, and this returns nothing.
pub fn wait_for_end(mut group: Group, is_stopped: &AtomicBool, after: impl FnOnce(&mut Group)) -> Option<ExitStatus> {
    while !is_stopped.load(SeqCst) {
        if let Some(status) = group.first_has_ended().transpose() {
            after(&mut group);
            return status.ok();
        }
        thread::sleep(LOOK_AGAIN);
    }
    group.end();
    None
}

/// Sends what becomes of the tests, until they have ended and nothing more is written.
fn follow(mut report: TestReport, send: &SyncSender<ToUi>, end: &Receiver<()>, stopped: &AtomicBool) {
    loop {
        // Before reading, or what was written in between would be missed.
        let is_over = end.recv_timeout(PAUSE) == Err(RecvTimeoutError::Disconnected);
        loop {
            let news = report.news();
            // After Stop, Node can report the interrupted worker as a file that failed to load.
            if news.is_empty() || stopped.load(SeqCst) {
                break;
            }
            tell(send, Event::Tests(news));
        }
        if is_over {
            return;
        }
    }
}

pub const NEVER_POISONED: &str = "no code panics while holding this lock";

/// The same lock covers sending and giving up on the pipe, so the end cannot overtake a send.
pub struct Forwarding {
    send: Option<SyncSender<ToUi>>,
    ended: Option<Instant>,
    remaining: usize,
    waited: Duration,
}

impl Forwarding {
    pub fn to(send: SyncSender<ToUi>) -> Self {
        Self { send: Some(send), ended: None, remaining: 1 << 20, waited: Duration::ZERO }
    }

    pub fn forward(&mut self, event: Event) {
        let Some(send) = &self.send else { return };
        if self.ended.is_some()
            && let Event::Output { text } = &event
        {
            // Bound the tail as for terminals. A detached child can still be filling the pipe.
            let Some(left) = self.remaining.checked_sub(text.len()) else {
                self.send = None;
                return;
            };
            self.remaining = left;
        }
        let before = Instant::now();
        tell(send, event);
        if self.ended.is_some() {
            self.waited += before.elapsed();
        }
    }
}

/// A program that has left the group can hold the pipe open for ever, even printing all the while.
pub fn wait_for_output(forwarding: &Mutex<Forwarding>, stopped: &AtomicBool, finished: impl Fn() -> bool) -> bool {
    loop {
        let mut forwarding = forwarding.lock().expect(NEVER_POISONED);
        if forwarding.send.is_none() {
            return false;
        }
        if finished() {
            return true;
        }
        // Cargo can send thousands of short lines at exit. Limit how long they can hold us up, not how many fit.
        let wait = if stopped.load(SeqCst) { Duration::ZERO } else { forwarding.waited.min(Duration::from_secs(10)) };
        let ended = forwarding.ended.get_or_insert_with(Instant::now);
        if ended.elapsed().saturating_sub(wait) >= LAST_WORDS {
            forwarding.send = None;
            return false;
        }
        drop(forwarding);
        thread::sleep(LOOK_AGAIN);
    }
}

/// Passes on what Cargo prints, and what became of the tests of each program as soon as it has ended. How many there are to come is not
/// known before.
fn read_cargo(folder: &Path, output: impl Read, forward: impl Fn(Event), all: bool) -> cargo_tests::CargoTests {
    cargo_tests::read_with_filter(
        Some(folder),
        !all,
        BufReader::new(output),
        |line| forward(Event::Output { text: line.into() }),
        |results| {
            if all {
                send_results(results, &forward);
            }
        },
    )
}

fn send_results(results: &[TestResult], forward: impl Fn(Event)) {
    for cases in results.chunks(cargo_tests::BATCH) {
        let mut news = vec![TestNews::Found(cases.len() as u32)];
        news.extend(cases.iter().cloned().map(TestNews::Result));
        forward(Event::Tests(news));
    }
}

fn is_typed(path: &str) -> bool {
    Dialect::of(path).is_some_and(Dialect::is_typed)
}

/// Whether there are tests in TypeScript. An older Node passes over them without a word. It looks in the same folders as Node, which knows
/// nothing of `.gitignore`.
fn has_typed_tests(folder: &Path, cancelled: &dyn Fn() -> bool) -> bool {
    WalkBuilder::new(folder)
        .standard_filters(false)
        .hidden(true)
        .filter_entry(|entry| entry.file_name() != "node_modules")
        .build()
        .take_while(|_| !cancelled())
        .filter_map(|entry| file_in(folder, &entry.ok()?))
        .any(|path| is_typed(&path) && is_node_test(&path))
}

/// Tells that some tests have no results. Then the run gets no tick.
fn tell_uncounted(group: String, message: String, send: &SyncSender<ToUi>) {
    let result = TestResult {
        group,
        name: String::new(),
        name_repaired: false,
        is_suite: false,
        around: Vec::new(),
        outcome: TestOutcome::NotCounted,
        microseconds: 0,
        message,
        place: None,
    };
    tell(send, Event::Tests(vec![TestNews::Found(1), TestNews::Result(result)]));
}

/// Tells what is only known when Cargo has ended.
fn tell_the_end(report: cargo_tests::Report, send: &SyncSender<ToUi>) {
    for group in report.unchecked {
        tell_uncounted(group, "Nobody knows which tests there were. Look in the output.".into(), send);
    }
    if report.complete {
        tell(send, Event::Tests(vec![TestNews::End]));
    } else if report.lacks_room {
        tell(send, Event::Tests(vec![TestNews::NoRoom]));
    }
}

/// Forward everything, but only a complete short message can tell us that pytest is missing.
pub fn pass_on(output: impl Read, forward: impl Fn(Event)) -> String {
    let mut message = Some(String::new());
    let read = pieces(output, |bytes| {
        let text = String::from_utf8_lossy(bytes).into_owned();
        if let Some(line) = &mut message {
            if text.len() <= 8192 - line.len() {
                line.push_str(&text);
            } else {
                message = None;
            }
        }
        forward(Event::Output { text });
    });
    read.ok().and(message).unwrap_or_default()
}

/// Show even a partial line straight away, but never split a character between pieces.
pub(super) fn pieces(mut output: impl Read, mut take: impl FnMut(&[u8])) -> std::io::Result<()> {
    let mut part = vec![0; 1 << 16];
    let mut kept = 0;
    // It goes on after the end, or a program that was set free would wait at a full pipe.
    loop {
        let count = output.read(&mut part[kept..])?;
        if count == 0 {
            if kept != 0 {
                take(&part[..kept]);
            }
            return Ok(());
        }
        let length = kept + count;
        let read = &part[..length];
        let is_part = |rest: &&[u8]| str::from_utf8(rest).is_err_and(|error| error.error_len().is_none());
        kept = read.utf8_chunks().last().map(|chunk| chunk.invalid()).filter(is_part).map_or(0, <[u8]>::len);
        take(&read[..length - kept]);
        part.copy_within(length - kept..length, 0);
    }
}

/// What the user can do if this is what a Python without pytest says, a single line: `/usr/bin/python3: No module named pytest`.
pub fn explain_missing_pytest(python: &str, said: &str) -> Option<String> {
    let is_missing = said.lines().count() == 1 && said.trim_end().ends_with(": No module named pytest");
    is_missing.then(|| {
        format!(
            "\npytest is missing in the Python that was used:\n{python}\n\
             Install pytest there, or choose a Python environment\n\
             that has it: click Python in the bar on top.\n"
        )
    })
}
