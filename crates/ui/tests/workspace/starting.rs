//! Starting and stopping a program: which one it is, what is saved before, and what may keep it from starting.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use protocol::{DebugRequest, Event, Failure, Launch, Response};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const START: &str = "shift-f9";
const STOP: &str = "ctrl-f2";

/// Opens a window with these files in front, the last one before the others.
fn open(files: &[&str]) -> (Fake, Screen) {
    let all: Vec<_> = files.iter().map(|name| (*name, "one\ntwo\nthree\n")).collect();
    let fake = Fake::with_files(&all);
    let mut screen = fake.open(&empty_folder("starting"));
    for name in files {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
    }
    (fake, screen)
}

fn launch_of(name: &str, breakpoints: &[(&str, &[u32])]) -> DebugRequest {
    let breakpoints = breakpoints.iter().map(|(name, lines)| (path(name), lines.to_vec())).collect();
    DebugRequest::Launch(Launch { program: path(name), args: vec![], cwd: FOLDER.into(), breakpoints })
}

/// The program that was asked to start, and nothing else.
#[track_caller]
fn started(fake: &Fake) -> String {
    match fake.debugging().as_slice() {
        [DebugRequest::Launch(launch)] => launch.program.clone(),
        other => panic!("{other:?}"),
    }
}

/// Answers the file dialog of the system.
fn pick(screen: &mut Screen, file: Option<PathBuf>) {
    screen.cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories);
        file.map(|file| vec![file])
    });
    screen.cx.run_until_parked();
}

/// The program that was asked for runs.
fn runs(fake: &Fake, screen: &mut Screen) {
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::Done), screen);
    assert!(screen.sees("program is:Running"));
}

#[test]
fn it_starts_the_file_in_front_with_all_breakpoints() {
    let (fake, mut screen) = open(&["a.py", "b.py", "main.py"]);
    screen.press("ctrl-f8 alt-right down down ctrl-f8 ctrl-f4 alt-1 escape");
    fake.work(&mut screen);
    while !screen.sees("front:main.py") {
        screen.press("alt-right");
    }
    assert!(screen.sees("program:main.py"));
    screen.press(START);
    assert_eq!(fake.debugging(), [launch_of("main.py", &[("main.py", &[0]), ("a.py", &[2])])]);
    assert!(screen.sees("program is:Starting…"));
    runs(&fake, &mut screen);
    fake.say(Event::DebugEnded { exit: Some(3) }, &mut screen);
    assert!(screen.sees("program is:Ended with exit code 3"));
    screen.press(START);
    fake.say(Event::DebugStarted { pid: None }, &mut screen);
    fake.say(Event::DebugEnded { exit: None }, &mut screen);
    assert!(screen.sees("program is:Ended"));
}

#[test]
fn the_last_program_starts_again_until_the_user_starts_another() {
    let (fake, mut screen) = open(&["main.py", "util.js", "notes.txt"]);
    assert!(screen.sees("program:Choose a program"));
    screen.press("alt-left alt-left").press(START);
    assert_eq!(started(&fake), path("main.py"));
    screen.press(STOP);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);

    // Another file is in front, such as the one where it has stopped.
    screen.press("alt-right");
    assert!(screen.sees("program:main.py"));
    screen.click("button:Debug");
    assert_eq!(started(&fake), path("main.py"));
    screen.click("button:Stop");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);

    screen.click("program:main.py");
    assert!(screen.sees("question:What do you want to debug?") && screen.sees("button:Debug main.py"));
    screen.click("button:Cancel");
    assert_eq!(fake.debugging(), []);
    screen.click("program:main.py").click("button:Debug util.js");
    assert_eq!(started(&fake), path("util.js"));
    assert!(screen.sees("program:util.js"));
}

#[test]
fn if_nothing_in_front_can_run_it_asks_what_to_debug() {
    let (fake, mut screen) = open(&["notes.txt"]);
    screen.press(START);
    assert!(screen.sees("question:What do you want to debug?"));
    let program = path("other.py");
    screen.click("button:Choose a file…");
    pick(&mut screen, Some(program.clone().into()));
    assert_eq!(started(&fake), program);
}

