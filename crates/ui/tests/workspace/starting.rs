//! Starting and stopping a program: which one it is, what is saved before, and what may keep it from starting.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use protocol::{DebugRequest, Event, Failure, Launch, Response, TestRunner, TestScope};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const START: &str = "shift-f9";
const RUN: &str = "shift-f10";
const STOP: &str = "ctrl-f2";

/// What the status line says about a breakpoint.
pub const REFUSED: &str = "breakpoint:The debugger has no place for this breakpoint yet";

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
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [launch_of("main.py", &[("main.py", &[0]), ("a.py", &[2])])]);
    assert!(screen.sees("program is:Starting…"));
    runs(&fake, &mut screen);
    fake.say(Event::DebugEnded { exit: Some(3) }, &mut screen);
    assert!(screen.sees("program is:Ended with exit code 3"));
    screen.press(START);
    fake.work(&mut screen);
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
    assert!(screen.sees("question:Which program do you want to start next?") && screen.sees("button:main.py"));
    screen.click("button:Cancel");
    assert_eq!(fake.debugging(), []);
    screen.click("program:main.py").click("button:util.js");
    assert!(screen.sees("program:util.js") && fake.debugging().is_empty());
    screen.press(START);
    assert_eq!(started(&fake), path("util.js"));
}

#[track_caller]
fn ran(fake: &Fake, screen: &mut Screen, name: &str) {
    assert_eq!(started(fake), path(name));
    runs(fake, screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, screen);
}

#[test]
fn renaming_the_last_script_changes_what_starts_again() {
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press(START);
    ran(&fake, &mut screen, "main.py");
    screen.press("alt-left").click("tree:main.py").press("shift-f6").type_text("taken").press("enter");
    fake.write("taken.py", Some("another program"));
    fake.work(&mut screen);
    assert!(screen.sees("program:main.py"));
    screen.press("escape").click("tree:main.py").press("shift-f6").type_text("renamed").press("enter");
    fake.work(&mut screen);
    screen.press(START);
    assert_eq!(started(&fake), path("renamed.py"));
}

#[test]
fn starting_a_closed_script_waits_for_its_pending_rename() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.press(START);
    ran(&fake, &mut screen, "main.py");
    screen.click("close:main.py").click("tree:main.py").press("shift-f6").type_text("renamed").press("enter");
    screen.press(START);
    assert!(fake.debugging().is_empty());
    fake.work(&mut screen);
    assert_eq!(started(&fake), path("renamed.py"));
}

#[test]
fn the_program_chosen_from_a_question_follows_a_rename_too() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.click("tree:main.py").press("shift-f6").type_text("renamed").press("enter");
    screen.click("program:main.py");
    fake.work(&mut screen);
    screen.click("button:main.py");
    assert!(screen.sees("program:renamed.py"));
    screen.press(START);
    fake.work(&mut screen);
    assert_eq!(started(&fake), path("renamed.py"));
}

#[test]
fn a_file_dialog_answer_keeps_the_program_behind_an_open_question() {
    let (fake, mut screen) = open(&["main.py", "main.rs"]);
    screen.press(START).press("alt-left").click("program:main.py");
    pick(&mut screen, Some(path("tool").into()));
    assert_eq!(started(&fake), path("tool"));
    runs(&fake, &mut screen);
    screen.click("button:main.py").press(START).click("button:Stop and start again");
    assert_eq!(fake.debugging(), [DebugRequest::Stop, launch_of("main.py", &[])]);
}

#[test]
fn escape_in_the_question_opens_no_file_dialog() {
    let (_, mut screen) = open(&["main.py"]);
    screen.click("program:main.py").press("escape");
    assert!(!screen.cx.did_prompt_for_paths() && screen.sees("program:main.py"));
}

