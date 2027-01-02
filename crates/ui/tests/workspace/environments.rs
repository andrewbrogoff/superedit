//! The tools of a language: what the bar says about them, the box that chooses others, and where a choice is kept.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use gpui::OperatingSystem;
use protocol::{DebugRequest, Event, Failure, Offer, Request, Response, TestRunner, TestScope, ToBackend};
use std::fs;
use std::path::Path;

const FILE: &str = "environments.json";
const RULE: &str = "The first one that is there, such as .venv or /envs/other.";
const OTHER: &str = "/envs/other";

/// The numbers of the requests about tools, with their languages, in the order asked.
fn asked(fake: &Fake) -> Vec<(u64, String)> {
    fake.take_messages();
    let of_tools = |message: &ToBackend| match message {
        ToBackend::Request { id, body: Request::Environment { language } } => Some((*id, language.clone())),
        _ => None,
    };
    fake.state().received.iter().filter_map(of_tools).collect()
}

/// What the backend was told to use, in order.
fn choices(fake: &Fake) -> Vec<(String, Option<String>)> {
    fake.take_messages();
    let of_choice = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::ChooseEnvironment { language, choice }, .. } => {
            Some((language.clone(), choice.clone()))
        }
        _ => None,
    };
    fake.state().received.iter().filter_map(of_choice).collect()
}

/// What each `OpenFolder` said about the choices. A new window says it twice: before and after the user trusts the folder.
fn told_with_folder(fake: &Fake) -> Vec<Vec<(String, String)>> {
    fake.take_messages();
    let of_folder = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::OpenFolder { chosen, .. }, .. } => Some(chosen.clone()),
        _ => None,
    };
    fake.state().received.iter().filter_map(of_folder).collect()
}

/// Answers a request: this is used, and there are `.venv` and two others to choose.
fn answer(id: u64, used: &str, fake: &Fake, screen: &mut Screen) {
    respond(fake, id, Ok(Response::Environment { used: Ok(used.into()), offers: offers() }), screen);
}

fn respond(fake: &Fake, id: u64, result: Result<Response, Failure>, screen: &mut Screen) {
    fake.respond(id, result);
    screen.cx.run_until_parked();
}

fn offers() -> Vec<Offer> {
    let local = path(".venv");
    let offer = |choice: Option<&str>, name: &str, detail: &str, about: String| Offer {
        choice: choice.map(String::from),
        name: name.into(),
        detail: detail.into(),
        about,
    };
    vec![
        offer(None, "Automatic", "", RULE.into()),
        offer(Some(&local), ".venv", "3.13.1", format!("{local} · in the open folder")),
        offer(Some(OTHER), "other", "3.12.0", format!("{OTHER} · named at the start")),
        offer(Some("/envs/venv"), "venv", "3.11.0", "/envs/venv".into()),
    ]
}

fn answer_newest(used: &str, fake: &Fake, screen: &mut Screen) {
    answer(asked(fake).last().unwrap().0, used, fake, screen);
}

/// Opens a window with a Python file in front, and says what Python uses.
fn open(state_dir: &Path) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", "x = 1\n"), ("main.rs", ""), ("notes.txt", "")]);
    let mut screen = fake.open(state_dir);
    show("a.py", &fake, &mut screen);
    assert!(screen.sees("environment:Python"), "the language is named before the answer is there");
    answer_newest(".venv", &fake, &mut screen);
    (fake, screen)
}

fn show(name: &str, fake: &Fake, screen: &mut Screen) {
    screen.double_click(&format!("tree:{name}"));
    fake.work(screen);
}

