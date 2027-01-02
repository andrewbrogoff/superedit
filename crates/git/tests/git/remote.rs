//! Fetching and pulling. The remote is a repository in a folder, or a small server of our own that hangs or wants a password. No test
//! uses the real network.

use crate::commit::{HANGS, stopped};
use crate::sandbox::{HOSTILE, Sandbox, isolated};
use git::without_logins;
use proptest::prelude::*;
use protocol::{Apart, Failure, Followed, GitRequest, Outcome, Response};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, channel};
use std::{fs, thread};

pub const NOT_DONE: Outcome = Outcome::NotDone { has_begun: false, was_stopped: false };

/// Some words of Git are looked for, and it must not translate them.
const GERMAN: [(&str, &str); 2] = [("LC_ALL", "en_US.UTF-8"), ("LANGUAGE", "de")];

/// Another repository beside the one of the sandbox.
pub fn beside(sandbox: &Sandbox, name: &str) -> Sandbox {
    let root = sandbox.home.join(name);
    Sandbox { opened: root.clone(), root, home: sandbox.home.clone() }
}

/// Puts a commit into a remote, from which the sandbox and a colleague have cloned. Both follow `main` there.
pub fn shared(sandbox: &Sandbox) -> Sandbox {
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

/// The same, and the colleague has written this file and pushed it. That has been fetched here.
fn behind(sandbox: &Sandbox, name: &str) -> Sandbox {
    let colleague = shared(sandbox);
    colleague.commit(name, "theirs\n");
    colleague.git(&["push", "--quiet"]);
    assert_eq!(fetch(sandbox).0, Outcome::Done);
    colleague
}

pub fn told(answer: Result<Response, Failure>) -> (Outcome, String) {
    match answer {
        Ok(Response::Remote { outcome, said }) => (outcome, said),
        other => panic!("{other:?}"),
    }
}

pub fn fetch(sandbox: &Sandbox) -> (Outcome, String) {
    told(sandbox.run(GitRequest::Fetch { branch: None }))
}

fn forward(sandbox: &Sandbox) -> (Outcome, String) {
    told(sandbox.run(GitRequest::FastForward { branch: sandbox.branch() }))
}

/// Both halves, as the window asks for them.
fn pull(sandbox: &Sandbox) -> (Outcome, String) {
    match told(sandbox.run(GitRequest::Fetch { branch: Some(sandbox.branch()) })) {
        (Outcome::Done, _) => forward(sandbox),
        failed => failed,
    }
}

pub fn well(outcome: Outcome) -> (Outcome, String) {
    (outcome, String::new())
}

pub fn follows(sandbox: &Sandbox) -> Option<Followed> {
    match sandbox.run(GitRequest::Status) {
        Ok(Response::Status { follows, .. }) => follows,
        other => panic!("{other:?}"),
    }
}

pub fn apart(name: &str, ahead: u32, behind: u32) -> Option<Followed> {
    Some(Followed { name: name.into(), apart: Some(Apart { ahead, behind }) })
}

/// The commit that a branch of the remote is at.
pub fn there(sandbox: &Sandbox, branch: &str) -> Vec<u8> {
    sandbox.git(&["--git-dir=../server", "rev-parse", "--verify", branch])
}

pub fn here(sandbox: &Sandbox) -> Vec<u8> {
    sandbox.git(&["rev-parse", "HEAD"])
}

#[test]
fn commits_go_there_and_come_back() {
    isolated(HOSTILE, &[], |sandbox| {
        let colleague = shared(&sandbox);
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 0));
        sandbox.commit("file", "2\n");
        sandbox.commit("file", "3\n");
        assert_eq!(follows(&sandbox), apart("origin/main", 2, 0));
        sandbox.git(&["push", "--quiet"]);
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 0));

        // Nothing is known before a fetch, and nothing but that changes with it.
        assert_eq!(forward(&colleague), well(Outcome::NothingNew));
        assert_eq!(fetch(&colleague), well(Outcome::Done));
        assert_eq!(follows(&colleague), apart("origin/main", 0, 2));
        assert_eq!(fs::read(colleague.path("file")).unwrap(), b"1\n");
        assert_eq!(forward(&colleague), well(Outcome::Done));
        assert_eq!(fs::read(colleague.path("file")).unwrap(), b"3\n");
        assert_eq!((here(&colleague), colleague.status()), (here(&sandbox), vec![]));
    });
}

