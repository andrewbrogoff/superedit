//! Listing the branches and switching to one, without ever losing something.

use crate::commit::{HANGS, stopped};
use crate::sandbox::{HOSTILE, Sandbox, isolated};
use protocol::{Branch, ChangeKind, Failure, GitRequest, Response, SwitchTo};
use std::fs;
use std::sync::atomic::AtomicBool;

fn branches(sandbox: &Sandbox) -> Vec<Branch> {
    match sandbox.run(GitRequest::Branches) {
        Ok(Response::Branches(branches)) => branches,
        other => panic!("{other:?}"),
    }
}

fn names(sandbox: &Sandbox) -> Vec<String> {
    branches(sandbox).into_iter().map(|branch| branch.name).collect()
}

/// Returns whether the branch is checked out now, and what was said.
fn switch(sandbox: &Sandbox, to: SwitchTo) -> (bool, String) {
    told(sandbox.run(GitRequest::Switch(to)))
}

fn told(answer: Result<Response, Failure>) -> (bool, String) {
    match answer {
        Ok(Response::Switched { switched, said, .. }) => (switched, said),
        other => panic!("{other:?}"),
    }
}

fn local(name: &str) -> SwitchTo {
    SwitchTo::Local(name.into())
}

fn new(name: &str) -> SwitchTo {
    SwitchTo::New(name.into())
}

const WELL: (bool, String) = (true, String::new());

/// A repository with a file on `main`, and another content of it on `other`. `other` also has the file `more`.
fn two_branches(sandbox: &Sandbox) {
    sandbox.commit("file", "main\n");
    sandbox.git(&["switch", "--quiet", "--create", "other"]);
    sandbox.write("more", "other\n");
    sandbox.git(&["add", "more"]);
    sandbox.commit("file", "other\n");
    sandbox.git(&["switch", "--quiet", "main"]);
}

#[test]
fn the_branches_used_last_come_first_and_remote_ones_at_the_end() {
    isolated(HOSTILE, &[], |sandbox| {
        sandbox.commit("file", "1\n");
        for name in ["a", "b", "ünder/way", "c"] {
            sandbox.git(&["branch", name]);
        }
        // Nobody has used this one here, but it has the newest commit.
        let commit = "GIT_COMMITTER_DATE='@4000000000 +0000' git commit-tree -m new HEAD^{tree}";
        let commit = sandbox.git(&["-c", &format!("alias.new=!{commit}"), "new"]);
        sandbox.git(&["branch", "newest", str::from_utf8(&commit).unwrap().trim()]);
        for name in ["ünder/way", "b", "a", "b"] {
            assert_eq!(switch(&sandbox, local(name)), WELL);
        }
        assert_eq!(names(&sandbox), ["b", "a", "ünder/way", "main", "newest", "c"]);

        // A rebase moves too, but to no branch. The one that is checked out is first, however it came to that.
        sandbox.git(&["symbolic-ref", "HEAD", "refs/heads/c"]);
        assert_eq!(names(&sandbox), ["c", "b", "a", "ünder/way", "main", "newest"]);
        let current = |sandbox: &Sandbox| {
            branches(sandbox).into_iter().filter(|branch| branch.is_current).map(|branch| branch.name).collect()
        };
        let found: Vec<String> = current(&sandbox);
        assert_eq!(found, ["c"]);

        // `main` follows its remote one, so that is not there twice.
        sandbox.git(&["switch", "--quiet", "main"]);
        sandbox.git(&["clone", "--quiet", ".", "../copy"]);
        let copy =
            Sandbox { opened: sandbox.home.join("copy"), root: sandbox.home.join("copy"), home: sandbox.home.clone() };
        let listed = branches(&copy);
        let names: Vec<_> = listed.iter().map(|branch| &*branch.name).collect();
        assert_eq!(names[..2], ["main", "origin/newest"]);
        assert_eq!(
            listed.iter().map(|branch| branch.is_remote).collect::<Vec<_>>(),
            [false, true, true, true, true, true]
        );
        assert!(!names.contains(&"origin/main") && !names.contains(&"origin") && !names.contains(&"origin/HEAD"));

        // No branch is checked out.
        copy.git(&["switch", "--quiet", "--detach"]);
        let found: Vec<String> = current(&copy);
        assert_eq!(found, [""; 0]);
    });
}