#[test]
fn the_bar_names_what_the_language_in_front_uses() {
    let (fake, mut screen) = open(&empty_folder("environments"));
    assert!(screen.sees("environment:Python · .venv") && screen.sees("button:Tools: Python · .venv"));
    show("notes.txt", &fake, &mut screen);
    assert!(!screen.sees("button:Tools: Python · .venv"), "a text has no tools");
    screen.press("ctrl-alt-s");
    assert!(!screen.sees("picker"));

    show("main.rs", &fake, &mut screen);
    assert_eq!(asked(&fake)[1].1, "Rust");
    let (id, _) = asked(&fake)[1];
    respond(
        &fake,
        id,
        Ok(Response::Environment { used: Err("rustup is broken".into()), offers: Vec::new() }),
        &mut screen,
    );
    assert!(screen.sees("environment:Rust · cannot be used"));

    // What was found once is asked again only when the project may want something else.
    screen.click("behind:a.py");
    assert!(screen.sees("environment:Python · .venv"));
    assert_eq!(asked(&fake).len(), 2);
    for (file, count) in [("src/pyvenv.cfg.txt", 2), (".venv", 3), (".venv/pyvenv.cfg", 4), (".venv/bin/python", 5)] {
        fake.say(Event::FileChanged { path: path(file), stamp: None }, &mut screen);
        assert_eq!(asked(&fake).len(), count, "{file}");
        assert!(screen.sees("environment:Python · .venv"), "it stays until the answer is there");
    }
    answer_newest("3.14.2", &fake, &mut screen);
    assert!(screen.sees("environment:Python · 3.14.2"));
    // The file of another language. Its tools are asked for when they are needed.
    fake.say(Event::FileChanged { path: path("rust-toolchain.toml"), stamp: None }, &mut screen);
    assert_eq!(asked(&fake).len(), 5);
    screen.click("behind:main.rs");
    assert_eq!(asked(&fake)[5].1, "Rust");
    assert!(screen.sees("environment:Rust"));
    // A search that a newer one ended says nothing about the tools. It is asked for again.
    respond(&fake, asked(&fake)[5].0, Err(Failure::Stale), &mut screen);
    assert_eq!(asked(&fake)[6].1, "Rust");
    assert!(screen.sees("environment:Rust") && !screen.sees("environment:Rust · cannot be used"));
    // Only this choice ends at the language server, and the box says so.
    screen.press("ctrl-alt-s");
    assert!(screen.sees("hint:A part of a name. Tests and the terminal do not follow this choice"));
}

#[test]
fn a_choice_counts_at_once_and_is_kept_for_the_folder() {
    let state_dir = empty_folder("environments");
    let (fake, mut screen) = open(&state_dir);
    screen.press("ctrl-alt-s");
    assert!(screen.sees("chosen:Automatic:current") && screen.sees(&format!("news:{RULE}")));
    assert!(!screen.sees("choice::typed"), "nothing was typed");
    assert!(screen.sees("choice:.venv:3.13.1") && screen.sees("choice:other:3.12.0"));
    screen.press("down");
    assert!(screen.sees(&format!("news:{} · in the open folder", path(".venv"))));
    screen.press("down enter");
    assert!(!screen.sees("picker"));
    assert_eq!(choices(&fake), [("Python".into(), Some(OTHER.into()))]);
    let kept = serde_json::json!({ FOLDER: { "Python": OTHER } }).to_string();
    wait_for_file(&state_dir.join(FILE), &kept);

    // The box asked when it opened, and that answer knows nothing of the choice.
    let [_, old, new] = <[(u64, String); 3]>::try_from(asked(&fake)).unwrap();
    answer(old.0, "late", &fake, &mut screen);
    assert!(screen.sees("environment:Python · .venv"));
    answer(new.0, "other", &fake, &mut screen);
    assert!(screen.sees("environment:Python · other"));

    // A line that the user went to stays chosen when more is known about it, so that Enter takes it.
    screen.press("ctrl-alt-s down down");
    assert!(screen.sees("chosen:other:3.12.0 · current") && screen.sees("choice:Automatic:"));
    let mut known = offers();
    known[2].about = "It is broken.".into();
    let (id, _) = *asked(&fake).last().unwrap();
    respond(&fake, id, Ok(Response::Environment { used: Ok("other".into()), offers: known }), &mut screen);
    assert!(screen.sees("chosen:other:3.12.0 · current") && screen.sees("news:It is broken."));
    screen.press("escape");

    // A new backend hears it with the folder, and so does the next window.
    fake.end(&mut screen);
    fake.work(&mut screen);
    let chosen = vec![("Python".to_owned(), OTHER.to_owned())];
    assert_eq!(told_with_folder(&fake), [vec![], vec![], chosen.clone()]);
    assert_eq!(asked(&fake).len(), 5);
    let (next_fake, mut next) = open(&state_dir);
    assert_eq!(told_with_folder(&next_fake), [chosen]);

    // A click chooses too. Automatic takes the choice away.
    next.click("button:Tools: Python · .venv");
    next.click("choice:.venv:3.13.1");
    assert_eq!(choices(&next_fake), [("Python".into(), Some(path(".venv")))]);
    wait_for_file(&state_dir.join(FILE), ".venv");
    next.press("ctrl-alt-s enter");
    assert_eq!(choices(&next_fake)[1], ("Python".into(), None));
    wait_for_file(&state_dir.join(FILE), "{}");
    assert_eq!(fs::read_to_string(state_dir.join(FILE)).unwrap(), "{}", "a folder without a choice is not kept");
    next_fake.end(&mut next);
    next_fake.work(&mut next);
    assert_eq!(told_with_folder(&next_fake)[1], []);

    // Another folder in the same window has choices of its own.
    next.press("ctrl-alt-s");
    answer_newest(".venv", &next_fake, &mut next);
    next.press("down enter");
    assert_eq!(choices(&next_fake).len(), 3);
    next.open_folder(path("src"));
    next_fake.work(&mut next);
    assert_eq!(told_with_folder(&next_fake)[2..], [vec![]]);
}

