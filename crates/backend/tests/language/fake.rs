//! Lets a test play both the interface and the language servers, with a real backend between them.

use crate::support::{Interface, PATIENCE, empty_folder, text_of};
use lsp::address::{HERE, from_path};
use protocol::{Event, Failure, LanguageAsk, Place, Request, Response, Snapshot, ToBackend, ToolState, content_length};
use serde_json::{Value, json};
use std::env::consts::EXE_SUFFIX;
use std::io::{BufReader, ErrorKind, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::{fs, thread};
use text::Point;

/// Tells a server what changed on disk.
pub const NEWS: &str = "workspace/didChangeWatchedFiles";

const PROGRAM: &str = env!("CARGO_BIN_EXE_backend-or-fake-server");

/// Starts a backend that finds programs only in `path`, or where it always does.
pub fn start_backend(path: Option<&Path>, change: impl FnOnce(&mut Command)) -> (Child, Interface) {
    let mut command = Command::new(PROGRAM);
    // The one who runs the tests may use an environment of their own.
    command.env_remove("VIRTUAL_ENV").env_remove("CONDA_PREFIX");
    if let Some(path) = path {
        // A home without settings, so that those of the user do not count.
        command.env("PATH", path).env("HOME", path).env("USERPROFILE", path);
    }
    change(&mut command);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let interface = Interface::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
    (child, interface)
}

/// Waits for language servers to be started. They find the test by the port of this address, which `FAKE_SERVER_PORT` must tell them.
pub fn fake_servers() -> (SocketAddr, Receiver<Fake>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, connections) = channel();
    thread::spawn(move || {
        for connection in listener.incoming() {
            let _ = sender.send(Fake::new(connection.unwrap()));
        }
    });
    (address, connections)
}

/// The interface, and what is around it.
pub struct Editor {
    pub interface: Interface,
    pub backend: Child,
    /// An empty folder for the test.
    pub place: PathBuf,
    /// The open folder.
    pub folder: PathBuf,
    /// The only folder where the backend looks for language servers.
    programs: PathBuf,
    /// Where the servers connect to.
    address: SocketAddr,
    connections: Receiver<Fake>,
    /// The names of all servers that were started.
    pub started: Vec<String>,
}

impl Editor {
    /// Starts a backend that can find these language servers. No folder is open yet.
    pub fn start(test: &str, servers: &[&str]) -> Self {
        let place = empty_folder(test);
        let [folder, programs] = ["project", "programs"].map(|name| place.join(name));
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&programs).unwrap();

