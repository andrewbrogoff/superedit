//! Choosing the tools of a language: what is offered, that a choice counts at once, and that nothing takes the place of one that is gone.

use crate::fake::{Editor, Fake};
use crate::support::text_of;
use protocol::{Event, Failure, LanguageAsk, Offer, Request, Response, ToolState};
use std::path::Path;
use std::{env, fs};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

fn choose(editor: &mut Editor, language: &str, choice: Option<&str>) {
    let request = Request::ChooseEnvironment { language: language.into(), choice: choice.map(String::from) };
    assert_eq!(editor.interface.ask(request), Ok(Response::Done));
}

/// What is used, and the offers: for each its name, its detail and what is said about it.
fn offers(editor: &mut Editor, language: &str) -> (Result<String, String>, Vec<[String; 3]>) {
    let answer = editor.interface.ask(Request::Environment { language: language.into() });
    let Ok(Response::Environment { used, offers }) = answer else { panic!("{answer:?}") };
    assert_eq!(offers[0].choice, None);
    (used, offers.into_iter().map(|Offer { name, detail, about, .. }| [name, detail, about]).collect())
}

/// Waits until the user is told why a server does not start, which must name the choice and the way out. A fake server that the
/// test dropped a moment before may also have ended by itself, which is told too.
fn refusal(editor: &mut Editor, server: &str, choice: &str) -> String {
    let way_out = format!("\nYou chose {choice} for this folder. To choose again");
    let is_refusal = |event: &Event| {
        matches!(event, Event::Tool { name, state: ToolState::Stopped { last_error } }
            if name == server && last_error.contains(&way_out))
    };
    let Event::Tool { state: ToolState::Stopped { last_error }, .. } = editor.interface.wait_for(is_refusal) else {
        unreachable!()
    };
    last_error
}

/// The line of a choice that is not among what was found: the end of its path, and below the list the whole of it.
fn chosen_row(choice: &str) -> [String; 3] {
    let name = Path::new(choice).file_name().unwrap().to_str().unwrap();
    row(name, "current", &format!("{choice} · you chose it for this folder"))
}

/// Waits for the server to be started with the open document.
fn started(editor: &mut Editor, name: &str) -> Fake {
    let mut server = editor.server(name);
    server.expect("textDocument/didOpen");
    server
}

fn row(name: &str, detail: &str, about: &str) -> [String; 3] {
    [name, detail, about].map(String::from)
}

#[test]
fn a_chosen_python_environment_counts_at_once_and_nothing_takes_its_place_when_it_is_gone() {
    let mut editor = Editor::start("chosen python", &["ty", PYTHON]);
    editor.write("../version", "3.14.2");
    let other = editor.place.join("other one");
    let python = other.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    fs::create_dir_all(python.parent().unwrap()).unwrap();
    fs::write(&python, "").unwrap();
    fs::write(other.join("pyvenv.cfg"), format!("home = {}\nversion_info = 3.12.1\n", text_of(&editor.place))).unwrap();
    let (other, local) = (text_of(&other), editor.path(".venv"));
    let rule = "The environment that VIRTUAL_ENV named when superedit was started, or else .venv in the open folder, \
                or else your own Python.";

    // A backend that is started again hears the choice with the folder.
    let chosen = vec![("Python".to_owned(), other.clone())];
    let open = Request::OpenFolder { path: text_of(&editor.folder), trusted: true, chosen };
    assert_eq!(editor.interface.ask(open), Ok(Response::Done));
    editor.sync("a.py", 1, "text");
    let mut ty = started(&mut editor, "ty");
    assert_eq!(ty.variables[0].as_ref(), Some(&other));
    let rows = vec![row("Automatic", "", rule), chosen_row(&other)];
    assert_eq!(offers(&mut editor, "Python"), (Ok("other one".into()), rows));

    choose(&mut editor, "Python", None);
    ty.expect_stop();
    ty = started(&mut editor, "ty");
    assert_eq!(ty.variables[0].as_deref(), Some("relative"));
    assert_eq!(offers(&mut editor, "Python"), (Ok("3.14.2".into()), vec![row("Automatic", "current", rule)]));
    editor.make_environment("3.13");
    ty.expect_stop();
    ty = started(&mut editor, "ty");
    let found = row(".venv", "3.13", &format!("{local} · in the open folder"));
    assert_eq!(offers(&mut editor, "Python"), (Ok(".venv".into()), vec![row("Automatic", "current", rule), found]));

    // `which python` names the Python of an environment.
    let python = text_of(&python);
    choose(&mut editor, "Python", Some(&python));
    ty.expect_stop();
    ty = started(&mut editor, "ty");
    assert_eq!(ty.variables[0].as_ref(), Some(&other));
    let (used, rows) = offers(&mut editor, "Python");
    assert_eq!(
        (used, &rows[1..]),
        (Ok("other one".into()), &[row(".venv", "3.13", &rows[1][2]), chosen_row(&python)][..])
    );

    for (choice, reason) in [(&*other, "is not there."), (&*text_of(&editor.folder), "is not a Python environment")] {
        if choice == other {
            fs::remove_dir_all(&other).unwrap();
        }
        choose(&mut editor, "Python", Some(choice));
        ty.expect_stop();
        let told = refusal(&mut editor, "ty", choice);
        assert!(told.starts_with(&format!("{choice} {reason}")), "{told}");
        assert_eq!(editor.ask("a.py", LanguageAsk::Complete), Err(Failure::Failed(told.clone())));
        let (used, rows) = offers(&mut editor, "Python");
        assert_eq!((used, &rows.last().unwrap()[1..]), (Err(told.clone()), &["current".to_owned(), told.clone()][..]));
        choose(&mut editor, "Python", None);
        ty = started(&mut editor, "ty");
        assert_eq!(ty.variables[0].as_ref(), Some(&local));
    }
    drop(ty);
    assert_eq!(editor.end(), ["ty"; 6]);
}

