//! The panel "Changes": the two groups of files, staging, and what it says when there is nothing to show.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{KeyUpEvent, Keystroke};
use protocol::ChangeKind::{self, Added, Conflicted, Deleted, Modified, Untracked};
use protocol::{Event, Failure, FileStatus, GitRequest, Request, Side, ToBackend};
use std::path::MAIN_SEPARATOR_STR;

pub fn file(name: &str, staged: Option<ChangeKind>, unstaged: Option<ChangeKind>) -> FileStatus {
    FileStatus { path: path(name), staged, unstaged }
}

/// Opens the panel of a repository with these changes. The keyboard is in it.
fn open(files: Vec<FileStatus>) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo.get_or_insert_default().files = files;
    let mut screen = fake.open(&empty_folder("changed files"));
    fake.settle(&mut screen);
    screen.press("alt-0");
    (fake, screen)
}

#[track_caller]
fn sees(screen: &mut Screen, names: &[&str]) {
    for name in names {
        let name = name.replace('/', MAIN_SEPARATOR_STR);
        assert!(screen.sees(&name), "{name}");
    }
}

#[test]
fn each_file_is_in_the_group_of_its_change() {
    let (_, mut screen) = open(vec![
        file("src/both.rs", Some(Modified), Some(Modified)),
        file("gone", None, Some(Deleted)),
        file("new", None, Some(Untracked)),
        file("added", Some(Added), None),
        file("clash", None, Some(Conflicted)),
    ]);
    sees(
        &mut screen,
        &[
            "group:Staged:2",
            "change:Staged:added:A",
            "change:Staged:src/both.rs:M",
            "group:Changes:4",
            "change:Changes:clash:!",
            "change:Changes:gone:D",
            "change:Changes:new:A",
            "change:Changes:src/both.rs:M",
        ],
    );
    let top = |screen: &mut Screen, name: &str| screen.place(name).unwrap().y;
    assert!(top(&mut screen, "group:Staged:2") < top(&mut screen, "change:Staged:added:A"));
    assert!(top(&mut screen, "change:Staged:added:A") < top(&mut screen, "group:Changes:4"));
}

#[test]
fn space_moves_a_file_to_the_other_side_and_the_next_one_is_chosen() {
    let files = ["a", "b", "c"].map(|name| file(name, None, Some(Modified))).to_vec();
    let (fake, mut screen) = open(files);
    screen.press("down down down space");
    fake.settle(&mut screen);
    sees(&mut screen, &["change:Staged:a:M", "group:Changes:2", "keyboard:change:Changes:b:M"]);
    screen.press("down space");
    fake.settle(&mut screen);
    sees(&mut screen, &["group:Staged:2", "keyboard:change:Changes:b:M"]);
    screen.press("space");
    fake.settle(&mut screen);
    // Nothing is left there, and Space on the title of an empty group does nothing.
    sees(&mut screen, &["group:Staged:3", "keyboard:group:Changes:0"]);
    screen.press("space up space");
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:change:Staged:b:M", "change:Changes:c:M"]);
}

#[test]
fn the_button_of_a_file_leaves_the_keyboard_and_the_choice_alone() {
    let (fake, mut screen) = open(vec![file("a", None, Some(Modified)), file("b", None, Some(Untracked))]);
    screen.press("down down down");
    screen.click("button:Stage b");
    fake.settle(&mut screen);
    sees(&mut screen, &["change:Staged:b:A", "keyboard:change:Changes:a:M"]);
    screen.click("button:Unstage b");
    fake.settle(&mut screen);
    sees(&mut screen, &["group:Staged:0", "change:Changes:b:A", "keyboard:change:Changes:a:M"]);
}

/// Staging a file in conflict tells Git that it is solved, so that must be a choice of its own.
#[test]
fn a_whole_group_moves_without_what_is_in_conflict() {
    let (fake, mut screen) = open(vec![
        file("a", None, Some(Modified)),
        file("b", Some(Modified), Some(Modified)),
        file("clash", None, Some(Conflicted)),
    ]);
    screen.click("button:Stage all");
    fake.settle(&mut screen);
    sees(&mut screen, &["group:Staged:2", "group:Changes:1", "change:Changes:clash:!"]);
    screen.press("down space");
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:group:Staged:0", "group:Changes:3"]);
    screen.click("button:Stage clash");
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:group:Staged:1"]);
    assert!(!screen.sees("button:Dismiss"));
}