/// Some of these would make Git merge, rebase or put changes away.
#[test]
fn settings_of_the_user_do_not_make_a_pull_something_else() {
    let settings = "
[pull]
    rebase = true
[merge]
    ff = false
    autoStash = true
[branch \"main\"]
    mergeOptions = --no-ff --squash --strategy=ours
[status]
    aheadBehind = false";
    isolated(settings, &GERMAN, |sandbox| {
        let colleague = behind(&sandbox, "secret");
        colleague.commit("file", "theirs\n");
        colleague.git(&["push", "--quiet"]);
        fetch(&sandbox);
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 2));
        // What would be lost stays, and Git names it, also if it is told to ignore the file.
        sandbox.write(".git/info/exclude", "secret\n");
        for name in ["file", "secret"] {
            sandbox.write(name, "mine\n");
            let (outcome, said) = forward(&sandbox);
            assert!(outcome == NOT_DONE && said.contains(&format!("\t{name}\n")), "{said}");
            assert_eq!(fs::read(sandbox.path(name)).unwrap(), b"mine\n");
            sandbox.git(&["checkout", "--quiet", "file"]);
        }
        assert!(sandbox.git(&["stash", "list"]).is_empty());
        fs::remove_file(sandbox.path("secret")).unwrap();
        assert_eq!(forward(&sandbox), well(Outcome::Done));
        assert_eq!(here(&sandbox), here(&colleague));
    });
}

#[test]
fn if_both_sides_have_commits_nothing_changes() {
    isolated("", &[], |sandbox| {
        let colleague = shared(&sandbox);
        colleague.commit("theirs", "1\n");
        colleague.commit("theirs", "2\n");
        colleague.git(&["push", "--quiet"]);
        sandbox.commit("mine", "1\n");
        let before = here(&sandbox);
        fetch(&sandbox);
        assert_eq!(forward(&sandbox), well(Outcome::Apart(Apart { ahead: 1, behind: 2 })));
        assert_eq!((here(&sandbox), sandbox.status()), (before, vec![]));
    });
}

/// What the user has not finished is in the way, and no file has changed.
#[test]
fn a_pull_waits_for_the_end_of_a_merge() {
    isolated("", &[], |sandbox| {
        behind(&sandbox, "file");
        let refuses = |words: &str| {
            let (outcome, said) = forward(&sandbox);
            assert!(outcome == NOT_DONE && said.contains(words), "{outcome:?} {said}");
        };
        sandbox.write(".git/MERGE_HEAD", here(&sandbox));
        refuses("You have not concluded your merge");
        fs::remove_file(sandbox.path(".git/MERGE_HEAD")).unwrap();
        // Another Git is at work, or a commit without a signature is not wanted.
        sandbox.write(".git/index.lock", "");
        refuses("index.lock': File exists");
        fs::remove_file(sandbox.path(".git/index.lock")).unwrap();
        sandbox.git(&["config", "merge.verifySignatures", "true"]);
        refuses("does not have a GPG signature");
        sandbox.git(&["config", "--unset", "merge.verifySignatures"]);

        // The user has not solved a conflict.
        let blob = String::from_utf8(sandbox.git(&["rev-parse", "HEAD:file"])).unwrap();
        sandbox
            .git_with_input(&["update-index", "--index-info"], format!("100644 {} 2\tfile\n", blob.trim()).as_bytes());
        refuses("unmerged files");
    });
}