#[test]
fn a_chosen_rust_toolchain_reaches_rustup_and_the_server() {
    let mut editor = Editor::start("chosen rust", &["rustup", "rust-analyzer"]);
    let folders = ["1.95.0", "1.96.0 beta"].map(|version| {
        let folder = editor.place.join(version);
        fs::create_dir_all(folder.join("bin")).unwrap();
        Fake::install(&folder.join("bin"), "rustc");
        fs::write(folder.join("version"), version).unwrap();
        text_of(&folder)
    });
    let listed = format!("stable (active, default) {}\nnightly {}\nno installed toolchains\n", folders[0], folders[1]);
    fs::write(editor.place.join("toolchains"), listed).unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("main.rs", 1, "text");
    let mut server = started(&mut editor, "rust-analyzer");
    assert_eq!(server.variables[2].as_deref(), Some("stable"));
    let (used, rows) = offers(&mut editor, "Rust");
    let stable = row("stable", "1.95.0", &format!("{} · active, default", folders[0]));
    assert_eq!((used, &rows[1..]), (Ok("1.95.0".into()), &[stable.clone(), row("nightly", "1.96.0", &folders[1])][..]));
    assert_eq!(rows[0][..2], ["Automatic", "current"]);

    choose(&mut editor, "Rust", Some("nightly"));
    server.expect_stop();
    server = started(&mut editor, "rust-analyzer");
    assert_eq!(server.variables[2].as_deref(), Some("nightly"));
    let (used, rows) = offers(&mut editor, "Rust");
    assert_eq!((used, &rows[2]), (Ok("1.96.0".into()), &row("nightly", "1.96.0 · current", &folders[1])));

    // What rustup says about a choice is passed on. Our advice about the toolchain of the project would be wrong here.
    fs::write(editor.place.join("missing-component"), "").unwrap();
    choose(&mut editor, "Rust", Some("nightly"));
    server.expect_stop();
    let told = refusal(&mut editor, "rust-analyzer", "nightly");
    assert!(told.contains("unknown binary 'rust-analyzer'") && !told.contains("in the project folder"), "{told}");
    choose(&mut editor, "Rust", Some("gone"));
    let told = refusal(&mut editor, "rust-analyzer", "gone");
    assert!(told.contains("'gone' is not installed") && !told.contains("rustup toolchain install"), "{told}");
    let (used, rows) = offers(&mut editor, "Rust");
    assert_eq!((used, &rows[1..]), (Err(told.clone()), &[stable, rows[2].clone(), row("gone", "current", &told)][..]));
    assert_eq!(editor.end(), ["rust-analyzer"; 2]);
}

