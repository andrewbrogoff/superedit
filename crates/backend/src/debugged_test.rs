//! One test of the project under the debugger.
//!
//! The crate `dap` runs the tool for the tests like any other program. That gets the same arguments and variables as in `test_run.rs`, and
//! reports in the same way what became of the test. That the debugger has ended says nothing about it.

use crate::debug;
use crate::test_report::{LOAD_PLUGIN, TestReport};
use crate::test_run::{explain_missing_pytest, find_runner};
use dap::{Adapter, Python, Session};
use protocol::{Event, Failure, Launch, Response, TestRunner, TestScope, ToUi, ToolCommand};
use std::iter;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

pub struct DebuggedTest {
    /// Its answers are those of a program, except for the first one.
    pub session: Session,
    /// It comes last, because it ends when the session is gone.
    _passing_on: PassingOn,
}

/// The thread that adds what became of the test to what the session tells.
struct PassingOn(Option<JoinHandle<()>>);

impl Drop for PassingOn {
    fn drop(&mut self) {
        // It fails only if the thread has panicked, and then nothing more is told.
        let _ = self.0.take().map(JoinHandle::join);
    }
}

impl DebuggedTest {
    /// Starts the tool for the test, and returns at once. Request `id` is answered once it runs, or with the reason why it cannot.
    pub fn start(
        id: u64,
        folder: &Path,
        (runner, scope): (TestRunner, &TestScope),
        breakpoints: Vec<(String, Vec<u32>)>,
        python: Option<&str>,
        send: &SyncSender<ToUi>,
    ) -> Result<Self, Failure> {
        if runner != TestRunner::Pytest {
            return Err(Failure::Failed("only tests of Python can be debugged so far".into()));
        }
        let (ToolCommand { program: interpreter, mut args }, mut variables) =
            find_runner(folder, runner, scope, python)?;
        let debugger = debug::find_debugpy()?;
        let command = format!("{interpreter} {}", args.join(" "));
        let report = TestReport::new(None)?;
        variables.extend([report.python_path(), ("SUPEREDIT_DEBUGS", "1".into())]);
        // Without `-m pytest`, because debugpy wants to know the module itself.
        let args = args.drain(2..).chain(LOAD_PLUGIN.map(String::from)).collect();
        let launch = Launch { program: "pytest".into(), args, cwd: folder.display().to_string(), breakpoints };

        let (session_send, news) = sync_channel(0);
        let (send, python) = (send.clone(), interpreter.clone());
        let passing_on = thread::spawn(move || pass_on(&news, id, &command, &python, report, &send));
        let adapter = Adapter::Debugpy(debugger, Some(Python { interpreter, variables }));
        Ok(Self {
            session: Session::launch(id, adapter, launch, session_send),
            _passing_on: PassingOn(Some(passing_on)),
        })
    }
}

/// Passes on what the session tells until that is gone, and before the end what became of the test.
fn pass_on(
    news: &Receiver<ToUi>,
    launch: u64,
    command: &str,
    python: &str,
    report: TestReport,
    send: &SyncSender<ToUi>,
) {
    // It fails only while the backend ends.
    let tell = |message| drop(send.send(message));
    let (mut first_words, mut report) = (String::new(), Some(report));
    for mut message in news {
        match &mut message {
            ToUi::Response { id, result: Ok(response) } if *id == launch => {
                *response = Response::TestsStarted { command: command.into() };
            }
            // A line can come in parts.
            ToUi::Event(Event::Output { text }) if first_words.len() < 8192 => first_words += text,
            ToUi::Event(Event::DebugEnded { .. }) => {
                // Its folder goes as soon as it is read.
                if let Some(mut report) = report.take() {
                    let results = iter::repeat_with(|| report.news()).take_while(|results| !results.is_empty());
                    results.for_each(|results| tell(ToUi::Event(Event::Tests(results))));
                }
                let missing = explain_missing_pytest(python, &first_words);
                missing.into_iter().for_each(|text| tell(ToUi::Event(Event::Output { text })));
            }
            _ => {}
        }
        tell(message);
    }
}
