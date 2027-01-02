//! Fetching. The remote is a repository in a folder, or a small server of our own that hangs or wants a password. No test
//! uses the real network.

use crate::sandbox::{HOSTILE, Sandbox, isolated};
use git::without_passwords;
use proptest::prelude::*;
use protocol::{Apart, Failure, Followed, GitRequest, Outcome, Response};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, channel};
use std::{fs, thread};

const NOT_DONE: Outcome = Outcome::NotDone { was_stopped: false };

/// Some words of Git are looked for, and it must not translate them.
const GERMAN: [(&str, &str); 2] = [("LC_ALL", "en_US.UTF-8"), ("LANGUAGE", "de")];

/// Another repository beside the one of the sandbox.
fn beside(sandbox: &Sandbox, name: &str) -> Sandbox {
    let root = sandbox.home.join(name);
    Sandbox { opened: root.clone(), root, home: sandbox.home.clone() }
}

/// Puts a commit into a remote, from which the sandbox and a colleague have cloned. Both follow `main` there.
fn shared(sandbox: &Sandbox) -> Sandbox {
    sandbox.commit("file", "1\n");
    sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
    sandbox.git(&["clone", "--quiet", "../server", "../colleague"]);
    // `file://` takes the way of a real server, and a plain path does not.
    let path = sandbox.home.join("server").to_str().unwrap().replace('\\', "/");
    sandbox.git(&["remote", "add", "origin", &format!("file:///{}", path.trim_start_matches('/'))]);
    sandbox.git(&["fetch", "--quiet"]);
    sandbox.git(&["branch", "--quiet", "--set-upstream-to=origin/main"]);
    beside(sandbox, "colleague")
}

fn told(answer: Result<Response, Failure>) -> (Outcome, String) {
    match answer {
        Ok(Response::Remote { outcome, said }) => (outcome, said),
        other => panic!("{other:?}"),
    }
}

fn fetch(sandbox: &Sandbox) -> (Outcome, String) {
    told(sandbox.run(GitRequest::Fetch))
}

fn well(outcome: Outcome) -> (Outcome, String) {
    (outcome, String::new())
}

fn follows(sandbox: &Sandbox) -> Option<Followed> {
    match sandbox.run(GitRequest::Status) {
        Ok(Response::Status { follows, .. }) => follows,
        other => panic!("{other:?}"),
    }
}

fn apart(name: &str, ahead: u32, behind: u32) -> Option<Followed> {
    Some(Followed { name: name.into(), apart: Some(Apart { ahead, behind }) })
}

#[test]
fn the_status_says_how_far_the_remote_branch_is() {
    isolated(HOSTILE, &[], |sandbox| {
        let colleague = shared(&sandbox);
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 0));
        sandbox.commit("file", "2\n");
        sandbox.commit("file", "3\n");
        assert_eq!(follows(&sandbox), apart("origin/main", 2, 0));
        sandbox.git(&["push", "--quiet"]);
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 0));

        // Nothing is known before a fetch, and nothing but that changes with it.
        assert_eq!(fetch(&colleague), well(Outcome::Done));
        assert_eq!(follows(&colleague), apart("origin/main", 0, 2));
        assert_eq!(fs::read(colleague.path("file")).unwrap(), b"1\n");
    });
}

#[test]
fn what_is_stopped_before_it_begins_does_nothing() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        let answer = sandbox.run_until(GitRequest::Fetch, &AtomicBool::new(true), &|event| panic!("{event:?}"));
        assert_eq!(told(answer), well(Outcome::NotDone { was_stopped: true }));
    });
}

#[test]
fn a_remote_branch_that_is_not_here_is_still_named() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(follows(&sandbox), Some(Followed { name: "origin/main".into(), apart: None }));
        sandbox.git(&["switch", "--quiet", "--create", "lonely"]);
        assert_eq!(follows(&sandbox), None);
    });
}

/// Git has no name here for what the branch follows, so its status is silent about it.
#[test]
fn a_clone_of_one_branch_names_what_another_follows() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.git(&["clone", "--quiet", "--single-branch", "../server", "../single"]);
        let single = beside(&sandbox, "single");
        single.git(&["switch", "--quiet", "--create", "fix"]);
        single.git(&["push", "--quiet", "--set-upstream", "origin", "fix"]);
        assert_eq!(follows(&single), Some(Followed { name: "origin/fix".into(), apart: None }));
    });
}

