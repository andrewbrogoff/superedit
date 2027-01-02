//! A pretend debug adapter that can misbehave, for the tests.
//!
//! Without arguments it behaves well: its program stops at once, and stops again after every step.
//! Each argument `COMMAND:TRICK` makes it misbehave whenever it is sent that command. `program:ADDRESS` gives it a real
//! program to debug. The adapter and then the program connect to that address, so that a test can see when each is gone.
//! `pid:NUMBER` makes it report that number instead.
//! `stopped:DETAILS` is what it says about the first stop, as JSON.
//! `helper:ADDRESS` starts another program in the adapter's process group, and says nothing of it.
//! `configurationDone:late` refuses the launch, and starts the program all the same.
//! `startDebugging:accept` means that this request, which only js-debug may make, will not be refused.
//!
//! Started like js-debug, it takes one connection from the network, and no second one. With `silent:ADDRESS` it takes none and says
//! nothing. It only connects to that address itself, so that a test can see when it is gone.

use protocol::content_length::{read_frame, write_frame};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio, exit};
use std::time::Duration;
use std::{env, mem, thread};

/// Longer than any test waits, but not for ever, so that a failed test leaves nothing running.
const FROZEN: Duration = Duration::from_secs(600);

/// The process tests of `backend` call this too. Their program plays several parts, and this is one of them.
pub fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    match &arguments[..] {
        [mode, address] if mode == "--run" => return stay_connected(address),
        [mode, words] if mode == "--run and complain" => {
            // The input closes when the one that started this has ended. The words come clearly later than that.
            io::stdin().read_to_end(&mut vec![]).unwrap();
            thread::sleep(Duration::from_millis(300));
            return eprintln!("{words}");
        }
        #[cfg(unix)]
        [mode, address] if mode == "--run in a new session" => {
            nix::unistd::setsid().unwrap();
            return stay_connected(address);
        }
        _ => {}
    }
    if let [tricks @ .., _, address] = &arguments[..]
        && address == "127.0.0.1"
    {
        return take_one_connection(tricks);
    }
    let tricks: HashMap<&str, &str> = arguments.iter().filter_map(|argument| argument.split_once(':')).collect();
    let _connected = tricks.get("program").map(|address| TcpStream::connect(address).unwrap());
    let _ = tricks.get("helper").map(|address| start(address, false));
    let (mut launch, mut has_taken_one) = (0, false);
    while let Ok(Some(message)) = read_frame::<Value>(&mut io::stdin().lock()) {
        if message["type"] == "response" {
            let accept = message["command"] == "startDebugging" && tricks.contains_key("startDebugging");
            assert_eq!(message["success"], accept, "{message}");
            continue;
        }
        let command = message["command"].as_str().unwrap();
        let number = message["seq"].as_i64().unwrap();
        let mut body = answer(command, &message["arguments"]);
        match tricks.get(command).copied().unwrap_or_default() {
            "twice" => say(json!({ "type": "response", "request_seq": number, "success": true, "body": body })),
            "shapeless" => body = json!({ "breakpoints": 1, "stackFrames": [{}], "scopes": "?", "variables": [null] }),
            "take one" if !mem::replace(&mut has_taken_one, true) => {}
            trick @ ("refuse" | "late" | "take one") => {
                // The launch is still unanswered when the adapter refuses to finish it.
                let refused = if command == "configurationDone" { vec![number, launch] } else { vec![number] };
                for number in refused {
                    say(json!({ "type": "response", "request_seq": number, "success": false, "message": "I refuse" }));
                }
                if trick == "late" {
                    event("process", json!({ "systemProcessId": start(tricks["program"], true) }));
                }
                continue;
            }
            "ignore" => continue,
            "slow" => thread::sleep(Duration::from_millis(50)),
            "strange" => be_strange(),
            "damage" => print!("Content-Length: 5\r\n\r\n{{oops"),
            "die" => {
                eprintln!("I feel unwell");
                exit(1);
            }
            "die first" => {
                // As when the user's command starts the debugger through another tool, which ends before the debugger has said why.
                let mut debugger = Command::new(env::current_exe().unwrap());
                debugger.args(["--run and complain", "I feel unwell"]).stdin(Stdio::piped()).stdout(Stdio::null());
                let _keeps_its_input_open = debugger.spawn().unwrap();
                exit(1);
            }
            "end" => {
                event("exited", json!({ "exitCode": 0xC000_0005_u32 }));
                event("terminated", json!({}));
            }
            "early" => say(json!({ "type": "response", "request_seq": number, "success": true })),
            "freeze" => thread::sleep(FROZEN),
            "flood" => loop {
                event("output", json!({ "category": "stdout", "output": "again\n" }));
            },
            _ => {}
        }
        if command == "launch" {
            // Like the real ones, answer only once the breakpoints are set.
            launch = number;
            event("initialized", json!({}));
            continue;
        }
        say(json!({ "type": "response", "request_seq": number, "success": true, "body": body }));
        match command {
            "configurationDone" => {
                say(json!({ "type": "response", "request_seq": launch, "success": true }));
                let pid = tricks.get("pid").map_or(0, |pid| pid.parse().unwrap());
                let pid = tricks.get("program").map_or(pid, |address| start(address, true));
                event("process", json!({ "systemProcessId": pid }));
                let crash = json!({ "reason": "exception", "description": "signal SIGSEGV" });
                let mut stop = tricks.get("stopped").map_or(crash, |details| serde_json::from_str(details).unwrap());
                stop["threadId"] = 7.into();
                event("stopped", stop);
            }
            "continue" | "next" | "stepIn" | "stepOut" => {
                event("stopped", json!({ "reason": command, "description": "more", "threadId": 7 }));
            }
            _ => {}
        }
    }
}

