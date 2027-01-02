//! Committing, with the hooks and signing the user set up, and without ever waiting for a terminal.

use crate::sandbox::{HOSTILE, Sandbox, isolated};
use protocol::{ChangeKind, Event, Failure, GitRequest, Response, Side, Stamp};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{fs, thread};

fn commit(sandbox: &Sandbox, message: &str) {
    let request = GitRequest::Commit { message: message.into(), seen: sandbox.stamp() };
    assert_eq!(sandbox.run(request), Ok(Response::Done));
}

fn refused_commit(sandbox: &Sandbox) -> String {
    let reason = sandbox.failure(GitRequest::Commit { message: "message".into(), seen: sandbox.stamp() });
    assert_eq!(sandbox.git(&["for-each-ref"]), b"", "something was committed");
    reason
}

#[test]
fn part_of_a_file_is_committed_and_the_rest_stays() {
    isolated(HOSTILE, &[], |sandbox| {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n";
        sandbox.commit("file", old);
        sandbox.write("file", old.replace('a', "A").replace('j', "J"));
        sandbox.apply_hunks("file", Side::Unstaged, &[1]);

        // Lines that start with "#" are part of the message, and so is every letter.
        let message = "Größe 😀\n\n#123 is fixed\n";
        commit(&sandbox, message);
        assert_eq!(sandbox.git(&["cat-file", "blob", "HEAD:file"]), old.replace('j', "J").as_bytes());
        assert_eq!(sandbox.git(&["show", "--no-patch", "--format=%B", "HEAD"]), format!("{message}\n").as_bytes());
        assert_eq!(sandbox.status(), [(sandbox.path("file"), None, Some(ChangeKind::Modified))]);
    });
}

#[test]
fn everything_works_before_the_first_commit() {
    isolated("", &[], |sandbox| {
        assert_eq!(sandbox.status(), []);
        sandbox.write("one", "1\n");
        sandbox.write("two", "2\n");
        for name in ["one", "two"] {
            sandbox.apply_file(name, Side::Unstaged);
            assert_eq!(sandbox.diff(name, Side::Staged).1.len(), 1);
        }
        sandbox.write("one", "1\nmore\n");
        sandbox.apply_hunks("one", Side::Unstaged, &[0]);
        assert_eq!(sandbox.staged("one"), b"1\nmore\n");
        sandbox.apply_hunks("one", Side::Staged, &[0]);
        sandbox.apply_file("two", Side::Staged);
        let untracked = |name| (sandbox.path(name), None, Some(ChangeKind::Untracked));
        assert_eq!(sandbox.status(), [untracked("one"), untracked("two")]);

        sandbox.apply_file("one", Side::Unstaged);
        commit(&sandbox, "first");
        assert_eq!(sandbox.git(&["ls-tree", "--name-only", "HEAD"]), b"one\n");
    });
}

/// Agents stage files and switch branches while the user writes the message.
#[test]
fn a_commit_takes_only_what_was_seen() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "old\n");
        sandbox.git(&["branch", "other"]);
        sandbox.write("file", "mine\n");
        sandbox.apply_file("file", Side::Unstaged);
        let seen = sandbox.stamp();
        let head = || sandbox.git(&["rev-parse", "HEAD"]);
        let try_commit = || sandbox.run(GitRequest::Commit { message: "message".into(), seen });
        let refused = |what: &str| {
            let before = (head(), sandbox.status());
            assert_eq!(try_commit(), Err(Failure::Stale), "{what}");
            assert_eq!((head(), sandbox.status()), before);
        };
        sandbox.git(&["switch", "--quiet", "other"]);
        refused("the same commit on another branch");
        sandbox.git(&["switch", "--quiet", "--detach"]);
        refused("no branch");
        sandbox.git(&["switch", "--quiet", "main"]);

        sandbox.write("agent", "agent\n");
        sandbox.apply_file("agent", Side::Unstaged);
        refused("another file");
        sandbox.apply_file("agent", Side::Staged);
        sandbox.write("file", "agent\n");
        sandbox.apply_file("file", Side::Unstaged);
        refused("another content");
        sandbox.write("file", "mine\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.git(&["update-index", "--chmod=+x", "file"]);
        refused("another mode");
        sandbox.git(&["update-index", "--chmod=-x", "file"]);
        let old = String::from_utf8(head()).unwrap();
        let tree = String::from_utf8(sandbox.git(&["rev-parse", "HEAD^{tree}"])).unwrap();
        let new = sandbox.git(&["commit-tree", "-p", old.trim(), "-m", "agent", tree.trim()]);
        sandbox.git(&["update-ref", "HEAD", str::from_utf8(&new).unwrap().trim()]);
        refused("another commit with the same files");
        sandbox.git(&["update-ref", "HEAD", old.trim()]);

        // What is not staged does not count, and what a hook stages is what the user wants.
        sandbox.write("file", "later\n");
        sandbox.write("agent", "more\n");
        sandbox.hook("pre-commit", "echo hook > formatted; git add formatted");
        sandbox.git(&["add", "--intent-to-add", "agent"]);
        assert_eq!(try_commit(), Ok(Response::Done));
        assert_eq!(sandbox.git(&["show", "HEAD:file"]), b"mine\n");
        assert_eq!(sandbox.git(&["show", "HEAD:formatted"]), b"hook\n");
    });
}

