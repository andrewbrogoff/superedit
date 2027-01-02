//! Fetching and pulling: what the panel offers, what the window says and asks, and what goes on meanwhile.

use crate::branches::git;
use crate::buttons::hears;
use crate::fake::{Fake, Repo, path};
use crate::real::Story;
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, px};
use protocol::ChangeKind::Modified;
use protocol::{Apart, Failure, FileStatus, Followed, GitRequest, Outcome, Request, Response, SwitchTo, ToBackend};
use std::{fs, path::Path};

const PULL: &str = "ctrl-t";

pub fn follows(ahead: u32, behind: u32) -> Option<Followed> {
    Some(Followed { name: "origin/main".into(), apart: Some(Apart { ahead, behind }) })
}

pub fn answer(outcome: Outcome, said: &str) -> Result<Response, Failure> {
    Ok(Response::Remote { outcome, said: said.into() })
}

fn done() -> Result<Response, Failure> {
    answer(Outcome::Done, "")
}

pub fn not_done(has_begun: bool, was_stopped: bool, said: &str) -> Result<Response, Failure> {
    answer(Outcome::NotDone { has_begun, was_stopped }, said)
}

const FETCH: GitRequest = GitRequest::Fetch { branch: None };

/// The first half of a pull.
fn fetch() -> GitRequest {
    GitRequest::Fetch { branch: Some("main".into()) }
}

fn forward() -> GitRequest {
    GitRequest::FastForward { branch: "main".into() }
}

/// Opens the panel, in a folder whose branch follows `origin/main`.
pub fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let files = vec![FileStatus { path: path("a"), staged: Some(Modified), unstaged: None }];
    fake.state().repo = Some(Repo { branch: "main".into(), follows: follows(0, 0), files, ..Repo::default() });
    let mut screen = fake.open(&empty_folder("remote"));
    fake.settle(&mut screen);
    screen.press("alt-0");
    (fake, screen)
}

pub fn was_asked(fake: &Fake, request: Request) -> bool {
    fake.take_messages();
    fake.state().received.iter().any(|message| matches!(message, ToBackend::Request { body, .. } if *body == request))
}

#[track_caller]
pub fn says(screen: &mut Screen, title: &str, text: &str) {
    assert!(screen.sees(&format!("output:{title}")) && screen.sees(&format!("output says:{text}")), "{title}: {text}");
}

/// Pulls with the key. The fetch works, and this becomes of the second half.
#[track_caller]
fn pull(fake: &Fake, screen: &mut Screen, end: Result<Response, Failure>) {
    screen.press(PULL);
    assert!(!screen.sees("output"), "what was said about the last one is gone");
    fake.end_remote(fetch(), done(), screen);
    fake.end_remote(forward(), end, screen);
}

#[test]
fn the_panel_says_how_far_the_branch_is_from_the_remote_one() {
    let (fake, mut screen) = open();
    let unknown = Followed { name: "origin/main".into(), apart: None };
    let gone = "origin/main is not here: nobody has fetched it yet, or it is gone on the remote.";
    let none = "This branch follows none on a remote. Push it to have it there.";
    for (follows, text, long) in [
        (follows(0, 0), "Even with origin/main", None),
        (follows(2, 0), "2 ahead of origin/main", None),
        (follows(0, 1), "1 behind origin/main", None),
        (follows(2, 31), "2 ahead, 31 behind origin/main", None),
        (Some(unknown), "Not fetched: origin/main", Some(gone)),
        (None, "No remote branch", Some(none)),
    ] {
        fake.change_repo(&mut screen, |repo| repo.follows = follows);
        let long = long.map_or(format!("{text}, as of the last fetch"), String::from);
        let place = screen.place(&format!("distance:{text}")).expect(text);
        screen.cx.simulate_mouse_move(place, None, Modifiers::default());
        screen.wait(600);
        assert!(screen.sees(&format!("tooltip:{long}")), "{long}");
        assert!(hears(&mut screen, "Status").iter().any(|news| news["label"] == *long));
        screen.cx.simulate_mouse_move(gpui::point(px(600.0), px(300.0)), None, Modifiers::default());
        screen.wait(600);
    }
}

#[test]
fn what_became_of_a_fetch_is_said() {
    let (fake, mut screen) = open();
    screen.click("button:Fetch");
    assert!(screen.sees("work:Fetching… 0 s"));
    fake.end_remote(FETCH, done(), &mut screen);
    assert!(screen.sees("work:Fetched") && !screen.sees("output"));
    screen.wait(8000);
    assert!(!screen.sees("work:Fetched"));

    screen.click("button:Fetch");
    fake.end_remote(FETCH, not_done(false, false, "no such server"), &mut screen);
    says(&mut screen, "The fetch failed", "no such server");
    screen.click("button:Fetch");
    assert!(!screen.sees("output"), "what was said about the last one is gone");
    fake.end_remote(FETCH, Err(Failure::Failed("no remote".into())), &mut screen);
    says(&mut screen, "The fetch failed", "no remote");

    // The user has not stopped it.
    screen.click("button:Fetch");
    fake.end_remote(FETCH, not_done(false, true, ""), &mut screen);
    says(&mut screen, "The fetch was stopped", "You do not trust this folder any more.");
}

