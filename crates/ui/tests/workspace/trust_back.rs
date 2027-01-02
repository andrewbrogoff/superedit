//! Users who take their trust in a folder back: what ends, what stays, and who hears of it.

use crate::fake::{FOLDER, Fake, Repo, Running, hunk, path};
use crate::folders::{FOLDERS, TRUST, choose, copies, name, open, root, row, wait_at_once};
use crate::remote::{self, answer, not_done, says};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use protocol::{
    ChangeKind, Diagnostic, Event, FileStatus, GitRequest, Location, Outcome, PushTo, Request, Response, Severity,
    Side, ToBackend, ToolState,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, mem, thread};
use text::Point;

pub const TRUSTED: &str = "trusted-folders.json";
const LINE: &str = "choice:Stop trusting this folder:";
const QUESTION: &str = "question:Stop trusting this folder?";
const OFF: &str = "button:Trust…";

/// What the backends were told about a folder, in order. The first is from before the user has answered.
pub fn told(fake: &Fake, folder: &str) -> Vec<bool> {
    fake.take_messages();
    let trust = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::OpenFolder { path, trusted, .. }, .. } if path == folder => Some(*trusted),
        _ => None,
    };
    fake.state().received.iter().filter_map(trust).collect()
}

/// Says "no", with the keyboard alone.
pub fn take_back(screen: &mut Screen) {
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

/// Another window or an agent's user has said "no".
fn say_no(state: &Path) {
    wait_for_file(&state.join(TRUSTED), "true"); // Otherwise the window's own answer could be written over this one.
    fs::write(state.join(TRUSTED), serde_json::json!({ FOLDER: false }).to_string()).unwrap();
}

fn with_file() -> (Fake, Screen) {
    with_file_in(&empty_folder("trust-back"))
}

fn with_file_in(state: &Path) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", "one two\nthree"), ("b.py", "b")]);
    let mut screen = fake.open(state);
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
        screen.wait(3000);
        fake.end(&mut screen); // The next one can end too.
        screen.wait(3000);
        assert!(fake.saves().len() == 1 && fake.state().running.is_some());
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

/// The old one said what it moves, and never whether it did.
#[test]
fn a_file_that_moved_without_an_answer_is_found_at_its_new_place() {
    let (fake, mut screen) = with_file();
    screen.press("alt-1 shift-f6").press("ctrl-a").type_text("c.py").press("enter");
    fake.take_messages();
    let id = fake.state().received.iter().rev().find_map(|message| match message {
        ToBackend::Request { id, body: Request::Move { .. } } => Some(*id),
        _ => None,
    });
    let mut old = take_back_from(&fake, &mut screen);
    swap(&fake, &mut old);
    fake.say(Event::Moving { id: id.unwrap(), identity: "original".into() }, &mut screen);
    swap(&fake, &mut old);
    fake.write("a.py", None);
    fake.write("c.py", Some("one two\nthree"));
    fake.state().moved = Some(path("c.py"));
    drop(old);
    screen.wait(8000);
    fake.work(&mut screen);
    assert!(screen.sees("front:c.py"));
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

fn with_changes(state: &Path) -> (Fake, Screen) {
    let (fake, mut screen) = with_file_in(state);
    let file = FileStatus { path: path("a.py"), staged: None, unstaged: Some(ChangeKind::Modified) };
    let mut repo = Repo { branch: "main".into(), files: vec![file], ..Repo::default() };
    *repo.hunks(&path("a.py"), Side::Unstaged) = vec![hunk(1, 1, "-one\n+one two")];
    fake.state().repo = Some(repo);
    fake.change_repo(&mut screen, |_| {});
    screen.press("alt-0").double_click("change:Changes:a.py:M");
    fake.work(&mut screen);
    assert!(screen.sees("differences") && screen.sees("branch:main"));
    (fake, screen)
}

/// An answer can be on its way, and the keyboard still be in the list of files.
#[test]
fn nothing_of_git_stays_on_the_screen() {
    for steps in 0..3 {
        let (fake, mut screen) = with_changes(&empty_folder("trust-back"));
        screen.click("change:Changes:a.py:M");
        fake.state().git_waits = true;
        fake.say(Event::GitChanged, &mut screen);
        fake.work(&mut screen);
        fake.state().git_waits = false;
        for _ in 0..steps {
            fake.take_messages();
            while !fake.do_git_work() {
                assert!(fake.tell(true), "{steps}");
                screen.cx.run_until_parked();
                fake.take_messages();
            }
            screen.cx.run_until_parked();
        }
        let mut old = take_back_from(&fake, &mut screen);
        swap(&fake, &mut old);
        fake.work(&mut screen);
        swap(&fake, &mut old);
        fake.work(&mut screen);
        fake.state().received.clear();
        screen.press("space").press("enter");
        fake.work(&mut screen);
        assert!(!screen.sees("differences") && !screen.sees("branch:main"), "{steps}");
        assert!(screen.sees("changes say:Git is off until you trust this folder."));
        let is_git = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::Git(_), .. });
        assert!(!fake.state().received.iter().any(is_git), "{steps}");

        screen.click(OFF).click("button:Trust");
        fake.work(&mut screen);
        assert!(screen.sees("branch:main") && screen.sees("change:Changes:a.py:M"), "{steps}");
    }
}

