//! The bar on top of the window.

use crate::fake::{FOLDER, Fake};
use crate::screen::{Screen, empty_folder};
use protocol::{Event, Failure};

fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo.get_or_insert_default().branch = "main".into();
    let mut screen = fake.open(&empty_folder("bar"));
    fake.settle(&mut screen);
    (fake, screen)
}

#[test]
fn it_says_the_folder_and_the_branch() {
    let (fake, mut screen) = open();
    assert!(screen.sees("folder:project") && screen.sees("branch:main"));
    // Somebody checks out a single commit in a terminal.
    fake.change_repo(&mut screen, |repo| repo.branch = "1a2b3c4".into());
    assert!(!screen.sees("branch:main") && screen.sees("branch:1a2b3c4"));
}

#[test]
fn without_a_repository_it_says_only_the_folder() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("bar"));
    fake.settle(&mut screen);
    assert!(screen.sees("folder:project") && !screen.sees("branch:"));
    fake.change_repo(&mut screen, |repo| repo.branch = "main".into());
    assert!(screen.sees("branch:main"), "somebody made one");
    fake.change_repo(&mut screen, |repo| repo.failure = Some(Failure::Failed("fatal: bad object".into())));
    assert!(!screen.sees("branch:main"));
}

#[test]
fn without_trust_it_says_only_the_folder() {
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo.get_or_insert_default().branch = "main".into();
    let mut screen = Screen::open(fake.connect(), &empty_folder("bar"), FOLDER);
    screen.click("button:Do not trust");
    fake.settle(&mut screen);
    assert!(screen.sees("folder:project") && !screen.sees("branch:main"));
}

#[test]
fn without_a_folder_there_is_no_bar() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("bar"));
    assert!(!screen.sees("folder:"));
}

#[test]
fn the_branch_stays_while_the_backend_starts_again() {
    let (fake, mut screen) = open();
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    fake.end(&mut screen);
    assert!(screen.sees("branch:main"));
}

/// Both are as long as they like, and neither leaves the window.
#[test]
fn a_long_name_is_cut() {
    let (fake, mut screen) = open();
    screen.cx.simulate_resize(ui::LEAST_SIZE);
    let long = "feature/".repeat(30);
    fake.change_repo(&mut screen, |repo| repo.branch = long.clone());
    let (folder, branch) = ("folder:project", format!("branch:{long}").leak() as &str);
    let [folder, branch] = [folder, branch].map(|name| screen.cx.debug_bounds(name).unwrap());
    assert!(folder.right() < branch.left() && branch.right() < ui::LEAST_SIZE.width, "{folder:?} {branch:?}");
}
