//! Lets a test play the language server. The other half is `program.rs`, which superedit starts as its server.

use crate::folder::Folder;
use lsp::Client;
use protocol::{Event, Failure, LanguageAsk, Place, Response, Snapshot, ToUi, ToolCommand, ToolState, content_length};
use serde_json::{Value, json};
use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Duration;
use text::Point;

/// Only so that a broken test fails instead of hanging. Longer than superedit's own patience of 30 seconds.
pub const LIMIT: Duration = Duration::from_secs(60);

/// The protocol's code for a question that a change interrupted.
pub const CONTENT_MODIFIED: i64 = -32801;

/// A client, and the connection on which the test is its server.
pub struct Fake {
    /// `None` once stopped.
    pub client: Option<Client>,
    pub news: Receiver<ToUi>,
    pub input: BufReader<TcpStream>,
    pub output: TcpStream,
    /// Holds the program. The server's name is its file name, because that is how superedit tells servers apart.
    _program: Folder,
}

impl Fake {
    /// Starts a server called `name`, and answers its first message so that it is ready.
    pub fn start(name: &str, folder: &Folder) -> Self {
        Self::start_with(name, folder, json!({}))
    }

    /// The same, for a server with these abilities.
    pub fn start_with(name: &str, folder: &Folder, capabilities: Value) -> Self {
        let fake = Self::initialized(name, folder, capabilities, false);
        assert_eq!(fake.next_news(), tool(name, ToolState::Ready));
        fake
    }

    /// Starts a server that has not said anything yet.
    pub fn silent(name: &str, folder: &Folder, last_words: &str) -> Self {
        Self::launch(name, folder, last_words, false)
    }

    /// An agent can still be waiting for the server to load its project after initialization.
    pub fn initialized(name: &str, folder: &Folder, capabilities: Value, agent: bool) -> Self {
        let mut fake = Self::launch(name, folder, "", agent);
        let hello = fake.expect("initialize");
        fake.reply(&hello, json!({ "capabilities": capabilities }));
        fake.expect("initialized");
        fake
    }

    pub fn launch(name: &str, folder: &Folder, last_words: &str, agent: bool) -> Self {
        // A link needs no copying, but works only on the same disk as the program itself.
        let program = Folder::inside(Path::new(env!("CARGO_TARGET_TMPDIR")));
        let file = program.path(&format!("{name}{}", std::env::consts::EXE_SUFFIX));
        std::fs::hard_link(env!("CARGO_BIN_EXE_fake-language-server"), &file).unwrap();

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let command = ToolCommand { program: file, args: vec![port, last_words.into()] };
        let (send, news) = sync_channel(10_000);
        let client = Client::start(name, &command, folder.root(), &vec![], None, send, agent).unwrap();
        let output = listener.accept().unwrap().0;
        output.set_read_timeout(Some(LIMIT)).unwrap();
        output.set_nodelay(true).unwrap(); // Otherwise each small message can wait for 40 ms.
        let input = BufReader::new(output.try_clone().unwrap());
        let fake = Self { client: Some(client), news, input, output, _program: program };
        assert_eq!(fake.next_news(), tool(name, ToolState::Starting));
        fake
    }

    pub fn client(&self) -> &Client {
        self.client.as_ref().unwrap()
    }

    /// The next message superedit wrote.
    pub fn read(&mut self) -> Value {
        content_length::read_frame(&mut self.input).unwrap().expect("superedit closed the connection")
    }

    /// The next message superedit wrote, which must be this one.
    #[track_caller]
    pub fn expect(&mut self, method: &str) -> Value {
        let message = self.read();
        assert_eq!(message["method"], method, "{message}");
        message
    }

    /// Reads how superedit opens a file that is not on disk, asks about it and closes it. Returns the file and the question.
    pub fn expect_made_up_file(&mut self, method: &str, beside: &str) -> (Value, Value) {
        let folder = |address: &str| address.rsplit_once('/').unwrap().0.to_owned();
        let file = self.expect("textDocument/didOpen")["params"]["textDocument"].clone();
        let address = file["uri"].as_str().unwrap();
        assert!(address != beside && folder(address) == folder(beside), "{address}");
        let question = self.expect(method);
        assert_eq!(self.expect("textDocument/didClose")["params"]["textDocument"]["uri"], file["uri"]);
        (file, question)
    }

