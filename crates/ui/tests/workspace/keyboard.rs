//! Lists, boxes and panels come and go, and many of them because of an answer that nobody waits for any more. After each step,
//! something on the screen must have the keyboard.

use crate::fake::{Fake, Repo, hunk, path, stamp};
use crate::screen::empty_folder;
use gpui::{ScrollDelta, ScrollEvent, point, px};
use proptest::prelude::*;
use protocol::{
    Base, ChangeKind, Completion, DebugRequest, Diagnostic, Event, Failure, FileEdits, FileMatches, FileStatus, Fix,
    FixKind, Frame, LanguageAsk, Location, Place, Response, Severity, Side, TestNews, TestOutcome, TestResult,
    TextEdit, Variable,
};
use text::{Match, Point};

const KEYS: [&str; 42] = [
    "ctrl-f",
    "ctrl-r",
    "f3",
    "alt-x",
    "alt-0",
    "ctrl-k",
    "ctrl-enter",
    "x",
    "(",
    ")",
    "backspace",
    "enter",
    "up",
    "down",
    "tab",
    "ctrl-alt-left",
    "f2",
    "ctrl-f1",
    "ctrl-q",
    "alt-enter",
    "ctrl-z",
    "ctrl-s",
    "alt-1",
    "alt-3",
    "alt-6",
    "alt-5",
    "alt-4",
    "alt-7",
    "alt-7",
    "f8",
    "ctrl-f2",
    "shift-f10",
    "shift-escape",
    "ctrl-tab",
    "ctrl-f4",
    "alt-insert",
    "pagedown",
    "ctrl-end",
    "home",
    "ctrl-e",
    "ctrl-g",
    "escape",
];

const PLACES: [&str; 45] = [
    "button:Close search",
    "button:Replace",
    "button:Replace all",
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
    "documentation",
    "choice:other:",
    "choice:b.py:91:",
    "new name",
    "button:Find uses",
    "button:Search again",
    "button:Back to the search",
    "button:Files",
    "button:Problems",
    "button:Debug panel",
    "button:Tests",
    "button:Run all tests",
    "test:test_a: failed",
    "button:New terminal",
    "button:Close bash",
    "button:Start again",
    "terminal behind:bash",
    "button:Step into",
    "button:Resume",
    "program:a.py",
    "button:Arguments of a.py…",
    "stack",
    "variables",
    "printout",
    "button:Go back",
    "button:Save all",
    "button:Discard",
    "button:Cancel",
    "button:Rename",
    "place of a problem",
    "hint:Work out an expression",
];

