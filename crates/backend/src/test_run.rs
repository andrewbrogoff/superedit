//! Runs all tests of the project, with the tool that its language has for that. What the tests print is passed on as it comes.
//!
//! Cargo's results come from `cargo_tests`. The exit code alone cannot tell whether any tests ran.

use crate::cargo_tests;
use crate::environment::{self, Chosen, Environment, PYTHON};
use crate::tools::{find_on_path, find_or_explain};
use git::{Group, LAST_WORDS, LOOK_AGAIN, wait_until};
use protocol::{Event, Failure, TestNews, TestOutcome, TestResult, TestRunner, ToUi, ToolCommand, Variables};
use std::io::{BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::SyncSender;
use std::thread::{self, JoinHandle};

/// The tests and all that they have started. Dropping it ends that, and waits until it is told.
pub struct TestRun {
    stop: Arc<AtomicBool>,
    has_ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TestRun {
    /// Starts the tests, and returns the command too, for the user to read. Tells that they have started, what they print, and their end.
    pub fn start(
        folder: &Path,
        runner: TestRunner,
        chosen: &Chosen,
        send: &SyncSender<ToUi>,
    ) -> Result<(Self, String), Failure> {
        let (ToolCommand { program, args }, variables) = find_runner(folder, runner, chosen)?;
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
            let (output_send, output_is_over) = (send.clone(), Arc::clone(&is_over));
            let reader = thread::spawn(move || {
                if runner == TestRunner::Cargo {
                    let tests = read_cargo(output, &output_send, &output_is_over);
                    (String::new(), Some(tests))
                } else {
                    (pass_on(output, &output_send, &output_is_over), None)
                }
            });
            let exit = wait_for_end(group, &is_stopped);
            // A program that has left the group can hold the output open for ever.
            let (start, tests) = wait_until(LAST_WORDS, || reader.is_finished())
                .then(|| reader.join().ok())
                .flatten()
                .unwrap_or_default();
            is_over.store(true, SeqCst);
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
                     Install pytest there, or choose a Python environment\n\
                     that has it: click Python in the bar on top.\n"
                );
                tell(&send, Event::Output { text });
            }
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
fn find_runner(folder: &Path, runner: TestRunner, chosen: &Chosen) -> Result<(ToolCommand, Variables), Failure> {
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
            let Environment { interpreter, variables, .. } = environment::python(folder, chosen)?;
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

fn read_cargo(output: impl Read, send: &SyncSender<ToUi>, is_over: &AtomicBool) -> cargo_tests::CargoTests {
    let forward = |event| {
        if !is_over.load(SeqCst) {
            tell(send, event);
        }
    };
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

/// Sends what is printed until the end of it, and nothing after the end was told. Returns the first piece.
fn pass_on(output: impl Read, send: &SyncSender<ToUi>, is_over: &AtomicBool) -> String {
    let mut start = String::new();
    let _ = pieces(output, |bytes| {
        let text = String::from_utf8_lossy(bytes).into_owned();
        if start.is_empty() {
            start.clone_from(&text);
        }
        if !is_over.load(SeqCst) {
            tell(send, Event::Output { text });
        }
    });
    start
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
