//! A real agent connection, with real language servers or one whose replies the test controls.

use super::*;
use protocol::content_length;
use std::net::{TcpListener, TcpStream};

impl Project {
    fn trusted(name: &str) -> Self {
        let project = Self::new(name);
        fs::create_dir_all(project.state()).unwrap();
        fs::write(project.answers(), json!({project.folder.to_str().unwrap(): true}).to_string()).unwrap();
        project.git(&["init", "-q"]);
        project
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(&self.folder)
            .env("HOME", &self.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn tools(&self, tools: Value) {
        let config = self.home.join(".config/superedit");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("tools.json"), tools.to_string()).unwrap();
    }

    fn write(&self, file: &str, text: impl AsRef<[u8]>) {
        let path = self.folder.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn missing(&self) -> Agent {
        self.tools(json!({"tsc":["missing-server"]}));
        self.agent()
    }
}

impl Agent {
    fn problems(&mut self, file: &str) -> String {
        let start = Instant::now();
        loop {
            let answer = self.page(json!({"file":file}));
            if !answer.contains("Still loading, ask again") || start.elapsed() >= LIMIT {
                return answer;
            }
        }
    }

    fn page(&mut self, arguments: Value) -> String {
        let answer = self.ask("tools/call", json!({"name":"problems","arguments":arguments}));
        answer["content"][0]["text"].as_str().expect("a tool answer").into()
    }

    fn check(&mut self, id: u32) {
        let params = json!({"name":"problems","arguments":{"file":"a.js"}});
        self.send(json!({"jsonrpc":"2.0","method":"tools/call","id":id,"params":params}));
    }
}

#[test]
fn only_four_agents_can_use_servers_and_a_slot_outlives_no_agent() {
    let project = Project::trusted("slots");
    project.write("a.js", "");
    let mut agents: Vec<_> = (0..5).map(|_| project.missing()).collect();
    let mut fifth = agents.pop().unwrap();
    fifth.call(0);
    assert_eq!(fifth.next(), tool_answer(0, project.folder.to_str().unwrap(), false));
    let starts = |agent: &mut Agent| assert!(agent.problems("a.js").contains("missing-server was not found"));
    agents.iter_mut().for_each(starts);
    // A normal agent keeps its slot past the first two-second idle check.
    thread::sleep(Duration::from_secs(3));
    assert_eq!(fifth.problems("a.js"), "All four slots are busy. Try again.");
    drop(agents.pop());
    starts(&mut fifth);
    assert!(fifth.end().is_empty());
    starts(&mut project.missing());
    for agent in agents {
        assert!(agent.end().is_empty());
    }
}

#[test]
fn nothing_about_a_file_before_trust_or_outside_the_copy() {
    let project = Project::trusted("paths");
    fs::remove_file(project.answers()).unwrap();
    let mut agent = project.missing();
    assert_eq!(agent.problems("absent.js"), NOT_TRUSTED);
    let slots = if cfg!(target_os = "linux") { project.home.join(".local/state/superedit") } else { project.state() };
    assert!(!slots.join("agent-1.lock").exists());
    fs::write(project.answers(), json!({project.folder.to_str().unwrap(): true}).to_string()).unwrap();
    for file in ["ok.js", ".git/a.js", ".env.js", ".ENV/a.js", "sub/private.js", "other/a.js", "a:b.js"] {
        if !cfg!(windows) || !file.contains(':') {
            project.write(file, "");
        }
    }
    project.write(".gitignore", "private.js\n");
    project.git(&["init", "-q", "other"]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("ok.js", project.folder.join("link.js")).unwrap();
        std::os::unix::fs::symlink("sub", project.folder.join("alias")).unwrap();
        project.write("sub/open.js", "");
    }
    for file in [
        ".git/a.js",
        ".env.js",
        ".ENV/a.js",
        "other/a.js",
        "sub/../ok.js",
        "link.js",
        "alias/open.js",
        "a:b.js",
        "/ok.js",
        "../ok.js",
        "NUL.js",
    ] {
        let answer = agent.problems(file);
        assert!(answer.contains("Choose a regular"), "{file}: {answer}");
    }
    assert_eq!(agent.problems("sub/private.js"), agent.problems("sub/missing.js"));
    project.write("bad.js", [0xff]);
    assert!(agent.problems("bad.js").contains("UTF-8"));
    assert!(agent.problems("./ok.js").contains("missing-server"));
    fs::hard_link(project.folder.join("sub/private.js"), project.folder.join("alias.js")).unwrap();
    assert!(agent.problems("alias.js").contains("Choose a regular"));
    project.write("big.js", vec![b'x'; text::MAX_BYTES + 1]);
    assert!(agent.problems("big.js").contains("8 MiB"));
    assert!(agent.problems("plain.txt").contains("No language server"));
    assert!(agent.problems("ok.js").contains("missing-server"));
    fs::rename(project.folder.join(".git"), project.home.join("aside")).unwrap();
    project.git(&["init", "-q"]);
    assert!(agent.problems("ok.js").contains("working copy changed"));
    assert!(agent.end().is_empty());

    // Here the parent directory belongs to the checkout that runs this test.
    fs::rename(project.folder.join(".git"), project.home.join("other")).unwrap();
    project.write("sub/.gitignore", "/nested.js\n");
    project.write("sub/nested.js", "");
    let mut agent = Agent::start(project.superedit().env("GIT_CEILING_DIRECTORIES", &project.home));
    for ignored in ["sub/private.js", "sub/nested.js"] {
        assert_eq!(agent.problems(ignored), agent.problems("sub/missing.js"));
    }
    assert!(agent.problems("ok.js").contains("missing-server"));
    assert!(agent.end().is_empty());
}

#[test]
fn real_python_servers_see_only_the_saved_text_of_their_own_copy() {
    let project = Project::trusted("copies");
    project.write("a.py", "x: str = 1\nimport os\n");
    project.git(&["add", "a.py"]);
    project.git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "first",
    ]);
    project.git(&["worktree", "add", "-q", "--detach", "../second"]);
    let second = Project { folder: project.home.join("second"), home: project.home.clone() };
    second.write("a.py", "x: str = 'ok'\n");
    fs::write(
        project.answers(),
        json!({project.folder.to_str().unwrap():true,second.folder.to_str().unwrap():true}).to_string(),
    )
    .unwrap();
    let mut first = project.agent();
    let mut other = Agent::start(second.superedit().env("GIT_DIR", project.folder.join(".git")));
    for (agent, expected) in [
        (&mut first, &["invalid-assignment", "F401"][..]),
        (&mut other, &["ty reports no problems", "ruff reports no problems"][..]),
    ] {
        let answer = agent.problems("a.py");
        for what in expected {
            assert!(answer.contains(what), "{answer}");
        }
    }
    let choices = json!({project.folder.to_str().unwrap(): {"Python":"missing-venv"}});
    fs::write(project.state().join("environments.json"), choices.to_string()).unwrap();
    let warning = first.problems("a.py");
    assert!(
        warning.contains("ty unchecked") && warning.contains("missing-venv") && warning.contains("F401"),
        "{warning}"
    );
    assert!(first.end().is_empty() && other.end().is_empty());
}

