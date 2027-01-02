//! Cloning. The server is a repository in a folder, which a script that stands for SSH reaches. No test uses the real network or a key.

use crate::sandbox::{Sandbox, isolated};
use git::{clone, progress};
use proptest::prelude::*;
use protocol::{Event, Failure};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Git starts this in place of SSH. Without the variant, it would first try which options it knows.
const SSH: [(&str, &str); 2] = [("GIT_SSH_COMMAND", "sh \"$HOME/ssh\""), ("GIT_SSH_VARIANT", "ssh")];

/// Runs on this computer what would run on the server.
const SERVE: &str = "for last; do :; done\neval \"$last\"";

/// An empty folder inside the repository of the sandbox.
fn folder(sandbox: &Sandbox) -> PathBuf {
    let folder = sandbox.root.join("clone");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir(&folder).unwrap();
    folder
}

/// Clones what the server has in `name`, with this script as SSH.
fn clone_with(sandbox: &Sandbox, ssh: &str, name: &str) -> Result<String, String> {
    sandbox.script("../ssh", ssh);
    let server = sandbox.home.join(name).to_str().unwrap().replace('\\', "/");
    told(clone(&format!("me@example.invalid:{server}"), &folder(sandbox), &AtomicBool::new(false), &|_| {}))
}

fn told(answer: Result<String, Failure>) -> Result<String, String> {
    answer.map_err(|failure| match failure {
        Failure::Failed(why) => why,
        other => panic!("{other:?}"),
    })
}

