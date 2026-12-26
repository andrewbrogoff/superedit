//! The tools of a language: what the bar says about them, the box that chooses others, and where a choice is kept.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use gpui::OperatingSystem;
use protocol::{Event, Offer, Request, Response, ToBackend};
use std::fs;
use std::path::Path;

const FILE: &str = "environments.json";
const RULE: &str = "The first one that is there.";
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

/// Answers a request: this is used, and there are `.venv` and another one to choose.
fn answer(id: u64, used: &str, fake: &Fake, screen: &mut Screen) {
    let local = path(".venv");
    let offer = |choice: Option<&str>, name: &str, detail: &str, about: String| Offer {
        choice: choice.map(String::from),
        name: name.into(),
        detail: detail.into(),
        about,
    };
    let offers = vec![
        offer(None, "Automatic", "current", RULE.into()),
        offer(Some(&local), ".venv", "3.13.1", format!("{local} · in the open folder")),
        offer(Some(OTHER), "other", "3.12.0", format!("{OTHER} · named at the start")),
    ];
    fake.respond(id, Ok(Response::Environment { used: Ok(used.into()), offers }), screen);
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
    fake.respond(
        id,
        Ok(Response::Environment { used: Err("rustup is broken".into()), offers: Vec::new() }),
        &mut screen,
    );
    assert!(screen.sees("environment:Rust · cannot be used"));

    // What was found once is asked again only when the project may want something else.
    screen.click("behind:a.py");
    assert!(screen.sees("environment:Python · .venv"));
    assert_eq!(asked(&fake).len(), 2);
    for (file, count) in [("src/pyvenv.cfg.txt", 2), (".venv", 3), (".venv/pyvenv.cfg", 4)] {
        fake.say(Event::FileChanged { path: path(file), stamp: None }, &mut screen);
        assert_eq!(asked(&fake).len(), count, "{file}");
        assert!(screen.sees("environment:Python · .venv"), "it stays until the answer is there");
    }
    answer_newest("3.14.2", &fake, &mut screen);
    assert!(screen.sees("environment:Python · 3.14.2"));
    // The file of another language. Its tools are asked for when they are needed.
    fake.say(Event::FileChanged { path: path("rust-toolchain.toml"), stamp: None }, &mut screen);
    assert_eq!(asked(&fake).len(), 4);
    screen.click("behind:main.rs");
    assert_eq!(asked(&fake)[4].1, "Rust");
    assert!(screen.sees("environment:Rust"));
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

    // A new backend hears it with the folder, and so does the next window.
    fake.end(&mut screen);
    fake.work(&mut screen);
    let chosen = vec![("Python".to_owned(), OTHER.to_owned())];
    assert_eq!(told_with_folder(&fake), [vec![], vec![], chosen.clone()]);
    assert_eq!(asked(&fake).len(), 4);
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
    next_fake.end(&mut next);
    next_fake.work(&mut next);
    assert_eq!(told_with_folder(&next_fake)[1], []);
}

#[test]
fn a_part_of_a_name_filters_and_a_typed_path_can_be_taken() {
    let (fake, mut screen) = open(&empty_folder("environments"));
    screen.press("ctrl-alt-s").type_text("OTH");
    assert!(screen.sees("chosen:other:3.12.0") && screen.sees("choice:OTH:typed"));
    assert!(!screen.sees("choice:Automatic:current") && !screen.sees("choice:.venv:3.13.1"));
    // The whole path of one that is offered is that one.
    screen.press("ctrl-a").type_text(&format!(" {OTHER} "));
    assert!(screen.sees("chosen:other:3.12.0") && !screen.sees(&format!("choice:{OTHER}:typed")));
    screen.press("ctrl-a").type_text("/new/place");
    assert!(screen.sees("chosen:/new/place:typed"));
    screen.press("enter");
    assert_eq!(choices(&fake), [("Python".into(), Some("/new/place".into()))]);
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
    screen.press("ctrl-alt-s");
    assert!(screen.sees("news:Looking…"));
    answer_newest(".venv", &fake, &mut screen);
    assert!(screen.sees("chosen:Automatic:current") && !screen.sees("news:Looking…"));
}

#[test]
fn a_damaged_file_is_said_and_left_alone() {
    let state_dir = empty_folder("environments");
    fs::write(state_dir.join(FILE), "damaged").unwrap();
    let (fake, mut screen) = open(&state_dir);
    let file = state_dir.join(FILE).display().to_string();
    let found_again =
        format!("notice:{file} is damaged, so the tools that you chose for folders are found automatically again");
    assert!(screen.sees(&found_again));
    assert_eq!(told_with_folder(&fake), [vec![], vec![]]);

    screen.press("ctrl-alt-s down enter");
    assert_eq!(choices(&fake).len(), 1);
    let not_kept = format!(
        "notice:Used until you close this folder, because your choice could not be kept: {file} is damaged. \
         Delete it and choose again"
    );
    screen.wait_until_sees(&not_kept, true);
    assert_eq!(fs::read_to_string(state_dir.join(FILE)).unwrap(), "damaged");
    fake.end(&mut screen);
    fake.work(&mut screen);
    assert_eq!(told_with_folder(&fake)[2], [("Python".to_owned(), path(".venv"))]);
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