#[test]
fn a_built_program_is_asked_for_once_and_can_be_changed() {
    let (fake, mut screen) = open(&["a.py", "main.rs"]);
    screen.press(START);
    pick(&mut screen, None);
    assert_eq!(fake.debugging(), [], "the dialog was cancelled");
    let choose = |screen: &mut Screen, name: &str| pick(screen, Some(path(name).into()));
    screen.press(START);
    choose(&mut screen, "target/one");
    assert_eq!(fake.debugging(), [launch_of("target/one", &[])]);
    let stop = |screen: &mut Screen| {
        screen.press(STOP);
        fake.answer_debugging(Ok(Response::Done), screen);
        fake.answer_debugging(Ok(Response::Done), screen);
    };
    stop(&mut screen);
    screen.press(START);
    assert_eq!(started(&fake), path("target/one"), "it is not asked again");
    stop(&mut screen);
    screen.click("program:one").click("button:Choose a file…");
    choose(&mut screen, "target/two");
    assert_eq!(started(&fake), path("target/two"));
    stop(&mut screen);

    // It is still known after another one.
    screen.press("alt-left").click("program:two").click("button:Debug a.py");
    assert_eq!(started(&fake), path("a.py"));
    stop(&mut screen);
    let built = format!("button:Debug {}", std::path::Path::new("target").join("two").display());
    screen.click("program:a.py").click(&built);
    assert_eq!(started(&fake), path("target/two"));
}

/// Real files, because only those have a time. The newer one is given, or neither.
fn built(name: &str, newer: Option<&str>) -> (Fake, Screen, PathBuf) {
    let folder = empty_folder("starting built");
    let (source, program) = (folder.join("main.rs"), folder.join(name));
    for file in [&source, &program] {
        fs::write(file, "one").unwrap();
    }
    let earlier = SystemTime::now() - Duration::from_secs(60);
    for file in [&source, &program].into_iter().filter(|file| newer.is_none_or(|newer| !file.ends_with(newer))) {
        fs::File::options().write(true).open(file).unwrap().set_modified(earlier).unwrap();
    }
    let fake = Fake::default();
    fake.state().disk = [(source.to_str().unwrap().to_owned(), "one".to_owned())].into();
    let mut screen = Screen::open(fake.connect(), &empty_folder("starting"), folder.to_str().unwrap());
    screen.click("button:Trust");
    fake.work(&mut screen);
    screen.double_click("tree:main.rs");
    fake.work(&mut screen);
    screen.press(START);
    pick(&mut screen, Some(program.clone()));
    (fake, screen, program)
}

#[test]
fn a_program_that_is_older_than_its_source_starts_only_if_the_user_wants_it() {
    let (fake, mut screen, program) = built("old", Some("main.rs"));
    let question = "question:old is older than main.rs.";
    assert!(screen.sees(question));
    screen.click("button:Cancel");
    assert_eq!(fake.debugging(), []);
    assert!(screen.sees("program is:Not started"));
    screen.press(START);
    assert!(screen.sees(question));
    screen.click("button:Start anyway");
    assert_eq!(started(&fake), program.to_str().unwrap());
    runs(&fake, &mut screen);
}

#[test]
fn a_program_that_is_not_older_than_its_source_starts_at_once() {
    for newer in [Some("new"), None] {
        let (fake, mut screen, program) = built("new", newer);
        assert_eq!(started(&fake), program.to_str().unwrap());
        runs(&fake, &mut screen);
    }
}

#[test]
fn only_what_is_unsaved_is_saved_before_the_start() {
    let (fake, mut screen) = open(&["a.py", "b.py"]);
    screen.type_text("x").press(START);
    let saved: Vec<_> = fake.saves().into_iter().map(|(snapshot, _)| snapshot.path).collect();
    assert_eq!(saved, [path("b.py")]);
}