#[test]
fn a_rename_that_finishes_during_the_restart_question_changes_what_starts() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.press(START);
    assert_eq!(started(&fake), path("main.py"));
    runs(&fake, &mut screen);
    screen.click("tree:main.py").press("shift-f6").type_text("renamed").press("enter").press(START);
    fake.work(&mut screen);
    screen.click("button:Stop and start again");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [DebugRequest::Stop, launch_of("renamed.py", &[])]);
}

#[test]
fn a_rename_can_start_while_the_built_programs_time_is_being_checked() {
    let (fake, mut screen) = open(&["tool", "main.rs"]);
    screen.press(START);
    pick(&mut screen, Some(path("tool").into()));
    ran(&fake, &mut screen, "tool");
    screen.click("tree:tool").press("shift-f6").type_text("renamed");
    for key in [START, "enter"] {
        let key = gpui::Keystroke::parse(crate::screen::on_this_system(key).leak()).unwrap();
        screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
    }
    screen.cx.run_until_parked();
    assert_eq!(fake.debugging(), []);
    fake.work(&mut screen);
    assert_eq!(started(&fake), path("renamed"));
}

#[test]
fn renaming_a_folder_changes_the_built_program_in_the_chooser() {
    let fake = Fake::with_files(&[("bin/tool", ""), ("bin.py", "")]);
    let mut screen = fake.open(&empty_folder("starting"));
    screen.double_click("tree:bin.py");
    fake.work(&mut screen);
    screen.click("program:bin.py").click("button:Choose a file…");
    pick(&mut screen, Some(path("bin/tool").into()));
    screen.press(START);
    ran(&fake, &mut screen, "bin/tool");
    screen.click("program:tool").click("button:bin.py").press(START);
    ran(&fake, &mut screen, "bin.py");
    screen.press("ctrl-f4");
    fake.work(&mut screen);
    assert!(screen.texts().is_empty(), "the last program cannot come from the front tab");

    screen.click("tree:bin").press("shift-f6").type_text("out").press("enter");
    // The fake moves only a single entry. Give it the folder and move the contents with it.
    fake.write("bin", Some(""));
    fake.take_messages();
    assert!(fake.do_file_work());
    fake.write("out", None);
    fake.write("bin/tool", None);
    fake.write("out/tool", Some(""));
    fake.work(&mut screen);

    let built = format!("button:{}", std::path::Path::new("out").join("tool").display());
    screen.click("program:bin.py").click(&built).press(START);
    assert_eq!(started(&fake), path("out/tool"));
}

