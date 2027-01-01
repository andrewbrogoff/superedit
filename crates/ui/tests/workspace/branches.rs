//! The list of branches: what it offers, what a switch says and asks, and what becomes of the open texts.

use crate::buttons::hears;
use crate::fake::{Fake, Repo, no_repository, path};
use crate::real::Story;
use crate::screen::{Screen, empty_folder};
use protocol::ChangeKind::Modified;
use protocol::{Branch, Failure, FileStatus, Response, SwitchTo};
use std::{fs, path::Path, process::Command};

const NOT_SWITCHED: &str = "output:The branch was not switched";

fn branch(name: &str) -> Branch {
    Branch { name: name.into(), is_remote: false, is_current: false, elsewhere: None }
}

fn repo() -> Repo {
    let branches = vec![
        Branch { is_current: true, ..branch("main") },
        branch("fix-login"),
        Branch { elsewhere: Some("/other/folder".into()), ..branch("release") },
        branch("login"),
        Branch { is_remote: true, ..branch("origin/Login-page") },
    ];
    let files = vec![FileStatus { path: path("a"), staged: None, unstaged: Some(Modified) }];
    Repo { branch: "main".into(), branches, files, ..Repo::default() }
}

fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    fake.state().repo = Some(repo());
    let mut screen = fake.open(&empty_folder("branches"));
    fake.settle(&mut screen);
    (fake, screen)
}

/// Opens the list with the key.
fn list() -> (Fake, Screen) {
    let (fake, mut screen) = open();
    screen.press("ctrl-~");
    fake.settle(&mut screen);
    (fake, screen)
}

fn lines(screen: &mut Screen) -> Vec<String> {
    hears(screen, "ListBoxOption").iter().map(|line| line["label"].as_str().unwrap().trim().to_owned()).collect()
}

#[track_caller]
fn switches(fake: &Fake, expected: &[SwitchTo]) {
    assert_eq!(fake.state().repo.as_ref().unwrap().switches, expected);
}

fn answer(switched: bool, said: &str) -> Result<Response, Failure> {
    Ok(Response::Switched { switched, said: said.into() })
}

/// Chooses `fix-login`, and Git takes its time.
fn begin_switch() -> (Fake, Screen) {
    let (fake, mut screen) = list();
    fake.state().git_waits = true;
    screen.press("down down enter");
    (fake, screen)
}

#[test]
fn a_click_on_the_branch_lists_all_and_enter_switches() {
    let (fake, mut screen) = open();
    screen.click("branch:main");
    assert!(screen.sees("news:Asking Git…"));
    fake.settle(&mut screen);
    let all =
        ["New branch…", "main current", "fix-login", "release in /other/folder", "login", "origin/Login-page remote"];
    assert_eq!(lines(&mut screen), all);
    screen.press("down down enter");
    assert!(!screen.sees("picker") && screen.sees("work:Switching to fix-login… 0 s"));
    fake.settle(&mut screen);
    switches(&fake, &[SwitchTo::Local("fix-login".into())]);
    assert!(screen.sees("branch:fix-login") && !screen.sees("work:Switching to fix-login… 0 s"));
    assert!(!screen.sees("output"), "there is nothing to say");
    screen.check_keyboard();
}

#[test]
fn typing_filters_and_the_exact_name_comes_first() {
    let (fake, mut screen) = list();
    screen.type_text("login");
    assert_eq!(lines(&mut screen), ["login", "fix-login", "origin/Login-page remote", "New branch…"]);
    screen.type_text("-P");
    assert_eq!(lines(&mut screen), ["origin/Login-page remote", "New branch…"]);
    assert!(screen.sees("news:Makes a local branch that follows this one."));
    screen.press("enter");
    fake.settle(&mut screen);
    switches(&fake, &[SwitchTo::Remote("origin/Login-page".into())]);
}

/// Whoever types fast is not held up by Git, and nothing that they do not see is taken.
#[test]
fn enter_before_the_list_is_there_takes_what_was_typed() {
    let (fake, mut screen) = open();
    screen.press("ctrl-~").type_text("login").press("enter");
    fake.settle(&mut screen);
    switches(&fake, &[SwitchTo::Local("login".into())]);
}