/// A filter of the user can take seconds. If the check before a commit waited for one, an agent could stage something meanwhile.
#[test]
fn the_check_before_a_commit_does_not_wait_for_filters() {
    isolated("[filter \"slow\"]\nclean = ./slow", &[], |sandbox| {
        sandbox.write(".git/info/attributes", "file filter=slow\n");
        sandbox.script("slow", "cat; git add agent 2> errors || true");
        sandbox.write("agent", "agent\n");
        sandbox.write("file", "mine\n");
        sandbox.apply_file("file", Side::Unstaged);
        // Git must read the whole file to see that it has changed.
        sandbox.write("file", "more\n");
        let seen = sandbox.stamp();
        sandbox.git(&["rm", "--cached", "--quiet", "--ignore-unmatch", "agent"]);
        assert_eq!(sandbox.run(GitRequest::Commit { message: "message".into(), seen }), Ok(Response::Done));
        assert_eq!(sandbox.git(&["ls-tree", "--name-only", "HEAD"]), b"file\n");
    });
}

/// `ignore = all` is about the files in the repository inside. What is staged of it goes into the commit all the same.
#[test]
fn a_repository_that_git_was_told_to_ignore_is_not_committed_unseen() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "old\n");
        sandbox.git(&["clone", "--quiet", ".", "inner"]);
        sandbox.git(&["-c", "advice.addEmbeddedRepo=false", "add", "inner"]);
        sandbox.commit(".gitmodules", "[submodule \"inner\"]\npath = inner\nurl = ./inner\nignore = all\n");
        let seen = sandbox.stamp();
        sandbox.write("inner/file", "new\n");
        sandbox.git(&["-C", "inner", "commit", "--quiet", "--all", "--message=new"]);
        sandbox.git(&["add", "--force", "inner"]);
        assert_eq!(sandbox.status(), [(sandbox.path("inner"), Some(ChangeKind::Modified), None)]);
        assert_eq!(sandbox.diff("inner", Side::Staged).1.len(), 1);
        assert_eq!(sandbox.run(GitRequest::Commit { message: "message".into(), seen }), Err(Failure::Stale));
    });
}

#[test]
fn a_commit_that_git_refuses_says_why() {
    isolated("", &[], |sandbox| {
        // Git prints this one as a normal answer, not as an error.
        assert!(refused_commit(&sandbox).contains("nothing to commit"));
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook("pre-commit", "echo on one side; echo on the other >&2; exit 1");
        let reason = refused_commit(&sandbox);
        assert!(reason.contains("on one side") && reason.contains("on the other"), "{reason}");
    });
}

/// Git does not store content that it finds in the other place, and this commit would be broken without that place.
#[test]
fn a_commit_is_complete_even_if_git_was_told_of_another_store() {
    isolated("", &[("GIT_ALTERNATE_OBJECT_DIRECTORIES", "other/.git/objects")], |sandbox| {
        sandbox.git(&["init", "--quiet", "other"]);
        sandbox.git_with_input(&["-C", "other", "hash-object", "-w", "--stdin"], b"content\n");
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        commit(&sandbox, "message");
        sandbox.git(&["fsck", "--full"]);
    });
}

