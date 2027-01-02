//! Running a program without the debugger, and the arguments that a program gets each time it starts.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::{leave, wait_for_file};
use protocol::{DebugRequest, Event, Launch, Response};
use std::fs;
use std::path::Path;

const DEBUG: &str = "shift-f9";
const RUN: &str = "shift-f10";
const FILE: &str = "arguments.json";

fn open(files: &[&str], state_dir: &Path) -> (Fake, Screen) {
    let all: Vec<_> = files.iter().map(|name| (*name, "one\ntwo\n")).collect();
    let fake = Fake::with_files(&all);
    let mut screen = fake.open(state_dir);
    for name in files {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
    }
    (fake, screen)
}

fn run_of(name: &str, args: &[&str]) -> DebugRequest {
    DebugRequest::Run { program: path(name), args: args.iter().map(ToString::to_string).collect() }
}

/// Starts the next program, and lets it end at once.
#[track_caller]
fn starts(key: &str, fake: &Fake, screen: &mut Screen) -> DebugRequest {
    screen.press(key);
    fake.work(screen);
    let asked = fake.debugging();
    assert_eq!(asked.len(), 1, "{asked:?}");
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::Done), screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, screen);
    asked.into_iter().next().unwrap()
}

/// Types the arguments of the program that the bar names.
fn type_arguments(name: &str, text: &str, screen: &mut Screen) {
    let name = Path::new(name).file_name().unwrap().display();
    screen.click(&format!("program:{name}")).click(&format!("button:Arguments of {name}…")).press("ctrl-a backspace");
    screen.type_text(text).press("enter");
}

#[test]
fn nothing_about_a_run_is_about_a_debugger() {
    let (fake, mut screen) = open(&["main.py"], &empty_folder("run"));
    screen.press("ctrl-f8").type_text("x").press(RUN);
    assert_eq!(fake.debugging(), [], "the text is saved first");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [run_of("main.py", &[])]);
    assert_eq!(fake.read("main.py").as_deref(), Some("xone\ntwo\n"));
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.say(Event::Output { text: "hello\n".into() }, &mut screen);
    screen.wait(100);
    assert!(screen.sees("program is:Running") && screen.sees("lower title:Run") && screen.sees("why:Running"));
    assert!(!screen.sees("button:Resume") && !screen.sees("button:Step over"));
    assert!(screen.sees("button:Stop"));
    screen.press("alt-5 ctrl-a ctrl-c escape");
    assert_eq!(screen.cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("hello\n"));
    // No debugger hears of a breakpoint or of a change.
    screen.press("down ctrl-f8").type_text("y");
    fake.work(&mut screen);
    assert!(fake.debugging().is_empty() && !screen.sees("notes:Changed since the start"));
    assert!(screen.press(RUN).sees("question:main.py is still running."));
    screen.click("button:Cancel");
    fake.say(Event::DebugEnded { exit: None }, &mut screen);
    assert!(screen.sees("program is:Ended by a signal, and the output says which"));

    screen.click("button:Debug");
    fake.work(&mut screen);
    assert!(matches!(&*fake.debugging(), [DebugRequest::Launch(_)]));
    assert!(screen.sees("lower title:Debug") && screen.sees("button:Resume"));
    fake.say(Event::DebugStarted { pid: Some(8) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    screen.click("button:Run").click("button:Stop and start again");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [DebugRequest::Stop, run_of("main.py", &[])]);
}

#[test]
fn what_is_run_is_chosen_as_for_the_debugger() {
    let (fake, mut screen) = open(&["notes.txt"], &empty_folder("run"));
    screen.press(RUN);
    assert!(screen.sees("question:What do you want to run?") && !screen.sees("button:Arguments of notes.txt…"));
    screen.click("button:Choose a file…");
    screen.cx.simulate_path_prompt_response(|options| {
        assert_eq!(options.prompt.as_deref(), Some("Run"));
        Some(vec![path("tool").into()])
    });
    screen.cx.run_until_parked();
    assert_eq!(fake.debugging(), [run_of("tool", &[])]);

    // What the user chose while the dialog was open is not what they chose last.
    let (fake, mut screen) = open(&["main.py", "notes.txt"], &empty_folder("run"));
    screen.press(RUN).click("button:Choose a file…").double_click("tree:main.py");
    screen.click("program:main.py").click("button:main.py");
    screen.cx.simulate_path_prompt_response(|_| Some(vec![path("tool").into()]));
    screen.cx.run_until_parked();
    assert_eq!(fake.debugging(), [run_of("tool", &[])]);
    assert!(screen.sees("program:tool"));
}

