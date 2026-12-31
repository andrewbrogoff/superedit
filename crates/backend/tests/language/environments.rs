//! Choosing the tools of a language: what is offered, that a choice counts at once, and that nothing takes the place of one that is gone.

use crate::fake::{Editor, Fake};
use crate::support::text_of;
use protocol::{Event, Failure, LanguageAsk, Offer, Request, Response, ToolState};
use std::path::Path;
use std::{env, fs};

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

/// Waits until the user is told why a server does not start, which must end with the way out. A fake server that the test dropped
/// a moment before may also have ended by itself, which is told too.
fn refusal(editor: &mut Editor, server: &str) -> String {
    let is_refusal = |event: &Event| {
        matches!(event, Event::Tool { name, state: ToolState::Stopped { last_error } }
            if name == server && last_error.ends_with(WAY_OUT))
    };
    let Event::Tool { state: ToolState::Stopped { last_error }, .. } = editor.interface.wait_for(is_refusal) else {
        unreachable!()
    };
    last_error
}

const WAY_OUT: &str =
    "\nYou chose this for the open folder. To choose again, click the name of the language in the bar on top.";

/// The line of a choice that is not among what was found: the end of its path, and below the list the whole of it.
fn chosen_row(choice: &str) -> [String; 3] {
    let name = Path::new(choice).file_name().unwrap().to_str().unwrap();
    row(name, "", &format!("{choice} · you chose it for this folder"))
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
    let mut editor = Editor::start("chosen python", &["ty"]);
    let other = editor.place.join("other one");
    let programs = other.join(if cfg!(windows) { "Scripts" } else { "bin" });
    fs::create_dir_all(&programs).unwrap();
    let (python, git) = (Fake::install(&programs, "python"), text_of(&Fake::install(&programs, "git")));
    fs::write(other.join("pyvenv.cfg"), format!("home = {}\nversion_info = 3.12.1\n", text_of(&editor.place))).unwrap();
    let (other, local) = (text_of(&other), editor.path(".venv"));
    let rule = "The environment that VIRTUAL_ENV named when superedit was started, or else .venv in the open folder, \
                or else your own Python.";

    // A backend that is started again hears the choice with the folder.
    let chosen = vec![("Python".to_owned(), other.clone())];
    let open = Request::OpenFolder { path: text_of(&editor.folder), trusted: true, chosen, history: None };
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
    // The debugger that we recommend for tools.json is no Python to ask for a version, and ty finds a Python by itself.
    assert_eq!(offers(&mut editor, "Python"), (Ok("no environment".into()), vec![row("Automatic", "", rule)]));
    editor.make_environment("3.13");
    ty.expect_stop();
    ty = started(&mut editor, "ty");
    let found = row(".venv", "3.13", &format!("{local} · in the open folder"));
    assert_eq!(offers(&mut editor, "Python"), (Ok(".venv".into()), vec![row("Automatic", "", rule), found]));

    // A part of a path counts from the open folder, wherever superedit was started, and `~` is the user's own folder.
    let home = editor.program("ty").parent().unwrap().to_owned();
    for (typed, place) in [(".venv", editor.folder.join(".venv")), ("~/../other one", home.join("../other one"))] {
        choose(&mut editor, "Python", Some(typed));
        ty.expect_stop();
        ty = started(&mut editor, "ty");
        assert_eq!(ty.variables[0], Some(text_of(&place)), "{typed}");
    }

    // `which python` names the Python of an environment. A program that is not there is not that one.
    let missing = format!("{}3.99", text_of(&python));
    choose(&mut editor, "Python", Some(&missing));
    ty.expect_stop();
    assert!(refusal(&mut editor, "ty").starts_with(&format!("{missing} is not there.")));
    // Nor is a program beside it that does not say that it is a Python.
    choose(&mut editor, "Python", Some(&git));
    let told = refusal(&mut editor, "ty");
    assert!(told.starts_with(&format!("{git} gave no version when asked: git version 2.56.1")), "{told}");
    assert_eq!(offers(&mut editor, "Python").0, Err(told.trim_end_matches(WAY_OUT).into()));
    choose(&mut editor, "Python", None);
    ty = started(&mut editor, "ty");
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

    // With conda on Windows, the Python lies in the environment's own folder.
    let conda = editor.place.join("conda");
    editor.write("../conda/conda-meta/history", "");
    if cfg!(not(windows)) {
        editor.write("../conda/bin/python", "");
    }
    choose(&mut editor, "Python", Some(&text_of(&Fake::install(&conda, "python"))));
    ty.expect_stop();
    ty = started(&mut editor, "ty");
    assert_eq!(ty.variables[2], Some(text_of(&conda)));

    let no_environment = "is neither a Python environment nor the Python of one.";
    for (choice, reason) in [(&*other, "is not there."), (&*text_of(&editor.folder), no_environment)] {
        if choice == other {
            fs::remove_dir_all(&other).unwrap();
        }
        choose(&mut editor, "Python", Some(choice));
        ty.expect_stop();
        let told = refusal(&mut editor, "ty");
        assert_eq!(editor.ask("a.py", LanguageAsk::Complete), Err(Failure::Failed(told.clone())));
        // The box is the way out, so it says only what is wrong, and the path once.
        let wrong = format!("{choice} {reason}");
        assert_eq!(told, format!("{wrong}{WAY_OUT}"));
        let (used, rows) = offers(&mut editor, "Python");
        assert_eq!((used, &rows.last().unwrap()[1..]), (Err(wrong.clone()), &[String::new(), wrong][..]));
        choose(&mut editor, "Python", None);
        ty = started(&mut editor, "ty");
        assert_eq!(ty.variables[0].as_ref(), Some(&local));
    }
    drop(ty);
    assert_eq!(editor.end(), ["ty"; 10]);
}

