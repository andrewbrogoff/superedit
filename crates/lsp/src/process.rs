//! A running language server: the program, and one thread for each of its three pipes.
//!
//! Reading and writing each wait for the server, which may be slow or stuck. With a thread for each, the session never waits:
//! everything that happens arrives in its one queue of [`Input`]s.
//!
//! Messages that the server has not taken yet wait in a list here, where newer text replaces older text of the same document.
//! Otherwise typing while a server is stuck would fill the memory, because each message holds a whole document.
//! The number of messages has a limit too, because a server can ask for ever without taking our replies.

use crate::message::Message;
use crate::session::Input;
use protocol::{ToolCommand, content_length};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel};
use std::thread;
use std::time::{Duration, Instant};

/// How many messages may wait before we call a server stuck. A healthy one can be behind by two for each file
/// when a rename opens many at once.
const MAX_UNSENT: usize = 10_000;

/// A running server.
pub(crate) struct Process {
    child: Child,
    /// Leads to the thread that writes. Dropping it closes the server's input.
    writer: Sender<Value>,
    /// Messages to send, oldest first. The writer gets one at a time.
    unsent: VecDeque<Value>,
    /// Whether the writer has a message that the server has not taken yet.
    busy: bool,
    /// Brings the last line of the server's error output, once that has ended.
    last_words: Receiver<String>,
}

impl Process {
    /// Starts the server in the folder `root`. What it does is reported to `inputs`.
    pub fn start(command: &ToolCommand, root: &Path, inputs: &SyncSender<Input>) -> io::Result<Self> {
        let mut child = Command::new(&command.program)
            .args(&command.args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (writer, messages) = channel();
        let (input, output, errors) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (Some(input), Some(output), Some(errors)) = (input, output, errors) else {
            unreachable!("all three pipes were asked for above")
        };
        let (for_writer, for_reader) = (inputs.clone(), inputs.clone());
        thread::spawn(move || write_all(input, &messages, &for_writer));
        thread::spawn(move || read_all(output, &for_reader));
        let (keep, last_words) = channel();
        thread::spawn(move || keep.send(last_line(errors)));
        Ok(Self { child, writer, unsent: VecDeque::new(), busy: false, last_words })
    }

    /// Sends a message after all earlier ones. An [`Input::Written`] follows each time the server has taken one.
    pub fn send(&mut self, message: Value) {
        match replaceable(&mut self.unsent, &message) {
            Some(older) => *older = message,
            None => self.unsent.push_back(message),
        }
        self.send_next();
    }

    /// Hands over the next message. To be called for each [`Input::Written`].
    pub fn written(&mut self) {
        self.busy = false;
        self.send_next();
    }

    fn send_next(&mut self) {
        if self.busy {
            return;
        }
        if let Some(mut message) = self.unsent.pop_front() {
            message["jsonrpc"] = "2.0".into();
            self.busy = true;
            // The thread is gone only if the server closed its input. Then its output ends too, and that is reported.
            let _ = self.writer.send(message);
        }
    }

    /// Whether so many messages wait that the server cannot be reading them any more.
    pub fn is_stuck(&self) -> bool {
        self.unsent.get(MAX_UNSENT).is_some()
    }

    /// Tells the server to end, and kills it if it has not ended by the deadline. Returns where its last words arrive.
    pub fn end(mut self, deadline: Instant) -> Receiver<String> {
        let _ = self.writer.send(json!({ "jsonrpc": "2.0", "method": "exit" }));
        // This closes the server's input, which ends most servers even if they do not know "exit".
        drop(self.writer);
        // Nothing can wake us when a program ends, so look again and again.
        while matches!(self.child.try_wait(), Ok(None)) && deadline.checked_duration_since(Instant::now()).is_some() {
            thread::sleep(Duration::from_millis(5));
        }
        // Does nothing if the server has ended.
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.last_words
    }
}

/// Finds the unsent text that `message` makes useless.
///
/// A question may wait behind that text and then meet the newer one. This does no harm, because the session drops
/// its answer if it names a document that has changed. A rename is different: the newer text can make it leave out files,
/// and nothing in the answer would show that. Text from before a tab was closed must stay there too.
fn replaceable<'a>(unsent: &'a mut VecDeque<Value>, message: &Value) -> Option<&'a mut Value> {
    let is_change = |message: &Value| message["method"] == "textDocument/didChange";
    let is_close = |message: &Value| message["method"] == "textDocument/didClose";
    let is_rename = |message: &Value| message["method"] == "textDocument/rename";
    let document = |message: &Value| message["params"]["textDocument"]["uri"].clone();
    if !is_change(message) {
        return None;
    }
    let last = unsent.iter_mut().rev().find(|older| {
        is_rename(older) || (is_change(older) || is_close(older)) && document(older) == document(message)
    });
    last.filter(|older| is_change(older))
}

fn write_all(mut input: ChildStdin, messages: &Receiver<Value>, inputs: &SyncSender<Input>) {
    for message in messages {
        if content_length::write_frame(&mut input, &message).is_err() || inputs.send(Input::Written).is_err() {
            return;
        }
    }
}

fn read_all(output: ChildStdout, inputs: &SyncSender<Input>) {
    let mut output = BufReader::new(output);
    let reason = loop {
        match content_length::read_frame::<Message>(&mut output) {
            Ok(Some(message)) => {
                if inputs.send(Input::Message(message)).is_err() {
                    return;
                }
            }
            Ok(None) => break "it ended".into(),
            Err(error) => break format!("it sent a message we cannot read: {error}"),
        }
    };
    let _ = inputs.send(Input::Ended(reason));
}

/// Reads everything, so that the server never waits for us, but keeps only the end.
fn last_line(mut errors: ChildStderr) -> String {
    const KEPT: usize = 4096;
    let mut end = Vec::new();
    let mut chunk = [0; KEPT];
    while let Ok(count @ 1..) = errors.read(&mut chunk) {
        end.extend_from_slice(&chunk[..count]);
        end.drain(..end.len().saturating_sub(KEPT));
    }
    let end = String::from_utf8_lossy(&end);
    end.trim_end().lines().last().unwrap_or_default().to_owned()
}