#[test]
fn if_nothing_in_front_can_run_it_asks_what_to_debug() {
    for front in ["notes.txt", "page.tsx"] {
        let (fake, mut screen) = open(&[front]);
        screen.press(START);
        assert!(screen.sees("question:What do you want to debug?"));
        let program = path("other.ts");
        screen.click("button:Choose a file…");
        pick(&mut screen, Some(program.clone().into()));
        assert_eq!(started(&fake), program);
    }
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
    screen.press(START);
    assert_eq!(started(&fake), path("target/two"));
    stop(&mut screen);

    // It is still known after another one.
    screen.press("alt-left").click("program:two").click("button:a.py").press(START);
    assert_eq!(started(&fake), path("a.py"));
    stop(&mut screen);
    let built = format!("button:{}", std::path::Path::new("target").join("two").display());
    screen.click("program:a.py").click(&built).press(START);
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
    assert!(screen.press(RUN).sees(question));
    screen.click("button:Start anyway");
    let plain = DebugRequest::Run { program: program.to_str().unwrap().to_owned(), args: vec![] };
    assert_eq!(fake.debugging(), [plain]);
    fake.answer_debugging(Err(Failure::Failed("no".into())), &mut screen);
    screen.press("alt-shift-f10").click("button:Rust: cargo test");
    assert_eq!(
        fake.debugging(),
        [DebugRequest::RunTests(TestRunner::Cargo, TestScope::All)],
        "tests do not need the program"
    );
    fake.answer_debugging(Err(Failure::Failed("no".into())), &mut screen);
    // Draw before the timestamp check finishes. The Tests panel still describes the last test run.
    let key = gpui::Keystroke::parse(crate::screen::on_this_system(START).leak()).unwrap();
    screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
    screen.cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(screen.sees("program is:Starting…") && screen.sees("why:Not started"));
    screen.cx.run_until_parked();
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

/// The file still has the old text.
#[test]
fn nothing_starts_while_another_place_is_chosen_for_a_text() {
    let (fake, mut screen) = open(&["a.py", "b.py"]);
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("x").press("ctrl-s");
    fake.work(&mut screen);
    fake.state().save_failure = None;
    screen.click("button:Save as").press("alt-left").press(START);
    fake.work(&mut screen);
    assert!(screen.sees("notice:a.py was not started, because b.py is not saved"));
    assert_eq!(fake.debugging(), []);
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
        assert!(screen.sees("question:Do you trust this folder?"), "{how}");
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
    assert!(screen.sees("program is:Stopping…"));
    assert_eq!(fake.debugging(), [launch_of("main.py", &[]), DebugRequest::Stop]);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    assert!(screen.sees("program is:Stopping…"));
    fake.say(Event::DebugEnded { exit: Some(1) }, &mut screen);
    fake.answer_debugging(Err(Failure::Failed("the program was stopped".into())), &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(screen.sees("program is:Stopped") && !screen.sees("button:Dismiss"));

    screen.press(START);
    runs(&fake, &mut screen);
    screen.press_exactly(if cfg!(target_os = "macos") { "cmd-f2" } else { "ctrl-2" });
    assert!(screen.sees("program is:Stopping…"));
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
    let refused = REFUSED;
    assert!(screen.sees(refused), "it may still find it when the program has loaded more");
    screen.press("down");
    assert!(!screen.sees(refused), "the caret is elsewhere");
    fake.say(lines(&[Some(4)]), &mut screen);
    assert_eq!(screen.breakpoints(), [0], "the text ends one line before that");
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
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(!screen.sees(refused));
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    // The debugger may change its mind about an older list at any time. Only what comes last before the last answer counts.
    fake.say(lines(&[None, None]), &mut screen);
    assert!(!screen.sees(refused));
    fake.say(lines(&[Some(1), Some(0)]), &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(!screen.sees(refused));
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

/// Undo can bring back a breakpoint whose line was deleted, and moves those that were set in between.
#[test]
fn after_undo_the_debugger_has_the_breakpoints_that_are_shown() {
    let sent = |name: &str, lines: &[u32]| DebugRequest::Breakpoints { path: path(name), lines: lines.to_vec() };
    let placed = |name: &str, lines: &[u32]| Event::Breakpoints {
        path: path(name),
        lines: lines.iter().copied().map(Some).collect(),
    };
    let (fake, mut screen) = open(&["main.py"]);
    screen.press("ctrl-f8 down ctrl-f8").press(START);
    runs(&fake, &mut screen);
    let done = |count, screen: &mut Screen| (0..count).for_each(|_| fake.answer_debugging(Ok(Response::Done), screen));
    screen.press("ctrl-y ctrl-f8");
    assert_eq!(fake.debugging(), [sent("main.py", &[0, 1])]);
    done(1, &mut screen);
    screen.press("x ctrl-z");
    assert_eq!(fake.debugging(), [], "this is not yet the text that the program was started with");
    screen.press("ctrl-z");
    assert_eq!((screen.breakpoints(), fake.debugging()), (vec![0, 1, 2], vec![sent("main.py", &[0, 1, 2])]));
    fake.say(placed("main.py", &[0, 1, 2]), &mut screen);
    done(1, &mut screen);

    // The debugger has found another place while its lines were not those on the screen.
    screen.press("ctrl-home ctrl-f8 down ctrl-f8 up");
    done(2, &mut screen);
    screen.press("enter");
    fake.say(placed("main.py", &[1]), &mut screen);
    assert_eq!(screen.breakpoints(), [3]);
    screen.press("ctrl-z");
    assert_eq!((screen.breakpoints(), fake.debugging()), (vec![2], vec![sent("main.py", &[2])]));
    fake.say(placed("main.py", &[1]), &mut screen);
    done(1, &mut screen);
    assert_eq!(screen.breakpoints(), [1]);

    // What it says while the line is gone counts when the line is back.
    for (line, is_refused) in [(None, true), (Some(1), false)] {
        let news = Event::Breakpoints { path: path("main.py"), lines: vec![line] };
        screen.press("ctrl-home down ctrl-y");
        assert!(screen.breakpoints().is_empty());
        fake.say(news.clone(), &mut screen);
        screen.press("ctrl-z");
        assert_eq!(fake.debugging(), [sent("main.py", &[1])]);
        fake.say(news, &mut screen);
        done(1, &mut screen);
        assert_eq!((screen.breakpoints(), screen.sees(REFUSED)), (vec![1], is_refused));
    }

    // Without a program, there is nobody to tell.
    screen.press("enter").press(STOP);
    done(1, &mut screen);
    screen.press("ctrl-f8 ctrl-z");
    assert_eq!(fake.debugging(), []);
}

/// Then the file still has the lines of the start.
#[test]
fn a_tab_that_is_closed_without_saving_puts_its_breakpoints_right() {
    let sent = |lines: &[u32]| DebugRequest::Breakpoints { path: path("other.py"), lines: lines.to_vec() };
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press(START);
    runs(&fake, &mut screen);
    screen.press("alt-left enter ctrl-f8");
    assert_eq!(fake.debugging(), [sent(&[1])]);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    screen.press("ctrl-f4").click("button:Discard");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [sent(&[0])]);
    fake.answer_debugging(Ok(Response::Done), &mut screen);

    // The only one went away with its line, and Undo with the tab.
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    screen.press("ctrl-home ctrl-y ctrl-f4").click("button:Discard");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [sent(&[])]);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    assert!(screen.breakpoints().is_empty());

    // Another text than at the start has other lines.
    screen.press("ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    for _ in 0..2 {
        fake.answer_debugging(Ok(Response::Done), &mut screen);
    }
    fake.write("other.py", Some("new\none\ntwo\nthree\n"));
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), []);

    // Without a program, there is nobody to tell.
    fake.write("other.py", Some("one\ntwo\nthree\n"));
    fake.work(&mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    screen.press(STOP);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    screen.press("ctrl-f4");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), []);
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
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [launch_of("main.py", &[("other.py", &[1])])]);
}