#[test]
fn a_hook_sees_git_as_the_user_does() {
    isolated("", &[], |sandbox| {
        sandbox.write("file.txt", "content\n");
        sandbox.apply_file("file.txt", Side::Unstaged);
        // Many hooks look for the staged files of one language like this.
        sandbox.hook("pre-commit", "git diff --cached --name-only -- '*.txt' >&2; exit 1");
        assert_eq!(refused_commit(&sandbox), "file.txt");
    });
}

#[test]
fn a_long_message_and_a_talkative_hook_do_not_block_each_other() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        // Both are far larger than a pipe holds. Git runs the hook first, and only then reads the message.
        sandbox.hook("pre-commit", "head -c 1000000 /dev/zero >&2");
        let message = "long line\n".repeat(100_000);
        commit(&sandbox, &message);
        assert!(sandbox.git(&["show", "--no-patch", "--format=%B", "HEAD"]) == format!("{message}\n").as_bytes());
    });
}

/// A hook that says so in the file `started`, and then hangs. If nobody stops it, it writes `finished` after a minute.
pub const HANGS: &str = "echo working; echo > started; sleep 60; echo > finished";

/// Commits what is staged, and stops that as soon as the file `started` is there. Returns whether it was made, and what was said.
fn stopped_commit(sandbox: &Sandbox) -> (Option<bool>, String) {
    stopped_commit_of(sandbox, sandbox.stamp())
}

fn stopped_commit_of(sandbox: &Sandbox, seen: Stamp) -> (Option<bool>, String) {
    match stopped(sandbox, GitRequest::Commit { message: " my\n\n\nmessage ".into(), seen }) {
        Ok(Response::CommitStopped { made, said }) => (made, said),
        other => panic!("{other:?}"),
    }
}

/// Stops a request as soon as the file `started` is there, and checks that nothing of it is left.
pub fn stopped(sandbox: &Sandbox, request: GitRequest) -> Result<Response, Failure> {
    let _ = fs::remove_file(sandbox.path("started"));
    let (stop, events) = (AtomicBool::new(false), RefCell::new(Vec::new()));
    let answer = thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            while !fs::exists(sandbox.path("started")).unwrap() && start.elapsed() < Duration::from_secs(60) {
                thread::sleep(Duration::from_millis(5));
            }
            stop.store(true, Relaxed);
        });
        sandbox.run_until(request, &stop, &|event| {
            // Otherwise nobody would notice if `exists` always said no.
            #[cfg(unix)]
            if let Event::GroupStarted { group } = event {
                assert!(exists(&format!("-{group}")));
            }
            events.borrow_mut().push(event);
        })
    });
    let events = events.into_inner();
    let [Event::GroupStarted { group }, Event::GroupEnded { group: ended }] = events[..] else { panic!("{events:?}") };
    assert_eq!(group, ended);
    assert!(!fs::exists(sandbox.path("finished")).unwrap(), "nobody has stopped the hook");
    #[cfg(unix)]
    assert!(!runs(&format!("-{group}")), "something is still running");
    let is_lock = |name: &std::ffi::OsStr| name.to_string_lossy().ends_with(".lock");
    assert!(!fs::read_dir(sandbox.path(".git")).unwrap().any(|entry| is_lock(&entry.unwrap().file_name())));
    answer
}

/// Whether a process exists, or a group if there is a minus before the number.
#[cfg(unix)]
fn exists(process: &str) -> bool {
    // The shell of Ubuntu does not understand `-0` together with `--`.
    let script = "kill -s 0 -- \"$1\" 2> /dev/null";
    std::process::Command::new("sh").args(["-c", script, "sh", process]).status().unwrap().success()
}

/// Whether it still exists after a moment. One that was killed is there until the system has noted its end.
#[cfg(unix)]
fn runs(process: &str) -> bool {
    (0..100).all(|_| {
        thread::sleep(Duration::from_millis(5));
        exists(process)
    })
}

