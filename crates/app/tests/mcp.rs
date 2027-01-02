//! Talks to `superedit mcp` as the program of an AI agent does: with the real program, through its standard input and output.
//! `SUPEREDIT_PROGRAM` can name another program, such as that of a package.

#[path = "mcp/host.rs"]
mod host;

#[path = "mcp/problems.rs"]
mod problems;

#[path = "../../ui/tests/workspace/screen.rs"]
#[allow(dead_code, reason = "the tests of `ui` need more of it")]
mod screen;

use host::{Agent, LIMIT};
use screen::{Screen, empty_folder};
use serde_json::{Value, json};
use std::fs;
#[cfg(unix)]
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const NOT_TRUSTED: &str = "Folder not trusted. Open the folder in superedit and choose Trust.";

/// A folder that the agent works in, and beside it a home folder for superedit.
struct Project {
    home: PathBuf,
    folder: PathBuf,
}

impl Project {
    fn new(name: &str) -> Self {
        let home = ui::real_folder(&empty_folder(name));
        let folder = home.join("project");
        fs::create_dir(&folder).unwrap();
        Self { home, folder }
    }

    /// Where superedit keeps the answers of the user.
    fn state(&self) -> PathBuf {
        let below = if cfg!(target_os = "macos") { "Library/Application Support" } else { "" };
        self.home.join(below).join("superedit")
    }

    fn answers(&self) -> PathBuf {
        self.state().join("trusted-folders.json")
    }

    /// The user opens the folder in a window and trusts it.
    fn trust(&self) {
        let no_backend = || Err(io::Error::other("not needed"));
        let mut screen = Screen::open(no_backend, &self.state(), self.folder.to_str().unwrap());
        screen.click("button:Trust");
        // Let the window handle the answer before closing it, even if the disk is busy.
        let start = Instant::now();
        while ui::is_trusted(&self.state(), &self.folder) != Some(true) {
            screen.wait(0);
            assert!(start.elapsed() < LIMIT, "the answer was not written");
            thread::sleep(Duration::from_millis(10));
        }
        screen.kill();
    }

    fn superedit(&self) -> Command {
        self.agent_command(false)
    }

    fn agent_command(&self, short_idle: bool) -> Command {
        // Only the debug binary honours the one-second idle timeout. All other calls test the package when given.
        let packaged = std::env::var_os("SUPEREDIT_PROGRAM").filter(|_| !short_idle);
        let mut command = Command::new(packaged.unwrap_or(env!("CARGO_BIN_EXE_superedit").into()));
        if short_idle {
            command.env("SUPEREDIT_TEST_SHORT_IDLE", "1");
        } else {
            command.env_remove("SUPEREDIT_TEST_SHORT_IDLE");
        }
        for variable in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "LOCALAPPDATA"] {
            command.env(variable, &self.home);
        }
        command.arg("mcp").current_dir(&self.folder);
        command
    }

    fn agent(&self) -> Agent {
        Agent::start(&mut self.superedit())
    }
}

impl Agent {
    fn call(&mut self, id: impl Into<Value>) {
        let params = json!({ "name": "folder", "arguments": {} });
        self.send(json!({ "jsonrpc": "2.0", "id": id.into(), "method": "tools/call", "params": params }));
    }

    fn cancel(&mut self, id: impl Into<Value>) {
        let params = json!({ "requestId": id.into(), "reason": "not needed any more" });
        self.send(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params }));
    }

    /// Messages are read in their order, so everything that was sent before has been read after this.
    #[track_caller]
    fn is_read(&mut self) {
        assert_eq!(self.ask("ping", json!({})), json!({}));
    }
}

fn tool_answer(id: impl Into<Value>, text: &str, is_error: bool) -> Value {
    let content = json!([{ "type": "text", "text": text }]);
    json!({ "jsonrpc": "2.0", "id": id.into(), "result": { "content": content, "isError": is_error } })
}