#[test]
fn unsaved_text_is_saved_before_the_start() {
    let (fake, mut screen) = open(&["a.py", "b.py"]);
    screen.type_text("x").press("alt-left").type_text("y");
    screen.press("alt-insert").type_text("no part of the program");
    screen.press("alt-right").press(START);
    assert!(!screen.cx.did_prompt_for_new_path(), "nobody asked to save the new document");
    assert_eq!(fake.debugging(), [], "the debugger would read the old text");
    // What is typed now is not saved, and does not hold up the start.
    screen.type_text("z");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.py").unwrap(), "yone\ntwo\nthree\n");
    assert_eq!(fake.read("b.py").unwrap(), "xone\ntwo\nthree\n");
    assert_eq!(started(&fake), path("a.py"));
}

#[test]
fn nothing_starts_if_a_text_cannot_be_saved() {
    let (fake, mut screen) = open(&["a.py", "b.py"]);
    screen.type_text("x").press("alt-left");
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.press(START);
    fake.work(&mut screen);
    assert!(screen.sees("notice:b.py was not saved: the disk is full"));
    assert!(screen.sees("notice:a.py was not started, because b.py is not saved"));
    assert!(screen.sees("program is:Not started"));

    // Another program has written it. Once that is known, the start does not even try.
    fake.state().save_failure = None;
    fake.write("b.py", Some("theirs"));
    for round in 0..2 {
        while screen.sees("button:Dismiss") {
            screen.click("button:Dismiss");
        }
        screen.press(START);
        fake.work(&mut screen);
        assert!(screen.sees("notice:a.py was not started, because b.py is not saved"), "{round}");
    }
    assert_eq!(fake.debugging(), []);
    assert_eq!(fake.read("b.py").unwrap(), "theirs");
}

#[test]
fn closing_the_tab_ends_the_wait_for_its_save() {
    let (fake, mut screen) = open(&["a.py", "b.py"]);
    screen.type_text("x").press("alt-left").press(START).press("alt-right").type_text("y");
    screen.press("ctrl-f4").click("button:Discard");
    assert_eq!(started(&fake), path("a.py"));
}

#[test]
fn a_folder_without_trust_starts_nothing() {
    let fake = Fake::with_files(&[("main.py", "one\n")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("starting"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:main.py");
    fake.work(&mut screen);
    screen.press("ctrl-f8");
    assert_eq!(screen.breakpoints(), [0], "breakpoints start nothing");
    for how in ["key", "button", "name"] {
        match how {
            "key" => screen.press(START),
            "button" => screen.click("button:Debug"),
            _ => screen.click("program:main.py"),
        };
        assert!(screen.sees("question:Do you trust the files in this folder?"), "{how}");
        screen.click("button:Do not trust");
    }
    screen.press(STOP);
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), []);
    screen.press(START).click("button:Trust");
    assert_eq!(fake.debugging(), [], "the answer was about trust, not about the start");
    screen.press(START);
    assert_eq!(started(&fake), path("main.py"));
}

#[test]
fn the_reason_why_it_did_not_start_is_shown_whole() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.press(START);
    let hint = "python3 was not found on PATH. Get it from the shop.\nThen try again.";
    fake.answer_debugging(Err(Failure::Unsupported(hint.into())), &mut screen);
    assert!(screen.sees(&format!("notice:main.py was not started: {hint}")));
    assert!(screen.sees("program is:Not started"));
    // It can also have run for a moment.
    screen.press(START);
    fake.say(Event::DebugStarted { pid: None }, &mut screen);
    fake.say(Event::DebugEnded { exit: None }, &mut screen);
    fake.answer_debugging(Err(Failure::Failed("no main function".into())), &mut screen);
    assert!(screen.sees("notice:main.py was not started: no main function"));
}

#[test]
fn stop_works_at_once_in_every_state() {
    let (fake, mut screen) = open(&["main.py"]);
    // While the text is being saved, the debugger knows nothing yet.
    screen.type_text("x").press(START).press(STOP);
    assert!(screen.sees("program is:Stopped"));
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), []);

    // While it starts. Then the answers of both arrive, and it is not started again.
    screen.press(START).press(STOP);
    assert!(screen.sees("program is:Stopped"));
    assert_eq!(fake.debugging(), [launch_of("main.py", &[]), DebugRequest::Stop]);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    assert!(screen.sees("program is:Stopped"));
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    fake.answer_debugging(Err(Failure::Failed("the program was stopped".into())), &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("program is:Stopped") && !screen.sees("button:Dismiss"));

    screen.press(START);
    runs(&fake, &mut screen);
    screen.press_exactly(if cfg!(target_os = "macos") { "cmd-f2" } else { "ctrl-2" });
    assert!(screen.sees("program is:Stopped"));
    assert_eq!(fake.debugging(), [DebugRequest::Stop]);
    // Again it does nothing.
    screen.press(STOP);
    assert_eq!(fake.debugging(), [DebugRequest::Stop]);
}

