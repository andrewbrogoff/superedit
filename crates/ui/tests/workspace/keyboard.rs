//! Lists, boxes and panels come and go, and many of them because of an answer that nobody waits for any more. After each step,
//! something on the screen must have the keyboard.

use crate::fake::{Fake, Repo, hunk, path, stamp};
use crate::screen::empty_folder;
use gpui::{ScrollDelta, ScrollEvent, point, px};
use proptest::prelude::*;
use protocol::{
    Base, ChangeKind, Completion, Diagnostic, Event, Failure, FileEdits, FileStatus, LanguageAsk, Location, Place,
    Response, Severity, Side, TextEdit,
};
use text::Point;

const KEYS: [&str; 23] = [
    "alt-0",
    "ctrl-k",
    "ctrl-enter",
    "x",
    "backspace",
    "enter",
    "up",
    "down",
    "tab",
    "ctrl-alt-left",
    "f2",
    "ctrl-f1",
    "ctrl-z",
    "ctrl-s",
    "alt-1",
    "alt-6",
    "shift-escape",
    "ctrl-tab",
    "ctrl-f4",
    "alt-insert",
    "pagedown",
    "ctrl-end",
    "home",
];

const PLACES: [&str; 22] = [
    "button:Commit",
    "button:Stage all",
    "change:Changes:a.py:M",
    "output",
    "tree:a.py",
    "tree:b.py",
    "front:a.py",
    "tab:b.py",
    "close:a.py",
    "text",
    "popup",
    "choice:other:",
    "choice:b.py:91:",
    "new name",
    "button:Files",
    "button:Problems",
    "button:Go back",
    "button:Save all",
    "button:Discard",
    "button:Cancel",
    "button:Rename",
    "place of a problem",
];

#[derive(Clone, Copy, Debug)]
enum Step {
    Press(&'static str),
    /// Clicks this, if it is there.
    Click(&'static str),
    /// Turns the wheel over the text.
    Scroll,
    /// The language server answers the next question. There are a few answers to each.
    Answer(usize),
    /// A tool finds a problem in this file, or takes it back.
    Report(&'static str, bool),
    /// The backend does its work with files.
    Work,
    /// Another program writes the file. A text without unsaved changes follows it.
    Write(&'static str),
    /// From now on, Git works or it does not.
    Git(bool),
    BackendDies,
}

fn step() -> impl Strategy<Value = Step> {
    let file = || prop::sample::select(&["a.py", "b.py"][..]);
    prop_oneof![
        12 => prop::sample::select(&KEYS[..]).prop_map(Step::Press),
        6 => prop::sample::select(&["ctrl-space", "ctrl-b", "shift-f6", "shift-f6 x enter"][..]).prop_map(Step::Press),
        4 => Just(Step::Press("escape")),
        5 => prop::sample::select(&PLACES[..]).prop_map(Step::Click),
        2 => Just(Step::Scroll),
        8 => (0..4usize).prop_map(Step::Answer),
        2 => (file(), any::<bool>()).prop_map(|(file, is_there)| Step::Report(file, is_there)),
        6 => Just(Step::Work),
        1 => file().prop_map(Step::Write),
        2 => any::<bool>().prop_map(Step::Git),
        1 => Just(Step::BackendDies),
    ]
}

/// An answer to a question of the user. The last one is that it did not work.
fn answer(fake: &Fake, (at, ask): &(Place, LanguageAsk), which: usize) -> Result<Response, Failure> {
    let (start, end) = (Point { line: 0, utf16: 0 }, at.point);
    let edit = |insert: &str| TextEdit { start: Point { line: at.point.line, utf16: 0 }, end, insert: insert.into() };
    let place = |name| Location { path: path(name), start: Point { line: 90, utf16: 0 }, end: start };
    if which == 3 {
        return Err(Failure::Failed("the server is asleep".into()));
    }
    Ok(match ask {
        LanguageAsk::Definition => {
            Response::Locations([&[place("a.py"), place("b.py")][..], &[place("b.py")], &[]][which].to_vec())
        }
        LanguageAsk::Complete => {
            let one = |label: &str| Completion { label: label.into(), detail: None, edits: vec![edit(label)] };
            Response::Completions([vec![one("xx"), one("other")], vec![one("x")], vec![]][which].clone())
        }
        LanguageAsk::Rename { .. } => {
            let here = FileEdits { path: at.path.clone(), base: Base::Version(at.version), edits: vec![edit("new")] };
            let there = fake.read("b.py").filter(|_| at.path != path("b.py")).map(|text| {
                let edits = vec![TextEdit { start, end: start, insert: "new".into() }];
                FileEdits { path: path("b.py"), base: Base::Disk(stamp(&text)), edits }
            });
            let warning = (which == 1).then(|| "some files may be missing".into());
            Response::Rename { files: there.into_iter().chain([here]).collect(), warning }
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 40, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn something_always_has_the_keyboard(steps in prop::collection::vec(step(), 1..60)) {
        let text = "name\n".repeat(100);
        let fake = Fake::with_files(&[("a.py", &text), ("b.py", &text)]);
        let changed = |name| FileStatus { path: path(name), staged: None, unstaged: Some(ChangeKind::Modified) };
        let mut repo = Repo { files: vec![changed("a.py"), changed("b.py")], ..Repo::default() };
        *repo.hunks(&path("a.py"), Side::Unstaged) = vec![hunk(0, 0, "-old\n+name"), hunk(9, 9, "+name")];
        fake.state().repo = Some(repo);
        let mut screen = fake.open(&empty_folder("keyboard"));
        screen.double_click("tree:a.py");
        fake.work(&mut screen);
        for (count, step) in steps.into_iter().enumerate() {
            match step {
                Step::Press(keys) => drop(screen.press(keys)),
                Step::Click(place) if screen.sees(place) => drop(screen.click(place)),
                Step::Click(_) => {}
                Step::Scroll => {
                    if let Some(position) = screen.place("text") {
                        let delta = ScrollDelta::Pixels(point(px(0.0), px(-900.0)));
                        screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
                    }
                }
                Step::Answer(which) => {
                    if let Some(question) = fake.questions().first() {
                        fake.answer(answer(&fake, question, which), &mut screen);
                    }
                }
                Step::Report(file, is_there) => {
                    let place = Point { line: 0, utf16: 0 };
                    let (message, source, code) = ("wrong".into(), "ty".into(), Some("a-rule".into()));
                    let found = Diagnostic { start: place, end: place, severity: Severity::Error, message, source, code };
                    let items = is_there.then_some(found).into_iter().collect();
                    fake.say(Event::Diagnostics { tool: "ty".into(), path: path(file), version: Some(1), items }, &mut screen);
                }
                Step::Work => fake.work(&mut screen),
                Step::Write(file) => fake.write(file, Some(&format!("{count}\n{text}"))),
                Step::Git(works) => {
                    let failure = (!works).then(|| Failure::Failed("a hook says no".into()));
                    fake.change_repo(&mut screen, |repo| repo.failure = failure);
                }
                Step::BackendDies => {
                    fake.end(&mut screen);
                    if screen.sees("button:Restart") {
                        screen.click("button:Restart");
                    }
                }
            }
            if screen.cx.did_prompt_for_new_path() {
                screen.cx.simulate_new_path_selection(|_| None);
                screen.cx.run_until_parked();
            }
            screen.check_keyboard();
        }
    }
}