/// Two environments can have one name and one version. Each line says where it is, and the one that the user went to is taken, also when
/// the list comes again and says something else about it.
#[test]
fn environments_of_one_name_are_told_apart_and_the_chosen_one_stays() {
    let (fake, mut screen) = open(&empty_folder("environments-one-name"));
    let mut known = offers();
    (known[2].name, known[2].detail) = (".venv".into(), "3.13.1".into());
    let offer = |known: &[Offer], screen: &mut Screen| {
        let (id, _) = *asked(&fake).last().unwrap();
        respond(&fake, id, Ok(Response::Environment { used: Ok(".venv".into()), offers: known.to_vec() }), screen);
    };
    screen.press("ctrl-alt-s");
    offer(&known, &mut screen);
    screen.press("down down");
    assert!(screen.sees(&format!("chosen:{OTHER}:3.13.1")) && screen.sees(&format!("choice:{}:3.13.1", path(".venv"))));
    fake.say(Event::FileChanged { path: path(".venv"), stamp: None }, &mut screen);
    known[2].detail = "3.13.2".into();
    offer(&known, &mut screen);
    assert!(screen.sees(&format!("chosen:{OTHER}:3.13.2")));
    screen.press("enter");
    assert_eq!(choices(&fake), [("Python".into(), Some(OTHER.into()))]);
}

/// The backend cannot ask a chosen Python before each start, which would hold up Stop. So what the bar knows counts: neither the tests
/// nor a program start with one that cannot be used. Each refusal asks anew, so that a Python that was repaired, or was only slow to
/// answer once, is not refused for ever.
#[test]
fn nothing_starts_with_a_chosen_python_that_cannot_be_used() {
    let (fake, mut screen) = open(&empty_folder("environments-unusable"));
    let reason = "/envs/other/bin/pytest gave no version when asked: pytest 9.0.2";
    let told = format!("not started: {reason}\nIt is asked again now.");
    screen.press("ctrl-alt-s down down enter");
    for (key, what) in [("alt-shift-f10", "The tests were"), ("shift-f9", "a.py was")] {
        let (id, _) = *asked(&fake).last().unwrap();
        respond(&fake, id, Ok(Response::Environment { used: Err(reason.into()), offers: offers() }), &mut screen);
        screen.press(key);
        fake.work(&mut screen); // The open file is saved first.
        assert!(screen.sees(&format!("notice:{what} {told}")), "{key}");
        assert_eq!((fake.debugging(), asked(&fake).last().unwrap().0), (vec![], id + 1), "{key}");
    }
    screen.press("alt-shift-f10");
    fake.work(&mut screen);
    assert_eq!(
        fake.debugging(),
        [DebugRequest::RunTests(TestRunner::Pytest, TestScope::All)],
        "nothing is known about it yet"
    );
}