#[test]
fn the_zig_warning_stays_with_the_unchecked_zig_report() {
    let project = Project::trusted("zig-warning");
    project.write("build.zig.zon", r#".{ .minimum_zig_version = "99.0.0", }"#);
    project.write("a.zig", "const x = ;\n");
    project.write("b.js", "");
    let mut agent = project.missing();
    let zig = agent.problems("a.zig");
    assert!(zig.contains("build.zig.zon needs Zig 99.0.0"), "{zig}");
    assert!(zig.contains("zls unchecked") && zig.contains("Check the saved file with Zig"), "{zig}");
    let other = agent.problems("b.js");
    assert!(other.contains("missing-server") && !other.contains("build.zig.zon"), "{other}");
    assert!(agent.end().is_empty());
}

#[test]
fn real_rust_reports_a_file_that_the_project_does_not_use() {
    let project = Project::trusted("rust");
    project.write("Cargo.toml", "[package]\nname = \"x\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n");
    project.write("src/lib.rs", "");
    project.write("src/new.rs", "pub fn new() {}\n");
    let mut agent = project.agent();
    let answer = agent.problems("src/new.rs");
    assert!(answer.contains("rust-analyzer") && answer.contains("unlinked-file"), "{answer}");
    assert!(agent.end().is_empty());
}

// The test plays a server through a socket. It keeps the socket open even if superedit dies, until the system closes it.
struct Server(BufReader<TcpStream>);

impl Server {
    fn start(project: &Project) -> (Agent, Self) {
        Self::for_file(project, "tsc", "a.js", false)
    }

    fn for_file(project: &Project, tool: &str, file: &str, short_idle: bool) -> (Agent, Self) {
        let (listener, command) = Self::listen();
        let agent = Self::check(project, file, short_idle, json!({tool:command}));
        (agent, Self::accept(listener))
    }

    fn python(project: &Project) -> (Agent, Self, Self) {
        let (ty, types) = Self::listen();
        let (ruff, lint) = Self::listen();
        let agent = Self::check(project, "a.py", false, json!({"ty":types,"ruff":lint}));
        (agent, Self::accept(ty), Self::accept(ruff))
    }

    fn listen() -> (TcpListener, Value) {
        const FORWARD: &str = r#"
import os, socket, sys, threading
connection = socket.create_connection(('127.0.0.1', int(sys.argv[1])))
def send():
    # A buffered read holds a lock that Python needs when the test disconnects.
    while data := os.read(sys.stdin.fileno(), 65536):
        connection.sendall(data)
threading.Thread(target=send, daemon=True).start()
while data := connection.recv(65536):
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()
"#;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let command = json!([python, "-c", FORWARD, listener.local_addr().unwrap().port().to_string()]);
        (listener, command)
    }

    fn check(project: &Project, file: &str, short_idle: bool, tools: Value) -> Agent {
        project.tools(tools);
        project.write(file, "first\r\n");
        let mut agent = Agent::start(&mut project.agent_command(short_idle));
        assert_eq!(agent.ask("tools/list", json!({}))["tools"][1]["name"], "problems");
        agent.send(json!({"method":"tools/call","id":1,"params":{"name":"problems","arguments":{"file":file}}}));
        agent
    }

    fn accept(listener: TcpListener) -> Self {
        let (send, receive) = mpsc::channel();
        thread::spawn(move || drop(send.send(listener.accept().unwrap().0)));
        let socket = receive.recv_timeout(LIMIT).unwrap();
        socket.set_read_timeout(Some(LIMIT)).unwrap();
        Self(BufReader::new(socket))
    }

    fn until(&mut self, method: &str) -> Value {
        loop {
            let message: Value = content_length::read_frame(&mut self.0).unwrap().unwrap();
            if message["method"] == method {
                return message;
            }
        }
    }

    fn open(&mut self) -> Value {
        let init = self.until("initialize");
        self.send(json!({"id":init["id"], "result":{"capabilities":{}}}));
        self.until("textDocument/didOpen")["params"]["textDocument"].take()
    }

    fn send(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        content_length::write_frame(self.0.get_mut(), &message).unwrap();
    }

    fn report(&mut self, document: &Value, message: &str) {
        let range = json!({"start":{"line":0,"character":1},"end":{"line":0,"character":3}});
        let diagnostic = json!({"range":range,"severity":2,"message":message,"source":"compiler"});
        let params = json!({"uri":document["uri"],"version":document["version"],"diagnostics":[diagnostic]});
        self.send(json!({"method":"textDocument/publishDiagnostics","params":params}));
    }

    fn gone(mut self) {
        loop {
            match content_length::read_frame::<Value>(&mut self.0) {
                Ok(None) => return,
                Ok(Some(_)) => {}
                Err(error) if error.kind() == io::ErrorKind::ConnectionReset => return,
                Err(error) => panic!("{error}"),
            }
        }
    }
}

#[test]
fn a_changed_file_is_checked_again_once_and_long_messages_continue_without_loss() {
    let project = Project::trusted("pages");
    let (mut agent, mut server) = Server::start(&project);
    let first = server.open();
    assert_eq!(first["text"], "first\r\n");
    for id in 2..=10 {
        agent.call(id);
    }
    agent.cancel(5);
    project.write("a.js", "saved\r\n");
    server.report(&first, "old result");
    let saved = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    assert_eq!(saved["text"], "saved\r\n");
    let long = "🐚".repeat(9000);
    server.report(&first, "late result");
    server.report(&saved, &long);
    let answer = agent.next();
    assert_eq!(answer["id"], 1);
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    let (start, cursor) = text.split_once("\nMore. Repeat with cursor ").unwrap();
    for id in (2..=10).filter(|id| *id != 5) {
        assert_eq!(agent.next()["id"], id);
    }
    let rest = agent.page(json!({"file":"a.js","cursor":cursor}));
    assert!((start.to_owned() + &rest).ends_with(&format!("1:2-1:4 Warning compiler (no rule): {long}")));
    agent.check(11);
    let next = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    server.report(&next, &long);
    let answer = agent.next();
    let (_, cursor) = answer["result"]["content"][0]["text"].as_str().unwrap().split_once("cursor ").unwrap();
    project.write("a.js", "third");
    agent.send(
        json!({"method":"tools/call","id":12,"params":{"name":"problems","arguments":{"file":"a.js","cursor":cursor}}}),
    );
    let new = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    server.report(&new, "new report");
    let answer = agent.next().to_string();
    assert!(answer.contains("Starting again") && answer.contains("new report"), "{answer}");
    agent.check(13);
    for content in ["fourth", "fifth"] {
        let old = server.until("textDocument/didOpen")["params"]["textDocument"].take();
        project.write("a.js", content);
        server.report(&old, "old result");
    }
    assert!(agent.next().to_string().contains("changed twice"));
    assert!(agent.end().is_empty());
    server.gone();
}

#[test]
fn loading_goes_on_after_the_first_call_and_unversioned_reports_are_unchecked() {
    let project = Project::trusted("loading");
    let (mut agent, mut server) = Server::start(&project);
    let answer = agent.next();
    assert!(answer.to_string().contains("Still loading, ask again"), "{answer}");
    let mut document = server.open();
    server.report(&document, "ready now");
    assert!(agent.problems("a.js").contains("ready now"));
    agent.check(2);
    document = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    document["version"] = Value::Null;
    server.report(&document, "unconfirmed");
    let answer = agent.next().to_string();
    assert!(answer.contains("unchecked") && !answer.contains("unconfirmed"), "{answer}");
    agent.check(3);
    server.until("textDocument/didOpen");
    drop(server);
    let answer = agent.next().to_string();
    assert!(answer.contains("stopped") && answer.contains("Ask again."), "{answer}");
    assert!(agent.end().is_empty());
}

#[test]
fn two_files_with_the_same_text_do_not_share_an_unfinished_check() {
    let project = Project::trusted("same-text");
    project.write("b.js", "first\r\n");
    let (mut agent, mut server) = Server::start(&project);
    let first = server.open();
    assert!(agent.next().to_string().contains("Still loading"));

    let params = json!({"name":"problems","arguments":{"file":"b.js"}});
    agent.send(json!({"method":"tools/call","id":2,"params":params}));
    let second = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    assert!(second["uri"].as_str().unwrap().ends_with("/b.js"));
    assert_eq!(first["text"], second["text"]);
    server.report(&first, "late report");
    server.report(&second, "second file");
    let answer = agent.next().to_string();
    assert!(answer.contains("second file") && !answer.contains("late report"), "{answer}");
    assert!(agent.end().is_empty());
}

#[test]
fn a_late_unversioned_report_ends_the_wait_on_retry() {
    let project = Project::trusted("late-unversioned");
    let (mut agent, mut server) = Server::start(&project);
    assert!(agent.next().to_string().contains("Still loading"));
    let mut document = server.open();
    document["version"] = Value::Null;
    server.report(&document, "unconfirmed");
    // The reply proves that the session saw the report before the retry.
    server.send(json!({"id":77,"method":"window/workDoneProgress/create","params":{"token":"done"}}));
    let reply: Value = content_length::read_frame(&mut server.0).unwrap().unwrap();
    assert_eq!(reply["id"], 77);
    agent.check(2);
    let answer = agent.answers.recv_timeout(Duration::from_secs(15)).unwrap().to_string();
    assert!(
        answer.contains("unchecked") && !answer.contains("Still loading") && !answer.contains("unconfirmed"),
        "{answer}"
    );
    assert!(agent.end().is_empty());
}

#[test]
fn cancelling_a_check_finishes_cleanup_before_the_next_call() {
    let project = Project::trusted("cancel-cleanup");
    let (mut agent, mut server) = Server::start(&project);
    server.open();
    agent.call(2);
    agent.cancel(1);
    let shutdown = server.until("shutdown");
    // The reader can answer a ping. The next tool call must wait for the server to finish.
    agent.is_read();
    server.send(json!({"id":shutdown["id"],"result":null}));
    server.until("exit");
    drop(server);
    assert_eq!(agent.next(), tool_answer(2, project.folder.to_str().unwrap(), false));
    assert!(agent.end().is_empty());
}

#[test]
fn revocation_cancellation_and_a_killed_agent_end_a_stuck_server() {
    for ending in ["revoked", "cancelled", "killed", "eof", "idle"] {
        let project = Project::trusted(ending);
        let (mut agent, mut server) = Server::start(&project);
        if ending == "idle" {
            let document = server.open();
            server.report(&document, "idle");
            assert!(agent.next().to_string().contains("idle"));
            server.until("textDocument/didClose");
            // Nobody knows what a damaged file has said, so the trust goes on.
            fs::write(project.answers(), "{\"").unwrap();
            agent.call(2);
            assert_eq!(agent.next(), tool_answer(2, project.folder.to_str().unwrap(), false));
            fs::remove_file(project.answers()).unwrap();
            server.gone();
            agent.call(3);
            assert_eq!(agent.next(), tool_answer(3, NOT_TRUSTED, true));
            continue;
        }
        server.until("initialize");
        match ending {
            "revoked" => {
                fs::remove_file(project.answers()).unwrap();
                // A final trust check after the 30 second timeout would give the same answer too late.
                let answer = agent.answers.recv_timeout(Duration::from_secs(15)).unwrap();
                assert_eq!(answer, tool_answer(1, NOT_TRUSTED, true));
            }
            "cancelled" => {
                agent.cancel(1);
                agent.call(2);
                assert_eq!(agent.next(), tool_answer(2, project.folder.to_str().unwrap(), false));
            }
            "killed" => drop(agent),
            _ => {
                agent.end();
            }
        }
        server.gone();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn waiting_for_a_report_does_not_read_trust_on_every_message() {
    use rustix::fs::inotify;
    use std::mem::MaybeUninit;

    let project = Project::trusted("trust-rechecks");
    let (mut agent, mut server) = Server::start(&project);
    let watch = inotify::init(inotify::CreateFlags::NONBLOCK).unwrap();
    // Include closes so the kernel cannot coalesce consecutive opens.
    let events = inotify::WatchFlags::OPEN | inotify::WatchFlags::CLOSE_NOWRITE;
    let start = Instant::now();
    inotify::add_watch(&watch, project.answers(), events).unwrap();
    let document = server.open();
    server.report(&document, "ready");
    assert!(agent.next().to_string().contains("ready"));
    assert!(agent.end().is_empty());

    let mut buffer = [MaybeUninit::uninit(); 4096];
    let mut reader = inotify::Reader::new(&watch, &mut buffer);
    let mut opens = 0;
    loop {
        match reader.next() {
            Ok(event) => opens += u64::from(event.events().contains(inotify::ReadFlags::OPEN)),
            Err(rustix::io::Errno::AGAIN) => break,
            Err(error) => panic!("{error}"),
        }
    }
    // Allow a recheck already due when we began watching, one every two seconds and the final check.
    let elapsed = start.elapsed();
    assert!((1..=2 + elapsed.as_secs() / 2).contains(&opens), "{opens} reads in {elapsed:?}");
}

#[test]
fn the_first_call_after_an_import_changes_sees_the_new_type() {
    let project = Project::trusted("imports");
    project.write("a.py", "from lib import get\n\nx: str = get()\n");
    project.write("lib.py", "def get() -> str: return 'yes'\n");
    let mut agent = project.agent();
    assert!(agent.problems("a.py").contains("ty reports no problems"));
    project.write("lib.py", "def get() -> int: return 42\n");
    let answer = agent.problems("a.py");
    assert!(answer.contains("invalid-assignment"), "{answer}");
    assert!(agent.end().is_empty());
}

#[test]
fn a_rust_answer_explains_which_errors_are_missing() {
    let project = Project::trusted("compiler");
    project.write("Cargo.toml", "[package]\nname = \"x\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n");
    project.write("src/lib.rs", "pub fn broken() -> u32 { missing_name }\n");
    let mut agent = project.agent();
    let answer = agent.problems("src/lib.rs");
    let last = answer.lines().last().unwrap();
    assert!(last.contains("compiler errors") && last.ends_with("run `cargo check`."), "{answer}");
    if !answer.contains("missing_name") {
        assert!(last.contains("rust-analyzer returned an empty list"), "{answer}");
    }
    assert!(!answer.contains("0 lines omitted"));
    assert!(agent.end().is_empty());
}

#[test]
fn an_empty_push_does_not_mean_the_server_is_done() {
    let project = Project::trusted("push");
    project.write("a.c", "int x = 0;\n");
    let mut agent = project.agent();
    let answer = agent.problems("a.c");
    assert!(answer.lines().any(|line| line.contains("clangd") && line.contains("more may follow")), "{answer}");
    assert!(agent.end().is_empty());
}

#[test]
fn a_refresh_withdraws_only_that_servers_report_until_the_replacement_arrives() {
    let project = Project::trusted("refresh");
    let (mut agent, mut ty, mut ruff) = Server::python(&project);
    let pull = |server: &mut Server| {
        let init = server.until("initialize");
        server.send(json!({"id":init["id"],"result":{"capabilities":{"diagnosticProvider":{}}}}));
        server.until("textDocument/diagnostic")
    };
    let report = |server: &mut Server, request: Value, message: &str| {
        let point = json!({"line":0,"character":0});
        let item = json!({"range":{"start":point,"end":point},"message":message});
        server.send(json!({"id":request["id"],"result":{"kind":"full","items":[item]}}));
    };
    let refresh = |server: &mut Server| {
        server.send(json!({"id":77,"method":"workspace/diagnostic/refresh"}));
        server.until("textDocument/diagnostic")
    };

    // Hold Ruff's answer until ty has withdrawn its own, so the call cannot finish before the refresh.
    let first = pull(&mut ty);
    report(&mut ty, first, "withdrawn");
    let types = refresh(&mut ty);
    let lint = pull(&mut ruff);
    report(&mut ruff, lint, &"still current ".repeat(3000));
    let answer = agent.next();
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("ty unchecked") && !text.contains("withdrawn"));
    assert!(text.contains("still current"));
    let (_, cursor) = text.split_once("More. Repeat with cursor ").unwrap();

    // Ruff now withdraws the paginated answer while the same file is still open.
    let lint = refresh(&mut ruff);
    report(&mut ty, types, "new types");
    report(&mut ruff, lint, "new lint");
    let answer = agent.page(json!({"file":"a.py","cursor":cursor}));
    assert!(answer.contains("Starting again") && !answer.contains("still current"));
    assert!(answer.contains("new types") && answer.contains("new lint"), "{answer}");
    assert!(agent.end().is_empty());
}

#[test]
fn a_crash_during_a_pull_keeps_only_current_pushes() {
    let publish = |server: &mut Server, message: &str| {
        let init = server.until("initialize");
        server.send(json!({"id":init["id"],"result":{"capabilities":{"diagnosticProvider":{}}}}));
        let mut document = server.until("textDocument/didOpen")["params"]["textDocument"].take();
        let pull = server.until("textDocument/diagnostic");
        server.report(&document, message);
        document["version"] = json!(0);
        server.report(&document, "stale");
        pull
    };
    for interrupted in [false, true] {
        let project = Project::trusted("crash-during-pull");
        let (mut agent, mut ty, mut ruff) = Server::python(&project);
        publish(&mut ty, "current finding");
        let old = publish(&mut ruff, "withdrawn");
        // A refresh must withdraw even a partial answer that has already reached the agent.
        if interrupted {
            ruff.send(json!({"id":old["id"],"error":{"code":-32802,"message":"cancelled"}}));
        }
        ruff.send(json!({"id":77,"method":"workspace/diagnostic/refresh"}));
        if !interrupted {
            ruff.send(json!({"id":old["id"],"result":{"kind":"full","items":[]}}));
        }
        ruff.until("textDocument/diagnostic");
        drop((ty, ruff));

        let answer = agent.next().to_string();
        assert!(answer.contains("ty incomplete") && answer.contains("current finding"), "{answer}");
        assert!(
            answer.contains("ruff unchecked") && !answer.contains("withdrawn") && !answer.contains("stale"),
            "{answer}"
        );
        assert!(agent.end().is_empty());
    }
}

#[test]
fn an_unfinished_pull_keeps_the_problems_sent_before_it_failed() {
    let project = Project::trusted("unfinished");
    let (mut agent, mut ty, mut ruff) = Server::python(&project);
    let init = ty.until("initialize");
    ty.send(json!({"id":init["id"],"result":{"capabilities":{"diagnosticProvider":{}}}}));
    let doc = ty.until("textDocument/didOpen")["params"]["textDocument"].take();
    let first = ty.until("textDocument/diagnostic");
    ty.report(&doc, "before interruption");
    ty.send(json!({"id":first["id"],"error":{"code":-32802,"message":"cancelled"}}));
    ty.report(&doc, "after interruption");
    // Keep Ruff pending until ty has processed the late push.
    ty.send(json!({"id":88,"method":"window/workDoneProgress/create","params":{"token":"done"}}));
    let reply: Value = content_length::read_frame(&mut ty.0).unwrap().unwrap();
    assert_eq!(reply["id"], 88);
    let doc = ruff.open();
    ruff.report(&doc, "lint");
    let answer = agent.next().to_string();
    assert!(
        answer.contains("ty incomplete")
            && answer.contains("before interruption")
            && !answer.contains("after interruption"),
        "{answer}"
    );
    assert!(agent.end().is_empty());
}

#[test]
fn a_versioned_push_counts_beside_an_empty_pull_only_for_its_own_text() {
    let project = Project::trusted("mixed");
    let (mut agent, mut server) = Server::start(&project);
    let init = server.until("initialize");
    server.send(json!({"id":init["id"], "result":{"capabilities":{"diagnosticProvider":{}}}}));
    for id in 1..=3 {
        if id != 1 {
            agent.check(id);
        }
        let mut document = server.until("textDocument/didOpen")["params"]["textDocument"].take();
        let pull = server.until("textDocument/diagnostic");
        if id != 2 {
            server.report(&document, "for this version");
        }
        document["version"] = json!(0);
        server.report(&document, "stale");
        document["version"] = Value::Null;
        server.report(&document, "unversioned");
        if id == 3 {
            server.send(json!({"id":pull["id"],"error":{"code":-32802,"message":"cancelled"}}));
        } else {
            server.send(json!({"id":pull["id"],"result":{"kind":"full","items":[]}}));
        }
        let answer = agent.next().to_string();
        assert_eq!(answer.contains("for this version"), id != 2, "{answer}");
        assert_eq!(answer.contains("incomplete"), id == 3, "{answer}");
        assert!(!answer.contains("stale") && !answer.contains("compiler (no rule): unversioned"), "{answer}");
        assert_eq!(answer.contains("tsc reports no problems"), id == 2, "{answer}");
    }
    assert!(agent.end().is_empty());
}

#[test]
fn the_same_file_can_have_two_different_reports() {
    let project = Project::trusted("cursors");
    let (mut agent, mut server) = Server::start(&project);
    let first = server.open();
    server.report(&first, &"a".repeat(35000));
    let answer = agent.next();
    let (_, cursor) = answer["result"]["content"][0]["text"].as_str().unwrap().split_once("cursor ").unwrap();
    agent.check(2);
    let second = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    server.report(&second, &"b".repeat(35000));
    let next = agent.next();
    let (_, other) = next["result"]["content"][0]["text"].as_str().unwrap().split_once("cursor ").unwrap();
    assert_ne!(cursor, other);
    agent.send(
        json!({"method":"tools/call","id":3,"params":{"name":"problems","arguments":{"file":"a.js","cursor":cursor}}}),
    );
    let again = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    server.report(&again, "third report");
    let answer = agent.next().to_string();
    assert!(answer.contains("Starting again") && answer.contains("third report"), "{answer}");
    assert!(agent.end().is_empty());
}

#[test]
fn refusing_a_file_does_not_lose_the_running_server() {
    let project = Project::trusted("warm");
    project.write("tracked.js", "");
    project.git(&["add", "tracked.js"]);
    project.write("private.js", "");
    project.write(".gitignore", "tracked.js\nprivate.js\n");
    let (mut agent, mut server) = Server::start(&project);
    let first = server.open();
    server.report(&first, "before refusal");
    assert!(agent.next().to_string().contains("before refusal"));
    assert_eq!(agent.problems("private.js"), agent.problems("missing.js"));
    agent.check(2);
    let second = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    server.report(&second, "still here");
    assert!(agent.next().to_string().contains("still here"));
    agent.send(json!({"method":"tools/call","id":3,"params":{"name":"problems","arguments":{"file":"tracked.js"}}}));
    let tracked = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    server.report(&tracked, "tracked file");
    assert!(agent.next().to_string().contains("tracked file"));
    assert!(agent.end().is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn an_idle_host_loses_its_servers_but_can_keep_calling() {
    let project = Project::trusted("expires");
    let (mut agent, mut server) = Server::for_file(&project, "tsc", "a.js", true);
    let document = server.open();
    server.report(&document, "done");
    assert!(agent.next().to_string().contains("done"));
    server.0.get_ref().set_read_timeout(Some(Duration::from_secs(12))).unwrap();
    server.gone();
    agent.call(2);
    assert_eq!(agent.next(), tool_answer(2, project.folder.to_str().unwrap(), false));
    assert!(agent.end().is_empty());
}

#[test]
fn a_rust_report_before_the_first_loading_notice_cannot_answer_the_call() {
    let project = Project::trusted("early");
    let (mut agent, mut server) = Server::for_file(&project, "rust-analyzer", "lib.rs", false);
    let init = server.until("initialize");
    server.send(json!({"id":init["id"],"result":{"capabilities":{"diagnosticProvider":{}}}}));
    let pull = server.until("textDocument/diagnostic");
    let point = json!({"line":0,"character":0});
    let item = json!({"range":{"start":point,"end":point},"message":"too early"});
    server.send(json!({"id":pull["id"],"result":{"kind":"full","items":[item]}}));
    let answer = agent.next().to_string();
    assert!(answer.contains("Still loading") && !answer.contains("too early"), "{answer}");
    server.send(json!({"method":"experimental/serverStatus","params":{"quiescent":true,"health":"ok"}}));
    let again = server.until("textDocument/diagnostic");
    server.send(json!({"id":again["id"],"result":{"kind":"full","items":[]}}));
    assert!(agent.problems("lib.rs").contains("returned an empty list"));
    assert!(agent.end().is_empty());
}

#[test]
fn a_retry_sees_an_import_changed_after_the_report() {
    retry_after_an_edit(true);
}

#[test]
fn a_retry_sees_an_import_changed_while_waiting_for_a_report() {
    retry_after_an_edit(false);
}

fn retry_after_an_edit(reported: bool) {
    let project = Project::trusted("retry");
    project.write("b.js", "first");
    let (mut agent, mut server) = Server::start(&project);
    let first = server.open();
    assert!(agent.next().to_string().contains("Still loading"));
    if reported {
        server.report(&first, "before edit");
    }
    project.write("b.js", "second");
    agent.check(2);
    let changed = server.until("workspace/didChangeWatchedFiles");
    assert!(changed.to_string().contains("b.js"));
    let next = server.until("textDocument/didOpen")["params"]["textDocument"].take();
    server.report(&first, "before edit");
    server.report(&next, "after edit");
    let answer = agent.next().to_string();
    assert!(answer.contains("after edit") && !answer.contains("before edit"), "{answer}");
    assert!(agent.end().is_empty());
}

#[test]
fn javascript_type_coverage_is_part_of_the_answer_even_when_nothing_was_found() {
    let project = Project::trusted("javascript-types");
    project.write("a.js", "Math.flor(1);");
    let mut agent = project.agent();
    for config in [None, Some(false), Some(true)] {
        if let Some(check) = config {
            project.write("jsconfig.json", json!({"compilerOptions":{"checkJs":check}}).to_string());
        }
        let answer = agent.problems("a.js");
        assert_eq!(answer.contains("JavaScript types were not checked"), config != Some(true), "{answer}");
        assert_eq!(answer.contains("2551"), config == Some(true), "{answer}");
        assert!(!answer.contains("reports no problems"), "{answer}");
    }
    project.write("jsconfig.json", "{ broken");
    let answer = agent.problems("a.js");
    assert!(answer.contains("Could not tell whether TypeScript checked JavaScript types"), "{answer}");
    assert!(agent.end().is_empty());
}
