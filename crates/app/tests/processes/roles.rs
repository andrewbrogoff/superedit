//! What this test program does when it is not the test: it plays the interface, the backend or a tool.

use dap::Adapter;
use futures::StreamExt;
use futures::executor::block_on;
use protocol::{Event, Launch, Outbox, ToBackend, ToUi, ToolCommand, ToolState, frame};
use std::fs::File;
use std::io::{self, Read, Stdin, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{self, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use std::{env, thread};
use superedit::{Output, connect, finish_cleanup};

/// Names the variable that says where the test waits for connections. `endless_build.rs` uses it too.
pub const ADDRESS: &str = "SUPEREDIT_TEST_ADDRESS";

/// Names the variable that lists the tools for the backend.
pub const TOOLS: &str = "SUPEREDIT_TEST_TOOLS";

/// How many messages a flood has.
pub const FLOOD: usize = 400;

/// Tells the test that this process exists. The connection stays open until the process ends.
pub fn report(name: &str) -> TcpStream {
    let mut test = TcpStream::connect(env::var(ADDRESS).unwrap()).unwrap();
    writeln!(test, "{name} {}", process::id()).unwrap();
    test
}

/// Waits until the test lets go of this process.
fn stay(mut test: TcpStream) {
    let _ = test.read(&mut [0]);
}

/// Passes on every message in both directions, and starts a new backend when one is needed. When its input ends, it closes the outbox.
pub fn interface() {
    let test = report("interface");
    let mut outbox = start_backend();
    while let Ok(Some(message)) = frame::read_frame::<ToBackend>(&mut io::stdin()) {
        if outbox.is_closed() {
            outbox = start_backend();
        }
        outbox.push(message);
    }
    outbox.close();
    stay(test);
    finish_cleanup();
}

fn start_backend() -> Arc<Outbox> {
    let mut link = connect().unwrap();
    thread::spawn(move || {
        while let Some(message) = block_on(link.receive.next()) {
            frame::write_frame(&mut io::stdout(), &message).unwrap();
        }
        frame::write_frame(&mut io::stdout(), &ToUi::Event(end_of_backend())).unwrap();
    });
    link.outbox
}

/// How the interface says that the messages of its backend have ended.
pub fn end_of_backend() -> Event {
    Event::Tool { name: "backend".into(), state: ToolState::Stopped { last_error: String::new() } }
}

/// Takes no message, and drops the link when its input ends.
pub fn silent_interface() {
    let test = report("interface");
    let link = connect().unwrap();
    let _ = io::copy(&mut io::stdin(), &mut io::sink());
    drop(link);
    stay(test);
}

/// Leaves as soon as its input ends, as the real program does when its window closes. It never lets go of its link.
pub fn hasty_interface() {
    let _test = report("interface");
    let _link = connect().unwrap();
    let _ = io::copy(&mut io::stdin(), &mut io::sink());
    finish_cleanup();
}

/// Stays until the test lets go of it, also if the test fails.
pub fn interface_in_terminal() {
    let test = report(if has_terminal() { "interface-with-terminal" } else { "interface-without-terminal" });
    let link = connect().unwrap();
    stay(test);
    drop(link);
    finish_cleanup();
}

fn has_terminal() -> bool {
    File::open("/dev/tty").is_ok()
}

/// The real backend, with the tools that the test asks for beside it.
pub fn backend_with_tools(input: Stdin, output: Output) -> io::Result<()> {
    let output = Arc::new(Mutex::new(output));
    let output = move |message: &ToUi| output.lock().unwrap()(message);
    let has_no_terminal = env::var(TOOLS).unwrap() == "terminal" && !has_terminal();
    let mut test = report(if has_no_terminal { "backend-without-terminal" } else { "backend" });
    // How to end each tool politely.
    let mut endings: Vec<Box<dyn FnOnce()>> = Vec::new();
    let mut is_slow = false;
    #[cfg(unix)]
    let mut terminals = backend::terminal::Terminals::default();
    for tool in env::var(TOOLS).unwrap().split_whitespace() {
        match tool {
            "polite" | "stubborn" => {
                let (_, input) = start_tool(tool, false);
                endings.push(Box::new(|| drop(input)));
            }
            "debugged" => {
                let (pid, input) = start_tool(tool, true);
                output(&ToUi::Event(Event::DebugStarted { pid: Some(pid) }))?;
                endings.push(Box::new(|| drop(input)));
            }
            "debugpy" => {
                let tool = command("python", &["-P", "-m", "debugpy.adapter"]);
                endings.push(debug(Adapter::Debugpy(tool, None), &program_of_dap("endless.py"), output.clone()));
            }
            "js-debug" => {
                let script = env::var("SUPEREDIT_JS_DEBUG").expect("SUPEREDIT_JS_DEBUG names dapDebugServer.js");
                let tool = command("node", &[&script]);
                endings.push(debug(Adapter::JsDebug(tool), &program_of_dap("endless.js"), output.clone()));
            }
            "lldb" => {
                let program = env::current_exe().unwrap().into_os_string().into_string().unwrap();
                endings.push(debug(Adapter::Lldb(command("lldb-dap", &[])), &program, output.clone()));
            }
            "rust-analyzer" => {
                let (send, messages) = mpsc::sync_channel(100);
                thread::spawn(move || messages.into_iter().for_each(drop));
                let folder = env::current_dir().unwrap();
                let client =
                    lsp::Client::start(tool, &command(tool, &[]), &folder, &vec![], None, send, false).unwrap();
                endings.push(Box::new(|| client.stop()));
            }
            "flood" => {
                for number in 0..FLOOD {
                    writeln!(test, "{number}")?;
                    output(&ToUi::Event(Event::Output { text: format!("{number:x>60000}") }))?;
                }
            }
            "nonsense" => println!("This is not a message."),
            #[cfg(unix)]
            "shells" | "pending" => crate::terminals::start(&mut terminals, tool, output.clone()),
            "terminal" => {}
            "slow" => is_slow = true,
            // A program was debugged, and has ended. Its number is that of a tool of ours, or the one after the colon.
            ended => {
                let stranger = ended.strip_prefix("ended:").map(|pid| pid.parse().unwrap());
                let pid = stranger.unwrap_or_else(|| start_tool(ended, true).0);
                output(&ToUi::Event(Event::DebugStarted { pid: Some(pid) }))?;
                // More than a busy interface takes.
                for _ in 0..20 {
                    output(&ToUi::Event(Event::Output { text: "still running".into() }))?;
                }
                output(&ToUi::Event(Event::DebugEnded { exit: None }))?;
            }
        }
    }
    let result = backend::run_with_terminals(
        input,
        output.clone(),
        #[cfg(unix)]
        terminals,
        #[cfg(windows)]
        backend::terminal::Terminals::default(),
    );
    endings.into_iter().for_each(|end| end());
    if is_slow {
        // The interface no longer listens. That must not stop the rest of the work.
        output(&ToUi::Event(Event::Output { text: "not finished yet".into() }))?;
        thread::sleep(Duration::from_secs(2));
    }
    let _ = test.write_all(b"finished");
    result
}

fn command(program: &str, args: &[&str]) -> ToolCommand {
    ToolCommand { program: program.into(), args: args.iter().map(ToString::to_string).collect() }
}

/// A program that ignores polite signals, from the tests of the `dap` crate.
fn program_of_dap(name: &str) -> String {
    let programs = Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("dap").join("tests/debugging/programs");
    programs.join(name).into_os_string().into_string().unwrap()
}

/// Debugs a program with a real debugger, and passes on its news. Returns how to end it.
fn debug(
    adapter: Adapter,
    program: &str,
    output: impl Fn(&ToUi) -> io::Result<()> + Send + 'static,
) -> Box<dyn FnOnce()> {
    let port = env::var(ADDRESS).unwrap().rsplit(':').next().unwrap().to_owned();
    let is_our_own = matches!(adapter, Adapter::Lldb(_));
    let args = if is_our_own { vec!["tool".into(), "debugged-program".into()] } else { vec![port] };
    let cwd = env::current_dir().unwrap().into_os_string().into_string().unwrap();
    let launch = Launch { program: program.into(), args, cwd, breakpoints: Vec::new() };
    let (send, messages) = mpsc::sync_channel(100);
    // It fails when the interface is gone.
    let news = thread::spawn(move || {
        // The interface did not ask for the program, so it must not see the answer.
        let events = messages.into_iter().filter(|message| matches!(message, ToUi::Event(_)));
        events.for_each(|event| drop(output(&event)));
    });
    let session = dap::Session::launch(0, adapter, launch, send);
    Box::new(|| {
        session.stop();
        news.join().unwrap();
    })
}

/// Starts this program again as a tool. Returns its number and its input.
#[expect(clippy::zombie_processes, reason = "ending them is up to superedit")]
fn start_tool(name: &str, in_its_own_group: bool) -> (u32, ChildStdin) {
    let mut command = Command::new(env::current_exe().unwrap());
    command.args(["tool", name]).stdin(Stdio::piped()).stdout(Stdio::null());
    if in_its_own_group {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x200); // CREATE_NEW_PROCESS_GROUP
    }
    let mut tool = command.spawn().unwrap();
    (tool.id(), tool.stdin.take().unwrap())
}

/// The polite tool ends when its input does. All others go on until someone kills them.
pub fn tool(name: &str) {
    #[cfg(unix)]
    if name == "detached" {
        nix::unistd::setsid().unwrap();
    }
    let mut test = report(name);
    match name {
        "polite" => {
            let _ = io::copy(&mut io::stdin(), &mut io::sink());
            return test.write_all(b"goodbye").unwrap();
        }
        "stubborn" => {
            start_tool("child-of-stubborn", false);
            if cfg!(windows) {
                start_tool("child-in-its-own-group", true);
            }
        }
        "debugged" | "debugged-program" => drop(start_tool(&format!("child-of-{name}"), false)),
        _ => {}
    }
    stay(test);
}