#[test]
fn a_branch_in_another_folder_says_where_and_stays_there() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "1\n");
        sandbox.git(&["worktree", "add", "--quiet", "-b", "away", "../the other"]);
        let other = sandbox.home.join("the other");
        let found = branches(&sandbox);
        assert_eq!([&*found[0].name, &*found[1].name], ["main", "away"]);
        assert_eq!(found[0].elsewhere, None);
        let place = found[1].elsewhere.as_ref().unwrap();
        assert_eq!(fs::canonicalize(place).unwrap(), fs::canonicalize(&other).unwrap());
        assert!(!cfg!(windows) || !place.contains('/'), "{place}");
        let (switched, said) = switch(&sandbox, local("away"));
        assert!(!switched && said.contains("the other"), "{said}");

        let linked = Sandbox { opened: other.clone(), root: other, home: sandbox.home.clone() };
        let found = branches(&linked);
        assert!(found[0].name == "away" && found[0].is_current && found[0].elsewhere.is_none());
        assert!(found[1].name == "main" && found[1].elsewhere.is_some());
    });
}

#[test]
fn a_switch_takes_along_what_is_not_committed() {
    isolated(HOSTILE, &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.write("new", "mine\n");
        assert_eq!(switch(&sandbox, local("other")), WELL);
        assert_eq!(sandbox.branch(), "other");
        assert_eq!(fs::read(sandbox.path("file")).unwrap(), b"other\n");
        let untracked = (sandbox.path("new"), None, Some(ChangeKind::Untracked));
        assert_eq!(sandbox.status(), std::slice::from_ref(&untracked));

        // A new one begins where this one is, also with a changed file.
        sandbox.write("file", "changed\n");
        assert_eq!(switch(&sandbox, new("feature/größe")), WELL);
        assert_eq!(sandbox.branch(), "feature/größe");
        assert_eq!(sandbox.git(&["rev-parse", "HEAD"]), sandbox.git(&["rev-parse", "other"]));
        assert_eq!(sandbox.status(), [(sandbox.path("file"), None, Some(ChangeKind::Modified)), untracked]);
    });
}

#[test]
fn a_remote_branch_gets_a_local_one_that_follows_it() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.git(&["clone", "--quiet", ".", "../copy"]);
        let copy =
            Sandbox { opened: sandbox.home.join("copy"), root: sandbox.home.join("copy"), home: sandbox.home.clone() };
        copy.git(&["tag", "origin/other"]); // The branch is meant, whatever else has its name.
        // The local one that follows it has another name, and whoever looks for this one must find it.
        copy.git(&["switch", "--quiet", "--create", "fix", "--track", "refs/remotes/origin/other"]);
        assert_eq!(names(&copy), ["fix", "main", "origin/other"]);
        copy.git(&["switch", "--quiet", "main"]);
        // Somebody has deleted the local one while the list was open.
        assert!(!switch(&copy, local("other")).0);
        assert_eq!(switch(&copy, SwitchTo::Remote("origin/other".into())), WELL);
        // And somebody has switched to it already.
        assert_eq!(switch(&copy, local("other")), WELL);
        assert_eq!(copy.branch(), "other");
        assert_eq!(copy.git(&["rev-parse", "--symbolic-full-name", "@{upstream}"]), b"refs/remotes/origin/other\n");
        assert_eq!(names(&copy), ["other", "main", "fix"]);
        copy.git(&["switch", "--quiet", "main"]);
        let (switched, said) = switch(&copy, SwitchTo::Remote("origin/other".into()));
        assert!(!switched && said.contains("'other' already exists"), "{said}");
    });
}

/// Git would overwrite a file that it ignores without a word.
#[test]
fn a_switch_that_would_lose_something_is_refused() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        let refused = |name: &str, content: &str| {
            sandbox.write(name, content);
            let before = sandbox.status();
            let (switched, said) = switch(&sandbox, local("other"));
            assert!(!switched && said.contains(name.trim_end_matches("/inside")), "{said}");
            assert_eq!(fs::read_to_string(sandbox.path(name)).unwrap(), content);
            assert_eq!((sandbox.branch(), sandbox.status()), ("main".into(), before));
        };
        refused("file", "changed\n");
        sandbox.git(&["add", "file"]);
        refused("file", "changed\n");
        sandbox.git(&["reset", "--quiet", "--hard"]);
        refused("more", "mine\n");
        sandbox.write(".git/info/exclude", "more\n");
        refused("more", "a secret that Git ignores\n");
        fs::remove_file(sandbox.path("more")).unwrap();
        refused("more/inside", "the same in a folder\n");
    });
}