#[test]
fn the_current_branch_and_one_in_another_folder_are_not_switched_to() {
    let (fake, mut screen) = list();
    screen.press("down down down enter");
    let why = "Git allows a branch in one folder at a time, and this one is checked out in /other/folder.";
    assert!(screen.sees("picker") && screen.sees(&format!("news:{why}")));
    screen.press("up up enter");
    assert!(!screen.sees("picker"));
    fake.settle(&mut screen);
    switches(&fake, &[]);
}

#[test]
fn a_new_branch_gets_its_name_and_git_decides_whether_it_is_one() {
    let (fake, mut screen) = list();
    screen.press("enter").press("enter");
    assert!(screen.sees("hint:Its name") && screen.sees("picker"), "it needs a name");
    fake.state().repo.as_mut().unwrap().refusal = Some("fatal: 'a b' is not a valid branch name".into());
    screen.type_text(" a b ").press("enter");
    fake.settle(&mut screen);
    assert!(screen.sees("picker") && screen.sees("news:'a b' is not a valid branch name"));
    assert!(!screen.sees(NOT_SWITCHED), "it is said only once");
    fake.state().repo.as_mut().unwrap().refusal = None;
    screen.press("ctrl-a").type_text("ab");
    let about = "news:It begins at the last commit here. What is not committed stays as it is.";
    assert!(screen.sees(about), "the reason was about the old name");
    screen.press("enter");
    fake.settle(&mut screen);
    switches(&fake, &[SwitchTo::New("a b".into()), SwitchTo::New("ab".into())]);
    assert!(!screen.sees("picker") && screen.sees("branch:ab"));
    screen.check_keyboard();
}

#[test]
fn what_was_typed_becomes_the_name_of_the_new_branch() {
    let (fake, mut screen) = list();
    screen.type_text("nothing-like-it");
    assert!(screen.sees("news:No branch has this in its name."));
    screen.press("enter").type_text("-2").press("enter");
    fake.settle(&mut screen);
    switches(&fake, &[SwitchTo::New("nothing-like-it-2".into())]);
}

#[test]
fn a_refusal_shows_what_git_said() {
    let (fake, mut screen) = list();
    let said = "error: Your local changes to the following files would be overwritten by checkout:\n\ta\nAborting";
    fake.state().repo.as_mut().unwrap().refusal = Some(said.into());
    screen.press("down down enter");
    fake.settle(&mut screen);
    assert!(screen.sees(NOT_SWITCHED) && screen.sees(&format!("output says:{said}")) && screen.sees("branch:main"));
    // The next try takes it away.
    fake.state().git_waits = true;
    screen.press("ctrl-~");
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    screen.press("down down enter");
    assert!(!screen.sees(NOT_SWITCHED));
    fake.end_switch(Err(Failure::Failed("no Git".into())), &mut screen);
    assert!(screen.sees(NOT_SWITCHED) && screen.sees("output says:no Git"));
}

#[test]
fn what_git_prints_during_a_switch_is_shown() {
    let (fake, mut screen) = begin_switch();
    fake.end_switch(answer(true, "error: unable to create file a"), &mut screen);
    assert!(screen.sees("output:The branch was switched, and this was printed"));
    assert!(screen.sees("output says:error: unable to create file a"));
}

#[test]
fn without_trust_or_a_repository_the_box_says_why_it_is_empty() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("branches"), crate::fake::FOLDER);
    screen.click("button:Do not trust").press("ctrl-~");
    fake.settle(&mut screen);
    assert!(screen.sees("news:Git is off until you trust this folder.") && lines(&mut screen).is_empty());

    let mut screen = fake.open(&empty_folder("branches"));
    screen.press("ctrl-~ enter");
    fake.settle(&mut screen);
    let Failure::Unsupported(reason) = no_repository() else { unreachable!() };
    assert!(screen.sees(&format!("news:{reason}")) && lines(&mut screen).is_empty());

    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("branches"));
    screen.press("ctrl-~");
    assert!(!screen.sees("picker"));
}

