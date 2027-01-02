//! Questions, lasting warnings, and a backend that keeps ending.

use crate::fake::{FOLDER, Fake, NOT_TEXT, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use protocol::{Request, ToBackend};
use std::fs;

/// What the last message about the folder said.
fn is_trusted(fake: &Fake) -> bool {
    fake.take_messages();
    let state = fake.state();
    let trust = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::OpenFolder { path, trusted, .. }, .. } if path == FOLDER => Some(*trusted),
        _ => None,
    };
    state.received.iter().rev().find_map(trust).unwrap()
}

const NOT_TRUSTED: &str =
    "notice:Terminals, language servers, Git, debuggers, tests and programs are off until you trust this folder.";

#[test]
fn a_folder_is_asked_about_once() {
    let state_dir = empty_folder("trust");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    screen.press("escape");
    assert!(!is_trusted(&fake) && screen.sees(NOT_TRUSTED));
    screen.kill();

    // The last question got no answer. The keyboard starts at the harmless one.
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    screen.press_button();
    assert!(!is_trusted(&fake) && screen.sees(NOT_TRUSTED));
    wait_for_file(&state_dir.join("trusted-folders.json"), "false");
    screen.kill();

    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    assert!(!is_trusted(&fake) && !screen.sees("button:Do not trust"));
    fake.work(&mut screen);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a").unwrap(), "1a", "without trust, only tools are off");
    screen.click("button:Trust…").click("button:Trust");
    assert!(is_trusted(&fake) && !screen.sees(NOT_TRUSTED));
    wait_for_file(&state_dir.join("trusted-folders.json"), "true");
    screen.kill();

    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    assert!(is_trusted(&fake) && !screen.sees("button:Trust"));

    // Trust is about one folder, and a damaged answer is none.
    assert!(Screen::open(fake.connect(), &state_dir, &path("other")).sees("button:Trust"));
    fs::write(state_dir.join("trusted-folders.json"), "{\"").unwrap();
    assert!(Screen::open(fake.connect(), &state_dir, FOLDER).sees("button:Trust"));
}

/// The second click comes before the window is drawn again.
#[test]
fn a_notice_that_is_dismissed_twice_takes_no_other_along() {
    let names = ["a", "b", "c"];
    let fake = Fake::with_files(&names.map(|name| (name, NOT_TEXT)));
    let mut screen = fake.open(&empty_folder("notices"));
    for name in names {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
    }
    let count = |screen: &mut Screen| {
        let notice = |name| format!("notice:{} cannot be opened: only text can be opened", path(name));
        names.into_iter().filter(|name| screen.sees(&notice(name))).count()
    };
    assert_eq!(count(&mut screen), 3);
    screen.click_twice_at_once("button:Dismiss");
    assert_eq!(count(&mut screen), 2);
}

/// The user was asked about a folder, and not about what a link in its place leads to.
#[cfg(unix)]
#[test]
fn a_link_that_replaces_a_trusted_folder_is_not_trusted() {
    let home = ui::real_folder(&empty_folder("trust-link"));
    let (folder, other) = (home.join("folder"), home.join("other"));
    let answers = std::collections::BTreeMap::from([(&folder, true), (&other, true)]);
    fs::write(home.join("trusted-folders.json"), serde_json::to_vec(&answers).unwrap()).unwrap();
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&other).unwrap();
    assert_eq!(ui::is_trusted(&home, &folder), Some(true));
    fs::remove_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&other, &folder).unwrap();
    assert_eq!(ui::is_trusted(&home, &folder), Some(false));
    assert_eq!(ui::is_trusted(&home, &other), Some(true));
}

#[test]
fn an_answer_that_cannot_be_kept_still_counts_for_now() {
    let state_dir = empty_folder("trust").join("file");
    fs::write(&state_dir, "").unwrap();
    let fake = Fake::default();
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    screen.click("button:Trust");
    assert!(is_trusted(&fake));
    screen.wait_until_sees("button:Dismiss", true);
}

