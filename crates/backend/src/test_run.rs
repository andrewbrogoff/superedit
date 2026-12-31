//! Runs all tests of the project, with the tool that its language has for that. What the tests print is passed on as it comes.
//!
//! Cargo's results come from `cargo_tests`. The exit code alone cannot tell whether any tests ran.

use crate::cargo_tests;
use crate::environment::{self, Environment, PYTHON};
use crate::tools::{find_on_path, find_or_explain};
use git::{Group, LAST_WORDS, LOOK_AGAIN};
use protocol::{Event, Failure, TestNews, TestOutcome, TestResult, TestRunner, ToUi, ToolCommand, Variables};
use std::io::{BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The tests and all that they have started. Dropping it ends that, and waits until it is told.
pub struct TestRun {
    stop: Arc<AtomicBool>,
    has_ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TestRun {
    /// Starts the tests, and returns the command too, for the user to read. Tells that they have started, what they print, and their end.
    pub fn start(folder: &Path, runner: TestRunner, send: &SyncSender<ToUi>) -> Result<(Self, String), Failure> {
        let (ToolCommand { program, args }, variables) = find_runner(folder, runner)?;
        let shown = [slice::from_ref(&program), &args].concat().join(" ");
        let mut command = Command::new(&program);
        command.args(args).envs(variables).current_dir(folder).stdin(Stdio::null());
        if runner == TestRunner::Cargo {
            // A project can still force its own environment or runner. Only complete libtest reports count.
            command
                .args(["--color", "never", "--message-format=json-render-diagnostics"])
                .env("RUST_TEST_NOCAPTURE", "0")
                .env("CARGO_TERM_VERBOSE", "false")
                .env("CARGO_TERM_QUIET", "false");
        }
        let (group, output) = Group::start(command)
            .map_err(|error| Failure::Failed(format!("{program} could not be started: {error}")))?;
        tell(send, Event::DebugStarted { pid: Some(group.id()) });

        let stop = Arc::<AtomicBool>::default();
        let has_ended = Arc::<AtomicBool>::default();
        let python = (runner == TestRunner::Pytest).then_some(program);
        let (is_stopped, is_over, send) = (Arc::clone(&stop), Arc::clone(&has_ended), send.clone());
        let thread = thread::spawn(move || {
            let forwarding = Arc::new(Mutex::new(Forwarding {
                send: Some(send.clone()),
                ended: None,
                remaining: 1 << 20,
                waited: Duration::ZERO,
            }));
            let to_window = Arc::clone(&forwarding);
            let reader = thread::spawn(move || {
                let forward = |event| to_window.lock().expect(NEVER_POISONED).forward(event);
                if runner == TestRunner::Cargo {
                    let tests = read_cargo(output, forward);
                    (String::new(), Some(tests))
                } else {
                    (pass_on(output, forward), None)
                }
            });
            let exit = wait_for_end(group, &is_stopped);
            let (start, tests) = wait_for_output(&forwarding, &is_stopped, || reader.is_finished())
                .then(|| reader.join().ok())
                .flatten()
                .unwrap_or_default();
            if let Some(tests) = tests
                && exit.is_some()
            {
                let report = tests.finish(exit);
                if report.complete {
                    tell(&send, Event::Tests(vec![TestNews::End]));
                }
                for group in report.unchecked {
                    let result = TestResult {
                        group,
                        name: String::new(),
                        outcome: TestOutcome::NotCounted,
                        message: "Cargo did not give a complete report for this target. See the output.".into(),
                        microseconds: 0,
                        place: None,
                    };
                    tell(&send, Event::Tests(vec![TestNews::Found(1), TestNews::Result(result)]));
                }
            }
            if let Some(python) = python
                && lacks_pytest(&start)
            {
                let text = format!(
                    "\npytest is missing in the Python that was used, {python}.\n\
                     Install pytest there, or in a Python environment\n\
                     with the name .venv in the open folder.\n"
                );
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

impl Drop for TestRun {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        // It fails only if the thread has panicked, and then there is nothing left to stop.
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

/// The whole command, and what it gets besides the variables of superedit itself.
fn find_runner(folder: &Path, runner: TestRunner) -> Result<(ToolCommand, Variables), Failure> {
    let (mut tool, args, variables): (_, &[&str], _) = match runner {
        TestRunner::Cargo => {
            let hint = "It comes with Rust, see https://rustup.rs";
            let cargo = find_or_explain("cargo", &[], hint)?;
            // Cargo would look for one further up, and run the tests of a project that is not open.
            if !folder.join("Cargo.toml").is_file() {
                let reason = "the open folder has no Cargo.toml. Open the folder of the Rust project, which has one";
                return Err(Failure::Failed(reason.into()));
            }
            (cargo, &["test", "--workspace", "--no-fail-fast"], Variables::default())
        }
        TestRunner::Node => {
            let hint = "It is part of Node.js, see https://nodejs.org";
            (find_or_explain("node", &[], hint)?, &["--test"], Variables::default())
        }
        TestRunner::Pytest => {
            let Environment { interpreter, variables, .. } = environment::python(folder)?;
            // The user's setting for Python is about the debugger, and names a whole command for that.
            let program = interpreter.map_or_else(|| find_on_path(PYTHON), Ok)?;
            (ToolCommand { program, args: Vec::new() }, &["-m", "pytest"], variables)
        }
    };
    tool.args.extend(args.iter().map(|arg| String::from(*arg)));
    Ok((tool, variables))
}

fn tell(send: &SyncSender<ToUi>, event: Event) {
    // It fails only while the backend ends.
    let _ = send.send(ToUi::Event(event));
}

/// Waits until the tests have ended or are to be stopped, and ends what is left of them. Returns their exit code. If they were stopped,
/// there is none.
fn wait_for_end(mut group: Group, is_stopped: &AtomicBool) -> Option<i32> {
    while !is_stopped.load(SeqCst) {
        if let Some(status) = group.first_has_ended().transpose() {
            // What the tests have left running would be in the way of the next run, and nobody could stop it any more.
            group.kill();
            return status.ok()?.code();
        }
        thread::sleep(LOOK_AGAIN);
    }
    group.end();
    None
}

const NEVER_POISONED: &str = "no code panics while holding this lock";

/// The same lock covers sending and giving up on the pipe, so the end cannot overtake a send.
struct Forwarding {
    send: Option<SyncSender<ToUi>>,
    ended: Option<Instant>,
    remaining: usize,
    waited: Duration,
}

impl Forwarding {
    fn forward(&mut self, event: Event) {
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
fn wait_for_output(forwarding: &Mutex<Forwarding>, stopped: &AtomicBool, finished: impl Fn() -> bool) -> bool {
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

fn read_cargo(output: impl Read, forward: impl Fn(Event)) -> cargo_tests::CargoTests {
    cargo_tests::read(
        BufReader::new(output),
        |line| forward(Event::Output { text: line.into() }),
        |results| {
            for cases in results.chunks(cargo_tests::BATCH) {
                let mut news = vec![TestNews::Found(cases.len() as u32)];
                news.extend(cases.iter().cloned().map(TestNews::Result));
                forward(Event::Tests(news));
            }
        },
    )
}

/// Forward everything, but only a complete short message can tell us that pytest is missing.
fn pass_on(output: impl Read, forward: impl Fn(Event)) -> String {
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

/// Whether this is what a Python without pytest says, a single line: `/usr/bin/python3: No module named pytest`.
fn lacks_pytest(said: &str) -> bool {
    said.lines().count() == 1 && said.trim_end().ends_with(": No module named pytest")
}
