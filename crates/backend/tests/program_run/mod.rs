//! Runs programs without a debugger: what they get, what the interface hears of them, and that nothing of them stays after Stop.

use crate::debug::{PYTHON, accept, expect_end, failed, is_end, programs, stack, start_backend, stop};
use crate::end;
use crate::support::{Interface, PATIENCE, empty_folder, text_of};
use protocol::{DebugRequest, Event, Failure, Request, Response};
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

pub const TESTS: [(&str, fn()); 4] = [
    ("a_program_runs_without_any_debugger", without_debuggers),
    ("what_runs_without_a_debugger_ends_with_all_it_has_started", all_ends),
    ("what_a_program_leaves_running_goes_on", left_running),
    ("a_program_that_cannot_run_is_explained", missing),
];

pub fn run(program: &Path, args: &[&str]) -> Request {
    let args = args.iter().map(ToString::to_string).collect();
    Request::Debug(DebugRequest::Run { program: text_of(program), args })
}

/// Waits for the end, and returns what was printed since the last look, and the exit code.
fn result(interface: &mut Interface) -> (String, Option<i32>) {
    let mut output = String::new();
    loop {
        match interface.next_news() {
            Event::Output { text } => output += &text,
            Event::DebugEnded { exit } => return (output.replace("\r\n", "\n"), exit),
            _ => {}
        }
    }
}

/// Prints its arguments and where it runs. Then it waits until the test has read that.
const PYTHON_SOURCE: &str = "import os, sys, time
print(sys.argv[1:], os.path.basename(os.getcwd()), repr(sys.stdin.read()), 'ä')
while not os.path.exists('go-on'):
    time.sleep(0.01)
sys.exit(3)
";

const NODE_SOURCE: &str = "const fs = require('fs'), path = require('path');
console.log(process.argv.slice(2), path.basename(process.cwd()), [fs.readFileSync(0, 'utf8')]);
const wait = () => fs.existsSync('go-on') ? process.exit(3) : setTimeout(wait, 10);
wait();
";

/// C keeps what it prints, unless it prints to a terminal. A program that crashes then loses it.
const C_SOURCE: &str = r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
int main(int count, char **args) {
  printf("[%s] [%s] %d\n", args[1], args[2], getchar());
  while (access("go-on", F_OK) != 0) usleep(10000);
  if (strcmp(args[1], "crash") == 0) { printf("last words\n"); fprintf(stderr, "of both\n"); abort(); }
  return 3;
}
"#;

fn without_debuggers() {
    let tools = json!({ "lldb-dap": [], "js-debug": [], PYTHON: [] });
    let (child, mut interface, started_in) = start_backend("without-debuggers", &tools, None);
    let project = started_in.join("opened");
    fs::create_dir(&project).unwrap();
    interface.open(&project, true);
    let go_on = project.join("go-on");
    let args = ["two words", "$HOME", "*", "", "\"'\\"];
    fs::write(project.join("a.py"), PYTHON_SOURCE).unwrap();
    fs::write(project.join("a.js"), NODE_SOURCE).unwrap();
    let python = r#"['two words', '$HOME', '*', '', '"\'\\'] opened '' ä"#;
    let node = r#"[ 'two words', '$HOME', '*', '', `"'\\` ] opened [ '' ]"#;
    let mut cases = vec![("a.py", &args[..], python, "", Some(3)), ("a.js", &args, node, "", Some(3))];
    if cfg!(unix) {
        fs::write(project.join("a.c"), C_SOURCE).unwrap();
        let built = Command::new("clang").args(["-o", "built", "a.c"]).current_dir(&project).status().unwrap();
        assert!(built.success());
        cases.push(("built", &args, "[two words] [$HOME] -1", "", Some(3)));
        cases.push((
            "built",
            &["crash", ""],
            "[crash] [] -1",
            "last words\nof both\n\nThe program was ended by a signal: 6",
            None,
        ));
    }
    for (name, args, first, last, exit) in cases {
        assert_eq!(interface.ask(run(&project.join(name), args)), Ok(Response::Done), "{name}");
        // This comes while the program still runs.
        let (mut output, mut has_number) = (String::new(), false);
        while !output.contains('\n') {
            match interface.next_news() {
                Event::Output { text } => output += &text,
                // With this number, the interface ends the program if the backend cannot.
                Event::DebugStarted { pid } => has_number = pid.is_some(),
                _ => {}
            }
        }
        assert!(has_number, "{name}");
        assert_eq!(output.trim_end(), first, "{name}");
        assert_eq!(interface.ask(run(&project.join(name), args)), failed("a program is still running"));
        assert_eq!(interface.ask(stack()), failed("no program is being debugged"));
        fs::write(&go_on, "").unwrap();
        let (rest, code) = result(&mut interface);
        assert!(rest.starts_with(last) && rest.is_empty() == last.is_empty(), "{name}: {rest}");
        assert_eq!(code, exit, "{name}");
        fs::remove_file(&go_on).unwrap();
    }
    end(child, interface);
}

fn all_ends() {
    for ending in ["stop", "another folder", "the end of the backend"] {
        for name in ["endless.py", "endless.js"] {
            let (child, mut interface, project) = start_backend(&format!("all ends {ending}"), &json!({}), None);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port().to_string();
            assert_eq!(interface.ask(run(&programs().join(name), &[&port])), Ok(Response::Done));
            let witnesses = [accept(&listener), accept(&listener)];
            match ending {
                "stop" => {
                    assert_eq!(interface.ask(stop()), Ok(Response::Done));
                    assert_eq!(interface.wait_for(is_end), Event::DebugEnded { exit: None });
                }
                "another folder" => interface.open(&project, false),
                _ => {
                    end(child, interface);
                    witnesses.into_iter().for_each(expect_end);
                    continue;
                }
            }
            witnesses.into_iter().for_each(expect_end);
            end(child, interface);
        }
    }
}

/// As in a terminal. It also holds the output open, which must not hold up the end.
fn left_running() {
    let (child, mut interface, project) = start_backend("left running", &json!({}), None);
    let source = "import socket, subprocess, sys
if len(sys.argv) == 2:
    subprocess.Popen([sys.executable, *sys.argv, 'child'])
else:
    connection = socket.create_connection(('127.0.0.1', int(sys.argv[1])))
    connection.sendall(connection.recv(1))
";
    fs::write(project.join("a.py"), source).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    assert_eq!(interface.ask(run(&project.join("a.py"), &[&port])), Ok(Response::Done));
    assert_eq!(result(&mut interface), (String::new(), Some(0)));
    let mut left = accept(&listener);
    left.set_read_timeout(Some(PATIENCE)).unwrap();
    left.write_all(b"x").unwrap();
    let mut answer = String::new();
    left.read_to_string(&mut answer).unwrap();
    assert_eq!(answer, "x");
    end(child, interface);
}

fn missing() {
    let empty = empty_folder("nothing on path");
    let (child, mut interface, project) = start_backend("missing tools", &json!({}), Some(&empty));
    for (name, words) in [("a.py", PYTHON), ("a.js", "node"), ("a.mjs", "nodejs.org"), ("a.cjs", "node")] {
        let answer = interface.ask(run(Path::new(name), &[]));
        let Err(Failure::Unsupported(reason)) = answer else { panic!("{name}: {answer:?}") };
        assert!(reason.contains("was not found on PATH") && reason.contains(words), "{reason}");
    }
    let answer = interface.ask(run(&project.join("gone"), &[]));
    let Err(Failure::Failed(reason)) = answer else { panic!("{answer:?}") };
    assert!(reason.starts_with("it could not be started: "), "{reason}");
    end(child, interface);
}