#[test]
fn windows_that_answer_at_the_same_moment_keep_all_answers() {
    let state_dir = empty_folder("trust");
    let folders = |window: usize| (0..10).map(move |number| path(&format!("{window}-{number}")));
    std::thread::scope(|scope| {
        for window in 0..4 {
            let state_dir = &state_dir;
            scope.spawn(move || {
                let mut screen = Screen::empty(Fake::default().connect(), state_dir);
                for folder in folders(window) {
                    screen.open_folder(&folder);
                    screen.click("button:Trust");
                }
                wait_for_file(&state_dir.join("trusted-folders.json"), &format!("{window}-9"));
            });
        }
    });
    let mut screen = Screen::empty(Fake::default().connect(), &state_dir);
    for folder in (0..4).flat_map(folders) {
        screen.open_folder(&folder);
        assert!(!screen.sees("button:Trust"), "{folder}");
    }
}

#[test]
fn a_question_is_answered_with_the_keyboard_and_nothing_behind_it_is_reached() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("questions"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-f4").type_text("x").click("tab:a").press("ctrl-f4");
    screen.shows("1a");
    // Save, Discard, Cancel, and around.
    screen.press("tab right down shift-tab left up").press("up").press_button();
    assert!(screen.shows("1a").sees("●:a") && !screen.sees("button:Discard"));
    assert!(fake.saves().is_empty(), "the answer was Cancel");
    screen.type_text("2").shows("12a").press("ctrl-f4 tab").press_button();
    assert!(screen.texts().is_empty());
}

#[test]
fn buttons_are_reached_with_the_keyboard() {
    let fake = Fake::default();
    let state_dir = empty_folder("questions");
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    screen.press("escape tab").press_button();
    assert!(screen.sees("button:Trust"));
    screen.press("escape").press("tab shift-tab").press_button();
    assert!(screen.sees("button:Trust"));
}

#[test]
fn a_backend_that_keeps_ending_is_started_again_only_a_few_times() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("restarts"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1");
    for _ in 0..5 {
        fake.end(&mut screen);
    }
    screen.wait(59_999);
    assert!(fake.state().starts == 6 && !screen.sees("button:Restart"));
    fake.end(&mut screen);
    assert!(fake.state().starts == 6 && screen.sees("button:Restart"));

    // Typing goes on, and so do saves once there is a backend.
    screen.type_text("2").press("ctrl-s").shows("12a");
    screen.press("ctrl-f4").click("button:Cancel");
    fake.state().cannot_start = true;
    screen.click("button:Restart");
    let error = "notice:Files cannot be opened or saved, because the backend keeps ending: no such program";
    assert!(screen.sees(error));
    fake.state().cannot_start = false;
    screen.click("button:Restart");
    fake.work(&mut screen);
    assert!(!screen.sees(error) && !screen.sees("button:Restart") && !screen.sees("●:a"));
    assert_eq!(fake.read("a").unwrap(), "12a");

    // A minute later, all restarts are allowed again.
    let starts = fake.state().starts;
    fake.end(&mut screen);
    screen.wait(60_000);
    for _ in 0..5 {
        fake.end(&mut screen);
    }
    assert!(fake.state().starts == starts + 6 && !screen.sees("button:Restart"));
}

#[test]
fn a_new_backend_is_told_everything_again() {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b"), ("c", "c")]);
    let mut screen = fake.open(&empty_folder("restarts"));
    for name in ["tree:c", "tree:a"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.type_text("1").press("ctrl-s").type_text("2").wait(60).double_click("tree:b"); // The old one has the newest text.
    fake.saves();
    fake.state().received.clear();
    fake.write("a", Some("theirs")); // Nobody says so, because the backend is dead.
    fake.end(&mut screen);
    let message = format!("notice:{} was not opened, because the backend ended", path("b"));
    assert!(screen.sees(&message));

    let saves = fake.saves();
    let [(snapshot, expected)] = saves.as_slice() else { panic!("{saves:?}") };
    assert_eq!((snapshot.text.as_str(), *expected), ("1a", Some(crate::fake::stamp("a"))), "the same save as before");
    let received = fake.state().received.clone();
    assert!(matches!(&received[0], ToBackend::Request { body: Request::OpenFolder { trusted: true, .. }, .. }));
    assert!(matches!(&received[2], ToBackend::Sync(snapshot) if snapshot.text == "12a"));
    let read = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { .. }, .. });
    assert!(!received.iter().any(read), "files are read again only when later changes will be reported");
    fake.work(&mut screen);
    assert_eq!(fake.read("a").unwrap(), "theirs");
    assert!(screen.shows("12a").sees("changed on disk:a"));
}