/// The user has pressed "Pull" on another branch, and the fetch took its time.
#[test]
fn a_pull_goes_only_to_the_branch_that_was_meant() {
    isolated("", &[], |sandbox| {
        behind(&sandbox, "file");
        let meant = || sandbox.run(GitRequest::FastForward { branch: "main".into() });
        sandbox.git(&["switch", "--quiet", "--create", "other", "--track", "origin/main"]);
        sandbox.git(&["reset", "--quiet", "--hard", "main"]);
        assert_eq!(meant(), Err(Failure::Stale));
        // The window only knows the short name of the commit then.
        sandbox.git(&["switch", "--quiet", "--detach"]);
        let fetch = GitRequest::Fetch { branch: Some(sandbox.branch()) };
        for request in [fetch, GitRequest::FastForward { branch: sandbox.branch() }] {
            assert!(sandbox.failure(request).starts_with("No branch is checked out"));
        }
        assert_eq!(fs::read(sandbox.path("file")).unwrap(), b"1\n");
    });
}

/// The window says then that files can have changed.
#[test]
fn a_pull_that_breaks_off_on_the_way_says_so() {
    isolated("", &[], |sandbox| {
        behind(&sandbox, "file");
        sandbox.write(".git/info/attributes", "file filter=broken\n");
        sandbox.git(&["config", "filter.broken.clean", "cat"]);
        sandbox.git(&["config", "filter.broken.smudge", "exit 1"]);
        sandbox.git(&["config", "filter.broken.required", "true"]);
        let breaks_off = |words: &str| {
            let (outcome, said) = forward(&sandbox);
            assert!(
                outcome == Outcome::NotDone { has_begun: true, was_stopped: false } && said.contains(words),
                "{outcome:?} {said}"
            );
        };
        let reset = || drop(sandbox.git(&["-c", "filter.broken.smudge=cat", "reset", "--quiet", "--hard"]));
        breaks_off("broken");
        reset();
        // The word with which Git itself refuses.
        sandbox.git(&["config", "filter.broken.smudge", "echo Aborting >&2; exit 1"]);
        breaks_off("Aborting");
        reset();
        fs::remove_file(sandbox.path(".git/info/attributes")).unwrap();
        let hook =
            "test \"$1\" = prepared && grep --quiet refs/heads/main && echo Aborting transaction && exit 1; exit 0";
        sandbox.hook("reference-transaction", hook);
        breaks_off("Aborting transaction");
    });
}

/// Git ends with the same number as if it had refused.
#[cfg(unix)]
#[test]
fn a_pull_that_cannot_write_everything_says_that_it_has_begun() {
    use std::os::unix::fs::PermissionsExt;
    isolated("", &GERMAN, |sandbox| {
        let colleague = behind(&sandbox, "file");
        colleague.commit("closed/new", "theirs\n");
        colleague.commit("before", "theirs\n");
        colleague.git(&["push", "--quiet"]);
        let allow = |mode| fs::set_permissions(sandbox.path("closed"), fs::Permissions::from_mode(mode)).unwrap();
        fs::create_dir(sandbox.path("closed")).unwrap();
        let before = here(&sandbox);
        // A filter prints the last word of Git's refusal, after Git's error or also before it.
        sandbox.git(&["config", "filter.loud.smudge", "echo Look: >&2; echo Aborting >&2; cat"]);
        for filtered in ["file", "*"] {
            sandbox.write(".git/info/attributes", format!("{filtered} filter=loud\n"));
            allow(0o555);
            let (outcome, said) = pull(&sandbox);
            allow(0o755);
            assert_eq!(outcome, Outcome::NotDone { has_begun: true, was_stopped: false }, "{said}");
            assert!(said.contains("closed/new") && said.ends_with("Aborting"), "{said}");
            assert_eq!(
                (here(&sandbox), fs::read(sandbox.path("file")).unwrap()),
                (before.clone(), b"theirs\n".to_vec())
            );
            sandbox.git(&["reset", "--quiet", "--hard"]);
            fs::remove_file(sandbox.path("before")).unwrap();
        }
    });
}