#[test]
fn only_one_program_runs_and_the_user_can_start_it_again() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.press(START);
    runs(&fake, &mut screen);
    screen.press(START);
    assert!(screen.sees("question:main.py is still being debugged."));
    screen.click("button:Cancel");
    assert_eq!(fake.debugging(), []);
    assert!(screen.sees("program is:Running"));

    screen.press(START).click("button:Stop and start again");
    assert_eq!(fake.debugging(), [DebugRequest::Stop, launch_of("main.py", &[])]);
    // What the old one still says is not about the new one.
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    assert!(screen.sees("program is:Starting…"));
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    runs(&fake, &mut screen);
}

#[test]
fn the_answer_to_an_earlier_start_says_nothing_about_now() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.press(START);
    fake.say(Event::DebugStarted { pid: Some(1) }, &mut screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    screen.press(START);
    fake.answer_debugging(Err(Failure::Failed("it is gone".into())), &mut screen);
    assert!(screen.sees("program is:Starting…") && !screen.sees("button:Dismiss"));
}

/// Start, stop and start, before the backend has said anything about the first one.
#[test]
fn news_of_an_earlier_start_are_not_taken_for_those_of_the_next() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.press(START).press(STOP).press(START);
    fake.say(Event::DebugStarted { pid: Some(1) }, &mut screen);
    assert!(screen.sees("program is:Starting…"));
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    fake.answer_debugging(Err(Failure::Failed("the program was stopped".into())), &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("program is:Starting…") && !screen.sees("button:Dismiss"));
    runs(&fake, &mut screen);
}

#[test]
fn breakpoints_reach_a_running_program_and_say_where_the_debugger_put_them() {
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press("ctrl-f8");
    assert_eq!(fake.debugging(), [], "nobody is there to tell");
    screen.press(START);
    let lines = |lines: &[Option<u32>]| Event::Breakpoints { path: path("main.py"), lines: lines.to_vec() };
    fake.say(lines(&[None]), &mut screen);
    let refused = "breakpoint:The debugger has found no code for this breakpoint";
    assert!(screen.sees(refused), "it may still find it when the program has loaded more");
    screen.press("down");
    assert!(!screen.sees(refused), "the caret is elsewhere");
    fake.say(lines(&[Some(1)]), &mut screen);
    assert!(!screen.sees(refused));
    assert_eq!(screen.breakpoints(), [1], "the first line with code");
    runs(&fake, &mut screen);

    screen.press("down ctrl-f8");
    let sent = |lines: &[u32]| DebugRequest::Breakpoints { path: path("main.py"), lines: lines.to_vec() };
    assert_eq!(fake.debugging(), [sent(&[1, 2])]);
    screen.press("ctrl-f8 ctrl-home ctrl-f8");
    assert_eq!(fake.debugging(), [sent(&[1, 2]), sent(&[1]), sent(&[1, 0])]);
    // This answers the first of three. It has as many lines as the last, but means others.
    fake.say(lines(&[None, None]), &mut screen);
    assert!(!screen.sees(refused));
    for _ in 0..3 {
        fake.answer_debugging(Ok(Response::Done), &mut screen);
    }
    fake.say(lines(&[Some(1), None]), &mut screen);
    assert!(screen.sees(refused));

    // Once the text was changed, the debugger counts other lines than the user sees.
    screen.press("ctrl-end").type_text("x");
    fake.say(lines(&[Some(2), Some(0)]), &mut screen);
    assert_eq!(screen.breakpoints(), [1, 0]);
    screen.press("ctrl-home");
    assert!(!screen.sees(refused));
    fake.say(lines(&[None, None]), &mut screen);
    screen.press(STOP);
    assert!(!screen.sees(refused), "without a program, nobody knows");
    fake.say(lines(&[None, None]), &mut screen);
    assert!(!screen.sees(refused), "this is about the program that was stopped");
}