#[test]
fn a_failure_is_told_and_ends_the_staging_of_a_group() {
    let (fake, mut screen) = open(vec![file("a", None, Some(Modified)), file("b", None, Some(Modified))]);
    let before = moves(&fake);
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("fatal: index.lock exists".into()));
    screen.click("button:Stage all");
    fake.settle(&mut screen);
    assert!(screen.sees("notice:a was not staged: fatal: index.lock exists"));
    assert!(!screen.sees("notice:b was not staged: fatal: index.lock exists"));
    assert_eq!(moves(&fake), before + 1);

    let (fake, mut screen) = open(vec![file("a", Some(Modified), None)]);
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("no".into()));
    screen.click("button:Unstage a");
    fake.settle(&mut screen);
    assert!(screen.sees("notice:a was not unstaged: no"));
}

fn moves(fake: &Fake) -> usize {
    let is_move = |message: &&ToBackend| {
        matches!(message, ToBackend::Request { body: Request::Git(GitRequest::ApplyFile { .. }), .. })
    };
    fake.state().received.iter().filter(is_move).count()
}

/// Agents change the list all the time.
#[test]
fn the_same_file_stays_chosen_when_others_come_and_go() {
    let (fake, mut screen) = open(vec![file("m", None, Some(Modified))]);
    screen.press("down down down");
    sees(&mut screen, &["keyboard:change:Changes:m:M"]);
    let mut set = |files: Vec<FileStatus>, expected: &str| {
        fake.change_repo(&mut screen, |repo| repo.files = files);
        sees(&mut screen, &[&format!("keyboard:{expected}")]);
    };
    let (b, m) = (file("b", Some(Added), None), file("m", None, Some(Deleted)));
    set(vec![b.clone(), file("c", None, Some(Untracked)), m.clone()], "change:Changes:m:D");
    // It is in both groups now, and stays chosen where it was.
    set(vec![b.clone(), file("m", Some(Modified), Some(Modified))], "change:Changes:m:M");
    // The last one is gone, so the one above it is chosen.
    set(vec![b.clone(), file("k", None, Some(Modified)), file("l", None, Some(Modified))], "change:Changes:k:M");
    set(vec![b], "group:Changes:0");
    set(vec![m], "group:Changes:1");
}

#[test]
fn it_follows_agents_without_a_key_and_only_asks_again_once_the_last_answer_is_there() {
    let (fake, mut screen) = open(Vec::new());
    sees(&mut screen, &["changes say:Nothing has changed since the last commit."]);
    fake.state().repo.as_mut().unwrap().files = vec![file("a", None, Some(Modified))];
    fake.write("a", Some("agent"));
    fake.settle(&mut screen);
    sees(&mut screen, &["change:Changes:a:M"]);
    // While the new answer is awaited, the old one stays on the screen.
    fake.state().git_waits = true;
    fake.state().repo.as_mut().unwrap().files.clear();
    fake.say(Event::GitChanged, &mut screen);
    fake.settle(&mut screen);
    sees(&mut screen, &["change:Changes:a:M"]);
}

#[test]
fn it_says_why_there_is_nothing_to_show() {
    let (fake, mut screen) = open(vec![file("a", None, Some(Modified))]);
    fake.state().repo = None;
    fake.say(Event::GitChanged, &mut screen);
    fake.settle(&mut screen);
    assert!(screen.sees(&format!("changes say:{FOLDER} is not in a Git repository.")));
    assert!(!screen.sees("button:Stage all"));
    for failure in [Failure::Failed("fatal: bad object".into()), Failure::Unsupported("Git is not installed".into())] {
        let (Failure::Failed(text) | Failure::Unsupported(text)) = failure.clone() else { continue };
        fake.change_repo(&mut screen, |repo| repo.failure = Some(failure));
        assert!(screen.sees(&format!("changes say:{text}")), "{text}");
    }
}

#[test]
fn before_the_first_answer_it_says_that_it_asks() {
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().git_waits = true;
    let mut screen = fake.open(&empty_folder("changed files"));
    screen.press("alt-0");
    sees(&mut screen, &["changes say:Asking Git…"]);
}