#[test]
fn an_agent_hears_its_folder_only_while_the_user_trusts_it() {
    let project = Project::new("mcp-trust");
    let mut agent = project.agent();
    let client = json!({ "name": "test", "version": "1" });
    let hello = json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": client });
    let welcome = agent.ask("initialize", hello);
    assert_eq!(welcome["protocolVersion"], "2025-11-25");
    assert_eq!(welcome["capabilities"], json!({ "tools": {} }));
    assert_eq!(welcome["serverInfo"]["name"], "superedit");
    agent.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));

    let tools = agent.ask("tools/list", json!({}))["tools"].take();
    assert_eq!(tools.as_array().unwrap().len(), 2);
    assert_eq!(tools[1]["name"], "problems");
    assert_eq!(tools[1]["inputSchema"]["required"], json!(["file"]));
    assert_eq!((&tools[0]["name"], &tools[0]["inputSchema"]["type"]), (&json!("folder"), &json!("object")));

    let folder = project.folder.to_str().unwrap();
    let mut hears = |id, text: &str| {
        agent.call(id);
        assert_eq!(agent.next(), tool_answer(id, text, text == NOT_TRUSTED));
    };
    hears(1, NOT_TRUSTED);
    project.trust();
    hears(2, folder);
    let answers = fs::read(project.answers()).unwrap();
    for no_trust in [json!({ folder: false }).to_string(), "{}".into(), "{\"".into()] {
        fs::write(project.answers(), no_trust).unwrap();
        hears(3, NOT_TRUSTED);
    }
    fs::write(project.answers(), answers).unwrap();
    hears(4, folder);
    assert!(agent.end().is_empty());
}

