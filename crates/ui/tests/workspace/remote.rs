//! Fetching: what the panel offers, what the window says and asks, and what goes on meanwhile.

use crate::branches::git;
use crate::buttons::hears;
use crate::fake::{Fake, Repo, path};
use crate::real::Story;
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, px};
use protocol::ChangeKind::Modified;
use protocol::{Apart, Failure, FileStatus, Followed, GitRequest, Outcome, Request, Response, SwitchTo, ToBackend};
use std::{fs, path::Path};

fn follows(ahead: u32, behind: u32) -> Option<Followed> {
    Some(Followed { name: "origin/main".into(), apart: Some(Apart { ahead, behind }) })
}

fn answer(outcome: Outcome, said: &str) -> Result<Response, Failure> {
    Ok(Response::Remote { outcome, said: said.into() })
}

fn done() -> Result<Response, Failure> {
    answer(Outcome::Done, "")
}

fn not_done(was_stopped: bool, said: &str) -> Result<Response, Failure> {
    answer(Outcome::NotDone { was_stopped }, said)
}

const FETCH: GitRequest = GitRequest::Fetch;

/// Opens the panel, in a folder whose branch follows `origin/main`.
fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let files = vec![FileStatus { path: path("a"), staged: Some(Modified), unstaged: None }];
    fake.state().repo = Some(Repo { branch: "main".into(), follows: follows(0, 0), files, ..Repo::default() });
    let mut screen = fake.open(&empty_folder("remote"));
    fake.settle(&mut screen);
    screen.press("alt-0");
    (fake, screen)
}

fn was_asked(fake: &Fake, request: Request) -> bool {
    fake.take_messages();
    fake.state().received.iter().any(|message| matches!(message, ToBackend::Request { body, .. } if *body == request))
}

#[track_caller]
fn says(screen: &mut Screen, title: &str, text: &str) {
    assert!(screen.sees(&format!("output:{title}")) && screen.sees(&format!("output says:{text}")), "{title}: {text}");
}

#[test]
fn the_panel_says_how_far_the_branch_is_from_the_remote_one() {
    let (fake, mut screen) = open();
    let unknown = Followed { name: "origin/main".into(), apart: None };
    let gone = "origin/main is not here: nobody has fetched it yet, or it is gone on the remote.";
    let none = "This branch follows none on a remote, so there is nothing to compare it with.";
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
    fake.end_remote(FETCH, not_done(false, "no such server"), &mut screen);
    says(&mut screen, "The fetch failed", "no such server");
    screen.click("button:Fetch");
    assert!(!screen.sees("output"), "what was said about the last one is gone");
    fake.end_remote(FETCH, Err(Failure::Failed("no remote".into())), &mut screen);
    says(&mut screen, "The fetch failed", "no remote");

    // The user has not stopped it.
    screen.click("button:Fetch");
    fake.end_remote(FETCH, not_done(true, ""), &mut screen);
    says(&mut screen, "The fetch was stopped", "You do not trust this folder any more.");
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
    screen.click("button:Fetch");
    fake.end_remote(FETCH, done(), &mut screen);
    let is_fetch = |message: &&ToBackend| matches!(message, ToBackend::Request { body: Request::Git(FETCH), .. });
    assert!(screen.sees("work:Fetched") && fake.state().received.iter().filter(is_fetch).count() == 1);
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
    fake.end_remote(FETCH, not_done(true, ""), &mut screen);
    says(&mut screen, "The fetch was stopped", "Nothing was printed.");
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

/// The whole way with the real Git and two folders: what somebody else has pushed is counted here, and the open file stays.
#[test]
fn commits_are_counted_with_the_real_git() {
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
    story.shows("old");
    commit(&mine, "mine", "mine");
    story.sees("distance:1 ahead, 1 behind origin/main");
    story.end();
}
