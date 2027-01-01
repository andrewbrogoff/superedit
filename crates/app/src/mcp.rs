//! `superedit mcp`: tools for an AI agent. The program that runs the agent starts this in the folder that the agent works in.
//!
//! The two talk in the Model Context Protocol, version 2025-11-25: JSON-RPC messages, one per line, over our standard input and output.
//! An agent can ask only about that one folder, and only as long as the user trusts it. Nothing here can give that trust.
//!
//! One thread reads the messages, so that a call can be cancelled while others wait. Another one answers the calls in their order.
//! If it cannot write any more, the program ends, whatever the other thread waits for.

use crate::agent::{Agent, Problems, RECHECK};
use protocol::line::{Line, read_line};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use ui::real_folder;

/// The version of the protocol that we speak. An agent that knows only others ends the connection when it hears this.
const VERSION: &str = "2025-11-25";

/// The longest line that we accept. No tool needs nearly as much.
const MAX_MESSAGE_BYTES: usize = 256 << 10;

/// How many calls can wait. Together with the longest line, this limits what the waiting ones take to 32 MiB.
const MAX_WAITING: usize = 128;

pub(crate) const NOT_TRUSTED: &str = "Folder not trusted. Open the folder in superedit and choose Trust.";

// What JSON-RPC calls the reasons for a refusal.
const NOT_JSON: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const UNKNOWN_METHOD: i32 = -32601;
const INVALID_PARAMETERS: i32 = -32602;
const BUSY: i32 = -32000;

#[derive(Deserialize)]
struct Message {
    /// A message without one wants no answer.
    id: Option<Id>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
enum Id {
    /// Larger ones and fractions are refused, because two of them can look the same to us.
    Number(i64),
    Text(String),
}

/// The calls that still get an answer. The first one stays here while it is worked on, so that it can be cancelled too.
#[derive(Default)]
struct Calls {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    queue: VecDeque<Arc<Call>>,
    /// No more calls will come.
    is_over: bool,
}

struct Call {
    id: Id,
    problems: Option<Problems>,
}

impl Calls {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().expect("no code panics while holding this lock")
    }

    fn change(&self, change: impl FnOnce(&mut Waiting)) {
        change(&mut self.lock());
        self.changed.notify_one();
    }

    /// Waits for a call. `None` if all are answered and no more will come.
    fn first(&self, agent: &mut Agent) -> Option<Arc<Call>> {
        let is_idle = |waiting: &mut Waiting| waiting.queue.is_empty() && !waiting.is_over;
        loop {
            let waiting = self.changed.wait_timeout_while(self.lock(), RECHECK, is_idle);
            let (mut waiting, _) = waiting.expect("no code panics while holding this lock");
            if !is_idle(&mut waiting) {
                return waiting.queue.front().cloned();
            }
            drop(waiting);
            agent.idle();
        }
    }

    /// Takes out the first call. Returns whether it is still this one, and was not cancelled.
    fn finish(&self, call: &Arc<Call>) -> bool {
        self.lock().queue.pop_front_if(|first| Arc::ptr_eq(first, call)).is_some()
    }

    fn wanted(&self, call: &Arc<Call>) -> bool {
        let waiting = self.lock();
        !waiting.is_over && waiting.queue.front().is_some_and(|first| Arc::ptr_eq(first, call))
    }
}

/// Answers an agent that works in `folder`, until our standard input ends.
pub fn serve_agent(folder: &Path, state_dir: &Path) -> io::Result<()> {
    let folder = real_folder(folder);
    let calls = Arc::new(Calls::default());
    let received = Arc::clone(&calls);
    let reader = thread::Builder::new().spawn(move || {
        let result = read_messages(&received);
        received.change(|waiting| waiting.is_over = true);
        result
    })?;
    answer_calls(&calls, &folder, state_dir)?;
    reader.join().expect("a crashed thread has ended the program")
}

fn read_messages(calls: &Calls) -> io::Result<()> {
    let mut input = io::stdin().lock();
    while let Some(line) = read_line(&mut input, MAX_MESSAGE_BYTES)? {
        let Line::Whole(line) = line else {
            refuse(None, INVALID_REQUEST, "This message is too long")?;
            continue;
        };
        match serde_json::from_slice(&line) {
            Ok(message) => receive(message, calls)?,
            Err(error) => {
                refuse(None, if error.is_data() { INVALID_REQUEST } else { NOT_JSON }, &error.to_string())?;
            }
        }
    }
    Ok(())
}