        let (address, connections) = fake_servers();
        let (backend, interface) = start_backend(Some(&programs), |command| {
            command
                .env("FAKE_SERVER_PORT", address.port().to_string())
                // A relative name does not say which environment is meant, so it counts as none.
                .env("VIRTUAL_ENV", "relative")
                .env_remove("RUSTUP_TOOLCHAIN")
                .env("RUSTUP_AUTO_INSTALL", "1");
        });
        let editor = Self { interface, backend, place, folder, programs, address, connections, started: Vec::new() };
        servers.iter().for_each(|name| editor.install(name));
        editor
    }

    /// The same, with the folder open and trusted.
    pub fn trusted(test: &str, servers: &[&str]) -> Self {
        let mut editor = Self::start(test, servers);
        editor.interface.open(&editor.folder.clone(), true);
        editor
    }

    pub fn install(&self, name: &str) {
        Fake::install(&self.programs, name);
    }

    pub fn program(&self, name: &str) -> PathBuf {
        self.programs.join(format!("{name}{EXE_SUFFIX}"))
    }

    /// Waits for the next server to be started. It has not said anything yet.
    #[track_caller]
    pub fn silent_server(&mut self) -> Fake {
        let fake = self.connections.recv_timeout(PATIENCE).expect("no server was started");
        self.started.push(fake.name.clone());
        fake
    }

    /// Waits for the next server to be started, which must be this one, and makes it ready.
    #[track_caller]
    pub fn server(&mut self, name: &str) -> Fake {
        let mut fake = self.silent_server();
        assert_eq!(fake.name, name);
        fake.begin();
        fake
    }

    /// The same for several that are started at the same time, in any order.
    #[track_caller]
    pub fn servers(&mut self, names: &[&str]) -> Vec<Fake> {
        let mut started = Vec::from_iter(names.iter().map(|_| self.silent_server()));
        started.sort_by_key(|fake| names.iter().position(|name| *name == fake.name));
        assert_eq!(Vec::from_iter(started.iter().map(|fake| &*fake.name)), names);
        started.iter_mut().for_each(Fake::begin);
        started
    }

    pub fn path(&self, name: &str) -> String {
        text_of(&self.folder.join(name))
    }

    pub fn write(&self, name: &str, text: &str) {
        let path = self.folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Opens a document or changes its text.
    pub fn sync(&mut self, name: &str, version: u64, text: &str) {
        let path = self.path(name);
        self.interface.send(&ToBackend::Sync(Snapshot { path, version, text: text.into() }));
    }

    pub fn close(&mut self, name: &str) {
        let path = self.path(name);
        self.interface.send(&ToBackend::Close { path });
    }

    /// Asks about the start of version 1 of a document.
    pub fn request(&mut self, name: &str, ask: LanguageAsk) -> u64 {
        let at = Place { path: self.path(name), version: 1, point: Point { line: 0, utf16: 0 } };
        self.interface.request(Request::Language { at, ask })
    }

    pub fn ask(&mut self, name: &str, ask: LanguageAsk) -> Result<Response, Failure> {
        let id = self.request(name, ask);
        self.interface.answer(id)
    }

    /// Freezes the backend with `-STOP`, or lets it go on with `-CONT`.
    #[cfg(target_os = "linux")]
    pub fn signal(&self, name: &str) {
        let backend = self.backend.id().to_string();
        assert!(Command::new("kill").args([name, &backend]).status().unwrap().success());
        // The signal is only sent by now. Each thread stops a little later, and its state is then `T`.
        let is_frozen = |thread: fs::DirEntry| {
            fs::read_to_string(thread.path().join("stat")).is_ok_and(|text| text.contains(") T "))
        };
        let threads = || fs::read_dir(format!("/proc/{backend}/task")).unwrap().flatten();
        while name == "-STOP" && !threads().all(is_frozen) {}
    }

    /// Changes files that matter to nobody, until the servers must have heard of the first one. Returns what the interface heard meanwhile.
    pub fn change_other_files(&mut self) -> Vec<Event> {
        let mut news = Vec::new();
        for name in ["first.txt", "second.txt"] {
            self.write(name, "");
            let file = self.path(name);
            self.interface.wait_for(|event| {
                news.push(event.clone());
                matches!(event, Event::FileChanged { path, .. } if *path == file)
            });
        }
        news
    }

    /// Makes a Python environment in the open folder by hand, or makes it again. Nobody runs its Python.
    pub fn make_environment(&self, version: &str) {
        let python = self.python();
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        fs::write(python, "").unwrap();
        // In one step, so that nobody sees a half of it.
        let settings = self.place.join("pyvenv.cfg");
        fs::write(&settings, format!("home = {}\nversion = {version}\n", text_of(&self.place))).unwrap();
        fs::rename(settings, self.folder.join(".venv/pyvenv.cfg")).unwrap();
    }

    /// The Python of that environment.
    pub fn python(&self) -> PathBuf {
        self.folder.join(if cfg!(windows) { r".venv\Scripts\python.exe" } else { ".venv/bin/python" })
    }

    /// Waits until the interface hears that a server ended by itself.
    pub fn wait_for_end_of(&mut self, server: &str) {
        self.interface.wait_for(
            |event| matches!(event, Event::Tool { name, state: ToolState::Stopped { .. } } if name == server),
        );
    }

    /// Ends the backend. Returns the names of all servers that were ever started.
    pub fn end(mut self) -> Vec<String> {
        self.interface.close();
        assert!(self.backend.wait().unwrap().success());
        // Connections arrive in order, so all servers have arrived once this one has.
        let hello = ("nobody", Vec::<String>::new(), "", [None::<String>, None, None]);
        content_length::write_frame(&mut TcpStream::connect(self.address).unwrap(), &hello).unwrap();
        let names = std::iter::from_fn(|| Some(self.connections.recv().expect("a server said nothing").name));
        self.started.extend(names.take_while(|name| name != "nobody"));
        self.started
    }
}

/// A language server that was started, played by the test. Dropping it ends the program.
pub struct Fake {
    pub name: String,
    pub args: Vec<String>,
    /// The folder it was started in.
    pub folder: PathBuf,
    /// Its `VIRTUAL_ENV`, `PATH` and `CONDA_PREFIX`. For Rust the two outer ones are `RUSTUP_AUTO_INSTALL` and `RUSTUP_TOOLCHAIN`.
    pub variables: [Option<String>; 3],
    input: BufReader<TcpStream>,
    output: TcpStream,
}