/// What starts now counts, and not the tests that ran before.
#[test]
fn a_program_without_python_starts_after_tests_that_needed_it() {
    let fake = Fake::with_files(&[("a.py", ""), ("b.js", "")]);
    let mut screen = fake.open(&empty_folder("environments-other-program"));
    show("a.py", &fake, &mut screen);
    answer_newest(".venv", &fake, &mut screen);
    screen.press("ctrl-alt-s down down enter alt-shift-f10");
    fake.work(&mut screen);
    assert_eq!(fake.debugging(), [DebugRequest::RunTests(TestRunner::Pytest, TestScope::All)]);
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::TestsStarted { command: "pytest".into() }), &mut screen);
    fake.say(Event::DebugEnded { exit: Some(0) }, &mut screen);
    let (id, _) = *asked(&fake).last().unwrap();
    respond(&fake, id, Ok(Response::Environment { used: Err("it is gone".into()), offers: offers() }), &mut screen);
    show("b.js", &fake, &mut screen);
    screen.press("shift-f9");
    fake.work(&mut screen);
    assert!(matches!(&fake.debugging()[..], [DebugRequest::Launch(launch)] if launch.program.ends_with("b.js")));
}

#[test]
fn taking_what_counts_already_starts_nothing_again() {
    let (fake, mut screen) = open(&empty_folder("environments"));
    screen.press("ctrl-alt-s enter");
    assert!(!screen.sees("picker") && choices(&fake).is_empty());
    screen.click("button:Tools: Python · .venv").click("chosen:Automatic:current");
    assert!(!screen.sees("picker") && choices(&fake).is_empty());

    // What cannot be used is tried again.
    let (id, _) = *asked(&fake).last().unwrap();
    respond(&fake, id, Ok(Response::Environment { used: Err("It is broken.".into()), offers: offers() }), &mut screen);
    screen.press("ctrl-alt-s enter");
    assert_eq!(choices(&fake), [("Python".into(), None)]);
}

#[test]
fn a_part_of_a_name_filters_and_a_typed_path_can_be_taken() {
    let (fake, mut screen) = open(&empty_folder("environments"));
    screen.press("ctrl-alt-s").type_text("OTH");
    assert!(screen.sees("chosen:other:3.12.0") && screen.sees("choice:OTH:typed"));
    assert!(!screen.sees("choice:Automatic:current") && !screen.sees("choice:.venv:3.13.1"));
    screen.press("ctrl-a").type_text("3.12");
    assert!(screen.sees("chosen:other:3.12.0") && !screen.sees("choice:.venv:3.13.1"), "a version finds its line");
    // The whole path of one that is offered is that one.
    screen.press("ctrl-a").type_text(&format!(" {OTHER} "));
    assert!(screen.sees("chosen:other:3.12.0") && !screen.sees(&format!("choice:{OTHER}:typed")));
    // A part of that path is another path. What is said about a line is not searched, or Automatic would be taken here.
    for typed in ["/envs/oth", "/envs/other/bin"] {
        screen.press("ctrl-a").type_text(typed);
        assert!(screen.sees(&format!("chosen:{typed}:typed")) && !screen.sees("choice:Automatic:current"), "{typed}");
    }
    // An exact name comes before one that only has it in it.
    screen.press("ctrl-a").type_text("venv");
    assert!(screen.sees("chosen:venv:3.11.0") && screen.sees("choice:.venv:3.13.1"));
    screen.press("ctrl-a").type_text(".venv");
    assert!(screen.sees("chosen:.venv:3.13.1") && !screen.sees("choice:venv:3.11.0"));

    let python = path("tools/python3");
    screen.press("ctrl-a").type_text(&python).press("enter");
    assert_eq!(choices(&fake), [("Python".into(), Some(python.clone()))]);
    // If the program that was chosen changes or goes away, the bar has to look again.
    let before = asked(&fake).len();
    fake.say(Event::FileChanged { path: python, stamp: None }, &mut screen);
    assert_eq!(asked(&fake).len(), before + 1);
}