#[test]
fn arguments_are_typed_with_the_keyboard_and_every_start_gets_them() {
    let state_dir = empty_folder("arguments");
    let (fake, mut screen) = open(&["main.py"], &state_dir);
    // Over the signs at the left edge and the buttons that start and stop.
    screen.press("alt-1").press(&"shift-tab ".repeat(13)).press_button();
    assert!(screen.sees("question:Which program do you want to start next?"));
    screen.press("shift-tab").press_button().type_text(r#"--token "two words" -v"#).press("enter");
    assert!(!screen.sees("picker") && screen.sees("3 arguments") && screen.sees("program:main.py"));
    assert!(screen.sees("button:Program: main.py with 3 arguments"), "the words themselves can be a password");
    let args = ["--token", "two words", "-v"];
    assert_eq!(starts(RUN, &fake, &mut screen), run_of("main.py", &args));
    let launch = Launch {
        program: path("main.py"),
        args: args.map(String::from).to_vec(),
        cwd: FOLDER.into(),
        breakpoints: vec![],
    };
    assert_eq!(starts(DEBUG, &fake, &mut screen), DebugRequest::Launch(launch));

    wait_for_file(&state_dir.join(FILE), "two words");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(state_dir.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    leave(screen, &state_dir);
    let (fake, mut screen) = open(&["other.py", "main.py"], &state_dir);
    assert_eq!(starts(RUN, &fake, &mut screen), run_of("main.py", &args));
    screen.double_click("tree:other.py");
    type_arguments("main.py", "-v", &mut screen);
    assert!(screen.sees("1 argument"));
    screen.click("program:main.py").click("button:other.py");
    assert!(!screen.sees("1 argument"));
    assert_eq!(starts(RUN, &fake, &mut screen), run_of("other.py", &[]));
    type_arguments("other.py", "-x", &mut screen);
    assert!(screen.sees("1 argument"));
    type_arguments("other.py", " ", &mut screen);
    assert!(!screen.sees("1 argument"));
    type_arguments("other.py", "", &mut screen);
    screen.double_click("tree:main.py").click("program:other.py").click("button:main.py");
    type_arguments("main.py", "-q", &mut screen);
    wait_for_file(&state_dir.join(FILE), "main.py\":\"-q\"}}");
}

#[test]
fn two_windows_keep_their_arguments_for_the_same_folder() {
    let state_dir = empty_folder("arguments");
    let (fake, mut screen) = open(&["a.py", "b.py", "c.py"], &state_dir);
    screen.click("program:c.py").click("button:c.py");
    type_arguments("c.py", "-c", &mut screen);
    wait_for_file(&state_dir.join(FILE), "-c");
    // This is what the other window has written since.
    let kept = serde_json::json!({ FOLDER: { path("b.py"): "-b", path("c.py"): "-c" } });
    fs::write(state_dir.join(FILE), kept.to_string()).unwrap();
    screen.click("tree:c.py").press("shift-f6").type_text("d").press("enter");
    fake.work(&mut screen);
    wait_for_file(&state_dir.join(FILE), "d.py");
    let kept: serde_json::Value = serde_json::from_slice(&fs::read(state_dir.join(FILE)).unwrap()).unwrap();
    assert_eq!(kept, serde_json::json!({ FOLDER: { path("b.py"): "-b", path("d.py"): "-c" } }));
}

#[test]
fn a_quote_that_is_open_keeps_the_box_open() {
    let (fake, mut screen) = open(&["main.py"], &empty_folder("arguments"));
    type_arguments("main.py", "it's", &mut screen);
    assert!(screen.sees("news:A quote in the arguments is still open. Another ' must close it"));
    assert!(!screen.type_text("'").sees("news:A quote in the arguments is still open. Another ' must close it"));
    screen.press("enter");
    assert_eq!(starts(RUN, &fake, &mut screen), run_of("main.py", &["its"]));
    type_arguments("main.py", "'", &mut screen);
    screen.press("escape");
    assert_eq!(starts(RUN, &fake, &mut screen), run_of("main.py", &["its"]), "Escape changes nothing");
    assert!(!screen.click("program:main.py").click("button:Cancel").sees("picker"));
    // Only on Windows does a path keep its backslash, and then this quote is closed.
    type_arguments("main.py", r#""b\""#, &mut screen);
    assert_eq!(screen.sees("news:A quote in the arguments is still open. Another \" must close it"), !cfg!(windows));
}

#[test]
fn a_renamed_program_keeps_its_arguments_and_tests_get_none() {
    let state_dir = empty_folder("arguments");
    // Another program had the new name once.
    let kept = serde_json::json!({ FOLDER: { path("renamed.py"): "--old" } });
    fs::write(state_dir.join(FILE), kept.to_string()).unwrap();
    let (fake, mut screen) = open(&["main.py"], &state_dir);
    screen.click("program:main.py").click("button:main.py");
    type_arguments("main.py", "-v", &mut screen);
    screen.click("tree:main.py").press("shift-f6").type_text("renamed").press("enter");
    fake.work(&mut screen);
    wait_for_file(&state_dir.join(FILE), &format!("{}\":\"-v\"", path("renamed.py").replace('\\', "\\\\")));
    assert!(!fs::read_to_string(state_dir.join(FILE)).unwrap().contains("main.py"));
    assert_eq!(starts(RUN, &fake, &mut screen), run_of("renamed.py", &["-v"]));
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    assert!(matches!(&*fake.debugging(), [DebugRequest::RunTests(..)]), "{:?}", fake.debugging());
}

/// Nothing starts with other arguments than the user wanted, unless a word says so.
#[test]
fn a_file_that_cannot_be_read_is_not_passed_over() {
    let state_dir = empty_folder("arguments");
    let kept = serde_json::json!({ FOLDER: { path("main.py"): "--dry-run '" } });
    fs::write(state_dir.join(FILE), kept.to_string()).unwrap();
    let (fake, mut screen) = open(&["main.py"], &state_dir);
    screen.press(RUN);
    let why = "A quote in the arguments is still open. Another ' must close it";
    assert!(fake.debugging().is_empty() && screen.sees(&format!("notice:main.py was not started. {why}")));
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    assert!(matches!(&*fake.debugging(), [DebugRequest::RunTests(..)]), "tests get none");

    let state_dir = empty_folder("arguments");
    fs::write(state_dir.join(FILE), "damaged").unwrap();
    let (_, mut screen) = open(&["main.py"], &state_dir);
    let lost = "cannot be used, so programs start without the arguments that you typed earlier";
    let error = "it is damaged (expected value at line 1 column 1)";
    assert!(screen.sees(&format!("notice:{} {lost}: {error}", state_dir.join(FILE).display())));
}