#[test]
fn the_tool_picker_and_language_server_use_the_choices_of_each_open_folder() {
    let mut editor = Editor::start("folder choices", &["ty"]);
    let choices = ["first", "second"].map(|name| {
        let folder = editor.place.join(name);
        let programs = folder.join(if cfg!(windows) { "Scripts" } else { "bin" });
        fs::create_dir_all(&programs).unwrap();
        Fake::install(&programs, "python");
        fs::write(folder.join("pyvenv.cfg"), format!("home = {}\nversion_info = 3.12.1\n", text_of(&editor.place)))
            .unwrap();
        text_of(&folder)
    });
    let folders = [editor.folder.clone(), editor.place.join("another project")];
    fs::create_dir(&folders[1]).unwrap();

    let mut previous: Option<Fake> = None;
    for (folder, choice) in folders.iter().zip(&choices) {
        let open = Request::OpenFolder {
            path: text_of(folder),
            trusted: true,
            chosen: vec![("Python".into(), choice.clone())],
            history: None,
        };
        assert_eq!(editor.interface.ask(open), Ok(Response::Done));
        editor.folder = folder.clone();
        assert_eq!(offers(&mut editor, "Python").1.last(), Some(&chosen_row(choice)));
        editor.sync("a.py", 1, "text");
        if let Some(server) = previous.take() {
            server.expect_stop();
        }
        let server = started(&mut editor, "ty");
        assert_eq!(server.folder, *folder);
        assert_eq!(server.variables[0].as_deref(), Some(choice.as_str()));
        previous = Some(server);
    }
    let last = previous.unwrap();
    assert_eq!(editor.end(), ["ty"; 2]);
    last.wait_until_killed();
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
    assert_eq!(rows[0][..2], ["Automatic", ""]);

    choose(&mut editor, "Rust", Some("nightly"));
    server.expect_stop();
    server = started(&mut editor, "rust-analyzer");
    assert_eq!(server.variables[2].as_deref(), Some("nightly"));
    let (used, rows) = offers(&mut editor, "Rust");
    assert_eq!((used, &rows[2]), (Ok("1.96.0".into()), &row("nightly", "1.96.0", &folders[1])));

    // What rustup says about a choice is passed on. Our advice about the toolchain of the project would be wrong here.
    fs::write(editor.place.join("missing-component"), "").unwrap();
    choose(&mut editor, "Rust", None);
    server.expect_stop();
    choose(&mut editor, "Rust", Some("nightly"));
    let told = refusal(&mut editor, "rust-analyzer");
    let advice = "\nIf rustup installed this toolchain, run `rustup component add rust-analyzer --toolchain nightly`.";
    assert!(told.contains("unknown binary 'rust-analyzer'") && told.ends_with(&format!("{advice}{WAY_OUT}")), "{told}");
    choose(&mut editor, "Rust", Some("gone"));
    let told = refusal(&mut editor, "rust-analyzer");
    assert!(told.contains("'gone' is not installed"), "{told}");
    assert!(!told.contains("rustup toolchain install") && !told.contains("rustup component add"), "{told}");
    let told = told.trim_end_matches(WAY_OUT).to_owned();
    let (used, rows) = offers(&mut editor, "Rust");
    assert_eq!((used, &rows[1..]), (Err(told.clone()), &[stable, rows[2].clone(), row("gone", "", &told)][..]));
    assert_eq!(editor.end(), ["rust-analyzer"; 2]);
}