/// The "no" of another window comes at any moment.
/// What has gone to a server cannot be taken back, so the last answer of the old backend still counts.
#[test]
fn a_push_and_a_pull_say_how_they_end() {
    let main = || "main".to_owned();
    let to = || PushTo { remote: "origin".into(), branch: main() };
    let push = || GitRequest::Push { branch: main(), agreed: None };
    let fetch = || GitRequest::Fetch { branch: Some(main()) };
    let ask_first = Outcome::AskFirst { to: to(), will_follow: true };
    let no_longer = "You do not trust this folder any more.";
    for (key, asked, end, title, text) in [
        (
            "ctrl-shift-k",
            push(),
            not_done(true, true, ""),
            "The push was stopped",
            "The remote may have the commits already. A fetch shows that.",
        ),
        ("ctrl-t", fetch(), answer(Outcome::Done, ""), "The pull was stopped", ""),
        ("ctrl-shift-k", push(), answer(ask_first, ""), "", ""),
    ] {
        let (fake, mut screen) = remote::open();
        screen.press(key);
        fake.take_messages();
        let mut old = take_back_from(&fake, &mut screen);
        swap(&fake, &mut old);
        fake.end_remote(asked, end, &mut screen);
        swap(&fake, &mut old);
        fake.settle(&mut screen);
        if title.is_empty() {
            assert!(!screen.sees("question:Push main to origin?"));
        } else {
            says(&mut screen, title, [no_longer, text].join("\n\n").trim_end());
        }
        let forward = Request::Git(GitRequest::FastForward { branch: main() });
        assert!(!remote::was_asked(&fake, forward));
    }
}

/// The file is written or not, whatever the user thinks of the folder by then.
#[test]
fn undoing_a_file_ends_where_it_has_begun_or_does_not_begin() {
    let state = empty_folder("trust-back");
    let (fake, mut screen) = with_changes(&state);
    fake.state().repo.as_mut().unwrap().index.insert(path("a.py"), "one".into());
    let (button, question) = ("button:Undo the changes in a.py…", "question:Undo all changes in a.py?");
    let says = |screen: &mut Screen, text: &str| {
        let notices = ["Nothing of a.py was undone: ", "a.py may not have been undone completely: "];
        notices.iter().any(|notice| screen.sees(&format!("notice:{notice}{text}")))
    };
    screen.click("change:Changes:a.py:M").click(button);
    fake.settle(&mut screen);
    assert!(screen.sees(question));
    fake.state().git_waits = true;
    screen.click("button:Undo changes");
    fake.settle(&mut screen);
    let mut old = take_back_from(&fake, &mut screen);
    fake.state().git_waits = false;
    swap(&fake, &mut old);
    fake.work(&mut screen);
    swap(&fake, &mut old);
    fake.settle(&mut screen);
    assert_eq!((fake.read("a.py").as_deref(), screen.texts()), (Some("one"), vec!["one".into()]));
    for reason in ["the folder is not trusted", "the backend ended"] {
        assert!(!says(&mut screen, reason), "{reason}");
    }

    let state = empty_folder("trust-back");
    let (fake, mut screen) = with_changes(&state);
    fake.state().history_waits = true;
    screen.click("change:Changes:a.py:M").click(button);
    fake.settle(&mut screen);
    say_no(&state);
    screen.wait_until_sees(OFF, true);
    fake.settle(&mut screen);
    assert!(!screen.sees(question));
}

