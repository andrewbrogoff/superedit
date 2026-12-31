//! The host side of an MCP connection, shared by the real-program tests and the test that plays the backend.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

/// Nothing takes this long, so a hang fails a test and does not block it.
pub const LIMIT: Duration = Duration::from_secs(60);

pub struct Agent {
    superedit: Child,
    input: Option<ChildStdin>,
    pub answers: Receiver<Value>,
}

impl Agent {
    pub fn start(command: &mut Command) -> Self {
        let mut superedit = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let output = BufReader::new(superedit.stdout.take().unwrap());
        // A broken superedit may never stop talking. No test waits with more answers than this.
        let (send, answers) = mpsc::sync_channel(200);
        thread::spawn(move || {
            for line in output.lines() {
                let _ = send.send(serde_json::from_str(&line.unwrap()).expect("only messages may be printed"));
            }
        });
        Self { input: superedit.stdin.take(), superedit, answers }
    }

    pub fn send_line(&mut self, line: &str) {
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
    }

    pub fn send(&mut self, message: Value) {
        self.send_line(&message.to_string());
    }

    #[track_caller]
    pub fn next(&mut self) -> Value {
        self.answers.recv_timeout(LIMIT).expect("there is no answer")
    }

    #[track_caller]
    pub fn ask(&mut self, method: &str, params: Value) -> Value {
        self.send(json!({ "jsonrpc": "2.0", "id": method, "method": method, "params": params }));
        let mut answer = self.next();
        assert_eq!((&answer["jsonrpc"], &answer["id"]), (&json!("2.0"), &json!(method)), "{answer}");
        answer["result"].take()
    }

    /// Ends the input, and returns what was still said.
    pub fn end(mut self) -> Vec<Value> {
        self.input = None;
        let mut rest = Vec::new();
        while rest.len() < 200 {
            match self.answers.recv_timeout(LIMIT) {
                Ok(answer) => rest.push(answer),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    assert!(self.superedit.wait().unwrap().success());
                    return rest;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("superedit did not end"),
            }
        }
        panic!("superedit does not stop talking");
    }
}

/// A test that fails leaves nothing behind.
impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.superedit.kill();
        let _ = self.superedit.wait();
    }
}