#[test]
fn the_rust_choices_report_a_bad_rustup_setting_even_with_rustc_on_path() {
    let mut editor = Editor::trusted("bad rustup setting", &["rustc"]);
    editor.write("../version", "1.90.0");
    crate::toolchains::configure(&editor, serde_json::json!({ "rustup": [] }));
    for choice in [None, Some("nightly")] {
        choose(&mut editor, "Rust", choice);
        let (used, rows) = offers(&mut editor, "Rust");
        let reason = "tools.json gives no program for rustup";
        assert_eq!(used, Err(reason.into()), "{choice:?}");
        assert_eq!(rows.last().unwrap()[2], reason);
    }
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
    let told = refusal(&mut editor, "rust-analyzer");
    let wrong = "rustup was not found, and only rustup can start the toolchain nightly.";
    assert_eq!((told, offers(&mut editor, "Rust").0), (format!("{wrong}{WAY_OUT}"), Err(wrong.into())));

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
    let (usual, custom) = (text_of(&editor.program("zig")), text_of(&Fake::install(&editor.place, "zig.custom")));
    let chosen = vec![("Zig".to_owned(), custom.clone())];
    let open = Request::OpenFolder { path: text_of(&editor.folder), trusted: true, chosen, history: None };
    assert_eq!(editor.interface.ask(open), Ok(Response::Done));
    editor.sync("a.zig", 1, "text");
    let mut zls = editor.silent_server();
    assert_eq!(zls.expect("initialize")["params"]["initializationOptions"]["zig_exe_path"], custom.as_str());
    let first = |zls: &Fake| env::split_paths(zls.variables[1].as_ref().unwrap()).next().unwrap();
    assert_eq!(first(&zls), editor.place);
    let name = Path::new(&usual).file_name().unwrap().to_str().unwrap(); // `zig.exe` on Windows
    let found = row(name, "0.17.1", &format!("{usual} · named in tools.json, or found on PATH"));
    let (used, rows) = offers(&mut editor, "Zig");
    assert_eq!((used, &rows[1..]), (Ok("0.17.1".into()), &[found, chosen_row(&custom)][..]));

    // The one on PATH has the usual name, but ZLS may have a setting of its own, which must not win over a choice.
    choose(&mut editor, "Zig", Some(&usual));
    drop(zls);
    zls = editor.silent_server();
    assert_eq!(zls.expect("initialize")["params"]["initializationOptions"]["zig_exe_path"], usual.as_str());
    // A part of a path counts from the open folder.
    let name = Path::new(&custom).file_name().unwrap();
    choose(&mut editor, "Zig", Some(Path::new("..").join(name).to_str().unwrap()));
    drop(zls);
    zls = editor.silent_server();
    let from_folder = text_of(&editor.folder.join("..").join(name));
    assert_eq!(zls.expect("initialize")["params"]["initializationOptions"]["zig_exe_path"], from_folder.as_str());
    choose(&mut editor, "Zig", None);
    drop(zls);
    zls = editor.silent_server();
    assert!(zls.expect("initialize")["params"]["initializationOptions"].is_null());
    assert_eq!(first(&zls), Path::new(&usual).parent().unwrap());

    // Nor is ZLS told to use a file that cannot be run, one that is gone, a folder, or another program.
    drop(zls);
    fs::remove_file(&custom).unwrap();
    fs::write(&custom, "no program").unwrap();
    let (folder, git) = (text_of(&editor.place), text_of(&Fake::install(&editor.place, "git")));
    let wrong = [
        (&custom, format!("Cannot check {custom}: ")),
        (&custom, format!("{custom} is not there.")),
        (&folder, format!("{folder} is a folder, and not the program zig.")),
        (&git, format!("{git} gave no version when asked: git version 2.56.1")),
    ];
    for (choice, wrong) in wrong {
        choose(&mut editor, "Zig", Some(choice));
        let told = refusal(&mut editor, "zls");
        assert!(told.starts_with(&wrong), "{told}");
        assert_eq!(offers(&mut editor, "Zig").0, Err(told.trim_end_matches(WAY_OUT).into()));
        let _ = fs::remove_file(&custom);
    }

    // What was chosen is also used where no other Zig is found.
    fs::remove_file(&usual).unwrap();
    Fake::install(&editor.place, "zig.custom");
    choose(&mut editor, "Zig", Some(&custom));
    zls = editor.silent_server();
    assert_eq!(zls.expect("initialize")["params"]["initializationOptions"]["zig_exe_path"], custom.as_str());
    let (used, rows) = offers(&mut editor, "Zig");
    assert_eq!((used, &rows[1..]), (Ok("0.17.1".into()), &[chosen_row(&custom)][..]));
    assert_eq!(editor.end(), ["zls"; 5]);
}