/// The hook after a commit can hang too, and then the commit is there.
#[test]
fn a_commit_whose_hook_hangs_can_be_stopped() {
    isolated("", &[], |sandbox| {
        // The first one makes the first commit of all, and the last one does not listen.
        let hooks = [("post-commit", ""), ("pre-commit", ""), ("commit-msg", ""), ("post-commit", "trap '' INT; ")];
        for (round, (hook, ignores)) in hooks.into_iter().enumerate() {
            sandbox.write("file", format!("{round}\n"));
            sandbox.apply_file("file", Side::Unstaged);
            sandbox.hook(hook, &format!("{ignores}{HANGS}"));
            let is_after = hook == "post-commit";
            let (made, said) = stopped_commit(&sandbox);
            // If the tests run where Ctrl+C is ignored, such as in the background of a script, Git goes on and says that it has worked.
            assert!(made == Some(is_after) && said.starts_with("working"), "{ignores}{hook}: {made:?} {said}");
            fs::remove_file(sandbox.path(&format!(".git/hooks/{hook}"))).unwrap();
            if !is_after {
                commit(&sandbox, "after all");
            }
        }
        // A hook can also add lines to the message, and print without end.
        sandbox.write("file", "more\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook("commit-msg", "echo 'Change-Id: 1' >> \"$1\"");
        sandbox.hook("post-commit", "echo > started; while :; do echo again; done");
        let (made, said) = stopped_commit(&sandbox);
        assert!(made == Some(true) && said.len() <= 1 << 20);
    });
}

/// The time that a hook gets is a limit, and nobody waits for it without need. A slow machine gets some more tries.
#[test]
fn a_hook_that_ends_at_once_is_stopped_at_once() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook("pre-commit", HANGS);
        let is_quick = || {
            stopped_commit(&sandbox);
            let started = fs::metadata(sandbox.path("started")).unwrap().modified().unwrap();
            started.elapsed().unwrap() < Duration::from_secs(4)
        };
        assert!((0..5).any(|_| is_quick()));
    });
}

/// Git has ended well, and what the hook has left behind still prints. Whoever stops that has a commit, and sees what was printed.
#[cfg(unix)]
#[test]
fn what_a_hook_leaves_behind_can_be_stopped_after_the_commit() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        // Git is a zombie, with the state Z, until somebody asks how it has ended.
        let wait_for_git = "until ps -o stat= -p $PPID | grep -q Z; do sleep 0.05; done";
        sandbox.hook("post-commit", &format!("({wait_for_git}; {HANGS}) &"));
        let (made, said) = stopped_commit(&sandbox);
        assert!(made == Some(true) && said.ends_with("working"), "{made:?} {said}");
    });
}

/// Managers of hooks put away what is not staged, so that the hooks see only what is committed. They bring it back after Ctrl+C, but not
/// after other signals. That takes a moment, also if they print nothing meanwhile.
#[cfg(unix)]
#[test]
fn a_stopped_hook_brings_back_what_it_has_put_away() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "staged\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.write("file", "staged\nnot staged\n");
        let put_away = "git diff > .git/away; git checkout --quiet -- file";
        let bring_back = "sleep 0.3; git apply .git/away; exit 1";
        // The shell defers its trap until the child exits, so Ctrl+C must reach both.
        let hook =
            format!("exec > /dev/null 2>&1; {put_away}; trap '{bring_back}' INT; (echo > started; exec sleep 60)");
        sandbox.hook("pre-commit", &hook);
        assert_eq!(stopped_commit(&sandbox), (Some(false), String::new()));
        assert!(fs::metadata(sandbox.path(".git/away")).unwrap().len() > 0);
        assert_eq!(fs::read_to_string(sandbox.path("file")).unwrap(), "staged\nnot staged\n");
    });
}

/// Such a program lives on, as in a terminal, but nobody waits for it.
#[cfg(target_os = "linux")]
#[test]
fn a_program_that_a_hook_has_set_free_does_not_hold_up_the_stop() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook("pre-commit", "setsid sh -c 'echo $$ > free; echo > started; exec sleep 60' & wait");
        assert_eq!(stopped_commit(&sandbox), (Some(false), String::new()));
        let free = fs::read_to_string(sandbox.path("free")).unwrap();
        assert!(runs(free.trim()), "the commit was over only after the end of this");
        assert!(std::process::Command::new("kill").arg(free.trim()).status().unwrap().success());
    });
}