#[test]
fn a_switch_that_hangs_can_be_stopped() {
    let (fake, mut screen) = begin_switch();
    screen.press("alt-0").wait(990);
    assert!(!screen.sees("button:Stop the switch"));
    screen.wait(1010);
    assert!(screen.sees("notice:Switching to fix-login… 2 s"));
    screen.wait(3000);
    let hint = "A hook may still be running, or a password is asked for in another window.";
    assert!(screen.sees(&format!("notice:Switching to fix-login… 5 s. {hint}")));
    screen.double_click("change:Changes:a:M");
    assert!(screen.sees("instead:Git is still switching. The changes are shown after that."));
    screen.click("button:Stop the switch");
    assert!(fake.is_told_to_stop());
    assert!(screen.sees("work:Stopping the switch…") && !screen.sees("button:Stop the switch"));
    fake.end_switch(answer(false, ""), &mut screen);
    assert!(screen.sees("output:The switch was stopped. Some files may be those of the other branch already"));
    assert!(screen.sees("output says:Nothing was printed.") && !screen.sees("work:Stopping the switch…"));
}

#[test]
fn nobody_knows_how_it_went_if_the_backend_ends() {
    let (fake, mut screen) = begin_switch();
    fake.end(&mut screen);
    let text = "Nobody knows whether the branch was switched, because the backend ended meanwhile. \
        Look at its name in the bar on top.";
    assert!(screen.sees(&format!("notice:{text}")) && !screen.sees(NOT_SWITCHED));
}

/// Git does one thing at a time, and the user can stop only the last one.
#[test]
fn a_second_switch_waits_for_the_first() {
    let (fake, mut screen) = list();
    screen.press("down down");
    // The list is there before Git is busy.
    fake.state().git_waits = true;
    screen.press("enter ctrl-~").type_text("x");
    assert!(screen.sees("news:Asking Git…"));
    screen.press("escape");
    fake.end_switch(answer(true, ""), &mut screen);

    screen.press("ctrl-~");
    fake.settle(&mut screen);
    screen.press("enter").type_text("new");
    fake.state().git_waits = true;
    screen.press("enter enter");
    assert!(screen.sees("news:Git is still switching to another branch."));
    fake.end_switch(answer(true, ""), &mut screen);
    assert!(!screen.sees("picker"));
}

/// Git would not see a text that reaches the disk after it has looked there.
#[test]
fn a_switch_waits_for_a_save() {
    let (fake, mut screen) = open();
    screen.double_click("tree:a");
    fake.settle(&mut screen);
    screen.press("ctrl-~");
    fake.settle(&mut screen);
    screen.press("escape").type_text("1").press("ctrl-s ctrl-~");
    fake.take_messages();
    while fake.do_git_work() {}
    screen.wait(0).press("down down enter");
    assert!(screen.sees("news:A file is still being saved. Try again."));
    fake.settle(&mut screen);
    screen.press("enter");
    fake.settle(&mut screen);
    switches(&fake, &[SwitchTo::Local("fix-login".into())]);
    assert_eq!(fake.read("a").unwrap(), "1a");
}

/// The files of the folder count, and a new text that has no place yet does not.
#[test]
fn several_unsaved_texts_are_asked_about_at_once() {
    let (fake, mut screen) = open();
    for name in ["tree:a", "tree:b"] {
        screen.double_click(name);
        fake.settle(&mut screen);
        screen.type_text("1");
    }
    screen.press("alt-insert").type_text("new").press("ctrl-~");
    fake.settle(&mut screen);
    screen.press("down down enter");
    let detail = "2 files have changes that are not saved. They stay in this window, and do not belong to either branch. \
        If a file is another one there, you are asked before your text replaces it.";
    assert!(screen.sees(&format!("detail:{detail}")));
}

#[test]
fn closing_the_window_during_a_switch_asks_first() {
    let (fake, mut screen) = begin_switch();
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees("question:Git is still switching to another branch"));
    screen.click("button:Keep the window open");
    fake.end_switch(answer(true, ""), &mut screen);
    assert!(screen.is_open() && screen.cx.simulate_close(), "nothing is in the way any more");
}