#[test]
fn breakpoints_of_a_closed_file_are_placed_too() {
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press("alt-left ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    screen.press(START);
    fake.work(&mut screen);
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
    assert!(!screen.sees(REFUSED));
}

/// Line 2 was marked, and is line 3 only in the text that was not saved.
#[test]
fn it_waits_until_files_with_breakpoints_are_read() {
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press("alt-left down ctrl-f8 up enter ctrl-f4").click("button:Discard").press(START);
    assert_eq!(fake.debugging(), []);
    assert!(screen.sees("program is:Starting…"));
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [launch_of("main.py", &[("other.py", &[1])])]);

    // A file that is gone keeps nobody waiting. The same with one that has a tab.
    screen.press(STOP);
    fake.write("other.py", None);
    fake.write("main.py", Some("new\none\n"));
    fake.look_for_changes();
    while fake.tell(false) {}
    screen.cx.run_until_parked();
    screen.press("ctrl-f8").press(START);
    let before = fake.debugging().len();
    fake.work(&mut screen);
    let asked = fake.debugging();
    assert_eq!(asked[before..], [launch_of("main.py", &[("main.py", &[1]), ("other.py", &[1])])]);

    // The only file is one with a tab.
    let (fake, mut screen) = open(&["main.py"]);
    screen.press("ctrl-f8");
    fake.write("main.py", Some("new\none\n"));
    fake.look_for_changes();
    while fake.tell(false) {}
    screen.cx.run_until_parked();
    screen.press(START);
    assert_eq!(fake.debugging(), []);
    fake.work(&mut screen);
    assert_eq!(fake.debugging()[0], launch_of("main.py", &[("main.py", &[1])]));
}

