//! Users who take their trust in a folder back: what ends, what stays, and who hears of it.

use crate::fake::{FOLDER, Fake, Repo, Running, hunk, path};
use crate::folders::{FOLDERS, TRUST, copies, name, open, root, row, wait_at_once};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use protocol::{
    ChangeKind, Diagnostic, Event, FileStatus, Location, Request, Response, Severity, Side, ToBackend, ToolState,
};
use std::path::Path;
use std::time::Duration;
use std::{fs, mem, thread};
use text::Point;

const TRUSTED: &str = "trusted-folders.json";
const LINE: &str = "choice:Stop trusting this folder:";
const QUESTION: &str = "question:Stop trusting this folder?";
const OFF: &str = "button:Trust…";

/// What the backends were told about a folder, in order. The first is from before the user has answered.
fn told(fake: &Fake, folder: &str) -> Vec<bool> {
    fake.take_messages();
    let trust = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::OpenFolder { path, trusted, .. }, .. } if path == folder => Some(*trusted),
        _ => None,
    };
    fake.state().received.iter().filter_map(trust).collect()
}

/// Says "no", with the keyboard alone.
fn take_back(screen: &mut Screen) {
    screen.press("alt-shift-o").type_text("stop tru").press("enter");
    assert!(screen.sees(QUESTION));
    screen.press("tab").press_button();
}

/// The same, and the old backend does not notice yet that nobody needs it. Returns it.
fn take_back_from(fake: &Fake, screen: &mut Screen) -> Option<Running> {
    let old = fake.state().running.take();
    take_back(screen);
    assert!(screen.sees(OFF) && fake.state().running.is_some());
    old
}

fn swap(fake: &Fake, other: &mut Option<Running>) {
    mem::swap(&mut fake.state().running, other);
}

fn with_file() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", "one two\nthree"), ("b.py", "b")]);
    let mut screen = fake.open(&empty_folder("trust-back"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    (fake, screen)
}

#[test]
fn the_list_of_folders_offers_it_last_and_it_asks_once() {
    let state = empty_folder("trust-back");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("alt-shift-o");
    assert!(screen.place(LINE).unwrap().y > screen.place("choice:Close project:").unwrap().y);
    // The keyboard starts at the harmless answer.
    screen.type_text("stop tru").press("enter").press_button();
    assert!(!screen.sees(QUESTION) && told(&fake, FOLDER) == [false, true]);

    take_back(&mut screen);
    assert_eq!(told(&fake, FOLDER), [false, true, false]);
    wait_for_file(&state.join(TRUSTED), "false");
    fake.work(&mut screen);
    assert!(screen.sees(OFF) && screen.sees("●:a") && fake.saves().is_empty());
    screen.shows("1a").press("alt-shift-o");
    assert!(screen.sees("choice:Close project:") && !screen.sees(LINE));
    screen.press("escape");

    // Another yes a moment later reaches one backend, once.
    let starts = fake.state().starts;
    screen.click(OFF).click("button:Trust").wait(10_000);
    assert_eq!((told(&fake, FOLDER), fake.state().starts), (vec![false, true, false, true], starts));
    screen.kill();

    let mut screen = Screen::open(fake.connect(), &state, FOLDER);
    take_back(&mut screen);
    wait_for_file(&state.join(TRUSTED), "false");
    screen.kill();
    let mut screen = Screen::open(fake.connect(), &state, FOLDER);
    assert!(screen.sees(OFF) && !screen.sees(TRUST), "the next start does not ask again");
}

#[test]
fn a_terminal_says_why_it_has_ended_and_starts_only_with_trust() {
    let fake = Fake::default();
    let mut screen = fake.open(&empty_folder("trust-back"));
    screen.press("alt-7");
    fake.respond(fake.terminals()[0], crate::terminals::started());
    screen.cx.run_until_parked();
    screen.press("alt-1");
    take_back(&mut screen);
    assert!(screen.sees("terminal says:This ended, because you no longer trust the folder"));
    screen.click("button:Start again");
    assert!(screen.sees(TRUST) && fake.terminals().len() == 1);
}

const PROBLEM: &str = "problem:Error:wrong:ty:a.py:1";

fn find_problem(fake: &Fake, screen: &mut Screen) {
    let [start, end] = [0, 3].map(|utf16| Point { line: 0, utf16 });
    let (tool, message) = ("ty".to_owned(), "wrong".into());
    let items = vec![Diagnostic { start, end, severity: Severity::Error, message, source: tool.clone(), code: None }];
    fake.say(Event::Tool { name: tool.clone(), state: ToolState::Ready }, screen);
    let path = path("a.py");
    fake.say(Event::Diagnostics { tool, path, version: None, items, unchecked_types: None }, screen);
}

#[test]
fn a_late_answer_opens_nothing() {
    let place = Location { path: path("b.py"), start: Point { line: 0, utf16: 0 }, end: Point { line: 0, utf16: 1 } };
    let answers = [
        ("ctrl-q", Response::Documentation("words".into())),
        ("ctrl-b", Response::Locations(vec![place])),
        ("ctrl-space", Response::Completions(Vec::new())),
    ];
    for (key, answer) in answers {
        let (fake, mut screen) = with_file();
        screen.press("alt-6");
        find_problem(&fake, &mut screen);
        assert!(screen.sees(PROBLEM));
        screen.press("alt-6").click("tab:a.py").press(key);
        assert_eq!(fake.questions().len(), 1, "{key}");
        let mut old = take_back_from(&fake, &mut screen);
        swap(&fake, &mut old);
        fake.answer(Ok(answer), &mut screen);
        screen.press("alt-6");
        assert!(!screen.sees(PROBLEM), "{key}");
        find_problem(&fake, &mut screen);
        swap(&fake, &mut old);
        fake.work(&mut screen);
        assert!(!screen.sees(PROBLEM) && screen.sees("front:a.py"), "{key}");
        assert!(!screen.sees("popup") && screen.documentation().is_none(), "{key}");
    }
}

#[test]
fn a_debugger_that_stops_late_shows_nothing() {
    let (fake, mut screen) = with_file();
    screen.press("shift-f9");
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    let mut old = take_back_from(&fake, &mut screen);
    assert!(screen.sees("why:Stopped"));
    swap(&fake, &mut old);
    fake.say(Event::Stopped { thread: 1, reason: "breakpoint".into() }, &mut screen);
    fake.say(Event::DebugStarted { pid: Some(8) }, &mut screen);
    swap(&fake, &mut old);
    fake.take_messages();
    assert!(!screen.sees("stack") && !screen.sees("program is:Running") && fake.debugging().is_empty());
}

/// Two backends must not write the same file. If the first never answers, the second saves.
#[test]
fn a_save_on_its_way_ends_where_it_has_begun() {
    for answers in [true, false] {
        let (fake, mut screen) = with_file();
        screen.type_text("1").press("ctrl-s");
        assert_eq!(fake.saves().len(), 1);
        let mut old = take_back_from(&fake, &mut screen);
        screen.wait(5000);
        assert_eq!(fake.saves().len(), 1);
        if answers {
            swap(&fake, &mut old);
            fake.work(&mut screen);
            swap(&fake, &mut old);
        }
        drop(old);
        screen.wait(5000);
        fake.work(&mut screen);
        assert_eq!(fake.saves().len(), if answers { 1 } else { 2 });
        assert!(!screen.sees("●:a.py") && fake.read("a.py").unwrap() == "1one two\nthree");
    }
}

#[test]
fn what_needs_no_trust_goes_on_at_the_next_backend() {
    let (fake, mut screen) = with_file();
    screen.press("ctrl-shift-f").type_text("two").wait(1000);
    screen.press("alt-1").double_click("tree:b.py");
    fake.take_messages();
    fake.state().received.clear();
    take_back(&mut screen);
    fake.take_messages();
    let is_search = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::Search { query, .. }, .. } => query.text == "two",
        _ => false,
    };
    assert!(fake.state().received.iter().any(is_search));
    fake.work(&mut screen);
    assert_eq!(screen.texts().len(), 2);
}