/// The settings of a repository can start programs, so nobody may even look at it.
#[test]
fn without_trust_git_is_not_asked() {
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo.get_or_insert_default().files = vec![file("a", None, Some(Modified))];
    let mut screen = Screen::open(fake.connect(), &empty_folder("changed files"), FOLDER);
    screen.click("button:Do not trust").press("alt-0");
    fake.settle(&mut screen);
    sees(&mut screen, &["changes say:Git is off until you trust this folder."]);
    let to_git = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::Git(_), .. });
    assert!(!fake.state().received.iter().any(to_git));
    screen.press("tab").press_button();
    sees(&mut screen, &["button:Trust"]);
    screen.press("escape alt-0 tab space");
    screen.cx.simulate_event(KeyUpEvent { keystroke: Keystroke::parse("space").unwrap() });
    screen.press("tab").press_button();
    fake.settle(&mut screen);
    sees(&mut screen, &["change:Changes:a:M"]);
}

#[test]
fn it_takes_the_place_of_the_files() {
    let (_, mut screen) = open(vec![file("a", None, Some(Modified))]);
    assert!(screen.sees("changes") && !screen.sees("tree"));
    screen.click("button:Files");
    assert!(screen.sees("tree") && !screen.sees("changes"));
    screen.click("button:Changes").press("down");
    sees(&mut screen, &["keyboard:group:Staged:0"]);
    screen.press("escape");
    assert!(screen.sees("keyboard:group:Staged:0"), "without a document there is nowhere else to go");
    screen.press("shift-escape");
    assert!(!screen.sees("changes") && !screen.sees("tree"));
    screen.check_keyboard();
    screen.press("alt-0 alt-0");
    assert!(!screen.sees("changes"));
}

#[test]
fn a_click_chooses_a_file_and_the_keyboard_follows() {
    let (_, mut screen) = open(vec![file("a", None, Some(Modified)), file("b", None, Some(Modified))]);
    screen.press("alt-1 alt-0").click("change:Changes:b:M").press("up");
    sees(&mut screen, &["keyboard:change:Changes:a:M", "change:Changes:b:M"]);
    screen.press("down down down");
    sees(&mut screen, &["keyboard:change:Changes:b:M"]);
}

#[test]
fn escape_goes_back_to_the_document() {
    let (fake, mut screen) = open(vec![file("a", None, Some(Modified))]);
    screen.press("alt-insert alt-0");
    fake.settle(&mut screen);
    screen.press("escape").type_text("1").shows("1");
    assert!(screen.sees("changes"));
}

/// A generated folder that nobody told Git to ignore.
#[test]
fn a_very_long_list_can_be_scrolled_with_the_keyboard() {
    let files = (0..20_000).map(|number| file(&format!("f{number:05}"), None, Some(Untracked))).collect();
    let (_, mut screen) = open(files);
    assert!(!screen.sees("change:Changes:f00100:A"));
    screen.press("down ".repeat(103).trim_end());
    sees(&mut screen, &["keyboard:change:Changes:f00100:A"]);
}

#[test]
fn staging_asks_for_the_whole_file_on_its_side() {
    let (fake, mut screen) = open(vec![file("a", Some(Modified), Some(Modified))]);
    screen.press("down down space");
    fake.work(&mut screen);
    let asked = GitRequest::ApplyFile { path: path("a"), side: Side::Staged };
    let is_that = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::Git(request), .. } if *request == asked);
    assert!(fake.state().received.iter().any(is_that));
}

#[test]
fn a_long_name_is_cut_and_shown_under_the_mouse() {
    let name = format!("{}/{}", "folder".repeat(20), "name".repeat(20));
    let (_, mut screen) = open(vec![file(&name, None, Some(Modified))]);
    let row = format!("change:Changes:{}:M", name.replace('/', MAIN_SEPARATOR_STR));
    let row = screen.cx.debug_bounds(row.leak()).unwrap();
    let button = screen.cx.debug_bounds(format!("button:Stage {}", "name".repeat(20)).leak()).unwrap();
    assert!(button.right() <= row.right(), "{button:?} in {row:?}");
    screen.cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    screen.wait(600);
    assert!(screen.sees(&format!("tooltip:{}", name.replace('/', MAIN_SEPARATOR_STR))));
}