/// Git does not need to know which branch this one follows there.
#[test]
fn a_fetch_asks_the_remote_of_the_branch() {
    isolated("", &[], |sandbox| {
        let colleague = shared(&sandbox);
        sandbox.git(&["switch", "--quiet", "--create", "fix"]);
        sandbox.git(&["remote", "add", "fork", "../colleague"]);
        assert_eq!(fetch(&sandbox), well(Outcome::Done), "without one, it is origin");
        sandbox.git(&["config", "branch.fix.remote", "fork"]);
        assert_eq!(fetch(&sandbox), well(Outcome::Done));
        assert_eq!(sandbox.git(&["rev-parse", "fork/main"]), colleague.git(&["rev-parse", "main"]));
        assert_eq!(follows(&sandbox), None);
    });
}

/// Git would do nothing, and call that a success.
#[test]
fn a_fetch_needs_a_remote() {
    isolated("", &[], |sandbox| {
        let fetch = || sandbox.failure(GitRequest::Fetch);
        sandbox.commit("file", "1\n");
        assert!(fetch().contains("git remote add origin"));
        sandbox.git(&["remote", "add", "one", "../nowhere"]);
        sandbox.git(&["remote", "add", "two", "../nowhere"]);
        assert!(fetch().starts_with("There are several remotes, and none is called origin."));
    });
}

/// A server that reads one request of each connection, and answers all of them like this. With `None` it never answers.
fn serve(answer: Option<&'static str>) -> (String, Receiver<String>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("127.0.0.1:{}", server.local_addr().unwrap().port());
    let (send, requests) = channel();
    thread::spawn(move || {
        for connection in server.incoming() {
            let mut connection: TcpStream = connection.unwrap();
            let lines = BufReader::new(connection.try_clone().unwrap()).lines().map_while(Result::ok);
            let request: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
            let _ = send.send(request.join("\n"));
            match answer {
                Some(answer) => drop(connection.write_all(answer.as_bytes())),
                None => std::mem::forget(connection),
            }
        }
    });
    (address, requests)
}

const WANTS_PASSWORD: &str = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// No program may ask, however it is set up. What the user has set up to answer is used.
#[test]
fn without_a_password_git_ends_and_says_what_to_do() {
    let asks = [("GIT_ASKPASS", "../asks"), ("SSH_ASKPASS", "../asks"), ("DISPLAY", ":nowhere")];
    isolated("", &[&asks[..], &GERMAN].concat(), |sandbox| {
        sandbox.commit("file", "1\n");
        sandbox.script("../asks", "echo started >> \"$HOME/asked\""); // Nobody expects its window.
        sandbox.git(&["config", "core.askPass", &sandbox.path("../asks").replace('\\', "/")]);
        let (address, requests) = serve(Some(WANTS_PASSWORD));
        sandbox.git(&["remote", "add", "origin", &format!("http://{address}/project")]);
        let (outcome, said) = fetch(&sandbox);
        assert!(outcome == NOT_DONE && said.starts_with("The server wants a name and a password"), "{said}");
        assert!(said.contains("\n\nfatal: could not read Username"), "{said}");
        assert!(requests.try_iter().all(|request| !request.contains("Authorization")));

        // `name:wrong` in the code that the server gets.
        let helper = "!f() { echo username=name; echo password=wrong; }; f";
        sandbox.git(&["config", "credential.helper", helper]);
        let (outcome, said) = fetch(&sandbox);
        assert!(outcome == NOT_DONE && said.starts_with("The server did not take the name"), "{said}");
        assert!(requests.try_iter().any(|request| request.contains("Authorization: Basic bmFtZTp3cm9uZw==")));
        assert!(!said.contains("wrong") && !sandbox.home.join("asked").exists());
    });
}

/// An address can hold a password, and then nothing that is said may hold it.
#[test]
fn a_password_in_an_address_is_never_said() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "1\n");
        // Nobody listens there any more.
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let address = format!("http://me:secr'et@{gone}/project");
        sandbox.git(&["remote", "add", "origin", &address]);
        let (outcome, said) = fetch(&sandbox);
        assert!(outcome == NOT_DONE && said.contains(&gone.to_string()) && !said.contains("secr"), "{said}");

        // A branch can follow an address instead of a remote.
        sandbox.git(&["config", "branch.main.remote", &address]);
        sandbox.git(&["config", "branch.main.merge", "refs/heads/other"]);
        assert_eq!(follows(&sandbox).unwrap().name, format!("http://{gone}/project/other"));
    });
}