#[test]
fn the_bar_checks_a_deleted_zig_chosen_from_home_or_the_open_folder() {
    let folder = std::env::home_dir().unwrap().join("shop");
    let fake = Fake::default();
    fake.state().disk.insert(folder.join("main.zig").to_str().unwrap().into(), String::new());
    let mut screen = Screen::open(fake.connect(), &empty_folder("environments-zig"), folder.to_str().unwrap());
    screen.click("button:Trust");
    fake.work(&mut screen);
    show("main.zig", &fake, &mut screen);
    let found = Response::Environment { used: Ok("0.17.1".into()), offers: Vec::new() };
    respond(&fake, asked(&fake)[0].0, Ok(found), &mut screen);

    let gone = |subfolder: &str| {
        let path = folder.join(subfolder).join("zig.custom");
        Event::FileChanged { path: path.to_str().unwrap().into(), stamp: None }
    };
    for choice in ["~/shop/tools/zig.custom", "tools/zig.custom"] {
        screen.press("ctrl-alt-s").type_text(choice).press("enter");
        assert_eq!(choices(&fake).last().unwrap().1.as_deref(), Some(choice));
        let before = asked(&fake).len();
        fake.say(gone("other"), &mut screen);
        assert_eq!(asked(&fake).len(), before);
        fake.say(gone("tools"), &mut screen);
        assert_eq!(asked(&fake).len(), before + 1, "{choice}");
    }
}

#[test]
fn without_trust_the_box_says_why_and_nothing_is_asked() {
    let fake = Fake::with_files(&[("a.py", "")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("environments"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    show("a.py", &fake, &mut screen);
    screen.click("button:Tools: Python");
    assert!(screen.sees("news:Tools are neither looked for nor started until you trust this folder."));
    screen.type_text("/new/place").press("enter");
    assert!(screen.sees("picker") && !screen.sees("chosen:/new/place:typed"));
    assert!(asked(&fake).is_empty() && choices(&fake).is_empty());

    screen.press("escape").click("button:Trust…").click("button:Trust");
    fake.work(&mut screen);
    // Enter before the lines are there takes the first one that fits, once they are.
    screen.press("ctrl-alt-s").type_text("oth").press("enter");
    assert!(screen.sees("news:Looking…") && choices(&fake).is_empty());
    answer_newest(".venv", &fake, &mut screen);
    assert!(!screen.sees("picker"));
    assert_eq!(choices(&fake), [("Python".into(), Some(OTHER.into()))]);
}

/// The next choice writes a damaged file anew, after the user has heard of it. One that cannot be read stays as it is.
#[test]
fn a_file_that_cannot_be_used_is_said() {
    let state_dir = empty_folder("environments");
    let file = state_dir.join(FILE);
    fs::write(&file, "damaged").unwrap();
    let (fake, mut screen) = open(&state_dir);
    let said = |error: &str| {
        let found = "Until you choose again, the tools of each folder are found automatically";
        format!("notice:{} cannot be used: {error}. {found}", file.display())
    };
    assert!(screen.sees(&said("it is damaged (expected value at line 1 column 1)")));
    assert_eq!(told_with_folder(&fake), [vec![], vec![]]);
    screen.press("ctrl-alt-s down enter");
    wait_for_file(&file, &serde_json::json!({ FOLDER: { "Python": path(".venv") } }).to_string());

    #[cfg(unix)]
    {
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let error = fs::read(&file).unwrap_err().to_string();
        let (fake, mut screen) = open(&state_dir);
        assert!(screen.sees(&said(&error)), "this is not the same as no choice");
        screen.press("ctrl-alt-s down down enter");
        let not_kept = "Used until you close this folder, because your choice could not be kept";
        screen.wait_until_sees(&format!("notice:{not_kept}: {error}"), true);
        fake.end(&mut screen);
        fake.work(&mut screen);
        assert_eq!(told_with_folder(&fake).last().unwrap(), &[("Python".to_owned(), OTHER.to_owned())]);
    }
}

#[test]
fn the_key_opens_the_box_on_each_system() {
    for (os, key) in [
        (OperatingSystem::Linux, "ctrl-alt-s"),
        (OperatingSystem::Windows, "ctrl-alt-s"),
        (OperatingSystem::Mac, "cmd-,"),
    ] {
        let fake = Fake::with_files(&[("a.py", "")]);
        let mut screen = Screen::on(os, fake.connect(), &empty_folder("environments"));
        screen.open_folder(FOLDER);
        screen.click("button:Trust");
        fake.work(&mut screen);
        show("a.py", &fake, &mut screen);
        screen.press_exactly(key);
        assert!(screen.sees("picker"), "{key} on {os:?}");
    }
}