/// Agents commit and switch branches meanwhile. Here the hook does it.
#[test]
fn nobody_claims_to_know_about_a_stopped_commit_if_the_branch_has_changed() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "old\n");
        let old = sandbox.git(&["write-tree"]);
        let old = str::from_utf8(&old).unwrap().trim();
        sandbox.write("file", "mine\n");
        sandbox.apply_file("file", Side::Unstaged);
        let tree = sandbox.git(&["write-tree"]);
        let tree = str::from_utf8(&tree).unwrap().trim();
        let same = |parents: &[&str]| {
            let new = sandbox.git(&[&["commit-tree", "-m", "my message"], parents, &[tree]].concat());
            String::from_utf8(new).unwrap().trim().to_owned()
        };
        // All of these have the same message and files as ours: a first commit, the last but one, and two that follow the last one, one of
        // them on another branch and one as a merge into something else.
        let first = same(&[]);
        sandbox.git(&["update-ref", "HEAD", &same(&["-p", "HEAD"])]);
        sandbox.commit("file", "later\n");
        sandbox.git(&["update-ref", "refs/heads/ahead", &same(&["-p", "HEAD"])]);
        let merge = same(&["-p", "HEAD~", "-p", "HEAD"]);
        sandbox.write("file", "mine\n");
        sandbox.apply_file("file", Side::Unstaged);
        for agent in [
            &format!("git update-ref HEAD $(git commit-tree -p HEAD -m agent {tree})"),
            &format!("git update-ref HEAD $(git commit-tree -p HEAD -m 'my message' {old})"),
            "git update-ref HEAD HEAD~",
            "git symbolic-ref HEAD refs/heads/other; git update-ref HEAD main",
            "git symbolic-ref HEAD refs/heads/ahead",
            &format!("git update-ref HEAD {first}"),
            &format!("git update-ref HEAD {merge}"),
        ] {
            let before = String::from_utf8(sandbox.git(&["rev-parse", "HEAD"])).unwrap();
            sandbox.hook("pre-commit", &format!("{agent}; {HANGS}"));
            assert_eq!(stopped_commit(&sandbox), (None, "working".into()), "{agent}");
            sandbox.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            sandbox.git(&["update-ref", "HEAD", before.trim()]);
        }
    });
}

/// A program of the user that tells Git which files have changed. The checks before the commit do not need it, and nobody could stop it
/// there. On Windows, Git cannot tidy up when it is stopped, and here its lock would stay.
#[cfg(unix)]
#[test]
fn a_monitor_that_hangs_can_be_stopped() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        let seen = sandbox.stamp();
        sandbox.script(".git/monitor", HANGS);
        sandbox.git(&["config", "core.fsmonitor", ".git/monitor"]);
        assert_eq!(stopped_commit_of(&sandbox, seen).0, Some(false));
    });
}

/// Other work of Git can take long, and the commit waits for that. By then, something else can be staged.
#[test]
fn a_commit_that_is_stopped_before_it_starts_runs_no_hook() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook("pre-commit", "echo > started");
        let request = GitRequest::Commit { message: "message".into(), seen: Stamp::of(b"something else") };
        let answer = sandbox.run_until(request, &AtomicBool::new(true), &|event| panic!("{event:?}"));
        assert_eq!(answer, Ok(Response::CommitStopped { made: Some(false), said: String::new() }));
        assert!(!fs::exists(sandbox.path("started")).unwrap());
    });
}

