//! Pushing: where the commits go, when the user is asked, and what comes back. The remotes are those of `remote.rs`.

use crate::commit::{HANGS, stopped};
use crate::remote::*;
use crate::sandbox::{Sandbox, isolated};
use protocol::{Failure, GitRequest, Outcome, PushTo};
use std::fs;
use std::sync::atomic::AtomicBool;

fn push(sandbox: &Sandbox, agreed: Option<PushTo>) -> (Outcome, String) {
    told(sandbox.run(push_request(sandbox, agreed)))
}

fn push_request(sandbox: &Sandbox, agreed: Option<PushTo>) -> GitRequest {
    GitRequest::Push { branch: sandbox.branch(), agreed }
}

fn pushed(remote: &str, branch: &str) -> Outcome {
    Outcome::Pushed(place(remote, branch))
}

fn ask_first(remote: &str, branch: &str) -> (Outcome, String) {
    well(Outcome::AskFirst { to: place(remote, branch), will_follow: true })
}

fn place(remote: &str, branch: &str) -> PushTo {
    PushTo { remote: remote.into(), branch: branch.into() }
}

#[test]
fn commits_go_to_the_branch_that_this_one_follows() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        assert_eq!(push(&sandbox, None), well(Outcome::NothingNew));
        sandbox.commit("file", "2\n");
        sandbox.commit("file", "3\n");
        assert_eq!(push(&sandbox, None), well(pushed("origin", "main")));
        assert_eq!(there(&sandbox, "main"), here(&sandbox));
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 0));
    });
}

/// Nothing is forced. A pull would not bring what is in the way in another remote, so there Git's own words are shown.
#[test]
fn if_the_remote_has_more_nothing_is_pushed() {
    isolated("", &[], |sandbox| {
        let colleague = shared(&sandbox);
        colleague.commit("file", "3\n");
        colleague.git(&["push", "--quiet"]);
        sandbox.commit("file", "2\n");
        let theirs = there(&sandbox, "main");
        // Whether that was fetched or not.
        assert_eq!(push(&sandbox, None).0, Outcome::PullFirst);
        fetch(&sandbox);
        assert_eq!(push(&sandbox, None).0, Outcome::PullFirst);
        assert_eq!(there(&sandbox, "main"), theirs);

        sandbox.git(&["clone", "--quiet", "--bare", "../colleague", "../fork"]);
        sandbox.git(&["remote", "add", "fork", "../fork"]);
        sandbox.git(&["config", "remote.pushDefault", "fork"]);
        let (outcome, said) = push(&sandbox, None);
        assert!(outcome == NOT_DONE && said.contains("[rejected]"), "{said}");
    });
}

#[test]
fn a_branch_that_follows_none_asks_once() {
    isolated("", &[], |sandbox| {
        let empty = sandbox.failure(push_request(&sandbox, None));
        assert!(empty.contains("no commit yet"), "{empty}");
        sandbox.commit("file", "1\n");
        let lonely = sandbox.failure(push_request(&sandbox, None));
        assert!(lonely.contains("git remote add origin"), "{lonely}");

        sandbox.git(&["init", "--quiet", "--bare", "../server"]);
        sandbox.git(&["remote", "add", "only", "../server"]);
        assert_eq!(follows(&sandbox), None);
        assert_eq!(push(&sandbox, None), ask_first("only", "main"));
        // Git takes `origin` if there are several.
        sandbox.git(&["remote", "add", "origin", "../server"]);
        assert_eq!(push(&sandbox, None), ask_first("origin", "main"));
        // The answer was about another place.
        assert_eq!(push(&sandbox, Some(place("only", "main"))), ask_first("origin", "main"));
        assert_eq!(push(&sandbox, Some(place("origin", "main"))), well(pushed("origin", "main")));
        assert_eq!(follows(&sandbox), apart("origin/main", 0, 0));
        sandbox.commit("file", "2\n");
        assert_eq!(push(&sandbox, None), well(pushed("origin", "main")));
        assert_eq!(there(&sandbox, "main"), here(&sandbox));

        let meant = push_request(&sandbox, None);
        sandbox.git(&["switch", "--quiet", "--detach"]);
        assert!(sandbox.failure(meant).starts_with("No branch is checked out"));
    });
}

