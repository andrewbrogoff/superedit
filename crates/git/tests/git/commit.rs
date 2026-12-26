//! Committing, with the hooks and signing the user set up, and without ever waiting for a terminal.

use crate::sandbox::{HOSTILE, Sandbox, isolated};
use protocol::{ChangeKind, Event, Failure, GitRequest, Response, Side};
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
const HANGS: &str = "echo working; echo > started; sleep 60; echo > finished";

/// Commits what is staged, and stops that as soon as the file `started` is there. Returns whether it was made, and what was said.
fn stopped_commit(sandbox: &Sandbox) -> (Option<bool>, String) {
    let _ = fs::remove_file(sandbox.path("started"));
    let (stop, events) = (AtomicBool::new(false), RefCell::new(Vec::new()));
    let request = GitRequest::Commit { message: " my\n\n\nmessage ".into(), seen: sandbox.stamp() };
    let answer = thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            while !fs::exists(sandbox.path("started")).unwrap() && start.elapsed() < Duration::from_secs(60) {
                thread::sleep(Duration::from_millis(5));
            }
            stop.store(true, Relaxed);
        });
        sandbox.run_until(request, &stop, &|event| events.borrow_mut().push(event))
    });
    let events = events.into_inner();
    let [Event::GroupStarted { group }, Event::GroupEnded { group: ended }] = events[..] else { panic!("{events:?}") };
    assert_eq!(group, ended);
    assert!(!fs::exists(sandbox.path("finished")).unwrap(), "nobody has stopped the hook");
    #[cfg(unix)]
    assert!(!runs(&format!("-{group}")), "something is still running");
    let is_lock = |name: &std::ffi::OsStr| name.to_string_lossy().ends_with(".lock");
    assert!(!fs::read_dir(sandbox.path(".git")).unwrap().any(|entry| is_lock(&entry.unwrap().file_name())));
    match answer {
        Ok(Response::CommitStopped { made, said }) => (made, said),
        other => panic!("{other:?}"),
    }
}

/// Whether a process exists, or a group if there is a minus before the number. One that was killed is there until the system has
/// noted its end.
#[cfg(unix)]
fn runs(process: &str) -> bool {
    let exists = || {
        let kill =
            std::process::Command::new("sh").args(["-c", "kill -0 -- \"$1\" 2> /dev/null", "sh", process]).status();
        kill.unwrap().success()
    };
    (0..100).all(|_| {
        thread::sleep(Duration::from_millis(5));
        exists()
    })
}

/// The hook after a commit can hang too, and then the commit is there.
#[test]
fn a_commit_whose_hook_hangs_can_be_stopped() {
    isolated("", &[], |sandbox| {
        for (round, ignores) in ["", "trap '' TERM; "].into_iter().enumerate() {
            for hook in ["pre-commit", "commit-msg", "post-commit"] {
                sandbox.write("file", format!("{round} {hook}\n"));
                sandbox.apply_file("file", Side::Unstaged);
                sandbox.hook(hook, &format!("{ignores}{HANGS}"));
                let is_after = hook == "post-commit";
                assert_eq!(stopped_commit(&sandbox), (Some(is_after), "working".into()), "{ignores}{hook}");
                fs::remove_file(sandbox.path(&format!(".git/hooks/{hook}"))).unwrap();
                if !is_after {
                    commit(&sandbox, "after all");
                }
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

/// It gets the time to tidy up, but only if it uses it. A hook that prints nothing gets it too.
#[cfg(unix)]
#[test]
fn a_stopped_hook_can_tidy_up() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook(
            "pre-commit",
            "exec > /dev/null 2>&1; trap 'sleep 0.3; echo > tidy; exit' TERM; echo > started; sleep 60 & wait",
        );
        assert_eq!(stopped_commit(&sandbox), (Some(false), String::new()));
        assert!(fs::exists(sandbox.path("tidy")).unwrap());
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
        let tree = sandbox.git(&["write-tree"]);
        let tree = str::from_utf8(&tree).unwrap().trim();
        // The last commit but one has the same message as ours.
        for message in ["my message", "later"] {
            let new = sandbox.git(&["commit-tree", "-p", "HEAD", "-m", message, tree]);
            sandbox.git(&["update-ref", "HEAD", str::from_utf8(&new).unwrap().trim()]);
        }
        sandbox.write("file", "mine\n");
        sandbox.apply_file("file", Side::Unstaged);
        for agent in [
            "git update-ref HEAD $(git commit-tree -p HEAD -m agent HEAD^{tree})",
            "git update-ref HEAD HEAD~",
            "git symbolic-ref HEAD refs/heads/other; git update-ref HEAD main",
        ] {
            let before = String::from_utf8(sandbox.git(&["rev-parse", "HEAD"])).unwrap();
            sandbox.hook("pre-commit", &format!("{agent}; {HANGS}"));
            assert_eq!(stopped_commit(&sandbox), (None, "working".into()), "{agent}");
            sandbox.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            sandbox.git(&["update-ref", "HEAD", before.trim()]);
        }
    });
}

/// Other work of Git can take long, and the commit waits for that.
#[test]
fn a_commit_that_is_stopped_before_it_starts_runs_no_hook() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.hook("pre-commit", "echo > started");
        let request = GitRequest::Commit { message: "message".into(), seen: sandbox.stamp() };
        let answer = sandbox.run_until(request, &AtomicBool::new(true), &|event| panic!("{event:?}"));
        assert_eq!(answer, Ok(Response::CommitStopped { made: Some(false), said: String::new() }));
        assert!(!fs::exists(sandbox.path("started")).unwrap());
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