    /// Plays rust-analyzer while it takes in changes on disk, until it knows that the made-up file is gone.
    pub fn catch_up(&mut self, beside: &str) {
        const VIEW: &str = "rust-analyzer/viewFileText";
        let (file, question) = self.expect_made_up_file(VIEW, beside);
        self.reply(&question, file["text"].clone());
        let question = self.expect(VIEW);
        self.reply_error(&question, CONTENT_MODIFIED, "content modified");
        let question = self.expect(VIEW);
        assert_eq!(question["params"], json!({ "uri": file["uri"] }));
        self.reply_error(&question, -32603, "file not found");
    }

    /// Writes any message to superedit.
    pub fn write(&mut self, message: Value) {
        content_length::write_frame(&mut self.output, &message).unwrap();
    }

    /// Writes bytes that need not be a message.
    pub fn write_raw(&mut self, bytes: &[u8]) {
        self.output.write_all(bytes).unwrap();
    }

    pub fn reply(&mut self, request: &Value, result: Value) {
        self.write(json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }));
    }

    pub fn reply_error(&mut self, request: &Value, code: i64, message: &str) {
        self.write(json!({ "jsonrpc": "2.0", "id": request["id"], "error": { "code": code, "message": message } }));
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Everything superedit has to say before it waits for the server again. So nobody has to guess how long that takes:
    /// superedit deals with one thing after the other, and this sends it one more thing that needs a reply.
    pub fn read_until_silence(&mut self) -> Vec<Value> {
        self.write(json!({ "jsonrpc": "2.0", "id": "silence", "method": "test/unknown" }));
        let mut messages = vec![];
        loop {
            match self.read() {
                message if message["id"] == "silence" => return messages,
                message => messages.push(message),
            }
        }
    }

    /// Ends the server.
    pub fn hang_up(&self) {
        let _ = self.output.shutdown(std::net::Shutdown::Both);
    }

    pub fn next_news(&self) -> ToUi {
        self.news.recv_timeout(LIMIT).expect("there should be more news")
    }

    /// The next news, which must be the answer to this question. Only that the server is loading or has finished may come before it, and
    /// that it found no problems.
    #[track_caller]
    pub fn answer_to(&self, id: u64) -> Result<Response, Failure> {
        loop {
            match self.next_news() {
                ToUi::Response { id: answered, result } if answered == id => return result,
                ToUi::Event(Event::Tool { state: ToolState::Starting | ToolState::Ready, .. }) => {}
                ToUi::Event(Event::Diagnostics { items, .. }) if items.is_empty() => {}
                other => panic!("expected the answer to {id}, got {other:?}"),
            }
        }
    }

    /// Opens a document, and returns what the server was told.
    pub fn open(&mut self, path: &str, version: u64, text: &str) -> Value {
        self.sync(path, version, text);
        self.expect("textDocument/didOpen")
    }

    pub fn sync(&self, path: &str, version: u64, text: &str) {
        self.client().sync(&Snapshot { path: path.into(), version, text: text.into() });
    }

    /// Asks about a place in version 1 of a document.
    pub fn ask(&self, id: u64, path: &str, (line, utf16): (u32, u32), ask: LanguageAsk) {
        self.client().request(id, Place { path: path.into(), version: 1, point: Point { line, utf16 } }, ask);
    }

    /// Stops the client while the server behaves as it should.
    pub fn stop(mut self) {
        let client = self.client.take().unwrap();
        let stopping = std::thread::spawn(move || client.stop());
        let shutdown = loop {
            let message = self.read();
            if message["method"] == "shutdown" {
                break message;
            }
        };
        // Until it has answered, a server may still ask something and wait for the reply.
        self.write(json!({ "id": "late", "method": "workspace/diagnostic/refresh" }));
        while self.read()["id"] != "late" {}
        self.reply(&shutdown, Value::Null);
        self.expect("exit");
        self.hang_up();
        stopping.join().unwrap();
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.hang_up();
    }
}

impl Folder {
    /// The address of a file in the folder.
    pub fn address(&self, name: &str) -> String {
        lsp::address::from_path(&self.path(name), lsp::address::HERE).unwrap()
    }
}

pub fn tool(name: &str, state: ToolState) -> ToUi {
    ToUi::Event(Event::Tool { name: name.into(), state })
}

pub fn rename() -> LanguageAsk {
    LanguageAsk::Rename { name: "new".into() }
}

/// A range on one line, as servers write it.
pub fn range(line: u32, start: u32, end: u32) -> Value {
    json!({ "start": { "line": line, "character": start }, "end": { "line": line, "character": end } })
}

/// An edit on one line, as servers write it.
pub fn edit(line: u32, start: u32, end: u32) -> Value {
    json!({ "range": range(line, start, end), "newText": "new" })
}
