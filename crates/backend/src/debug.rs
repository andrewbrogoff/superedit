//! Runs the user's program, mostly under a debugger, or the tests of the project, but only one of them at a time.
//!
//! The crate `dap` does the work for a debugged program, `program_run.rs` for one without a debugger, `test_run.rs` for tests, and
//! `debugged_test.rs` for a test under the debugger. This file
//! finds the right debugger for a program, and decides what happens to requests that come before, after and between them.

use crate::debugged_test::DebuggedTest;
use crate::environment::{self, Environment};
use crate::program_run;
use crate::test_run::Run;
use crate::tools::{find_on_path, find_or_explain};
use dap::{Adapter, PYTHON_HINT, Python, Session};
use protocol::{DebugRequest, Dialect, Failure, Response, ToUi, ToolCommand};
use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::sync::mpsc::{Receiver, SyncSender};

pub type Work = Option<(u64, PathBuf, DebugRequest, Option<String>, Weak<()>)>;

enum Running {
    Program(Session),
    Tests(Run),
    /// A program without a debugger.
    Plain(Run),
    DebuggedTest(DebuggedTest),
}

impl Running {
    fn has_ended(&self) -> bool {
        match self {
            Self::Program(session) | Self::DebuggedTest(DebuggedTest { session, .. }) => session.has_ended(),
            Self::Tests(run) | Self::Plain(run) => run.has_ended(),
        }
    }
}

/// The whole life of the debugger's thread. It gets requests with the open folder, only if the user trusts that, and `None` when
/// another folder is opened. It ends when `requests` does. Both that and another folder end what is running.
///
/// A start while something runs is refused, because the user may be in the middle of looking at that one. To start it again, the
/// interface sends `Stop` and then `Launch`, without waiting in between.
pub fn run(requests: Receiver<Work>, send: SyncSender<ToUi>) {
    let mut running: Option<Running> = None;
    for request in requests {
        let Some((id, folder, request, python, wanted)) = request else {
            running = None;
            continue;
        };
        let is_start = matches!(
            request,
            DebugRequest::Launch(_)
                | DebugRequest::Run { .. }
                | DebugRequest::RunTests(..)
                | DebugRequest::DebugTest { .. }
        );
        if is_start && running.as_ref().is_some_and(Running::has_ended) {
            // This waits until the end of the old one is told. Then the start of the new one cannot overtake it.
            running = None;
        }
        let is_unwanted = || wanted.strong_count() == 0;
        let was_stopped = || Err(Failure::Failed("the program was stopped".into()));
        let runs_types = |node: &ToolCommand| {
            let tell = |event| _ = send.send(ToUi::Event(event));
            environment::node_runs_typescript(&folder, node, &is_unwanted, &tell)?;
            if is_unwanted() { was_stopped() } else { Ok(()) } // Asking Node can take a while.
        };
        let result = match (request, &running) {
            (DebugRequest::Stop, _) => {
                running = None;
                Ok(Response::Done)
            }
            // The session answers, also after the end of its program.
            (request, Some(Running::Program(session) | Running::DebuggedTest(DebuggedTest { session, .. }))) => {
                session.request(id, request);
                continue;
            }
            (_, Some(Running::Tests(_))) if is_start => Err(Failure::Failed("the tests are still running".into())),
            (DebugRequest::Launch(_) | DebugRequest::Run { .. }, None) if is_unwanted() => {
                was_stopped().map(|()| Response::Done)
            }
            (_, Some(Running::Plain(_))) if is_start => Err(Failure::Failed("a program is still running".into())),
            (DebugRequest::Run { program, args }, None) => {
                program_run::start(&folder, &program, &args, python.as_deref(), &runs_types, &send).map(|run| {
                    running = Some(Running::Plain(run));
                    Response::Done
                })
            }
            (DebugRequest::RunTests(runner, scope), None) => {
                Run::start_tests(&folder, runner, &scope, python.as_deref(), &is_unwanted, &send).map(
                    |(tests, command)| {
                        running = Some(Running::Tests(tests));
                        Response::TestsStarted { command }
                    },
                )
            }
            (DebugRequest::DebugTest { runner, scope, breakpoints }, None) => {
                match DebuggedTest::start(id, &folder, (runner, &scope), breakpoints, python.as_deref(), &send) {
                    Ok(test) => {
                        running = Some(Running::DebuggedTest(test));
                        continue;
                    }
                    Err(failure) => Err(failure),
                }
            }
            (DebugRequest::Launch(launch), None) => {
                match find_adapter(&folder, &launch.program, python.as_deref(), &runs_types) {
                    Ok(adapter) => {
                        running = Some(Running::Program(Session::launch(id, adapter, launch, send.clone())));
                        continue;
                    }
                    Err(failure) => Err(failure),
                }
            }
            _ => Err(Failure::Failed("no program is being debugged".into())),
        };
        let _ = send.send(ToUi::Response { id, result });
    }
}

/// Chooses the debugger by the ending of the program's name. If it is missing, the failure says how to get it. `runs_types` refuses a Node
/// that cannot run TypeScript.
fn find_adapter(
    folder: &Path,
    program: &str,
    python: Option<&str>,
    runs_types: &dyn Fn(&ToolCommand) -> Result<(), Failure>,
) -> Result<Adapter, Failure> {
    if let Some(dialect) = Dialect::of(program) {
        if !dialect.runs_in_node() {
            return Err(Failure::Failed(NO_TAGS.into()));
        }
        let debugger = find_or_explain("js-debug", &[], JS_DEBUG_HINT)?;
        // js-debug starts this one too. If there is none, it says so itself.
        if dialect.is_typed()
            && let Ok(program) = find_on_path("node")
        {
            runs_types(&ToolCommand { program, args: Vec::new() })?;
        }
        return Ok(Adapter::JsDebug(debugger));
    }
    match Path::new(program).extension().and_then(|ending| ending.to_str()) {
        Some("py") => {
            let debugger = find_debugpy()?;
            let Environment { interpreter, variables, .. } = environment::python(folder, python)?;
            Ok(Adapter::Debugpy(debugger, interpreter.map(|interpreter| Python { interpreter, variables })))
        }
        _ => find_or_explain("lldb-dap", &[], LLDB_HINT).map(Adapter::Lldb),
    }
}

pub const NO_TAGS: &str = "Node cannot run .jsx and .tsx files, because it does not know tags such as <p>. \
    Start the JavaScript file that your build tool makes of it";

pub fn find_debugpy() -> Result<ToolCommand, Failure> {
    find_or_explain(environment::PYTHON, &["-P", "-m", "debugpy.adapter"], PYTHON_HINT)
}

const JS_DEBUG_HINT: &str = "Debugging JavaScript and TypeScript needs Node and js-debug. Get the file js-debug-dap from \
    https://github.com/microsoft/vscode-js-debug/releases, unpack it, and write where it is into .config/superedit/tools.json in \
    your home folder: { \"js-debug\": [\"node\", \"/path/to/js-debug/src/dapDebugServer.js\"] }";

const LLDB_HINT: &str = "It belongs to LLDB, see https://lldb.llvm.org. If it has another name or place, write that into \
    .config/superedit/tools.json in your home folder: { \"lldb-dap\": [\"/path/to/lldb-dap\"] }. \
    On a Mac with Xcode, write { \"lldb-dap\": [\"xcrun\", \"lldb-dap\"] }.";