#[test]
fn a_pull_fetches_first_and_then_goes_on_to_the_new_commits() {
    let (fake, mut screen) = open();
    screen.press(PULL);
    assert!(screen.sees("work:Pulling… 0 s"));
    fake.end_remote(fetch(), done(), &mut screen);
    assert!(screen.sees("work:Pulling… 0 s"), "only the first half is done");
    fake.end_remote(forward(), done(), &mut screen);
    assert!(screen.sees("work:Pulled") && !screen.sees("output"));
    screen.wait(8000);
    assert!(!screen.sees("work:Pulled"));

    screen.click("button:Pull");
    fake.end_remote(fetch(), done(), &mut screen);
    fake.end_remote(forward(), answer(Outcome::NothingNew, ""), &mut screen);
    assert!(screen.sees("work:Nothing to pull"));
}

#[test]
fn a_pull_that_needs_a_merge_says_so_with_the_numbers() {
    let (fake, mut screen) = open();
    for (ahead, behind, ours, theirs) in [(1, 2, "1 commit", "2 commits"), (3, 1, "3 commits", "1 commit")] {
        pull(&fake, &mut screen, answer(Outcome::Apart(Apart { ahead, behind }), ""));
        let text = format!(
            "Both sides have new commits. main has {ours} that origin/main does not have, and origin/main has {theirs} that main does not have. \
            This needs a merge or a rebase. For now, do that in a terminal, or let an agent do it."
        );
        says(&mut screen, "Nothing was pulled", &text);
    }
}

#[test]
fn a_pull_stops_at_the_first_half_if_that_fails() {
    let (fake, mut screen) = open();
    screen.press(PULL);
    fake.end_remote(fetch(), not_done(false, false, "no such server"), &mut screen);
    says(&mut screen, "The pull failed", "no such server");
    assert!(!was_asked(&fake, Request::Git(forward())));

    pull(&fake, &mut screen, not_done(true, false, "the filter failed"));
    says(&mut screen, "The pull failed", "Some files may be the new ones already.\n\nthe filter failed");

    screen.press(PULL);
    fake.end_remote(fetch(), done(), &mut screen);
    fake.change_repo(&mut screen, |repo| repo.branch = "other".into());
    fake.end_remote(forward(), Err(Failure::Stale), &mut screen);
    fake.change_repo(&mut screen, |repo| repo.branch = "main".into());
    let text = "Another branch than main is checked out now. Try again if that one is meant.";
    says(&mut screen, "The pull failed", text);

    // The user has not stopped it.
    pull(&fake, &mut screen, not_done(true, true, ""));
    let text = "You do not trust this folder any more.\n\nSome files may be the new ones already.";
    says(&mut screen, "The pull was stopped", text);
}

/// A server that hangs holds up nothing else.
#[test]
fn a_commit_a_save_and_a_switch_go_on_during_a_fetch() {
    let (fake, mut screen) = open();
    screen.click("button:Fetch");
    fake.settle(&mut screen);
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    assert!(screen.sees("work:Committing… 0 s") && screen.sees("work:Fetching… 0 s"));
    fake.settle(&mut screen);
    assert_eq!(fake.state().repo.as_ref().unwrap().commits, ["message"]);
    assert!(screen.sees("work:Committed: message") && screen.sees("work:Fetching… 0 s"));
    screen.press("ctrl-~");
    fake.settle(&mut screen);
    screen.press("enter").type_text("new").press("enter");
    fake.settle(&mut screen);
    assert_eq!(fake.state().repo.as_ref().unwrap().switches, [SwitchTo::New("new".into())]);
    // But there is one of these at a time, because the user can stop only the last one.
    screen.press(PULL);
    screen.click("button:Fetch");
    fake.end_remote(FETCH, done(), &mut screen);
    let pulls = Request::Git(GitRequest::Fetch { branch: Some("new".into()) });
    assert!(screen.sees("work:Fetched") && !was_asked(&fake, pulls));
    let is_fetch = |message: &&ToBackend| matches!(message, ToBackend::Request { body: Request::Git(FETCH), .. });
    assert_eq!(fake.state().received.iter().filter(is_fetch).count(), 1);
}