/// Git has the commits whatever becomes of the hook.
#[test]
fn a_hook_that_hangs_can_be_stopped() {
    isolated("", &[], |sandbox| {
        let colleague = behind(&sandbox, "file");
        sandbox.hook("post-merge", &format!("echo https://me:secret@host/\n{HANGS}"));
        let (outcome, said) = told(stopped(&sandbox, GitRequest::FastForward { branch: "main".into() }));
        assert!(outcome == Outcome::Done && said.starts_with("https://host/\nworking"), "{outcome:?} {said}");
        assert_eq!(here(&sandbox), here(&colleague));
    });
}

#[test]
fn what_is_stopped_before_it_begins_does_nothing() {
    isolated("", &[], |sandbox| {
        behind(&sandbox, "file");
        let forward = GitRequest::FastForward { branch: "main".into() };
        for request in [GitRequest::Fetch { branch: None }, forward] {
            let answer = sandbox.run_until(request, &AtomicBool::new(true), &|event| panic!("{event:?}"));
            assert_eq!(told(answer), well(Outcome::NotDone { has_begun: false, was_stopped: true }));
        }
    });
}

/// Before the first commit, `git merge` would replace a file that Git ignores.
#[test]
fn the_first_commits_can_come_from_the_remote() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.git(&["init", "--quiet", "../new"]);
        let new = beside(&sandbox, "new");
        new.git(&["remote", "add", "origin", "../server"]);
        new.git(&["config", "branch.main.remote", "origin"]);
        new.git(&["config", "branch.main.merge", "refs/heads/main"]);
        new.write(".git/info/exclude", "file\n");
        new.write("file", "mine\n");
        let (outcome, said) = pull(&new);
        assert!(outcome == NOT_DONE && said.contains("\tfile\n"), "{said}");
        assert_eq!(fs::read(new.path("file")).unwrap(), b"mine\n");
        fs::remove_file(new.path("file")).unwrap();
        assert_eq!(pull(&new), well(Outcome::Done));
        assert_eq!((here(&new), new.status(), follows(&new)), (here(&sandbox), vec![], apart("origin/main", 0, 0)));
    });
}

/// It also brings what `git pull` brings: the other branches and the tags.
#[test]
fn a_pull_asks_for_the_branch_that_this_one_follows() {
    isolated("", &[], |sandbox| {
        let colleague = shared(&sandbox);
        colleague.commit("file", "theirs\n");
        colleague.git(&["tag", "v1"]);
        colleague.git(&["push", "--quiet", "origin", "main", "main:other", "v1"]);
        assert_eq!(pull(&sandbox), well(Outcome::Done));
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 0));
        sandbox.git(&["rev-parse", "v1", "origin/other"]);
        // A `git merge FETCH_HEAD` of the user takes only the one.
        let listing = fs::read_to_string(sandbox.path(".git/FETCH_HEAD")).unwrap();
        assert_eq!(listing.lines().filter(|line| !line.contains("not-for-merge")).count(), 1, "{listing}");

        // What was fetched before is still here, but it is not what the remote has.
        colleague.commit("file", "more\n");
        colleague.git(&["push", "--quiet"]);
        fetch(&sandbox);
        let before = here(&sandbox);
        sandbox.git(&["--git-dir=../server", "update-ref", "-d", "refs/heads/main"]);
        let why = sandbox.failure(GitRequest::Fetch { branch: Some("main".into()) });
        assert!(why.starts_with("The branch that this one follows is not on the remote"), "{why}");
        assert_eq!(here(&sandbox), before);

        sandbox.git(&["switch", "--quiet", "--create", "lonely"]);
        let request = |branch: &str| GitRequest::Fetch { branch: Some(branch.into()) };
        assert!(sandbox.failure(request("lonely")).starts_with("lonely follows no remote branch"));
        assert_eq!(sandbox.run(request("main")), Err(Failure::Stale));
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

/// Git itself would also pull nothing then.
#[test]
fn a_pull_takes_only_what_was_fetched_for_this_branch() {
    isolated("", &[], |sandbox| {
        let colleague = shared(&sandbox);
        colleague.commit("file", "theirs\n");
        colleague.git(&["push", "--quiet", "origin", "main", "main:other"]);
        let why = || sandbox.failure(GitRequest::Fetch { branch: Some("main".into()) });
        sandbox.git(&["config", "--add", "remote.origin.fetch", "^refs/heads/main"]);
        assert!(why().ends_with("or this repository is set up not to fetch it."), "{}", why());
        sandbox.git(&["config", "--unset", "remote.origin.fetch", "\\^"]);

        // Another Git writes the same while this one fetches.
        sandbox.hook(
            "reference-transaction",
            "test \"$1$AGAIN\" != committed || AGAIN=1 git update-ref refs/remotes/origin/main HEAD",
        );
        assert!(why().starts_with("The commit that was fetched is not the one"), "{}", why());
        fs::remove_file(sandbox.path(".git/hooks/reference-transaction")).unwrap();
        // Git would merge both.
        sandbox.git(&["config", "--add", "branch.main.merge", "refs/heads/other"]);
        assert!(why().starts_with("The commit that was fetched is not the one"), "{}", why());
        assert_eq!(fs::read(sandbox.path("file")).unwrap(), b"1\n");
        sandbox.git(&["config", "--unset", "branch.main.merge", "other"]);
        assert_eq!(pull(&sandbox), well(Outcome::Done));
    });
}

/// Git has no name here for what the branch follows, so its status is silent about it.
#[test]
fn a_clone_of_one_branch_says_why_it_cannot_pull_another() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.git(&["clone", "--quiet", "--single-branch", "../server", "../single"]);
        let single = beside(&sandbox, "single");
        single.git(&["switch", "--quiet", "--create", "fix"]);
        single.git(&["push", "--quiet", "--set-upstream", "origin", "fix"]);
        assert_eq!(follows(&single), Some(Followed { name: "origin/fix".into(), apart: None }));
        let why = single.failure(GitRequest::Fetch { branch: Some("fix".into()) });
        assert!(
            why.starts_with("fix follows fix on origin, but this repository is set up not to fetch that."),
            "{why}"
        );
    });
}