/// Git's status does not know that the branch follows one there.
#[test]
fn a_clone_of_one_branch_asks_once_too() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.git(&["clone", "--quiet", "--single-branch", "../server", "../single"]);
        let single = beside(&sandbox, "single");
        single.git(&["switch", "--quiet", "--create", "fix"]);
        single.commit("file", "2\n");
        assert_eq!(push(&single, Some(place("origin", "fix"))), well(pushed("origin", "fix")));
        single.commit("file", "3\n");
        assert_eq!(push(&single, None), well(pushed("origin", "fix")));
    });
}

/// One line for each of the table at `target`, and what Git settings forbid. A branch that was made from `origin/main` follows that, and must
/// not end up in it unasked.
#[test]
fn a_push_goes_where_git_would_send_it() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.git(&["clone", "--quiet", "--bare", ".", "../fork"]);
        sandbox.git(&["remote", "add", "fork", "../fork"]);
        sandbox.git(&["switch", "--quiet", "--create", "fix"]);
        let settings = fs::read(sandbox.path(".git/config")).unwrap();
        let (main, same) = ("branch.fix.merge=refs/heads/main", "branch.fix.merge=refs/heads/fix");
        let (origin, upstream) = ("branch.fix.remote=origin", "push.default=upstream");
        let to_fork = "remote.pushDefault=fork";
        for (number, (set, remote, branch, is_asked)) in [
            (&[][..], "origin", "fix", true),
            (&[to_fork], "fork", "fix", true),
            (&["branch.fix.remote=fork"], "fork", "fix", true),
            (&["remote.origin.mirror=no"], "origin", "fix", true),
            (&[origin, same], "origin", "fix", false),
            (&[origin, main, upstream], "origin", "main", false),
            (&[origin, main], "origin", "fix", true),
            (&[origin, main, to_fork], "fork", "fix", false),
            (&[origin, main, "branch.fix.pushRemote=fork", "remote.pushDefault=origin"], "fork", "fix", false),
            (&["branch.fix.remote=.", main, to_fork], "fork", "fix", false),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(sandbox.path(".git/config"), &settings).unwrap();
            for setting in set {
                let (name, value) = setting.split_once('=').unwrap();
                sandbox.git(&["config", name, value]);
            }
            sandbox.commit("file", format!("push {number}\n"));
            if is_asked {
                assert_eq!(push(&sandbox, None), ask_first(remote, branch), "{set:?}");
            }
            let agreed = is_asked.then(|| place(remote, branch));
            assert_eq!(push(&sandbox, agreed), well(pushed(remote, branch)), "{set:?}");
            let there = sandbox.git(&[
                &format!("--git-dir=../{}", if remote == "fork" { "fork" } else { "server" }),
                "rev-parse",
                branch,
            ]);
            assert_eq!(there, here(&sandbox), "{set:?}");
            // After a question, the branch follows that place.
            if is_asked {
                assert_eq!(follows(&sandbox), apart(&format!("{remote}/{branch}"), 0, 0));
            }
        }
        sandbox.commit("file", "stays here\n");
        for (set, reason) in [
            (&["branch.fix.remote=.", main][..], "settings keep fix in this repository"),
            (&["push.default=nothing"], "push.default=nothing"),
            (&[origin, main, to_fork, upstream], "push.default=upstream"),
            (&["remote.origin.push=refs/heads/fix:refs/heads/main"], "remote.origin.push"),
            (&["remote.origin.mirror=ON"], "remote.origin.mirror"),
            (&[origin, main, "branch.fix.merge=refs/heads/other", upstream], "more than one branch.fix.merge"),
            (&["remote.origin.url=../fork"], "more than one remote.origin.url"),
            (
                &["remote.origin.pushUrl=../server", "remote.origin.pushUrl=../fork"],
                "more than one remote.origin.pushurl",
            ),
        ] {
            fs::write(sandbox.path(".git/config"), &settings).unwrap();
            for setting in set {
                let (name, value) = setting.split_once('=').unwrap();
                sandbox.git(&["config", "--add", name, value]);
            }
            let why = sandbox.failure(push_request(&sandbox, Some(place("origin", "fix"))));
            assert!(why.contains(reason), "{why}");
        }
    });
}