/// Agents make worktrees all day. Here the real Git makes them, and one of them by hand.
#[test]
fn an_agent_in_a_later_worktree_needs_no_further_yes() {
    let mut project = Project::new("mcp-worktrees");
    let main = project.folder.clone();
    let git = |arguments: &[&str]| {
        let mut git = Command::new("git");
        git.current_dir(&main).args(["-c", "user.name=Ann", "-c", "user.email=ann@example.invalid"]).args(arguments);
        for (variable, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_")) {
            git.env_remove(variable);
        }
        git.env("HOME", &project.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", project.home.join("none"));
        git.output().unwrap()
    };
    let works = |arguments: &[&str]| {
        let output = git(arguments);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    works(&["init", "--quiet"]);
    works(&["commit", "--quiet", "--allow-empty", "--message=First"]);
    works(&["worktree", "add", "--quiet", "../whole"]);
    // Git knows this since 2.48.
    let has_relative = git(&["worktree", "add", "--quiet", "--relative-paths", "../relative"]).status.success();
    let forged = project.home.join("forged");
    fs::create_dir(&forged).unwrap();
    fs::copy(project.home.join("whole/.git"), forged.join(".git")).unwrap();

    let no_backend = || Err(io::Error::other("not needed"));
    let mut screen = Screen::open(no_backend, &project.state(), project.folder.to_str().unwrap());
    screen.click("tick:Also trust the other worktrees of this repository, and later ones:false").click("button:Trust");
    let repositories = project.state().join("trusted-repositories.json");
    let start = Instant::now();
    while !fs::read_to_string(&repositories).is_ok_and(|text| text.contains("true")) {
        screen.wait(0);
        assert!(start.elapsed() < LIMIT, "the answer was not written");
        thread::sleep(Duration::from_millis(10));
    }
    screen.kill();
    works(&["worktree", "add", "--quiet", "../later"]);
    for (name, is_trusted) in [("whole", true), ("relative", has_relative), ("later", true), ("forged", false)] {
        project.folder = project.home.join(name);
        if !project.folder.exists() {
            continue;
        }
        let mut agent = project.agent();
        agent.call(1);
        let text = if is_trusted { project.folder.to_str().unwrap() } else { NOT_TRUSTED };
        assert_eq!(agent.next(), tool_answer(1, text, !is_trusted), "{name}");
        if name == "later" {
            fs::write(&repositories, "{}").unwrap();
            agent.call(2);
            assert_eq!(agent.next(), tool_answer(2, NOT_TRUSTED, true));
        }
        assert!(agent.end().is_empty());
    }
}

/// The program of the agent may start us elsewhere, and may name the folder by a link.
#[test]
fn the_folder_can_be_an_argument() {
    let project = Project::new("mcp-argument");
    project.trust();
    let place = project.folder.clone();
    #[cfg(unix)]
    let place = {
        std::os::unix::fs::symlink(&place, project.home.join("link")).unwrap();
        project.home.join("link")
    };
    let mut agent = Agent::start(project.superedit().arg(place).current_dir(&project.home));
    agent.call("a");
    assert_eq!(agent.next(), tool_answer("a", project.folder.to_str().unwrap(), false));

    fs::rename(&project.folder, project.home.join("moved")).unwrap();
    agent.call("gone");
    assert_eq!(agent.next(), tool_answer("gone", NOT_TRUSTED, true));
    fs::write(&project.folder, "a file").unwrap();
    agent.call("file");
    assert_eq!(agent.next(), tool_answer("file", NOT_TRUSTED, true));
    fs::remove_file(&project.folder).unwrap();
    fs::create_dir(&project.folder).unwrap();
    agent.call("replaced");
    assert_eq!(agent.next(), tool_answer("replaced", NOT_TRUSTED, true));
    assert!(agent.end().is_empty());
}

/// The answers of the user behind a pipe that is still silent. So no call can be answered, and the test knows which ones wait.
#[cfg(unix)]
struct Held {
    pipe: File,
    answers: PathBuf,
    aside: PathBuf,
}

#[cfg(unix)]
impl Project {
    fn hold_answers(&self) -> Held {
        let (answers, aside) = (self.answers(), self.state().join("aside"));
        fs::rename(&answers, &aside).unwrap();
        assert!(Command::new("mkfifo").arg(&answers).status().unwrap().success());
        // Open for both, so that neither this nor superedit waits for the other one here.
        let pipe = File::options().read(true).write(true).open(&answers).unwrap();
        Held { pipe, answers, aside }
    }
}

#[cfg(unix)]
impl Held {
    fn release(mut self) {
        let content = fs::read(&self.aside).unwrap();
        fs::rename(&self.aside, &self.answers).unwrap(); // For all but the first call, which reads the pipe already.
        self.pipe.write_all(&content).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn waiting_calls_are_answered_in_order_unless_they_are_cancelled() {
    let project = Project::new("mcp-order");
    project.trust();
    let held = project.hold_answers();
    let mut agent = project.agent();
    for id in 1..=5 {
        agent.call(id);
    }
    agent.call("5"); // This is another one.
    agent.is_read();
    agent.cancel(1);
    agent.cancel(3);
    agent.cancel(9);
    agent.send(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled" }));
    agent.call(4);
    agent.send(json!({ "jsonrpc": "2.0", "id": 4, "method": "ping" }));
    for _ in 0..2 {
        let refusal = agent.next();
        assert_eq!((&refusal["error"]["code"], refusal.get("id")), (&json!(-32600), None), "{refusal}");
    }
    agent.is_read();
    held.release();

    // The end of the input is no reason to drop them.
    let folder = project.folder.to_str().unwrap();
    let expected = [json!(2), json!(4), json!(5), json!("5")].map(|id| tool_answer(id, folder, false));
    assert_eq!(agent.end(), expected);
}

#[cfg(unix)]
#[test]
fn a_flood_of_calls_is_refused_and_each_gets_one_answer() {
    let project = Project::new("mcp-flood");
    project.trust();
    let held = project.hold_answers();
    let mut agent = project.agent();
    // A cancelled call takes no place from the others.
    for id in 0..200 {
        agent.call(id);
        agent.cancel(id);
    }
    for id in 0..129 {
        agent.call(id);
    }
    let refusal = agent.next();
    assert_eq!(refusal["error"]["code"], -32000, "{refusal}");
    held.release();
    assert_eq!(refusal["id"], 128);
    for id in 0..128 {
        assert_eq!(agent.next()["id"], id);
    }

    agent.call(128);
    assert_eq!(agent.end(), [tool_answer(128, project.folder.to_str().unwrap(), false)]);
}

/// Its input may stay open, for example because another program has it too.
#[test]
fn superedit_ends_when_nobody_reads_its_answers() {
    let project = Project::new("mcp-deaf");
    let mut superedit = project.superedit().stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    drop(superedit.stdout.take());
    let mut input = superedit.stdin.take().unwrap();
    writeln!(input, r#"{{"id":1,"method":"tools/call","params":{{"name":"folder"}}}}"#).unwrap();
    let start = Instant::now();
    while superedit.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < LIMIT, "superedit still runs");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn what_makes_no_sense_is_refused_and_the_next_message_still_works() {
    let mut agent = Project::new("mcp-nonsense").agent();
    let ping = json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" }).to_string();
    let filled = |length: usize| ping.clone() + &" ".repeat(length - ping.len());
    let limit = 256 << 10; // With the end of the line.
    let mut refuses = |line: &str, code: i32, id: Option<Value>| {
        agent.send_line(line);
        let answer = agent.next();
        assert_eq!((&answer["error"]["code"], answer.get("id")), (&json!(code), id.as_ref()), "{answer}");
        agent.send_line(&filled(limit - 1));
        assert_eq!(agent.next(), json!({ "jsonrpc": "2.0", "id": 7, "result": {} }));
        answer
    };
    refuses("{", -32700, None);
    refuses("", -32700, None);
    refuses("[]", -32600, None);
    refuses(r#"{"id":1}"#, -32600, None);
    refuses(r#"{"id":[1],"method":"ping"}"#, -32600, None);
    refuses(r#"{"id":18446744073709551616,"method":"ping"}"#, -32600, None);
    refuses(&filled(limit), -32600, None);
    refuses(&json!({"id":"a".repeat(4097),"method":"ping"}).to_string(), -32600, None);
    for arguments in [json!({}), json!({"file":"a.py","folder":"other"}), json!({"file":4})] {
        let params = json!({"name":"problems","arguments":arguments});
        refuses(&json!({"id":1,"method":"tools/call","params":params}).to_string(), -32602, Some(json!(1)));
    }
    refuses(&filled(3 * limit), -32600, None);
    // Newer agents ask this first. The refusal tells them which version of the protocol to use.
    refuses(r#"{"id":1,"method":"server/discover"}"#, -32601, Some(json!(1)));
    refuses(r#"{"id":"b","method":"tools/call","params":{"name":"other"}}"#, -32602, Some(json!("b")));
    refuses(r#"{"id":"c","method":"tools/call"}"#, -32602, Some(json!("c")));
    for arguments in [r#"{"path":"/"}"#, "[]", "1"] {
        let call =
            format!(r#"{{"id":"d","method":"tools/call","params":{{"name":"folder","arguments":{arguments}}}}}"#);
        let answer = refuses(&call, -32602, Some(json!("d")));
        assert_eq!(answer["error"]["message"], "This tool takes no arguments");
    }

    // Nobody waits for an answer to these.
    for method in ["ping", "tools/call", "other"] {
        agent.send(json!({ "jsonrpc": "2.0", "method": method, "params": { "name": "folder" } }));
    }
    assert!(agent.end().is_empty());
}

#[test]
fn a_wrong_start_is_explained_and_prints_nothing_else() {
    let project = Project::new("mcp-start");
    let check = |arguments: &[&str], code: i32, reason: &str| {
        let output = project.superedit().args(arguments).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.code() == Some(code) && said.contains(reason), "{}: {said}", output.status);
        assert!(output.stdout.is_empty());
    };
    check(&["missing"], 1, "missing cannot be opened");
    check(&["one", "two"], 2, "usage: superedit");
    check(&[], 0, "");
}