/// Git does not need to know which branch this one follows there.
#[test]
fn a_fetch_asks_the_remote_of_the_branch() {
    isolated("", &[], |sandbox| {
        let colleague = shared(&sandbox);
        sandbox.git(&["switch", "--quiet", "--create", "fix"]);
        sandbox.git(&["remote", "add", "fork", "../colleague"]);
        sandbox.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(fetch(&sandbox), well(Outcome::Done), "without one, it is origin");
        assert_eq!(sandbox.git(&["rev-parse", "origin/main"]), colleague.git(&["rev-parse", "main"]));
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
        let fetch = || sandbox.failure(GitRequest::Fetch { branch: None });
        sandbox.commit("file", "1\n");
        assert!(fetch().contains("git remote add origin"));
        sandbox.git(&["remote", "add", "one", "../nowhere"]);
        sandbox.git(&["remote", "add", "two", "../nowhere"]);
        assert!(fetch().starts_with("There are several remotes, and none is called origin."));
    });
}

/// A server that reads one request of each connection, and answers all of them like this. With `None` it never answers.
pub fn serve(answer: Option<&'static str>) -> (String, Receiver<String>) {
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

pub const WANTS_PASSWORD: &str = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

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
            sandbox.git(&["config", "core.sshCommand", &format!(r"{first} -o BatchMode=no -i key\ ")]);
            assert_eq!(fetch(&sandbox), well(Outcome::Done), "{name}");
            let calls = fs::read_to_string(&called).unwrap();
            let call = calls.lines().last().unwrap();
            assert!(call.starts_with(options) && call.contains("me@example.invalid"), "{name}: {call}");
            assert_eq!(call.contains("-batch"), options.contains("-batch"));
            assert!(call.contains("-i key  "), "the space at the end is a part of the name: {call}");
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
        prop_assert_eq!(&without_logins(&format!("{before}https://{name}@{host}{after}")), &clean);
        prop_assert_eq!(&without_logins(&clean), &clean);
    }
}