#[test]
fn a_start_that_another_choice_overtook_answers_no_question() {
    let mut editor = Editor::trusted("overtaken", &["rustup", "rust-analyzer"]);
    // This rustup never answers. Without the new choice, the start would fail after some seconds, and the question with it.
    editor.write("hang", "");
    editor.sync("main.rs", 1, "text");
    let rustup = editor.silent_server();
    fs::remove_file(editor.folder.join("hang")).unwrap();
    choose(&mut editor, "Rust", Some("nightly"));
    let completion = editor.request("main.rs", LanguageAsk::Complete);
    rustup.wait_until_killed();
    let mut server = started(&mut editor, "rust-analyzer");
    assert_eq!(server.variables[2].as_deref(), Some("nightly"));
    let question = server.expect("textDocument/completion");
    server.reply(&question, serde_json::Value::Null);
    assert_eq!(editor.interface.answer(completion), Ok(Response::Completions(vec![])));
    // Nor is the user told that the start for the old choice took too long.
    let of_server = |event: &Event| matches!(event, Event::Tool { name, .. } if name == "rust-analyzer");
    let first = editor.interface.wait_for(of_server);
    assert!(!matches!(first, Event::Tool { state: ToolState::Stopped { .. }, .. }), "{first:?}");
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

    // This rustup never answers. Only the newest search counts, so the next one does not wait behind it.
    editor.write("hang", "");
    editor.interface.open(&folder, true);
    let old = editor.interface.request(ask.clone());
    let rustup = editor.silent_server();
    fs::remove_file(folder.join("hang")).unwrap();
    let new = editor.interface.request(ask.clone());
    assert_eq!(editor.interface.answer(old), Err(Failure::Stale));
    rustup.wait_until_killed();
    assert!(matches!(editor.interface.answer(new), Ok(Response::Environment { used: Ok(_), .. })));

    // Without the end, the answer would come after some seconds and name what failed.
    editor.write("hang", "");
    let id = editor.interface.request(ask);
    let rustup = editor.silent_server();
    editor.interface.open(&folder, true);
    assert_eq!(editor.interface.answer(id), Err(Failure::Stale));
    rustup.wait_until_killed();
    let unknown = editor.interface.ask(Request::Environment { language: "Lisp".into() });
    assert!(matches!(unknown, Err(Failure::Unsupported(_))), "{unknown:?}");
}

/// A server that ended three times before it answered anything is not started again, until the user chooses other tools.
#[test]
fn a_choice_gives_a_server_that_ended_too_often_all_its_chances_again() {
    let mut editor = Editor::trusted("chances", &["ty"]);
    for version in 1..=3 {
        editor.sync("a.py", version, "text");
        drop(editor.silent_server());
        editor.wait_for_end_of("ty");
    }
    let refused = editor.ask("a.py", LanguageAsk::Complete);
    assert!(matches!(&refused, Err(Failure::Failed(reason)) if reason.contains("ty is not running")), "{refused:?}");
    choose(&mut editor, "Python", None);
    drop(editor.silent_server());
    editor.wait_for_end_of("ty");
    editor.sync("a.py", 4, "text");
    drop(editor.silent_server());
    assert_eq!(editor.end().len(), 5);
}