/// The debugger counts the lines of the file as it was at the start.
#[test]
fn breakpoints_of_a_closed_file_are_not_placed_after_a_change() {
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press("alt-left down ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    screen.press(START);
    fake.work(&mut screen);
    fake.write("other.py", Some("new\none\ntwo\nthree\n"));
    fake.work(&mut screen);
    fake.say(Event::Breakpoints { path: path("other.py"), lines: vec![Some(1)] }, &mut screen);
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    assert_eq!(screen.breakpoints(), [2]);
}

#[test]
fn news_about_the_breakpoints_of_an_earlier_program_change_nothing() {
    let (fake, mut screen) = open(&["main.py"]);
    let lines = |lines: &[Option<u32>]| Event::Breakpoints { path: path("main.py"), lines: lines.to_vec() };
    screen.press("ctrl-f8").press(START);
    runs(&fake, &mut screen);
    screen.press("ctrl-f8 down ctrl-f8").press(STOP).press(START);
    fake.work(&mut screen);
    fake.say(lines(&[Some(2)]), &mut screen);
    assert_eq!(screen.breakpoints(), [1]);
    for _ in 0..2 {
        fake.answer_debugging(Err(Failure::Failed("the program was stopped".into())), &mut screen);
    }
    fake.say(lines(&[None]), &mut screen);
    assert!(!screen.sees(REFUSED) && !screen.sees("button:Dismiss"));
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.say(lines(&[Some(2)]), &mut screen);
    assert_eq!(screen.breakpoints(), [2], "this is about the new one");

    // The first one was stopped before it ran.
    let (fake, mut screen) = open(&["main.py"]);
    screen.press("ctrl-f8").press(START).press(STOP).press("ctrl-f8 down ctrl-f8").press(START);
    fake.say(lines(&[Some(2)]), &mut screen);
    assert_eq!(screen.breakpoints(), [1]);
}

#[test]
fn the_user_hears_that_breakpoints_could_not_be_changed() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.press(START);
    runs(&fake, &mut screen);
    screen.press("ctrl-f8 down ctrl-f8");
    let failure = || Err(Failure::Failed("no".into()));
    fake.answer_debugging(failure(), &mut screen);
    assert!(!screen.sees("button:Dismiss"), "the second list has all of them");
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    assert!(!screen.sees("button:Dismiss") && !screen.sees(REFUSED));
    screen.press("down ctrl-f8");
    fake.answer_debugging(failure(), &mut screen);
    assert!(screen.sees("notice:The breakpoints of main.py were not changed: no") && screen.sees(REFUSED));
    // It still has an older list, and what it says about that one means others.
    let lines =
        |lines: &[u32]| Event::Breakpoints { path: path("main.py"), lines: lines.iter().copied().map(Some).collect() };
    fake.say(lines(&[1, 1, 1]), &mut screen);
    assert!(screen.breakpoints() == [0, 1, 2] && screen.sees(REFUSED));
    // Until it takes a new one.
    screen.press("ctrl-f8 ctrl-f8");
    fake.say(lines(&[0, 1, 2]), &mut screen);
    for _ in 0..2 {
        fake.answer_debugging(Ok(Response::Done), &mut screen);
    }
    assert!(!screen.sees(REFUSED));
    fake.say(Event::Breakpoints { path: path("main.py"), lines: vec![Some(0), Some(1), None] }, &mut screen);
    assert!(screen.sees(REFUSED));

    // Its line is gone when the program ends. But Undo brings it back.
    screen.press("ctrl-y").press(STOP).press("ctrl-z");
    assert!(screen.breakpoints() == [0, 1, 2] && !screen.sees(REFUSED));
}