/// In the place of Git there is a script that holds up the check of what is staged until the commit was stopped.
#[cfg(unix)]
#[test]
fn a_commit_that_is_stopped_during_the_checks_does_not_start() {
    let folder = concat!(env!("CARGO_TARGET_TMPDIR"), "/slow-git");
    let _ = fs::remove_dir_all(folder); // If the last run has failed, its script would wait for ever.
    let path = format!("{folder}:{}", std::env::var("PATH").unwrap());
    isolated("", &[("PATH", &path)], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        let request = GitRequest::Commit { message: "message".into(), seen: sandbox.stamp() };
        let slow =
            "case \"$*\" in *diff-index*) echo > \"$2/started\"; until test -e \"$2/go\"; do sleep 0.01; done;; esac";
        sandbox.script("git", &format!("PATH=${{PATH#*:}}\n{slow}\nexec git \"$@\""));
        fs::create_dir_all(folder).unwrap();
        fs::rename(sandbox.path("git"), format!("{folder}/git")).unwrap();
        let stop = AtomicBool::new(false);
        let answer = thread::scope(|scope| {
            scope.spawn(|| {
                let start = Instant::now();
                while !fs::exists(sandbox.path("started")).unwrap() && start.elapsed() < Duration::from_secs(60) {
                    thread::sleep(Duration::from_millis(5));
                }
                stop.store(true, Relaxed);
                fs::write(sandbox.path("go"), "").unwrap();
            });
            sandbox.run_until(request, &stop, &|event| panic!("{event:?}"))
        });
        assert_eq!(answer, Ok(Response::CommitStopped { made: Some(false), said: String::new() }));
    });
}

/// All of it would be too much for the memory if a hook prints without end.
#[test]
fn only_the_end_of_what_a_hook_prints_is_kept() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook("pre-commit", "head -c 3000000 /dev/zero | tr '\\0' x; echo the end; exit 1");
        let reason = refused_commit(&sandbox);
        // The last line ending is not a part of it.
        assert!(reason.ends_with("xthe end") && reason.len() == (1 << 20) - 1, "{}", reason.len());
    });
}

#[test]
fn a_question_on_the_terminal_becomes_a_failure() {
    isolated("", &[("GPG_TTY", "/dev/tty")], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        // A hook that needs a password from Git, as one that uses a private repository does.
        sandbox.hook("pre-commit", "printf 'protocol=https\\nhost=example.invalid\\n\\n' | git credential fill");
        assert!(refused_commit(&sandbox).contains("terminal prompts disabled"));
        // GPG asks on the terminal that this variable names.
        sandbox.hook("pre-commit", "echo \"GPG would ask on '$GPG_TTY'\"; exit 1");
        assert!(refused_commit(&sandbox).contains("GPG would ask on ''"));
    });
}

/// SSH has its own way to ask in a window, and must use that even if there is a terminal.
#[cfg(unix)]
#[test]
fn a_locked_signing_key_is_unlocked_in_a_window_or_the_commit_fails() {
    isolated("[gpg]\nformat = ssh\n[commit]\ngpgSign = true", &[("SSH_ASKPASS", "./ask")], |sandbox| {
        let key = sandbox.path(".git/key");
        let made = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "correct password", "-f", &key])
            .status()
            .unwrap();
        assert!(made.success());
        sandbox.git(&["config", "user.signingKey", &key]);
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);

        sandbox.script("ask", "echo wrong password");
        assert!(refused_commit(&sandbox).contains("incorrect passphrase"));
        sandbox.script("ask", "echo correct password");
        commit(&sandbox, "signed");
        let content = String::from_utf8(sandbox.git(&["cat-file", "commit", "HEAD"])).unwrap();
        assert!(content.contains("BEGIN SSH SIGNATURE"));
    });
}

/// A new project can begin with a repository. If Git refuses, its own words say why.
#[test]
fn a_folder_becomes_a_repository() {
    isolated("", &[], |sandbox| {
        let folder = sandbox.home.join("new");
        fs::create_dir(&folder).unwrap();
        let init = |stop| git::init(&folder, &AtomicBool::new(stop), &|_| ());
        assert_eq!(init(false), Ok(()));
        assert!(folder.join(".git/HEAD").exists());

        fs::remove_dir_all(folder.join(".git")).unwrap();
        fs::write(folder.join(".git"), "something else").unwrap();
        let refused = init(false);
        assert!(
            matches!(&refused, Err(Failure::Failed(said)) if said.contains("invalid gitfile format")),
            "{refused:?}"
        );
    });
}