/// They would only be in a log that few people know, and are deleted after a while.
#[test]
fn commits_that_no_branch_has_are_not_left_behind() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.git(&["switch", "--quiet", "--detach"]);
        // So far all of them are on a branch.
        assert_eq!(switch(&sandbox, local("other")), WELL);
        sandbox.git(&["switch", "--quiet", "--detach"]);
        sandbox.commit("file", "lonely\n");
        let reason = sandbox.failure(GitRequest::Switch(local("main")));
        assert!(reason.contains("on no branch"), "{reason}");
        // A tag is enough to find them.
        sandbox.git(&["tag", "kept"]);
        assert_eq!(switch(&sandbox, local("other")), WELL);
        sandbox.git(&["switch", "--quiet", "--detach", "kept"]);
        sandbox.git(&["tag", "--delete", "kept"]);
        assert_eq!(switch(&sandbox, new("found")), WELL);
        assert_eq!(switch(&sandbox, local("main")), WELL);
        assert_eq!(sandbox.git(&["show", "found:file"]), b"lonely\n");
    });
}

#[test]
fn git_decides_about_names_and_none_is_an_option() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        for name in ["", "-f", "--detach", "--discard-changes", "a b", "a..b", "@{-1}", "main", "other", "HEAD"] {
            let (switched, said) = switch(&sandbox, new(name));
            assert!(!switched && said.starts_with("fatal: ") && said.lines().count() == 1, "{name}: {said}");
        }
        sandbox.write("file", "changed\n");
        for name in ["--detach", "--discard-changes", "--force", "origin", "HEAD", "HEAD~0", "refs/heads/other"] {
            let (switched, said) = switch(&sandbox, local(name));
            assert!(!switched && !said.is_empty(), "{name}");
        }
        // Git would go back to the branch before this one.
        sandbox.git(&["update-ref", "refs/heads/-", "main"]);
        let reason = sandbox.failure(GitRequest::Switch(local("-")));
        assert!(reason.contains("the name -"), "{reason}");
        assert!(!switch(&sandbox, new("-")).0);
        sandbox.git(&["update-ref", "-d", "refs/heads/-"]);
        assert_eq!((sandbox.branch().as_str(), names(&sandbox)), ("main", vec!["main".into(), "other".into()]));
        assert_eq!(fs::read(sandbox.path("file")).unwrap(), b"changed\n");
        // Git makes no such branch by itself, but it can be there.
        sandbox.git(&["update-ref", "refs/heads/-f", "main"]);
        assert_eq!(switch(&sandbox, local("-f")), WELL);
        assert_eq!(sandbox.branch(), "-f");
        assert_eq!(fs::read(sandbox.path("file")).unwrap(), b"changed\n");
    });
}

#[test]
fn before_the_first_commit_there_are_no_branches_and_the_name_can_change() {
    isolated("", &[], |sandbox| {
        assert_eq!(branches(&sandbox), []);
        assert_eq!(switch(&sandbox, new("first")), WELL);
        assert_eq!(sandbox.branch(), "first");
    });
}

/// It runs after the switch. So whatever becomes of it, the other branch is checked out.
#[test]
fn what_the_hook_after_a_switch_says_is_told() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.hook("post-checkout", "echo run the installer; exit 3");
        assert_eq!(switch(&sandbox, local("other")), (true, "run the installer".into()));
        for ignores in ["", "trap '' INT; "] {
            sandbox.hook("post-checkout", &format!("{ignores}{HANGS}"));
            let to = if ignores.is_empty() { local("main") } else { new("third") };
            let (switched, said) = told(stopped(&sandbox, GitRequest::Switch(to)));
            assert!(switched && said.starts_with("working"), "{said}");
        }
        assert_eq!(sandbox.branch(), "third");
    });
}

/// Such as one that loads large files from somewhere else.
#[test]
fn a_filter_that_hangs_can_be_stopped_and_the_branch_stays() {
    isolated("[filter \"slow\"]\nsmudge = ./slow\nclean = cat", &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.write(".git/info/attributes", "more filter=slow\n");
        sandbox.script("slow", &format!("{HANGS} >&2"));
        let answer = stopped(&sandbox, GitRequest::Switch(local("other")));
        assert!(matches!(answer, Ok(Response::Switched { switched: false, has_begun: true, .. })), "{answer:?}");
        assert_eq!(sandbox.branch(), "main");
    });
}