/// The debugger reads the file as it is now, not as it was in the tab.
#[test]
fn breakpoints_of_a_closed_file_go_along_with_what_others_do_to_it() {
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press("alt-left ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    fake.write("other.py", Some(&format!("new\n{}", fake.read("other.py").unwrap())));
    fake.work(&mut screen);
    screen.press(START);
    assert_eq!(fake.debugging(), [launch_of("main.py", &[("other.py", &[1])])]);
}

#[test]
fn breakpoints_of_a_closed_file_are_placed_too() {
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press("alt-left ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    screen.press(START);
    let lines = |lines: &[Option<u32>]| Event::Breakpoints { path: path("other.py"), lines: lines.to_vec() };
    fake.say(lines(&[Some(2)]), &mut screen);
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    assert_eq!(screen.breakpoints(), [2]);
    screen.press("ctrl-f4");
    fake.work(&mut screen);
    fake.say(lines(&[None]), &mut screen);
    fake.say(lines(&[Some(4)]), &mut screen); // One more than it has.
    fake.say(lines(&[None]), &mut screen);
    screen.press(STOP).double_click("tree:other.py");
    fake.work(&mut screen);
    screen.press("down down");
    assert_eq!(screen.breakpoints(), [2]);
    assert!(!screen.sees("breakpoint:The debugger has found no code for this breakpoint"));
}

#[test]
fn the_end_of_the_backend_ends_the_program_in_every_state() {
    let (fake, mut screen) = open(&["main.py"]);
    let gone = "program is:The backend ended, and the program with it";
    screen.type_text("x").press(START);
    fake.end(&mut screen);
    assert!(screen.sees(gone));
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [], "it was saved again, but not started again");

    screen.press(START);
    assert_eq!(started(&fake), path("main.py"));
    fake.end(&mut screen);
    assert!(screen.sees("notice:main.py was not started: the backend ended"));
    fake.work(&mut screen);

    screen.press(START);
    runs(&fake, &mut screen);
    fake.end(&mut screen);
    assert!(screen.sees(gone));
    fake.work(&mut screen);
    screen.press(START);
    runs(&fake, &mut screen);
}

#[test]
fn without_a_backend_nothing_starts() {
    let (fake, mut screen) = open(&["main.py"]);
    fake.state().cannot_start = true;
    fake.end(&mut screen);
    screen.press(START);
    assert!(screen.sees("notice:main.py was not started: the backend ended"));
}

#[test]
fn another_folder_ends_the_program_and_forgets_it() {
    let (fake, mut screen) = open(&["main.py", "notes.txt"]);
    screen.press("alt-left").press(START);
    runs(&fake, &mut screen);
    screen.press("alt-right");
    screen.open_folder(path("src"));
    screen.click("button:Trust");
    assert!(screen.sees("program is:") && screen.sees("program:Choose a program"));
}

#[test]
fn without_a_folder_nothing_can_be_started() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("starting"));
    screen.press(START);
    assert!(!screen.sees("folder:") && !screen.sees("question:What do you want to debug?"));
    let (_fake, mut screen) = open(&["main.py"]);
    assert!(screen.sees("folder:project"));
}

/// Everything stays in the window, however little room there is.
#[test]
fn the_buttons_fit_into_the_smallest_window() {
    let long = format!("{}.py", "name".repeat(30));
    let (fake, mut screen) = open(&[&long]);
    screen.press(START);
    fake.answer_debugging(Err(Failure::Failed("no".into())), &mut screen);
    screen.cx.simulate_resize(ui::LEAST_SIZE);
    let program: &str = format!("button:What to debug: {long}").leak();
    for name in ["button:Debug", "button:Stop", program, "folder:project"] {
        let place = screen.cx.debug_bounds(name).unwrap();
        assert!(place.left() >= gpui::px(0.0) && place.right() <= ui::LEAST_SIZE.width, "{name}: {place:?}");
    }
}