#[derive(Clone, Debug)]
enum Step {
    Press(&'static str),
    /// Clicks this, if it is there.
    Click(&'static str),
    /// Turns the wheel over the text.
    Scroll,
    /// The language server answers the next question. There are a few answers to each.
    Answer(usize),
    /// The debugged program starts if it can, and then this happens to it.
    Debug(Event),
    /// The same with tests.
    Test(Event),
    /// The debugger answers the next question.
    Tell,
    /// A tool finds a problem in this file, or takes it back.
    Report(&'static str, bool),
    /// All shells that were asked for start, or cannot.
    Shells(bool),
    /// The first shell ends.
    ShellEnds,
    /// The backend does its work with files.
    Work,
    /// Another program writes the file. A text without unsaved changes follows it.
    Write(&'static str),
    /// From now on, Git works or it does not.
    Git(bool),
    BackendDies,
}

fn debug_events() -> Vec<Event> {
    vec![
        Event::DebugStarted { pid: None },
        Event::Stopped { thread: 1, reason: "breakpoint".into() },
        Event::Stopped { thread: 2, reason: "it is wrong".into() },
        Event::Output { text: "a line\n".repeat(20) },
        Event::DebugEnded { exit: Some(1) },
    ]
}

fn test_events() -> Vec<Event> {
    let failed = TestResult {
        group: path("a.py"),
        name: "test_a".into(),
        name_repaired: false,
        is_suite: false,
        around: Vec::new(),
        outcome: TestOutcome::Failed,
        microseconds: 0,
        message: "wrong".into(),
        place: Some((path("a.py"), 90)),
    };
    vec![
        Event::DebugStarted { pid: None },
        Event::Tests(vec![TestNews::Found(1), TestNews::Result(failed)]),
        Event::DebugEnded { exit: Some(1) },
    ]
}

/// What a debugger says about a program that is always in two functions.
fn tell(request: &DebugRequest) -> Response {
    let variable = |name: &str, reference| Variable { name: name.into(), value: "1".into(), reference };
    let frame = |id, file| Frame { id, name: "main".into(), place: Some((path(file), 90)) };
    match request {
        DebugRequest::Stack { .. } => Response::Frames(vec![frame(1, "a.py"), frame(2, "b.py")]),
        DebugRequest::Scopes { .. } => Response::Variables(vec![variable("Locals", 1)]),
        DebugRequest::Variables { .. } => Response::Variables(vec![variable("x", 0), variable("y", 2)]),
        DebugRequest::Evaluate { .. } | DebugRequest::Value { .. } => Response::Variables(vec![variable("name", 3)]),
        _ => Response::Done,
    }
}

fn step() -> impl Strategy<Value = Step> {
    let file = || prop::sample::select(&["a.py", "b.py"][..]);
    prop_oneof![
        12 => prop::sample::select(&KEYS[..]).prop_map(Step::Press),
        6 => prop::sample::select(&["ctrl-space", "ctrl-b", "shift-f6", "alt-f7", "shift-f6 x enter", "ctrl-alt-l"][..]).prop_map(Step::Press),
        4 => Just(Step::Press("escape")),
        5 => prop::sample::select(&PLACES[..]).prop_map(Step::Click),
        2 => Just(Step::Scroll),
        8 => (0..4usize).prop_map(Step::Answer),
        2 => (file(), any::<bool>()).prop_map(|(file, is_there)| Step::Report(file, is_there)),
        6 => Just(Step::Work),
        4 => prop::sample::select(&[true, true, false][..]).prop_map(Step::Shells),
        2 => Just(Step::ShellEnds),
        4 => prop::sample::select(debug_events()).prop_map(Step::Debug),
        2 => prop::sample::select(test_events()).prop_map(Step::Test),
        10 => Just(Step::Tell),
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
        LanguageAsk::RustTests => Response::RustTests(Vec::new()),
        LanguageAsk::Definition => {
            Response::Locations([&[place("a.py"), place("b.py")][..], &[place("b.py")], &[]][which].to_vec())
        }
        LanguageAsk::Complete => {
            let one = |label: &str| Completion { label: label.into(), detail: None, edits: vec![edit(label)] };
            Response::Completions([vec![one("xx"), one("other")], vec![one("x")], vec![]][which].clone())
        }
        LanguageAsk::Uses => {
            let line = |name: &str| FileMatches {
                path: path(name),
                lines: vec![Match { start, end: start, text: "name".into(), cut: 0 }],
            };
            let files = [vec![line("a.py"), line("b.py")], vec![line("b.py")], vec![]][which].clone();
            Response::Uses { files, left_out: vec![], more: false, warning: None }
        }
        LanguageAsk::Hover => Response::Documentation([&"word ".repeat(300), "a", ""][which].into()),
        LanguageAsk::Format { .. } => Response::Edits([vec![edit("new")], vec![], vec![]][which].clone()),
        LanguageAsk::Fixes { .. } => {
            let files =
                vec![FileEdits { path: at.path.clone(), base: Base::Version(at.version), edits: vec![edit("new")] }];
            let fix = |title: &str| Fix { title: title.into(), kind: FixKind::Quick, files: files.clone() };
            Response::Fixes([vec![fix("one"), fix("two")], vec![fix("one")], vec![]][which].clone())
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
                Step::Debug(event) => {
                    screen.press("shift-f9").press("escape");
                    fake.say(event, &mut screen);
                }
                Step::Test(event) => {
                    screen.press("alt-shift-f10").press("escape");
                    fake.say(event, &mut screen);
                }
                Step::Tell => {
                    if let Some(request) = fake.debugging().first() {
                        fake.answer_debugging(Ok(tell(request)), &mut screen);
                    }
                }
                Step::Report(file, is_there) => {
                    let place = Point { line: 0, utf16: 0 };
                    let (message, source, code) = ("wrong".into(), "ty".into(), Some("a-rule".into()));
                    let found = Diagnostic { start: place, end: place, severity: Severity::Error, message, source, code };
                    let items = is_there.then_some(found).into_iter().collect();
                    fake.say(Event::Diagnostics { unchecked_types: None, tool: "ty".into(), path: path(file), version: Some(1), items }, &mut screen);
                }
                Step::Shells(can_start) => {
                    for id in fake.terminals() {
                        // An answer that was given already is not heard.
                        let failure = Err(Failure::Failed("no shell".into()));
                        fake.respond(id, if can_start { Ok(Response::TerminalStarted { shell: "bash".into(), left_out: None }) } else { failure });
                    }
                    screen.cx.run_until_parked();
                }
                Step::ShellEnds => {
                    if let Some(id) = fake.terminals().first() {
                        fake.say(Event::TerminalEnded { id: *id, code: Some(1), reason: String::new() }, &mut screen);
                    }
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