/// Here after one second, because nobody wants to wait for five minutes.
#[test]
fn a_server_that_says_nothing_is_given_up_in_the_end() {
    isolated("", &[("GIT_HTTP_LOW_SPEED_TIME", "1")], |sandbox| {
        sandbox.commit("file", "1\n");
        let (address, _requests) = serve(None);
        sandbox.git(&["remote", "add", "origin", &format!("http://{address}/project")]);
        let (outcome, said) = fetch(&sandbox);
        assert!(outcome == NOT_DONE && said.contains("too slow"), "{said}");
    });
}

/// Stands for SSH: it notes how it was called, and then runs on this computer what would run on the server.
const SSH: &str =
    "echo \"$SSH_ASKPASS_REQUIRE $LANGUAGE $*\" >> \"$HOME/called\"\nfor last; do :; done\neval \"$last\"";

/// The user's own command and all its options stay, and it gives up instead of asking. SSH takes the first value of each option.
#[test]
fn ssh_never_asks_and_stays_the_one_of_the_user() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        let server = sandbox.home.join("server").to_str().unwrap().replace('\\', "/");
        sandbox.git(&["remote", "set-url", "origin", &format!("me@example.invalid:{server}")]);
        let called = sandbox.home.join("called");
        let quiet = [
            ("../my tools/ssh", "never en -o BatchMode=yes -o BatchMode=no"),
            ("../my tools/SSH.exe", "never en -o BatchMode=yes -o BatchMode=no"),
            ("../it's mine/ssh", "never en -o BatchMode=yes -o BatchMode=no"),
            ("../plink", "never en -batch -o BatchMode=no"),
            ("../wrapper", "never en -o BatchMode=no"), // Nobody knows its options.
        ];
        for (name, options) in quiet {
            sandbox.script(name, SSH);
            let path = sandbox.path(name).replace('\\', "/");
            let first = match name {
                _ if name.contains('\'') => format!("'{}'", path.replace('\'', r"'\''")),
                _ if name.contains(' ') => format!("\"{path}\""),
                _ => format!("KEY=1 OTHER=a\\ b {path}"),
            };
            sandbox.git(&["config", "core.sshCommand", &format!("{first} -o BatchMode=no")]);
            assert_eq!(fetch(&sandbox), well(Outcome::Done), "{name}");
            let calls = fs::read_to_string(&called).unwrap();
            let call = calls.lines().last().unwrap();
            assert!(call.starts_with(options) && call.contains("me@example.invalid"), "{name}: {call}");
            assert_eq!(call.contains("-batch"), options.contains("-batch"));
            fs::remove_file(&called).unwrap();
        }
    });
}

/// Git takes the variable before the setting, and the older variable after it. That one is a program, so a space belongs to its path.
#[test]
fn ssh_is_found_where_git_finds_it() {
    let environment = [("GIT_SSH_COMMAND", "sh \"$HOME/first\""), ("GIT_SSH", "nowhere")];
    isolated("", &environment, |sandbox| {
        shared(&sandbox);
        sandbox.script("../first", "echo first >&2; exit 1");
        sandbox.git(&["remote", "set-url", "origin", "me@example.invalid:x"]);
        sandbox.git(&["config", "core.sshCommand", "nowhere"]);
        assert!(fetch(&sandbox).1.starts_with("first"));
    });
}

#[test]
fn the_reasons_of_ssh_come_with_advice() {
    isolated("", &[("GIT_SSH", "../it's mine/ssh")], |sandbox| {
        shared(&sandbox);
        sandbox.git(&["remote", "set-url", "origin", "me@example.invalid:x"]);
        for (reason, advice) in [
            ("Host key verification failed.", "SSH does not know this server"),
            ("me@example.invalid: Permission denied (publickey).", "The server took none of your SSH keys"),
        ] {
            sandbox.script("../it's mine/ssh", &format!("echo '{reason}' >&2; exit 255"));
            let (outcome, said) = fetch(&sandbox);
            assert!(outcome == NOT_DONE && said.starts_with(advice) && said.contains(reason), "{said}");
        }
    });
}

proptest! {
    /// What is around an address stays as it is.
    #[test]
    fn only_passwords_are_taken_out(
        before in "[a-z '\n]{0,9}", name in "[a-zäß%:@'\"]{1,9}", host in "[a-z.:0-9]{0,8}[a-z0-9]", after in "([/ \n?#][a-z@/' ]{0,9})?",
    ) {
        let clean = format!("{before}https://{host}{after}");
        prop_assert_eq!(&without_passwords(&format!("{before}https://{name}@{host}{after}")), &clean);
        prop_assert_eq!(&without_passwords(&clean), &clean);
    }
}