/// The branch or the settings can change while the question is there.
#[test]
fn a_push_goes_only_where_the_user_has_agreed() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.commit("file", "2\n");
        let before = there(&sandbox, "main");
        // This branch follows `origin/main`, and nobody would be asked. But the answer was about something else.
        let asks_again = Outcome::AskFirst { to: place("origin", "main"), will_follow: false };
        assert_eq!(push(&sandbox, Some(place("origin", "fix"))), well(asks_again));
        let other = GitRequest::Push { branch: "fix".into(), agreed: Some(place("origin", "fix")) };
        assert_eq!(sandbox.run(other), Err(Failure::Stale));
        assert_eq!(there(&sandbox, "main"), before);
        assert_eq!(push(&sandbox, Some(place("origin", "main"))), well(pushed("origin", "main")));
    });
}

/// With these settings, Git would publish a tag too, or nothing but submodules.
#[test]
fn a_push_sends_the_branch_and_nothing_else() {
    isolated("[push]\nfollowTags = true\nrecurseSubmodules = only", &[], |sandbox| {
        shared(&sandbox);
        sandbox.commit("file", "2\n");
        sandbox.git(&["tag", "--annotate", "--message=mine", "private"]);
        assert_eq!(push(&sandbox, None), well(pushed("origin", "main")));
        assert_eq!(there(&sandbox, "main"), here(&sandbox));
        assert!(sandbox.git(&["--git-dir=../server", "tag"]).is_empty());
    });
}

/// The remote says where to make a pull request, and its hook refuses a push.
#[test]
fn what_the_remote_says_is_passed_on() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        sandbox.hook("pre-push", "echo checked");
        sandbox.script("../server/hooks/post-receive", "echo 'Look at https://me:secret@host/new'");
        sandbox.commit("file", "2\n");
        let (outcome, said) = push(&sandbox, None);
        assert_eq!(outcome, pushed("origin", "main"));
        assert_eq!(said.trim_end(), "remote: Look at https://host/new");

        sandbox.script("../server/hooks/pre-receive", "echo 'not on a Friday'; exit 1");
        sandbox.commit("file", "3\n");
        let (outcome, said) = push(&sandbox, None);
        assert!(outcome == NOT_DONE && said.contains("remote: not on a Friday") && said.contains("checked"), "{said}");
    });
}

#[test]
fn a_push_can_be_stopped() {
    isolated("", &[], |sandbox| {
        shared(&sandbox);
        let before = there(&sandbox, "main");
        sandbox.commit("file", "2\n");
        sandbox.hook("pre-push", HANGS);
        let (outcome, said) = told(stopped(&sandbox, push_request(&sandbox, None)));
        assert!(
            outcome == Outcome::NotDone { has_begun: true, was_stopped: true } && said == "working",
            "{outcome:?} {said}"
        );
        // Before it begins, it does nothing.
        let answer =
            sandbox.run_until(push_request(&sandbox, None), &AtomicBool::new(true), &|event| panic!("{event:?}"));
        assert_eq!(told(answer), well(Outcome::NotDone { has_begun: false, was_stopped: true }));
        assert_eq!(there(&sandbox, "main"), before);
    });
}

/// As for a fetch, nobody is asked, and no password is said.
#[test]
fn a_push_without_a_password_ends_and_says_what_to_do() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "1\n");
        let (address, _requests) = serve(Some(WANTS_PASSWORD));
        sandbox.git(&["remote", "add", "origin", &format!("http://{address}/project")]);
        let (outcome, said) = push(&sandbox, Some(place("origin", "main")));
        assert!(outcome == NOT_DONE && said.starts_with("The server wants a name and a password"), "{said}");

        // A branch can follow an address instead of a remote. Its hook is told that, and fails.
        sandbox.git(&["config", "branch.main.remote", "http://me:secret@localhost/project"]);
        sandbox.git(&["config", "branch.main.merge", "refs/heads/other"]);
        let shown = place("http://localhost/project", "main");
        assert_eq!(push(&sandbox, None), well(Outcome::AskFirst { to: shown.clone(), will_follow: true }));
        sandbox.hook("pre-push", "echo \"to $2\"; exit 1");
        let (outcome, said) = push(&sandbox, Some(shown));
        assert!(outcome == NOT_DONE && said.contains("localhost") && !said.contains("secret"), "{said}");
    });
}