#[test]
fn a_breakpoint_that_was_not_changed_says_so_wherever_it_is_now() {
    let failure = || Err(Failure::Failed("no".into()));
    let (fake, mut screen) = open(&["other.py", "main.py"]);
    screen.press(START);
    runs(&fake, &mut screen);
    screen.press("alt-left ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    for _ in 0..2 {
        fake.answer_debugging(failure(), &mut screen); // It got the list once more when the tab was closed.
    }
    screen.double_click("tree:other.py");
    fake.work(&mut screen);
    assert!(screen.sees(REFUSED), "its tab was closed");

    // It went away with its line, and one that the user has removed stays away.
    screen.press("down ctrl-f8 down ctrl-f8 ctrl-y up ctrl-f8 down");
    for _ in 0..2 {
        fake.answer_debugging(Ok(Response::Done), &mut screen);
    }
    fake.answer_debugging(failure(), &mut screen);
    screen.press("ctrl-z");
    assert!(screen.breakpoints() == [0, 2] && screen.sees(REFUSED));
    screen.press(STOP);
    assert!(screen.breakpoints() == [0, 2] && !screen.sees(REFUSED));
}

/// Whatever comes late, it must not bring the program back.
#[test]
fn news_after_the_end_of_a_program_change_nothing() {
    let (fake, mut screen) = open(&["main.py"]);
    let failure = || Err(Failure::Failed("it is gone".into()));
    screen.press(START);
    runs(&fake, &mut screen);
    screen.press("ctrl-f8");
    fake.say(Event::DebugEnded { exit: None }, &mut screen);
    fake.say(Event::Breakpoints { path: path("main.py"), lines: vec![None] }, &mut screen);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(failure(), &mut screen);
    assert!(screen.sees("program is:Ended") && !screen.sees(REFUSED) && !screen.sees("button:Dismiss"));

    // The answer about a list of the first program comes when the second one has got a list too.
    screen.press(START);
    runs(&fake, &mut screen);
    screen.press("ctrl-f8").press(STOP).press(START);
    fake.say(Event::DebugStarted { pid: Some(8) }, &mut screen);
    screen.press("ctrl-f8");
    fake.answer_debugging(failure(), &mut screen);
    assert!(!screen.sees("button:Dismiss") && !screen.sees(REFUSED));
}

/// What the panel says about files with another text than at the start.
const CHANGED: &str = "note:Changed since the start, so lines may be wrong: ";

#[test]
fn what_is_typed_during_the_start_is_not_in_the_program() {
    let (fake, mut screen) = open(&["main.py"]);
    screen.type_text("x").press(START).press("enter");
    fake.work(&mut screen);
    assert_eq!(started(&fake), path("main.py"));
    assert!(screen.sees(&format!("{CHANGED}main.py")));
    screen.press("ctrl-z").shows("xone\ntwo\nthree\n");
    assert!(!screen.sees(&format!("{CHANGED}main.py")), "the program has this text");

    // Undo can have made the text that is saved, too.
    screen.press(STOP);
    fake.work(&mut screen);
    screen.type_text("y").press("right left").type_text("z").press("ctrl-z").press(START).press("enter");
    fake.work(&mut screen);
    assert!(screen.sees(&format!("{CHANGED}main.py")));
    screen.press("ctrl-z").shows("xyone\ntwo\nthree\n");
    assert!(!screen.sees(&format!("{CHANGED}main.py")), "the program has this text");
}