#[test]
fn what_is_typed_on_does_not_land_in_a_file() {
    for place in ["commit message", "differences", "branch:main", "new name"] {
        let state = empty_folder("trust-back");
        let (fake, mut screen) = with_changes(&state);
        match place {
            "commit message" => screen.press("ctrl-k"),
            "new name" => screen.click("tab:a.py").press("shift-f6"),
            _ => screen.click(place),
        };
        screen.type_text("X");
        assert!(!screen.sees("●:a.py") && !screen.sees(OFF), "{place}");
        say_no(&state);
        screen.wait_until_sees(OFF, true);
        screen.type_text("Y").press("space").press("enter");
        fake.work(&mut screen);
        assert!(!screen.sees("●:a.py"), "{place}");
        screen.check_keyboard();
        screen.press("alt-1").press("alt-0");
        assert!(screen.sees("changes"), "{place}: shortcuts work");
    }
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

/// The thread that writes waits for another program, and nothing of that is about trust.
#[test]
fn a_no_counts_while_this_window_cannot_write() {
    let state = empty_folder("trust-back");
    let (fake, mut screen) = with_file_in(&state);
    wait_for_file(&state.join(TRUSTED), "true");
    let lock = fs::File::create(state.join(format!("{FOLDERS}.lock"))).unwrap();
    lock.lock().unwrap();
    screen.double_click("tree:b.py");
    fake.work(&mut screen);
    screen.wait(5000);
    say_no(&state);
    screen.wait_until_sees(OFF, true);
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

#[test]
fn a_new_no_of_another_window_counts_even_if_the_yes_of_this_one_cannot_be_written() {
    for was_no in [true, false] {
        let state = empty_folder("trust-back");
        let no = serde_json::json!({ FOLDER: false }).to_string();
        if was_no {
            fs::write(state.join(TRUSTED), &no).unwrap();
        }
        fs::create_dir(state.join(format!("{TRUSTED}.lock"))).unwrap();
        let fake = Fake::default();
        let mut screen = fake.open(&state);
        if was_no {
            screen.click(OFF).click("button:Trust");
        }
        screen.wait_until_sees("button:Dismiss", true);
        screen.wait(2500).wait(2500);
        assert!(!screen.sees(OFF), "{was_no}: an older no does not count");
        if was_no {
            fs::remove_file(state.join(TRUSTED)).unwrap();
            screen.wait(2500);
        }
        fs::write(state.join(TRUSTED), &no).unwrap();
        assert!(screen.wait(2500).sees(OFF), "{was_no}");
    }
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
    let start = Instant::now();
    while !is_no(&state) {
        assert!(start.elapsed().as_secs() < 60);
        thread::sleep(Duration::from_millis(5));
    }
}

pub const LOST: &str = "question:This folder may still be trusted";

/// The file can be read and not be written, because something stands in the place of its lock, or holds it.
fn trusted(is_held: bool) -> (Fake, Screen, PathBuf, Option<fs::File>) {
    let state = empty_folder("trust-back");
    let (fake, screen) = with_file_in(&state);
    wait_for_file(&state.join(TRUSTED), "true");
    let path = state.join(format!("{TRUSTED}.lock"));
    let lock = is_held.then(|| fs::File::create(&path).unwrap());
    match &lock {
        Some(lock) => lock.lock().unwrap(),
        None => {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
        }
    }
    (fake, screen, state, lock)
}

/// Lets the thread that writes go on until the window shows this, or is closed.
fn wait_for(screen: &mut Screen, mut is_there: impl FnMut(&mut Screen) -> bool) {
    let start = Instant::now();
    while !is_there(screen) {
        assert!(start.elapsed().as_secs() < 60);
        thread::sleep(Duration::from_millis(5));
        screen.cx.run_until_parked();
    }
}

fn is_no(state: &Path) -> bool {
    !fs::read_to_string(state.join(TRUSTED)).unwrap().contains("true")
}

#[test]
fn a_window_closes_as_soon_as_the_no_is_on_the_disk() {
    let (_fake, mut screen, state, lock) = trusted(true);
    screen.type_text("unsaved");
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close() && screen.is_open());
    lock.unwrap().unlock().unwrap();
    wait_for(&mut screen, |screen| screen.sees("button:Discard"));
    assert!(is_no(&state));
    screen.click("button:Discard");
    assert!(!screen.is_open(), "it asks once");
}

/// A hook takes its time to end, and the user does not wait for it.
#[test]
fn a_window_that_closes_during_a_commit_still_waits_for_the_no() {
    let (fake, mut screen, state, lock) = trusted(true);
    let file = FileStatus { path: path("a.py"), staged: Some(ChangeKind::Modified), unstaged: None };
    fake.state().repo = Some(Repo { branch: "main".into(), files: vec![file], ..Repo::default() });
    fake.change_repo(&mut screen, |_| {});
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("Fix").press("ctrl-enter");
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    screen.click("button:Close");
    assert!(screen.is_open());
    lock.unwrap().unlock().unwrap();
    wait_for(&mut screen, |screen| !screen.is_open());
    assert!(is_no(&state));
}

/// Whoever closes the window again while it waits is asked no later, and the last answer counts.
#[test]
fn a_window_stays_open_if_the_user_wants_that_when_the_no_cannot_be_written() {
    let (_fake, mut screen, state, lock) = trusted(true);
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    assert!(!screen.wait(3000).cx.simulate_close());
    assert!(screen.wait(2500).sees(LOST));
    assert!(!screen.cx.simulate_close());
    screen.click("button:Keep the window open");
    lock.unwrap().unlock().unwrap();
    wait_for(&mut screen, |_| is_no(&state));
    assert!(screen.wait(6000).is_open() && !screen.sees(LOST));

    // A save that ends then would close the window.
    let (fake, mut screen, _, _lock) = trusted(true);
    screen.type_text("unsaved").press("ctrl-s");
    assert!(!screen.cx.simulate_close());
    take_back(&mut screen);
    screen.wait(8000);
    fake.work(&mut screen);
    assert!(fake.read("a.py").unwrap().starts_with("unsaved") && screen.is_open());

    // What is typed meanwhile stops it, as it stops every other wait before the end.
    let (_fake, mut screen, state, lock) = trusted(true);
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    screen.type_text("more");
    lock.unwrap().unlock().unwrap();
    wait_for(&mut screen, |_| is_no(&state));
    assert!(screen.wait(6000).is_open() && !screen.sees("button:Discard"));
}

/// The next folder gets the "no", so nothing about it comes in the way of the questions before that.
#[test]
fn another_folder_ends_the_wait_for_the_no() {
    let [other] = copies(["other"]);
    let (_fake, mut screen, _, _lock) = trusted(true);
    screen.type_text("unsaved");
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    choose(&mut screen, "enter", &other);
    assert!(screen.sees("button:Discard"));
    assert!(screen.wait(6000).sees("button:Discard") && !screen.sees(LOST));
}

/// The texts come last: a text that was given up would no longer be safe from a crash.
#[test]
fn a_window_asks_about_the_no_before_it_asks_about_the_texts() {
    let (fake, mut screen, state, _) = trusted(false);
    screen.type_text("unsaved");
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    wait_for(&mut screen, |screen| screen.sees(LOST));
    assert!(!screen.sees("button:Discard"));
    screen.click("button:Keep the window open");
    fake.work(&mut screen);
    screen.kill();

    fake.open(&state).shows("unsavedone two\nthree");

    let (_fake, mut screen, ..) = trusted(false);
    screen.type_text("unsaved");
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    wait_for(&mut screen, |screen| screen.sees(LOST));
    screen.click("button:Close anyway").click("button:Discard");
    assert!(!screen.is_open(), "it asks once");
}

#[test]
fn a_window_that_closes_keeps_the_no_of_every_folder() {
    let [first, second] = copies(["first", "second"]);
    let (_fake, mut screen, state) = open(&first, &[&second]);
    screen.click(OFF).click("button:Trust");
    wait_for_file(&state.join(TRUSTED), "true");
    let names = [&first, &second].map(|folder| folder.to_str().unwrap());
    fs::write(state.join(TRUSTED), serde_json::json!({ names[0]: true, names[1]: true }).to_string()).unwrap();
    let lock = state.join(format!("{TRUSTED}.lock"));
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    take_back(&mut screen);
    choose(&mut screen, "enter", &second);
    screen.workspace = root(&mut screen);
    assert!(screen.wait(6000).sees("folder:second"));
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    wait_for(&mut screen, |screen| screen.sees(LOST));
    let problem = fs::File::create(&lock).unwrap_err();
    let detail = format!(
        "That you no longer trust it could not be kept: {problem}. The next start, other windows and agents may still trust it.\n\n{}",
        names.join("\n")
    );
    assert!(screen.sees(&format!("detail:{detail}")));
    screen.click("button:Keep the window open");
    fs::remove_dir(&lock).unwrap();
    assert!(!screen.cx.simulate_close());
    wait_for(&mut screen, |screen| !screen.is_open());
    let kept: serde_json::Value = serde_json::from_str(&fs::read_to_string(state.join(TRUSTED)).unwrap()).unwrap();
    assert_eq!(kept, serde_json::json!({ names[0]: false, names[1]: false }));
}