impl Fake {
    /// Puts a language server with this name into a folder.
    pub fn install(folder: &Path, name: &str) -> PathBuf {
        let program = folder.join(format!("{name}{EXE_SUFFIX}"));
        fs::hard_link(PROGRAM, &program).unwrap();
        program
    }

    fn new(output: TcpStream) -> Self {
        output.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut input = BufReader::new(output.try_clone().unwrap());
        let (name, args, folder, variables) = content_length::read_frame(&mut input).unwrap().unwrap();
        Self { name, args, folder, variables, input, output }
    }

    pub fn begin(&mut self) {
        self.begin_with(json!({}));
    }

    pub fn begin_with(&mut self, capabilities: Value) {
        let hello = self.expect("initialize");
        self.reply(&hello, json!({ "capabilities": capabilities }));
        self.expect("initialized");
    }

    /// The next message for the server.
    #[track_caller]
    pub fn next(&mut self) -> Value {
        content_length::read_frame(&mut self.input).unwrap().expect("the server was killed")
    }

    /// The next message for the server, which must be this one. News of the disk can come in between at any time.
    #[track_caller]
    pub fn expect(&mut self, method: &str) -> Value {
        let mut message = self.next();
        while message["method"] == NEWS && method != NEWS {
            message = self.next();
        }
        assert_eq!(message["method"], method, "{message}");
        message
    }

    /// The next message, which must open or change a document. Returns the name of the file and its text.
    #[track_caller]
    pub fn expect_text(&mut self, method: &str) -> (String, String) {
        let params = self.expect(method)["params"].take();
        let text = params["textDocument"]["text"].as_str().or(params["contentChanges"][0]["text"].as_str());
        let address = params["textDocument"]["uri"].as_str().unwrap();
        (address.rsplit('/').next().unwrap().into(), text.unwrap().into())
    }

    /// The next two messages, which must open documents. A new server hears of them in any order. This returns them sorted.
    #[track_caller]
    pub fn expect_two_documents(&mut self) -> [(String, String); 2] {
        let mut documents = [self.expect_text("textDocument/didOpen"), self.expect_text("textDocument/didOpen")];
        documents.sort();
        documents
    }

    /// Prints this and ends, like a tool that answers one question.
    pub fn print(mut self, text: &str) {
        self.output.write_all(text.as_bytes()).unwrap();
    }

    fn write(&mut self, message: Value) {
        content_length::write_frame(&mut self.output, &message).unwrap();
    }

    pub fn reply(&mut self, question: &Value, result: Value) {
        self.write(json!({ "id": question["id"], "result": result }));
    }

    /// Answers a rename: only the first letter of the document has to change.
    pub fn reply_with_edit(&mut self, question: &Value) {
        self.reply_with_edit_of(question, question["params"]["textDocument"]["uri"].as_str().unwrap());
    }

    /// The same for the file with this address.
    pub fn reply_with_edit_of(&mut self, question: &Value, address: &str) {
        let range = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
        self.reply(question, json!({ "changes": { address: [{ "range": range, "newText": "new" }] } }));
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.write(json!({ "method": method, "params": params }));
    }

    /// Reports on the first text of each of these documents, which this server was told in this order.
    pub fn find_no_problems(&mut self, documents: &[String]) {
        for (path, number) in documents.iter().zip(1..) {
            let report = json!({ "uri": address(path), "version": number, "diagnostics": [] });
            self.notify("textDocument/publishDiagnostics", report);
        }
    }

    /// Whether the program runs and has nothing new to read.
    pub fn is_waiting(&self) -> bool {
        self.output.set_nonblocking(true).unwrap();
        let result = self.output.peek(&mut [0]);
        self.output.set_nonblocking(false).unwrap();
        result.is_err_and(|error| error.kind() == ErrorKind::WouldBlock)
    }

    /// Waits until the backend stops this server, and lets it end.
    #[track_caller]
    pub fn expect_stop(mut self) {
        self.expect("shutdown");
    }

    /// Reads until the program is gone. It does not go by itself, so it must be killed.
    pub fn wait_until_killed(mut self) {
        loop {
            match content_length::read_frame::<Value>(&mut self.input) {
                Ok(Some(_)) => {}
                Ok(None) => return,
                // It was killed in the middle of a message. Windows has its own way to say that a program is gone.
                Err(error) if matches!(error.kind(), ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset) => return,
                Err(error) => panic!("{error}"),
            }
        }
    }
}

pub fn rename() -> LanguageAsk {
    LanguageAsk::Rename { name: "new".into() }
}

pub fn address(path: &str) -> String {
    from_path(path, HERE).unwrap()
}