#[test]
fn a_file_that_is_opened_again_may_have_changed_since_the_start() {
    let (fake, mut screen) = open(&["closed.py", "other.py", "main.py"]);
    let note = |name: &str| format!("{CHANGED}{name}");
    screen.press("alt-left alt-left ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    while !screen.sees("front:main.py") {
        screen.press("alt-right");
    }
    screen.press(START);
    fake.work(&mut screen);
    runs(&fake, &mut screen);
    screen.press("alt-left ctrl-f4");
    for name in ["closed.py", "other.py"] {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
        assert!(screen.sees(&format!("front:{name}")) && !screen.sees(&note(name)), "{name}");
        screen.press("ctrl-f4");
        fake.write(name, Some("new\n"));
        fake.work(&mut screen);
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
        assert!(screen.sees(&note(name)), "{name}");
        screen.press("ctrl-f4");
    }
    // This one is no part of the program, whatever it holds.
    screen.press("alt-insert ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("new.py").into()));
    fake.work(&mut screen);
    assert!(screen.sees(&note("new.py")));
    screen.press(STOP);
    assert!(!screen.sees(&note("new.py")));
}

/// Nobody has read this file before the start, but its time says whether it was written since.
#[test]
fn a_file_that_is_opened_during_a_run_may_have_changed_since_the_start() {
    let folder = empty_folder("starting opened");
    let now = SystemTime::now();
    let minute = Duration::from_secs(60);
    for (name, time) in [("old.py", now - minute), ("new.py", now + minute), ("main.py", now)] {
        fs::write(folder.join(name), "one\n").unwrap();
        fs::File::options().write(true).open(folder.join(name)).unwrap().set_modified(time).unwrap();
    }
    let fake = Fake::default();
    let text = |name: &str| (folder.join(name).to_str().unwrap().to_owned(), "one\n".to_owned());
    fake.state().disk = ["old.py", "new.py", "main.py", "unknown.py"].map(text).into();
    let mut screen = Screen::open(fake.connect(), &empty_folder("starting"), folder.to_str().unwrap());
    screen.click("button:Trust");
    fake.work(&mut screen);
    screen.double_click("tree:main.py");
    fake.work(&mut screen);
    screen.press(START);
    runs(&fake, &mut screen);
    for (name, is_changed) in [("old.py", false), ("new.py", true), ("unknown.py", true)] {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
        assert_eq!(screen.sees(&format!("{CHANGED}{name}")), is_changed, "{name}");
        // If the file is as it was at the start, its breakpoints are right again when the tab is closed.
        screen.press("enter ctrl-f8 ctrl-f4").click("button:Discard");
        fake.work(&mut screen);
        let path = folder.join(name).to_str().unwrap().to_owned();
        let sent = |line| DebugRequest::Breakpoints { path: path.clone(), lines: vec![line] };
        let expected = if is_changed { vec![sent(1)] } else { vec![sent(1), sent(0)] };
        assert_eq!(fake.debugging(), expected, "{name}");
        for _ in expected {
            fake.answer_debugging(Ok(Response::Done), &mut screen);
        }
    }
    screen.double_click("tree:old.py");
    fake.work(&mut screen);
    assert!(!screen.sees(&format!("{CHANGED}old.py")));
    screen.press("enter");
    assert!(screen.sees(&format!("{CHANGED}old.py")));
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
    screen.type_text("x").press(START);
    assert!(screen.sees("notice:main.py was not started: the backend ended"));
    assert!(screen.sees("program is:Not started") && !screen.sees("lower panel"));
    fake.state().cannot_start = false;
    screen.click("button:Restart");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [], "nobody waits for it any more");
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
    let (bar, arguments) = (format!("program:{long}"), format!("button:Arguments of {long}…"));
    screen.click(&bar).click(&arguments).type_text("a b c").press("enter");
    let program: &str = format!("button:Program: {long} with 3 arguments").leak();
    for name in ["button:Run", "button:Debug", "button:Stop", "3 arguments", program, "folder:project"] {
        let place = screen.cx.debug_bounds(name).unwrap();
        assert!(place.left() >= gpui::px(0.0) && place.right() <= ui::LEAST_SIZE.width, "{name}: {place:?}");
    }
}