#[test]
fn a_filter_that_fails_on_the_way_leaves_files_behind_and_that_is_told() {
    isolated("[filter \"broken\"]\nsmudge = exit 1\nclean = cat\nrequired = true", &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.write(".git/info/attributes", "more filter=broken\n");
        sandbox.write("mine", "was there before\n");
        let answer = sandbox.run(GitRequest::Switch(local("other")));
        let Ok(Response::Switched { switched: false, has_begun: true, said }) = &answer else { panic!("{answer:?}") };
        assert!(said.contains("more"), "{said}");
        assert_eq!((sandbox.branch().as_str(), fs::read(sandbox.path("file")).unwrap()), ("main", b"other\n".to_vec()));
    });
}

/// With this setting Git would also switch in there, and there it replaces what nobody has added, whatever else it is told.
#[test]
fn nothing_is_overwritten_in_a_submodule() {
    isolated("[submodule]\nrecurse = true", &[], |sandbox| {
        sandbox.git(&["init", "--quiet", "../source"]);
        sandbox.write("../source/file", "1\n");
        sandbox.git(&["-C", "../source", "add", "file"]);
        sandbox.git(&["-C", "../source", "commit", "--quiet", "--message=1"]);
        let source = sandbox.path("../source");
        sandbox.git(&["-c", "protocol.file.allow=always", "submodule", "--quiet", "add", &source, "inner"]);
        sandbox.git(&["commit", "--quiet", "--message=with inner"]);
        sandbox.git(&["switch", "--quiet", "--create", "other"]);
        for name in ["ignored", "new"] {
            sandbox.write(&format!("inner/{name}"), "theirs\n");
        }
        sandbox.git(&["-C", "inner", "add", "--all"]);
        sandbox.git(&["-C", "inner", "commit", "--quiet", "--message=2"]);
        sandbox.git(&["commit", "--quiet", "--all", "--message=newer inner"]);
        sandbox.git(&["switch", "--quiet", "--recurse-submodules", "main"]);
        sandbox.write(".git/modules/inner/info/exclude", "ignored\n");
        for name in ["ignored", "new"] {
            sandbox.write(&format!("inner/{name}"), "mine\n");
        }
        assert_eq!(switch(&sandbox, local("other")), WELL);
        for name in ["ignored", "new"] {
            assert_eq!(fs::read(sandbox.path(&format!("inner/{name}"))).unwrap(), b"mine\n", "{name}");
        }
    });
}

/// Git refuses a new branch too, so that would be no help.
#[test]
fn during_a_rebase_git_says_what_helps() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.git(&["switch", "--quiet", "--create", "third"]);
        sandbox.commit("new", "picked\n");
        sandbox.commit("file", "in conflict\n");
        // The first commit is picked, and the second one cannot be. So the first one is on no branch.
        sandbox.git(&["-c", "alias.try=!git rebase --quiet other || true", "try"]);
        for to in [local("main"), new("fourth")] {
            let (switched, said) = switch(&sandbox, to);
            assert!(!switched && said.contains("git rebase --quit"), "{said}");
        }
    });
}

/// Once the conflict of the first one has its commit, only the list of the others says that Git is not done.
#[test]
fn while_several_commits_are_picked_git_says_what_helps() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        sandbox.git(&["switch", "--quiet", "--create", "third"]);
        sandbox.commit("file", "in conflict\n");
        sandbox.commit("new", "the second\n");
        sandbox.git(&["switch", "--quiet", "--detach", "other"]);
        sandbox.git(&["-c", "alias.try=!git cherry-pick third~2..third || true", "try"]);
        sandbox.commit("file", "solved\n");
        for to in [local("main"), new("fourth")] {
            let (switched, said) = switch(&sandbox, to);
            assert!(!switched && said.contains("git cherry-pick --quit"), "{said}");
        }
    });
}

#[test]
fn a_switch_that_is_stopped_before_it_starts_changes_nothing() {
    isolated("", &[], |sandbox| {
        two_branches(&sandbox);
        let request = GitRequest::Switch(local("other"));
        let answer = sandbox.run_until(request, &AtomicBool::new(true), &|event| panic!("{event:?}"));
        assert_eq!(told(answer), (false, String::new()));
        assert_eq!(sandbox.branch(), "main");
    });
}