#[test]
fn nothing_of_git_stays_on_the_screen() {
    let (fake, mut screen) = with_file();
    let file = FileStatus { path: path("a.py"), staged: None, unstaged: Some(ChangeKind::Modified) };
    let mut repo = Repo { branch: "main".into(), files: vec![file], ..Repo::default() };
    *repo.hunks(&path("a.py"), Side::Unstaged) = vec![hunk(1, 1, "-one\n+one two")];
    fake.state().repo = Some(repo);
    fake.change_repo(&mut screen, |_| {});
    screen.press("alt-0").double_click("change:Changes:a.py:M");
    fake.work(&mut screen);
    assert!(screen.sees("differences") && screen.sees("branch:main"));
    take_back(&mut screen);
    fake.work(&mut screen);
    assert!(!screen.sees("differences") && !screen.sees("branch:main"));
    assert!(screen.sees("changes say:Git is off until you trust this folder."));
}

#[test]
fn a_no_counts_in_every_window_and_a_yes_only_in_its_own() {
    let state = empty_folder("trust-back");
    let (fake, other_fake) = (Fake::with_files(&[("a.py", "one")]), Fake::default());
    let mut screen = fake.open(&state);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    wait_for_file(&state.join(TRUSTED), "true");
    let mut other = other_fake.open(&state);

    // Nobody knows what a damaged file has said.
    let answers = fs::read(state.join(TRUSTED)).unwrap();
    fs::write(state.join(TRUSTED), "{\"").unwrap();
    for _ in 0..5 {
        screen.wait(2500);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(!screen.sees(OFF));
    fs::write(state.join(TRUSTED), answers).unwrap();

    screen.press("ctrl-q");
    fake.answer(Ok(Response::Documentation("words".into())), &mut screen);
    assert!(screen.documentation().is_some());
    take_back(&mut other);
    screen.wait_until_sees(OFF, true);
    assert!(screen.documentation().is_none());
    assert_eq!(told(&fake, FOLDER), [false, true, false]);
    screen.click(OFF).click("button:Trust");
    wait_for_file(&state.join(TRUSTED), "true");
    for _ in 0..5 {
        other.wait(2500);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(other.sees(OFF) && !screen.sees(OFF));
    assert_eq!(told(&other_fake, FOLDER), [true, false]);
}

/// A folder in the place of the lock lets everything be read and nothing be written.
#[test]
fn a_yes_that_cannot_be_written_stays_valid_in_its_window() {
    let state = empty_folder("trust-back");
    fs::create_dir(state.join(format!("{TRUSTED}.lock"))).unwrap();
    let fake = Fake::default();
    let mut screen = fake.open(&state);
    screen.wait_until_sees("button:Dismiss", true);
    for _ in 0..5 {
        screen.wait(2500);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(!screen.sees(OFF) && told(&fake, FOLDER) == [false, true]);
    take_back(&mut screen);
    assert!(screen.sees(OFF), "a no counts too");
}

/// The disk has the old "yes" all the time, and the window waits for it only five seconds between two folders.
#[test]
fn a_no_goes_along_to_another_folder_and_back_while_the_disk_is_stuck() {
    let [first, second] = copies(["first", "second"]);
    let (fake, mut screen, state) = open(&first, &[&second]);
    screen.click(OFF).click("button:Trust");
    wait_for_file(&state.join(TRUSTED), "true");
    wait_for_file(&state.join(FOLDERS), name(&first));
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    take_back(&mut screen);
    for folder in [&second, &first] {
        screen.press("alt-shift-o");
        wait_at_once(&mut screen, &row(folder));
        screen.type_text(name(folder)).press("enter");
        screen.workspace = root(&mut screen);
        assert!(screen.wait(6000).sees(&format!("folder:{}", name(folder))));
        if screen.sees(TRUST) {
            assert_eq!(folder, &second);
            screen.press("escape");
        }
    }
    assert!(screen.sees(OFF) && fs::read_to_string(state.join(TRUSTED)).unwrap().contains("true"));
    assert_eq!(told(&fake, first.to_str().unwrap()).last(), Some(&false));
    lock.unlock().unwrap();
    let is_no = |state: &Path| !fs::read_to_string(state.join(TRUSTED)).unwrap().contains("true");
    while !is_no(&state) {
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_window_closes_only_when_the_no_is_on_the_disk_or_the_user_knows_that_it_is_not() {
    const LOST: &str = "question:The next start may still trust this folder";
    let trusted = || {
        let state = empty_folder("trust-back");
        let fake = Fake::with_files(&[("a", "a")]);
        let mut screen = fake.open(&state);
        screen.double_click("tree:a");
        fake.work(&mut screen);
        wait_for_file(&state.join(TRUSTED), "true");
        let lock = state.join(format!("{TRUSTED}.lock"));
        (screen, state, lock)
    };

    let (mut screen, state, lock) = trusted();
    let other = fs::File::create(lock).unwrap();
    other.lock().unwrap();
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close() && screen.is_open());
    other.unlock().unwrap();
    while screen.is_open() {
        thread::sleep(Duration::from_millis(5));
        screen.cx.run_until_parked();
    }
    assert!(fs::read_to_string(state.join(TRUSTED)).unwrap().contains("false"));

    let (mut screen, _, lock) = trusted();
    let other = fs::File::create(lock).unwrap();
    other.lock().unwrap();
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    assert!(screen.wait(6000).sees(LOST));
    screen.click("button:Keep the window open");
    assert!(screen.is_open() && !screen.sees(LOST));
    other.unlock().unwrap();

    let (mut screen, _, lock) = trusted();
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    screen.type_text("unsaved");
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    screen.click("button:Discard");
    while !screen.sees(LOST) {
        thread::sleep(Duration::from_millis(5));
        screen.cx.run_until_parked();
    }
    screen.click("button:Close anyway");
    assert!(!screen.is_open());
}

/// On macOS and Windows, both names lead to the same folder.
#[test]
fn a_no_also_takes_back_what_was_said_with_other_capitals() {
    let state = empty_folder("trust-back");
    let other = FOLDER.to_uppercase();
    assert_ne!(other, FOLDER);
    fs::write(state.join(TRUSTED), serde_json::json!({ &other: true }).to_string()).unwrap();
    let mut screen = Fake::default().open(&state);
    wait_for_file(&state.join(TRUSTED), FOLDER.rsplit(['/', '\\']).next().unwrap());
    take_back(&mut screen);
    wait_for_file(&state.join(TRUSTED), "false");
    let answers: serde_json::Value = serde_json::from_slice(&fs::read(state.join(TRUSTED)).unwrap()).unwrap();
    assert_eq!(answers[other], cfg!(not(any(windows, target_os = "macos"))));
}