/// Git starts only what the user has set up. The repository around the new folder is a stranger's, and so is the cloned one.
#[test]
fn a_clone_is_whole_and_nothing_in_it_or_around_it_runs() {
    let settings = "
[submodule]
    recurse = true
[clone]
    recurseSubmodules = true
[filter \"mine\"]
    smudge = tr a b
";
    isolated(settings, &SSH, |sandbox| {
        sandbox.write(".gitattributes", "file filter=mine\nother filter=theirs\n");
        sandbox.write("file", "aa\n");
        sandbox.write("other", "aa\n");
        sandbox.write(".gitmodules", "[submodule \"part\"]\n\tpath = part\n\turl = ../nowhere\n");
        sandbox.git(&["add", "."]);
        sandbox.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{},part", "1".repeat(40))]);
        sandbox.git(&["commit", "--quiet", "--message=first"]);
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
        let planted = "touch \"$HOME/planted\"";
        for (name, value) in
            [("core.sshCommand", planted), ("core.fsmonitor", planted), ("filter.theirs.smudge", planted)]
        {
            sandbox.git(&["config", name, value]);
        }
        assert_eq!(clone_with(&sandbox, SERVE, "server"), Ok(String::new()));
        let folder = sandbox.root.join("clone");
        assert_eq!(fs::read(folder.join("file")).unwrap(), b"bb\n");
        assert_eq!(fs::read(folder.join("other")).unwrap(), b"aa\n");
        assert_eq!(fs::read_dir(folder.join("part")).unwrap().count(), 0);
        assert!(!sandbox.home.join("planted").exists());
    });
}

/// Without the variable, Git's own setting counts. Nobody trusts the one of the repository around the new folder.
#[test]
fn the_ssh_command_of_a_repository_around_the_folder_has_no_say() {
    isolated("[core]\n    sshCommand = sh ~/ssh\n", &[], |sandbox| {
        sandbox.commit("file", "1\n");
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
        sandbox.git(&["config", "core.sshCommand", "touch \"$HOME/planted\";"]);
        assert_eq!(clone_with(&sandbox, SERVE, "server"), Ok(String::new()));
        assert!(!sandbox.home.join("planted").exists());
    });
}

/// Somebody who keeps the hooks of each project in it has this setting. In a clone that nobody trusts yet, it must not count.
#[test]
fn no_hook_of_the_cloned_repository_runs() {
    isolated("[core]\n    hooksPath = .githooks\n", &SSH, |sandbox| {
        sandbox.script(".githooks/post-checkout", "touch \"$HOME/planted\"");
        sandbox.git(&["add", "."]);
        sandbox.git(&["commit", "--quiet", "--message=first"]);
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
        assert_eq!(clone_with(&sandbox, SERVE, "server"), Ok(String::new()));
        assert!(sandbox.root.join("clone/.githooks/post-checkout").is_file());
        assert!(!sandbox.home.join("planted").exists());
    });
}

/// The user's own command is found, and it gives up instead of asking.
fn uses_the_ssh_for_work(sandbox: &Sandbox) {
    sandbox.script("../work-ssh/ssh", &format!("echo \"$*\" > \"$HOME/called\"\n{SERVE}"));
    sandbox.write("../for-work", "[core]\n    sshCommand = ~/work-ssh/ssh -i work-key\n");
    sandbox.commit("file", "1\n");
    sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
    assert_eq!(clone_with(sandbox, "exit 1", "server"), Ok(String::new()));
    let called = fs::read_to_string(sandbox.home.join("called")).unwrap();
    assert!(called.starts_with("-o BatchMode=yes -i work-key"), "{called}");
}

#[test]
fn a_setting_for_the_place_of_the_clone_counts() {
    isolated("[includeIf \"gitdir:~/work/clone/\"]\n    path = ~/for-work\n", &[], |sandbox| {
        uses_the_ssh_for_work(&sandbox);
    });
}

/// On a network drive or one of another system, the files seem to belong to somebody else. Git refuses a repository there that it finds
/// by itself, unless the user has named it.
#[test]
fn a_clone_works_where_files_belong_to_somebody_else() {
    let named = "[safe]\n    directory = ~/work\n    directory = ~/server\n";
    isolated(named, &[SSH[0], SSH[1], ("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1")], |sandbox| {
        sandbox.commit("file", "1\n");
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
        assert_eq!(clone_with(&sandbox, SERVE, "server"), Ok(String::new()));
    });
}

#[test]
fn a_setting_for_the_address_counts() {
    isolated(
        "[includeIf \"hasconfig:remote.*.url:me@example.invalid:*/**\"]\n    path = ~/for-work\n",
        &[],
        |sandbox| {
            uses_the_ssh_for_work(&sandbox);
        },
    );
}

#[test]
fn an_empty_repository_is_cloned_with_a_warning() {
    isolated("", &SSH, |sandbox| {
        sandbox.git(&["init", "--quiet", "--bare", "../server"]);
        let said = clone_with(&sandbox, SERVE, "server");
        assert_eq!(said, Ok("You appear to have cloned an empty repository.".into()));
    });
}

#[test]
fn a_clone_that_fails_says_why_and_nothing_else() {
    isolated("", &SSH, |sandbox| {
        sandbox.git(&["init", "--quiet", "--bare", "../server"]);
        let refused = "printf 'Receiving objects:  45%% (9/20)\\rme@example.invalid: Permission denied (publickey).\\n' >&2; exit 255";
        let why = clone_with(&sandbox, refused, "server").unwrap_err();
        assert!(why.starts_with("The server took none of your SSH keys."), "{why}");
        assert!(why.contains("\n\nme@example.invalid: Permission denied (publickey).\nfatal: "), "{why}");

        // The server can say as much as it likes.
        let endless = "yes 'ö, no such repository' | head -c 100000 >&2; exit 1";
        let why = clone_with(&sandbox, endless, "server").unwrap_err();
        assert!(why.len() <= 1000 && why.len() > 990 && why.contains("fatal: "), "{why}");

        // Git itself refuses this one. It would keep the password in the new repository.
        let address = "https://me:secret@127.0.0.1:9/shop";
        let why = told(clone(address, &folder(&sandbox), &AtomicBool::new(false), &|_| {})).unwrap_err();
        assert!(why.contains("credentials") && !why.contains("secret"), "{why}");
    });
}

/// On Windows it is the whole path that can be too long.
#[cfg(unix)]
#[test]
fn a_path_that_is_too_long_comes_with_advice() {
    isolated("", &SSH, |sandbox| {
        sandbox.commit("file", "1\n");
        let blob = String::from_utf8(sandbox.git(&["rev-parse", "HEAD:file"])).unwrap();
        sandbox.git(&["update-index", "--add", "--cacheinfo", &format!("100644,{},{}", blob.trim(), "n".repeat(300))]);
        sandbox.git(&["commit", "--quiet", "--message=long"]);
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
        let why = clone_with(&sandbox, SERVE, "server").unwrap_err();
        assert!(why.starts_with("The path of a file in it is too long"), "{why}");
    });
}

/// Git says that the clone is there, but not all files are, and the folder is removed. Git LFS does this if it cannot download a file.
#[test]
fn a_filter_of_the_user_that_fails_comes_with_advice() {
    isolated("[filter \"mine\"]\n    clean = cat\n    smudge = false\n    required = true\n", &SSH, |sandbox| {
        sandbox.write(".gitattributes", "file filter=mine\n");
        sandbox.git(&["add", "."]);
        sandbox.commit("file", "1\n");
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
        let why = clone_with(&sandbox, SERVE, "server").unwrap_err();
        assert!(why.starts_with("All was downloaded, but Git could not write all files."), "{why}");
    });
}

/// SSH here ignores Ctrl+C, and it would hold up everything for a while. The backend may have to end before that.
#[test]
fn a_clone_says_how_far_it_is_and_is_stopped_at_once() {
    isolated("", &SSH, |sandbox| {
        let steps = "trap '' INT
printf 'remote: Counting objects:   7%% (1/14)        \\r' >&2
for try in $(seq 500); do [ -e \"$HOME/heard\" ] || sleep 0.01; done
printf 'Receiving objects:  45%% (9/20), 1.20 MiB | 1.00 MiB/s\\rReceiving obj' >&2
sleep 20";
        sandbox.script("../ssh", steps);
        let (stop, heard) = (AtomicBool::new(false), RefCell::new(Vec::new()));
        let tell = |event| {
            if let Event::Cloning { step, percent } = event {
                fs::write(sandbox.home.join("heard"), "").unwrap();
                stop.store(step == "Receiving objects", Relaxed);
                heard.borrow_mut().push((step, percent));
            }
        };
        let start = std::time::Instant::now();
        let answer = told(clone("me@example.invalid:x", &folder(&sandbox), &stop, &tell));
        assert_eq!(answer, Err("Git was stopped.".into()));
        assert_eq!(heard.take(), [("Counting objects".into(), 7), ("Receiving objects".into(), 45)]);
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    });
}

/// Such as the connection that SSH keeps for the next time. After a failure nothing may go on, because the folder is removed.
#[cfg(unix)]
#[test]
fn what_git_leaves_running_holds_up_nothing_and_ends_only_with_a_failure() {
    isolated("", &SSH, |sandbox| {
        sandbox.commit("file", "1\n");
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../server"]);
        let is_running = |sandbox: &Sandbox| {
            let process = fs::read_to_string(sandbox.home.join("process")).unwrap();
            let look = ["-c", &format!("ps -o stat= -p {} | grep -qv Z", process.trim())];
            std::process::Command::new("sh").args(look).status().unwrap().success()
        };
        // It holds open what Git prints to, and nothing that Git itself waits for.
        let leave = "sleep 100 < /dev/null > /dev/null & echo $! > \"$HOME/process\"";
        assert_eq!(clone_with(&sandbox, &format!("{leave}\n{SERVE}"), "server"), Ok(String::new()));
        assert!(is_running(&sandbox));
        let process = fs::read_to_string(sandbox.home.join("process")).unwrap();
        std::process::Command::new("kill").arg(process.trim()).status().unwrap();

        for leave in [leave, "sleep 100 < /dev/null > /dev/null 2>&1 & echo $! > \"$HOME/process\""] {
            clone_with(&sandbox, &format!("{leave}\nexit 1"), "server").unwrap_err();
            let start = std::time::Instant::now();
            while is_running(&sandbox) {
                assert!(start.elapsed().as_secs() < 20, "it still runs");
            }
        }
    });
}

#[test]
fn only_whole_lines_of_git_count_as_steps() {
    for (said, step) in [
        ("Updating files: 100% (3/3), done.\n", Some(("Updating files", 100))),
        ("remote: Counting objects:   5% (1/20)  \rReceiving objects:  6%", Some(("Counting objects", 5))),
        ("Receiving objects:   5% (1/20)\rReceiving objects:   6% (2/20)\rnews\n", Some(("Receiving objects", 6))),
        ("Receiving objects: 101% (1/20)\n", None),
        ("Receiving objects: 1\n", None),
        ("mote: Counting objects: 5%\n", None),
        ("remote: Look at https://example.com: 5%\n", None),
        ("remote: Counting objects counting objects counting: 5%\n", None),
        ("Counting objects: 5%", None),
        ("", None),
    ] {
        assert_eq!(progress(said), step, "{said:?}");
    }
}

proptest! {
    #[test]
    fn a_step_is_read_wherever_it_stands(
        before in "[a-z \r\n]{0,20}", step in "[A-Z][a-z ]{0,39}", percent in 0_u8..=100, after in "[a-z ]{0,20}", is_remote: bool,
    ) {
        let remote = if is_remote { "remote: " } else { "" };
        let said = format!("{before}\n{remote}{step}: {percent:3}% (1/2)\r{after}");
        prop_assert_eq!(progress(&said), Some((step.as_str(), percent)));
    }
}
