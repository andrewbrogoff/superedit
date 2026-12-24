//! Runs the user's program under a debugger, one program at a time.
//!
//! The crate `dap` does the work. This file finds the right debugger for a program, and decides what happens to requests that come
//! before, after and between programs.

use crate::tools::find_tool;
use dap::{Adapter, PYTHON_HINT, Session};
use protocol::{DebugRequest, Failure, Response, ToUi};
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, SyncSender};

/// The whole life of the debugger's thread. It gets requests with the open folder, only if the user trusts that, and `None` when another folder is
/// opened. It ends when `requests` does. Both that and another folder end the program.
///
/// A start while a program runs is refused, because the user may be in the middle of looking at that one. To start it again, the
/// interface sends `Stop` and then `Launch`, without waiting in between.
pub fn run(requests: Receiver<Option<(u64, PathBuf, DebugRequest)>>, send: SyncSender<ToUi>) {
    let mut session: Option<Session> = None;
    for request in requests {
        let Some((id, folder, request)) = request else {
            session = None;
            continue;
        };
        if session.as_ref().is_some_and(Session::has_ended) && matches!(request, DebugRequest::Launch(_)) {
            // This waits until the end of the old program is told. Then the start of the new one cannot overtake it.
            session = None;
        }
        let result = match (request, &session) {
            (DebugRequest::Stop, _) => {
                session = None;
                Ok(Response::Done)
            }
            // The session answers, also after the end of its program.
            (request, Some(session)) => {
                session.request(id, request);
                continue;
            }
            (DebugRequest::Launch(launch), None) => match find_adapter(&folder, Path::new(&launch.program)) {
                Ok(adapter) => {
                    session = Some(Session::launch(id, adapter, launch, send.clone()));
                    continue;
                }
                Err(failure) => Err(failure),
            },
            (_, None) => Err(Failure::Failed("no program is being debugged".into())),
        };
        let _ = send.send(ToUi::Response { id, result });
    }
}

/// Chooses the debugger by the ending of the program's name. If it is missing, the failure says how to get it.
fn find_adapter(folder: &Path, program: &Path) -> Result<Adapter, Failure> {
    let find = |name, args: &[&str], hint| {
        find_tool(name, args).map_err(|failure| match failure {
            Failure::Unsupported(reason) => Failure::Unsupported(format!("{reason}. {hint}")),
            wrong_setting => wrong_setting,
        })
    };
    match program.extension().and_then(|ending| ending.to_str()) {
        Some("py") => {
            // On Windows, `python3` can be a program that only opens the shop. Elsewhere, `python` can be missing or very old.
            let name = if cfg!(windows) { "python" } else { "python3" };
            let debugger = find(name, &["-P", "-m", "debugpy.adapter"], PYTHON_HINT)?;
            Ok(Adapter::Debugpy(debugger, find_python(folder, program)?))
        }
        Some("js" | "mjs" | "cjs") => find("js-debug", &[], JS_DEBUG_HINT).map(Adapter::JsDebug),
        _ => find("lldb-dap", &[], LLDB_HINT).map(Adapter::Lldb),
    }
}

/// Finds the Python that has the libraries of the program: the one in the nearest `.venv`, up to the open folder. Without one, or
/// if superedit was started in an environment of the user's choice, the program runs in the debugger's Python.
///
/// Another Python would not do if this one is broken: the program would only fail later, for a reason that is hard to see.
fn find_python(folder: &Path, program: &Path) -> Result<Option<String>, Failure> {
    let inside = program.ancestors().skip(1).take_while(|above| above.starts_with(folder));
    let mut environments = inside.map(|above| above.join(".venv")).filter(|environment| environment.is_dir());
    let Some(environment) = environments.next().filter(|_| env::var_os("VIRTUAL_ENV").is_none()) else {
        return Ok(None);
    };
    // Mostly a link, which must stay one: Python finds the libraries by the place where it was started.
    let python = environment.join(if cfg!(windows) { "Scripts\\python.exe" } else { "bin/python" });
    // debugpy would wait for a minute. Without `site`, this takes a few milliseconds.
    let mut attempt = Command::new(&python);
    let problem = match attempt.args(["-I", "-S", "-c", ""]).stdin(Stdio::null()).output() {
        Ok(output) if output.status.success() => return Ok(Some(python.to_string_lossy().into_owned())),
        Ok(output) => String::from_utf8_lossy(&output.stderr).trim_end().to_owned(),
        Err(error) => error.to_string(),
    };
    let python = python.display();
    Err(Failure::Failed(format!("{python} cannot be started. Make this environment again, or delete it.\n{problem}")))
}

const JS_DEBUG_HINT: &str = "Debugging JavaScript needs Node and js-debug. Get the file js-debug-dap from \
    https://github.com/microsoft/vscode-js-debug/releases, unpack it, and write where it is into .config/superedit/tools.json in \
    your home folder: { \"js-debug\": [\"node\", \"/path/to/js-debug/src/dapDebugServer.js\"] }";

const LLDB_HINT: &str = "It belongs to LLDB, see https://lldb.llvm.org. If it has another name or place, write that into \
    .config/superedit/tools.json in your home folder: { \"lldb-dap\": [\"/path/to/lldb-dap\"] }. \
    On a Mac with Xcode, write { \"lldb-dap\": [\"xcrun\", \"lldb-dap\"] }.";
