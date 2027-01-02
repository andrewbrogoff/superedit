//! Pushing: the question before it, and what the window says at the end. What it shares with a fetch and a pull is in `remote.rs`.

use crate::remote::*;
use protocol::{Failure, GitRequest, Outcome, PushTo, Request};

const PUSH: &str = "ctrl-shift-k";

fn origin(branch: &str) -> PushTo {
    PushTo { remote: "origin".into(), branch: branch.into() }
}

fn push(branch: &str, agreed: Option<PushTo>) -> GitRequest {
    GitRequest::Push { branch: branch.into(), agreed }
}

#[test]
fn a_branch_that_follows_none_is_pushed_only_after_a_question() {
    let (fake, mut screen) = open();
    fake.change_repo(&mut screen, |repo| (repo.branch, repo.follows) = ("fix".into(), None));
    let ask = || answer(Outcome::AskFirst { to: origin("fix"), will_follow: true }, "");
    screen.press(PUSH);
    fake.end_remote(push("fix", None), ask(), &mut screen);
    let detail = "fix follows no remote branch yet. Its commits go to the branch fix on origin, and from then on it follows that one.";
    assert!(screen.sees("question:Push fix to origin?") && screen.sees(&format!("detail:{detail}")));
    screen.press_button();
    fake.settle(&mut screen);
    assert!(!screen.sees("question:Push fix to origin?") && !screen.sees("work:Pushing… 0 s"));

    fake.change_repo(&mut screen, |repo| repo.follows = follows(1, 0));
    screen.click("button:Push");
    fake.end_remote(push("fix", None), ask(), &mut screen);
    let detail = "fix follows origin/main now. Its commits go to the branch fix on origin, and from then on it follows that one.";
    assert!(screen.sees(&format!("detail:{detail}")));
    screen.press("tab").press_button();
    assert!(screen.sees("work:Pushing… 0 s"));
    let said = "remote: Create a pull request for 'fix' by visiting:";
    let pushed = Outcome::Pushed(origin("fix"));
    fake.end_remote(push("fix", Some(origin("fix"))), answer(pushed, said), &mut screen);
    assert!(screen.sees("work:Pushed to origin/fix"));
    says(&mut screen, "Pushed to origin/fix, and this was printed", said);
}

/// Another program has switched to another branch meanwhile. The commits of that one must not go where the question said.
#[test]
fn a_question_is_about_the_branch_that_it_names() {
    let (fake, mut screen) = open();
    screen.press(PUSH);
    // The settings have changed since the last answer, and the branch follows this place already.
    let ask = Outcome::AskFirst { to: origin("there"), will_follow: false };
    fake.end_remote(push("main", None), answer(ask, ""), &mut screen);
    let detail = "main follows origin/main now. Its commits go to the branch there on origin.";
    assert!(screen.sees("question:Push main to origin?") && screen.sees(&format!("detail:{detail}")));
    fake.change_repo(&mut screen, |repo| (repo.branch, repo.follows) = ("other".into(), None));
    screen.press("tab").press_button();
    fake.end_remote(push("main", Some(origin("there"))), Err(Failure::Stale), &mut screen);
    let text = "Another branch than main is checked out now. Try again if that one is meant.";
    says(&mut screen, "The push failed", text);
}

#[test]
fn a_push_says_what_became_of_it() {
    let (fake, mut screen) = open();
    let behind = "output says:origin/main has commits that are not here. Pull first, and then push again.";
    for (result, expected) in [
        (answer(Outcome::Pushed(origin("main")), ""), "work:Pushed to origin/main"),
        (answer(Outcome::NothingNew, ""), "work:Nothing to push"),
        (answer(Outcome::PullFirst, ""), behind),
        (not_done(false, false, ""), "output:The push failed"),
        (Err(Failure::Failed("no remote yet".into())), "output says:no remote yet"),
    ] {
        screen.press(PUSH);
        // The answer is about the branch that was there at the press.
        fake.change_repo(&mut screen, |repo| (repo.branch, repo.follows) = ("other".into(), None));
        fake.end_remote(push("main", None), result, &mut screen);
        assert!(screen.sees(expected), "{expected}");
        fake.change_repo(&mut screen, |repo| (repo.branch, repo.follows) = ("main".into(), follows(0, 1)));
    }
    screen.press(PUSH);
    fake.work(&mut screen);
    fake.end(&mut screen);
    says(&mut screen, "The push failed", "the backend ended");
}

#[test]
fn a_push_that_hangs_can_be_stopped() {
    let (fake, mut screen) = open();
    let late = "The remote may have the commits already. A fetch shows that.";
    for (has_begun, text) in [(true, late), (false, "Nothing was printed.")] {
        screen.press(PUSH).wait(1000).click("button:Stop the push");
        assert!(was_asked(&fake, Request::StopRemote) && screen.sees("work:Stopping the push…"));
        fake.end_remote(push("main", None), not_done(has_begun, true, ""), &mut screen);
        says(&mut screen, "The push was stopped", text);
    }
}

#[test]
fn closing_asks_about_a_push() {
    let (_, mut screen) = open();
    screen.press(PUSH);
    assert!(!screen.cx.simulate_close() && screen.sees("question:A push is still running"));
    let detail = "If the window closes now, Git and its hooks are stopped, and the remote may not have your commits.";
    assert!(screen.sees(&format!("detail:{detail}")));
    screen.click("button:Keep the window open");
    assert!(screen.is_open());
}