fn receive(message: Message, calls: &Calls) -> io::Result<()> {
    let Message { id, method, params } = message;
    let Some(id) = id else {
        if method == "notifications/cancelled"
            && let Ok(id) = Id::deserialize(&params["requestId"])
        {
            calls.change(|waiting| waiting.queue.retain(|waiting| waiting.id != id));
        }
        return Ok(());
    };
    if calls.lock().queue.iter().any(|call| call.id == id) {
        // With the id, this would look like the answer to the first call.
        return refuse(None, INVALID_REQUEST, "A call with the same id is still waiting");
    }
    if matches!(&id, Id::Text(text) if text.len() > 4096) {
        return refuse(None, INVALID_REQUEST, "Use a shorter id");
    }
    match method.as_str() {
        "initialize" => {
            let server = json!({ "name": "superedit", "version": env!("CARGO_PKG_VERSION") });
            answer(&id, json!({ "protocolVersion": VERSION, "capabilities": { "tools": {} }, "serverInfo": server }))
        }
        "ping" => answer(&id, json!({})),
        "tools/list" => answer(&id, json!({ "tools": tools() })),
        "tools/call" if calls.lock().queue.len() == MAX_WAITING => {
            refuse(Some(&id), BUSY, "Too many calls are waiting. Try again")
        }
        "tools/call" => {
            let problems = match params["name"].as_str() {
                Some("folder") if [Value::Null, json!({})].contains(&params["arguments"]) => None,
                Some("folder") => return refuse(Some(&id), INVALID_PARAMETERS, "This tool takes no arguments"),
                Some("problems") => match Problems::deserialize(&params["arguments"]) {
                    Ok(arguments) => Some(arguments),
                    Err(_) => {
                        return refuse(Some(&id), INVALID_PARAMETERS, "Give a file and, for another page, its cursor");
                    }
                },
                _ => return refuse(Some(&id), INVALID_PARAMETERS, "There is no such tool"),
            };
            calls.change(|waiting| waiting.queue.push_back(Arc::new(Call { id, problems })));
            Ok(())
        }
        _ => refuse(Some(&id), UNKNOWN_METHOD, "There is no such method"),
    }
}

fn tools() -> Value {
    json!([{
        "name": "folder",
        "description": "Names the folder that superedit answers about. If you work in another one, tell the user: \
            superedit must be started in your folder.",
        "inputSchema": { "type": "object", "additionalProperties": false },
        "annotations": { "readOnlyHint": true },
    }, {
        "name": "problems",
        "description": "Reports language server problems in one saved source file relative to this folder. \
            Excludes unsaved edits and reports without a version, including Zig with ZLS 0.17.1. \
            For Rust compiler errors, run cargo check. For more, repeat with the returned cursor.",
        "inputSchema": { "type": "object", "required": ["file"], "additionalProperties": false,
            "properties": { "file": {"type": "string"}, "cursor": {"type": "string"} } },
        "annotations": { "readOnlyHint": true },
    }])
}

fn answer_calls(calls: &Calls, folder: &Path, state_dir: &Path) -> io::Result<()> {
    let mut agent = Agent::new(folder, state_dir);
    while let Some(call) = calls.first(&mut agent) {
        let result = if !agent.check_trust() {
            Err(NOT_TRUSTED.into())
        } else if let Some(arguments) = &call.problems {
            let answer = agent.problems(arguments, || calls.wanted(&call));
            if agent.check_trust() { answer } else { Err(NOT_TRUSTED.into()) }
        } else {
            Ok(folder.display().to_string())
        };
        if calls.finish(&call) {
            let failed = result.is_err();
            let text = result.unwrap_or_else(|reason| reason);
            answer(&call.id, json!({ "content": [{ "type": "text", "text": text }], "isError": failed }))?;
        }
    }
    Ok(())
}

fn answer(id: &Id, result: Value) -> io::Result<()> {
    send(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Without an id if we do not know which message it is about.
fn refuse(id: Option<&Id>, code: i32, message: &str) -> io::Result<()> {
    let mut refusal = json!({ "jsonrpc": "2.0", "error": { "code": code, "message": message } });
    if let Some(id) = id {
        refusal["id"] = json!(id);
    }
    send(refusal)
}

fn send(message: Value) -> io::Result<()> {
    // Both threads write, and each line must stay in one piece.
    writeln!(io::stdout().lock(), "{message}")
}