#[test]
fn a_toolchain_chosen_by_name_needs_rustup_and_gives_way_to_one_named_in_tools_json() {
    let mut editor = Editor::start("rust alone", &["rustc"]);
    editor.write("../version", "1.90.0");
    let server = Fake::install(&editor.place, "rust-analyzer");
    let settings = editor.program("rustc").with_file_name(".config/superedit");
    fs::create_dir_all(&settings).unwrap();
    fs::write(settings.join("tools.json"), serde_json::json!({ "rust-analyzer": [server] }).to_string()).unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    assert_eq!(offers(&mut editor, "Rust").0, Ok("1.90.0".into()));
    choose(&mut editor, "Rust", Some("nightly"));
    editor.sync("main.rs", 1, "text");
    let told = refusal(&mut editor, "rust-analyzer", "nightly");
    assert!(told.starts_with("rustup was not found"), "{told}");
    assert_eq!(offers(&mut editor, "Rust").0, Err(told));

    editor.install("rustup");
    let command = serde_json::json!({ "rust-analyzer": ["rustup", "run", "stable", "rust-analyzer"] });
    fs::write(settings.join("tools.json"), command.to_string()).unwrap();
    choose(&mut editor, "Rust", Some("nightly"));
    let is_warning =
        |event: &Event| matches!(event, Event::Tool { name, state: ToolState::Missing { .. } } if name == "Rust");
    let Event::Tool { state: ToolState::Missing { hint }, .. } = editor.interface.wait_for(is_warning) else {
        unreachable!()
    };
    assert!(hint.contains("`rustup run`, so nightly, which you chose for this folder, is not used"), "{hint}");
    assert_eq!(editor.server("rustup").variables[2], None);
}

#[test]
fn a_chosen_zig_is_the_one_that_zls_is_told() {
    let mut editor = Editor::start("chosen zig", &["zig", "zls"]);
    editor.write("version", "0.17.1");
    let (usual, custom) = (text_of(&editor.program("zig")), text_of(&Fake::install(&editor.place, "zig-custom")));
    let chosen = vec![("Zig".to_owned(), custom.clone())];
    let open = Request::OpenFolder { path: text_of(&editor.folder), trusted: true, chosen };
    assert_eq!(editor.interface.ask(open), Ok(Response::Done));
    editor.sync("a.zig", 1, "text");
    let mut zls = editor.silent_server();
    assert_eq!(zls.expect("initialize")["params"]["initializationOptions"]["zig_exe_path"], custom.as_str());
    let first = |zls: &Fake| env::split_paths(zls.variables[1].as_ref().unwrap()).next().unwrap();
    assert_eq!(first(&zls), editor.place);
    let found = row("zig", "0.17.1", &format!("{usual} · named in tools.json, or found on PATH"));
    let (used, rows) = offers(&mut editor, "Zig");
    assert_eq!((used, &rows[1..]), (Ok("0.17.1".into()), &[found, chosen_row(&custom)][..]));

    // The one on PATH has the usual name, but ZLS may have a setting of its own, which must not win over a choice.
    choose(&mut editor, "Zig", Some(&usual));
    drop(zls);
    zls = editor.silent_server();
    assert_eq!(zls.expect("initialize")["params"]["initializationOptions"]["zig_exe_path"], usual.as_str());
    choose(&mut editor, "Zig", None);
    drop(zls);
    zls = editor.silent_server();
    assert!(zls.expect("initialize")["params"]["initializationOptions"].is_null());
    assert_eq!(first(&zls), Path::new(&usual).parent().unwrap());

    fs::remove_file(&custom).unwrap();
    choose(&mut editor, "Zig", Some(&custom));
    let told = refusal(&mut editor, "zls", &custom);
    assert!(told.starts_with(&format!("{custom} is not there.")), "{told}");
    assert_eq!(offers(&mut editor, "Zig").0, Err(told));
}

#[test]
fn nothing_is_looked_for_without_trust_and_a_search_ends_with_its_folder() {
    let mut editor = Editor::start("search", &["rustup"]);
    let folder = editor.folder.clone();
    editor.interface.open(&folder, false);
    let ask = Request::Environment { language: "Rust".into() };
    assert_eq!(editor.interface.ask(ask.clone()), Err(Failure::Untrusted));
    let choose = Request::ChooseEnvironment { language: "Rust".into(), choice: None };
    assert_eq!(editor.interface.ask(choose), Err(Failure::Untrusted));

    // This rustup never answers. Without the end, the answer would come after some seconds and name what failed.
    editor.write("hang", "");
    editor.interface.open(&folder, true);
    let id = editor.interface.request(ask);
    let rustup = editor.silent_server();
    editor.interface.open(&folder, true);
    assert_eq!(editor.interface.answer(id), Err(Failure::Stale));
    rustup.wait_until_killed();
    let unknown = editor.interface.ask(Request::Environment { language: "Lisp".into() });
    assert!(matches!(unknown, Err(Failure::Unsupported(_))), "{unknown:?}");
}
