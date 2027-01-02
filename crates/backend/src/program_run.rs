//! Runs the user's program without a debugger, as from a terminal, but with its output in the window and no input.
//!
//! No debug adapter takes part. Each has a `noDebug`, but with it js-debug still attaches to Node and never learns the exit code, and
//! lldb-dap still holds the program and pauses it at a signal. So this needs no debugger to be installed either. What a program gets
//! besides its arguments is the same as under its debugger, so that it prints the same.

use crate::debug::NO_TAGS;
use crate::environment::{self, Environment, PYTHON};
use crate::test_run::{Forwarding, NEVER_POISONED, Run, pass_on, tell, wait_for_end, wait_for_output};
use crate::tools::{find_on_path, find_or_explain};
use git::Group;
use protocol::{Dialect, Event, Failure, ToUi, ToolCommand};
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::thread;

type Output = Box<dyn Read + Send>;

/// Starts it in the open folder. Tells that it has started, what it prints, and its end. `runs_types` refuses a Node that cannot run
/// TypeScript.
pub fn start(
    folder: &Path,
    program: &str,
    args: &[String],
    python: Option<&str>,
    runs_types: &dyn Fn(&ToolCommand) -> Result<(), Failure>,
    send: &SyncSender<ToUi>,
) -> Result<Run, Failure> {
    let dialect = Dialect::of(program);
    let is_python = program.ends_with(".py");
    let is_built = !is_python && dialect.is_none();
    let mut command = match dialect {
        _ if is_python => {
            let Environment { interpreter, variables, .. } = environment::python(folder, python)?;
            let mut command = Command::new(interpreter.map_or_else(|| find_on_path(PYTHON), Ok)?);
            // As debugpy does. Otherwise Python keeps what it prints until there is much of it, and Windows writes it in an old encoding.
            command.envs(variables).env("PYTHONUNBUFFERED", "1").env("PYTHONIOENCODING", "utf-8");
            command.arg(program);
            command
        }
        None => Command::new(program),
        Some(dialect) if !dialect.runs_in_node() => return Err(Failure::Failed(NO_TAGS.into())),
        Some(dialect) => {
            let node = find_or_explain("node", &[], "It is part of Node.js, see https://nodejs.org")?;
            if dialect.is_typed() {
                runs_types(&node)?;
            }
            let mut command = Command::new(node.program);
            command.args(node.args).arg(program);
            command
        }
    };
    command.args(args).current_dir(folder).stdin(Stdio::null());
    let (group, output) = if is_built { start_built(command) } else { through_a_pipe(command) }
        .map_err(|error| Failure::Failed(format!("it could not be started: {error}")))?;
    tell(send, Event::DebugStarted { pid: Some(group.id()) });

    let (stop, has_ended) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
    let (is_stopped, is_over, send) = (Arc::clone(&stop), Arc::clone(&has_ended), send.clone());
    let thread = thread::spawn(move || {
        let forwarding = Arc::new(Mutex::new(Forwarding::to(send.clone())));
        let to_window = Arc::clone(&forwarding);
        let reader =
            thread::spawn(move || pass_on(output, |event| to_window.lock().expect(NEVER_POISONED).forward(event)));
        // What it leaves running goes on, as in a terminal.
        let status = wait_for_end(group, &is_stopped, |_| ());
        wait_for_output(&forwarding, &is_stopped, || reader.is_finished());
        if let Some(status) = status.filter(|status| status.code().is_none()) {
            tell(&send, Event::Output { text: format!("\nThe program was ended by a {status}\n") });
        }
        is_over.store(true, SeqCst);
        tell(&send, Event::DebugEnded { exit: status.and_then(|status| status.code()) });
    });
    Ok(Run { stop, has_ended, thread: Some(thread) })
}

fn through_a_pipe(command: Command) -> io::Result<(Group, Output)> {
    Group::start(command).map(|(group, output)| (group, Box::new(output) as Output))
}

/// It prints into a terminal of its own, as under lldb. Into a pipe, a program in C prints nothing until it has printed much, and if it
/// crashes before that, nobody ever sees it.
#[cfg(unix)]
fn start_built(mut command: Command) -> io::Result<(Group, Output)> {
    let terminal = rustix_openpty::openpty(None, None)?;
    command.stdout(terminal.user.try_clone()?).stderr(terminal.user);
    Ok((Group::spawn(command)?, Box::new(std::fs::File::from(terminal.controller))))
}

/// The terminals of Windows change what goes through them.
#[cfg(windows)]
fn start_built(command: Command) -> io::Result<(Group, Output)> {
    through_a_pipe(command)
}