#[test]
fn unsaved_text_asks_first_and_stays() {
    let (fake, mut screen) = open();
    screen.double_click("tree:a");
    fake.settle(&mut screen);
    screen.type_text("mine ").press("ctrl-~");
    fake.settle(&mut screen);
    screen.press("down down enter");
    let detail = "a has changes that are not saved. They stay in this window, and do not belong to either branch. \
        If its file is another one there, you are asked before your text replaces it.";
    assert!(screen.sees("question:Switch to fix-login with unsaved text?") && screen.sees(&format!("detail:{detail}")));
    screen.press("escape");
    fake.settle(&mut screen);
    switches(&fake, &[]);

    screen.press("ctrl-~");
    fake.settle(&mut screen);
    screen.press("down down enter").click("button:Switch");
    fake.settle(&mut screen);
    switches(&fake, &[SwitchTo::Local("fix-login".into())]);
    screen.shows("mine a");
    assert!(screen.sees("●:a"));
}

/// Git has looked at the file before, so it would replace the text without a word, or be overwritten by it.
#[test]
fn a_save_waits_until_the_switch_is_over_and_then_asks() {
    for theirs in [None, Some("theirs")] {
        let (fake, mut screen) = open();
        screen.double_click("tree:a");
        fake.settle(&mut screen);
        screen.press("ctrl-~");
        fake.settle(&mut screen);
        fake.state().git_waits = true;
        screen.press("down down enter").type_text("mine ").press("ctrl-s ctrl-s");
        fake.settle(&mut screen);
        assert!(fake.saves().is_empty() && fake.read("a").unwrap() == "a");
        if let Some(theirs) = theirs {
            fake.write("a", Some(theirs));
            fake.settle(&mut screen);
        }
        fake.end_switch(answer(true, ""), &mut screen);
        assert_eq!(fake.read("a").unwrap(), theirs.unwrap_or("mine a"));
        assert_eq!(screen.sees("button:Save mine"), theirs.is_some());
        screen.shows("mine a");
    }
}

fn git(folder: &Path, arguments: &[&str]) {
    let output = Command::new("git").current_dir(folder).args(arguments).output().unwrap();
    assert!(output.status.success(), "{arguments:?}: {output:?}");
}

/// The whole way with the real Git: a file that is another one there, one that is gone, and text that was not saved.
#[test]
fn open_files_follow_the_branch_and_unsaved_text_is_never_written_over_it() {
    let folder = empty_folder("branches-project");
    git(&folder, &["init", "--quiet", "--initial-branch=main"]);
    // What is set up for the person who runs the tests must not count.
    for setting in [
        "user.name=Test",
        "user.email=test@example.com",
        "commit.gpgsign=false",
        "core.autocrlf=false",
        "core.hooksPath=.git/hooks",
    ] {
        let (key, value) = setting.split_once('=').unwrap();
        git(&folder, &["config", key, value]);
    }
    let commit = |text: &str| {
        fs::write(folder.join("same"), text).unwrap();
        fs::write(folder.join("edited"), format!("edited {text}")).unwrap();
        git(&folder, &["add", "--all"]);
        git(&folder, &["commit", "--quiet", "--message", text]);
    };
    commit("old");
    git(&folder, &["switch", "--quiet", "--create", "other"]);
    fs::write(folder.join("only-here"), "only here").unwrap();
    commit("new");

    let mut story = Story::open(folder.clone(), empty_folder("state"), "Trust");
    story.sees("branch:other");
    for (name, text) in [("same", "new"), ("only-here", "only here"), ("edited", "edited new")] {
        story.sees(&format!("tree:{name}")).screen.double_click(&format!("tree:{name}"));
        story.shows(text);
    }
    story.screen.type_text("mine ").press("ctrl-~");
    story.sees("choice:main:").screen.type_text("main").press("enter");
    story.sees("button:Switch").screen.click("button:Switch");
    story.sees("branch:main").sees("changed on disk:edited").sees("button:Choose");
    story.shows("mine edited new").screen.press("ctrl-s");
    story.sees("button:Save mine").screen.click("button:Cancel").click("tab:same");
    story.shows("old");
    assert!(story.read("edited") == "edited old" && !folder.join("only-here").exists());
    story.screen.click("tab:only-here");
    story.shows("only here");
    story.end();
}