#[test]
fn what_hangs_can_be_stopped() {
    let (fake, mut screen) = open();
    screen.click("button:Fetch").wait(990);
    assert!(!screen.sees("button:Stop the fetch"));
    screen.wait(4010);
    let hint = "The server may be slow, a hook may still be running, or a password is asked for in another window.";
    assert!(screen.sees(&format!("notice:Fetching… 5 s. {hint}")));
    assert!(!was_asked(&fake, Request::StopRemote));
    screen.click("button:Stop the fetch");
    assert!(was_asked(&fake, Request::StopRemote) && !was_asked(&fake, Request::StopGit));
    assert!(screen.sees("work:Stopping the fetch…") && !screen.sees("button:Stop the fetch"));
    fake.end_remote(FETCH, not_done(false, true, ""), &mut screen);
    says(&mut screen, "The fetch was stopped", "Nothing was printed.");

    // The fetch was done just before the stop. The files stay as they are.
    screen.press(PULL);
    screen.wait(1000).click("button:Stop the pull");
    fake.end_remote(fetch(), done(), &mut screen);
    assert!(screen.sees("output:The pull was stopped") && !was_asked(&fake, Request::Git(forward())));
}

/// The save waits for the second half of the pull, and a hook can hang in that.
#[test]
fn closing_during_a_pull_stops_it_and_keeps_what_is_being_saved() {
    let (fake, mut screen) = open();
    screen.press("alt-1").double_click("tree:b");
    fake.settle(&mut screen);
    screen.press(PULL);
    fake.end_remote(fetch(), done(), &mut screen);
    screen.type_text("mine ").press("ctrl-s");
    assert!(!screen.cx.simulate_close() && screen.sees("question:A pull is still running"));
    let detail = "If the window closes now, Git and its hooks are stopped, and only some files may be the new ones.";
    assert!(screen.sees(&format!("detail:{detail}")));
    screen.click("button:Close");
    assert!(was_asked(&fake, Request::StopRemote));
    fake.settle(&mut screen);
    assert!(!screen.is_open() && fake.read("b").unwrap() == "mine b");
}

/// It can be done again.
#[test]
fn closing_does_not_ask_about_a_fetch() {
    let (_, mut screen) = open();
    screen.click("button:Fetch");
    assert!(screen.cx.simulate_close());
}

#[test]
fn without_trust_or_a_repository_there_is_no_button() {
    let fake = Fake::with_files(&[("a", "a")]);
    for answer in ["button:Do not trust", "button:Trust"] {
        let mut screen = Screen::open(fake.connect(), &empty_folder("remote"), crate::fake::FOLDER);
        screen.click(answer);
        fake.settle(&mut screen);
        screen.press("alt-0");
        assert!(!screen.sees("button:Fetch"));
    }
}

#[test]
fn without_trust_or_a_repository_nothing_is_pulled() {
    let asks = |fake: &Fake| was_asked(fake, Request::Git(fetch()));
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("remote"), crate::fake::FOLDER);
    screen.click("button:Do not trust").press("alt-0");
    screen.press(PULL);
    assert!(!asks(&fake));

    let mut screen = fake.open(&empty_folder("remote"));
    fake.settle(&mut screen);
    screen.press("alt-0");
    screen.press(PULL);
    assert!(!asks(&fake) && screen.sees("output:The pull failed"));
}

/// The whole way with the real Git and two folders: what somebody else has pushed comes here, and the open file shows it. What is committed
/// here goes there.
#[test]
fn commits_come_and_go_with_the_real_git() {
    let folder = empty_folder("remote-project");
    let (theirs, mine) = (folder.join("theirs"), folder.join("mine"));
    git(&folder, &["init", "--quiet", "--bare", "--initial-branch=main", "server"]);
    for clone in [&theirs, &mine] {
        git(&folder, &["clone", "--quiet", "server", clone.to_str().unwrap()]);
        // What is set up for the person who runs the tests must not count.
        git(clone, &["config", "user.name", "Test"]);
        git(clone, &["config", "user.email", "test@example.com"]);
        git(clone, &["config", "commit.gpgsign", "false"]);
        git(clone, &["config", "core.hooksPath", ".git/hooks"]);
    }
    let commit = |folder: &Path, name: &str, text: &str| {
        fs::write(folder.join(name), text).unwrap();
        git(folder, &["add", "--all"]);
        git(folder, &["commit", "--quiet", "--message", text]);
    };
    commit(&theirs, "file", "old");
    git(&theirs, &["push", "--quiet"]);
    git(&mine, &["pull", "--quiet", "--ff-only"]);
    commit(&theirs, "file", "new");
    git(&theirs, &["push", "--quiet"]);

    let mut story = Story::open(mine.clone(), empty_folder("state"), "Trust");
    story.sees("tree:file").screen.double_click("tree:file");
    story.shows("old").screen.press("alt-0");
    story.sees("distance:Even with origin/main").screen.click("button:Fetch");
    story.sees("distance:1 behind origin/main").until("no work", |screen| !screen.sees("work:Fetching… 0 s"));
    story.screen.press(PULL);
    story.sees("distance:Even with origin/main").shows("new").sees("work:Pulled");

    commit(&mine, "mine", "mine");
    story.sees("distance:1 ahead of origin/main");
    story.screen.press("ctrl-shift-k");
    story.sees("work:Pushed to origin/main").sees("distance:Even with origin/main");
    git(&theirs, &["pull", "--quiet", "--ff-only"]);
    assert_eq!(fs::read_to_string(theirs.join("mine")).unwrap(), "mine");
    story.end();
}