fn answer(command: &str, arguments: &Value) -> Value {
    match command {
        // One place too few, and only the first is good.
        "setBreakpoints" => {
            let asked = arguments["breakpoints"].as_array().unwrap();
            let places = asked
                .iter()
                .enumerate()
                .skip(1)
                .map(|(index, asked)| json!({ "id": index, "verified": index == 1, "line": asked["line"] }));
            json!({ "breakpoints": places.collect::<Vec<_>>() })
        }
        // Until version 20, lldb repeats the command first.
        "evaluate" => {
            let said = "(lldb) breakpoint set …\nBreakpoint 9: where = a`rust_panic at a.rs:1\n";
            json!({ "result": said, "variablesReference": 0 })
        }
        "stackTrace" => json!({ "stackFrames": [{ "id": 1, "name": "main", "line": 0, "source": { "path": "/a" } }] }),
        "scopes" => json!({ "scopes": [{ "name": "Locals", "variablesReference": 1 }] }),
        "variables" => json!({ "variables": [{ "name": "x", "value": "1", "variablesReference": 0 }] }),
        _ => json!({}),
    }
}

/// Sends things that make no sense but do no harm.
fn be_strange() {
    say(json!({ "type": "response", "request_seq": 1000, "success": true }));
    say(json!({ "type": "response", "request_seq": -1, "success": false, "message": null }));
    say(json!({ "type": "request", "seq": 1, "command": "startDebugging", "arguments": [] }));
    say(json!({ "type": "request", "seq": 2, "command": "runInTerminal" }));
    event("breakpoint", json!({ "breakpoint": { "id": 1000, "verified": true, "line": 3 } }));
    event("breakpoint", json!({ "breakpoint": { "verified": true, "line": 3 } }));
    event("breakpoint", json!("?"));
    event("output", json!({ "category": "telemetry", "output": "secret" }));
    event("no such event", json!([]));
}

fn event(event: &str, body: Value) {
    say(json!({ "type": "event", "event": event, "body": body }));
}

fn say(message: Value) {
    if write_frame(&mut io::stdout().lock(), &message).is_err() {
        exit(0);
    }
}

#[expect(clippy::zombie_processes, reason = "ending it is up to the session")]
fn start(address: &str, in_its_own_group: bool) -> u32 {
    let mut program = Command::new(env::current_exe().unwrap());
    // As with the real ones, only the adapter's messages may go to its output, and the program usually gets a group of its own.
    program.args(["--run", address]).stdout(Stdio::piped());
    if in_its_own_group {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut program, 0);
    }
    let mut program = program.spawn().unwrap();
    // Its first word says that it is connected. If it were killed before that, the test would wait for it in vain.
    program.stdout.take().unwrap().read_exact(&mut [0]).unwrap();
    program.id()
}

/// Runs this program again for the connection, and carries the messages.
fn take_one_connection(tricks: &[String]) {
    if let Some(address) = tricks.iter().find_map(|trick| trick.strip_prefix("silent:")) {
        let _connected = TcpStream::connect(address).unwrap();
        thread::sleep(FROZEN);
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    println!("listening at {}", listener.local_addr().unwrap());
    let connection = listener.accept().unwrap().0;
    drop(listener);
    let mut adapter = Command::new(env::current_exe().unwrap());
    let mut adapter = adapter.args(tricks).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let (requests, input) = (connection.try_clone().unwrap(), adapter.stdin.take().unwrap());
    thread::spawn(|| carry(requests, input));
    carry(adapter.stdout.take().unwrap(), connection);
    adapter.wait().unwrap();
}

/// `io::copy` would hold messages back: between a socket and a pipe, it leaves the work to Linux.
fn carry(from: impl Read, mut to: impl Write) {
    let mut from = BufReader::new(from);
    while let Ok(Some(message)) = read_frame::<Value>(&mut from) {
        let _ = write_frame(&mut to, &message);
    }
}

fn stay_connected(address: &str) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.write_all(b"here").unwrap();
    println!("connected");
    let _ = stream.read(&mut [0]);
}
