//! When a rename is asked, and which warning comes with it. The design document says why each server needs its own rule.
//! Here the test decides when the server is ready. `real_servers.rs` checks the same rules against the real ones.

use crate::fake::{CONTENT_MODIFIED, Fake, edit, range, rename, tool};
use crate::folder::Folder;
use protocol::{Event, Failure, LanguageAsk, Response, ToUi, ToolState, UncheckedTypes};
use serde_json::{Value, json};
use std::fs;
use std::time::{Duration, Instant};

/// Waits for the rename question, answers it, and returns the warning that comes with the rename.
fn finish_rename(fake: &mut Fake, id: u64, address: &str) -> Option<String> {
    let question = fake.expect("textDocument/rename");
    answer_rename(fake, id, &question, address)
}

fn answer_rename(fake: &mut Fake, id: u64, question: &Value, address: &str) -> Option<String> {
    fake.reply(question, json!({ "changes": { address: [edit(0, 0, 3)] } }));
    match fake.answer_to(id) {
        Ok(Response::Rename { warning, .. }) => warning,
        other => panic!("{other:?}"),
    }
}

/// The number is that of the text, counted from the start of the server.
fn no_problems(fake: &mut Fake, address: &str, number: i64) {
    let report = json!({ "uri": address, "version": number, "diagnostics": [] });
    fake.notify("textDocument/publishDiagnostics", report);
}

fn progress(fake: &mut Fake, kind: &str, message: Value) {
    fake.notify("$/progress", json!({ "token": "loading", "value": { "kind": kind, "message": message } }));
}

fn is_silent(fake: &mut Fake) -> bool {
    fake.read_until_silence().is_empty()
}

#[test]
fn ty_is_asked_at_once() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start("ty", &folder);
    fake.open(&folder.path("a.py"), 1, "old");
    fake.ask(1, &folder.path("a.py"), (0, 0), rename());
    assert_eq!(finish_rename(&mut fake, 1, &folder.address("a.py")), None);
}

#[test]
fn typescript_warns_if_no_configuration_covers_the_file() {
    let folder = Folder::with(&[]);
    let (path, address) = (folder.path("a.js"), folder.address("a.js"));
    let mut fake = Fake::start("tsc", &folder);
    fake.open(&path, 1, "old");
    for (id, info, warns) in [
        (1, json!({ "configFilePath": folder.path("jsconfig.json") }), false),
        (2, json!({ "configFilePath": "" }), true),
        (3, Value::Null, true),
    ] {
        fake.ask(id, &path, (0, 0), rename());
        let question = fake.expect("custom/projectInfo");
        assert_eq!(question["params"], json!({ "textDocument": { "uri": address } }));
        fake.reply(&question, info);
        let warning = finish_rename(&mut fake, id, &address);
        assert_eq!(warning.is_some_and(|warning| warning.contains("jsconfig.json")), warns);
    }
    // A jsconfig.json would not cover this one.
    fake.open(&folder.path("a.tsx"), 1, "old");
    fake.ask(4, &folder.path("a.tsx"), (0, 0), rename());
    let question = fake.expect("custom/projectInfo");
    fake.reply(&question, Value::Null);
    let warning = finish_rename(&mut fake, 4, &folder.address("a.tsx")).unwrap();
    assert!(warning.contains("Add a tsconfig.json") && !warning.contains("jsconfig.json"), "{warning}");
}

/// The server reads a file by this name, and not by its ending.
#[test]
fn typescript_hears_which_form_of_javascript_a_file_has() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start("tsc", &folder);
    for (file, language) in [
        ("a.mjs", "javascript"),
        ("a.jsx", "javascriptreact"),
        ("a.ts", "typescript"),
        ("a.d.cts", "typescript"),
        ("a b.tsx", "typescriptreact"),
    ] {
        let opened = fake.open(&folder.path(file), 1, "text");
        assert_eq!(opened["params"]["textDocument"]["languageId"], language, "{file}");
    }
}

/// One folder can have several paths. On Windows, even a folder without links has two.
#[cfg(unix)]
#[test]
fn a_part_of_the_open_folder_is_recognised_behind_a_link() {
    let folder = Folder::with(&[("lib/a.js", "old"), ("lib/jsconfig.json", "{}")]);
    std::os::unix::fs::symlink(folder.root(), folder.path("link")).unwrap();
    let mut fake = Fake::start("tsc", &folder);
    fake.open(&folder.path("lib/a.js"), 1, "old");
    for (id, config, warns) in
        [(1, "lib/jsconfig.json", true), (2, "link/lib/jsconfig.json", true), (3, "link/jsconfig.json", false)]
    {
        fake.ask(id, &folder.path("lib/a.js"), (0, 0), rename());
        let question = fake.expect("custom/projectInfo");
        fake.reply(&question, json!({ "configFilePath": folder.path(config) }));
        let warning = finish_rename(&mut fake, id, &folder.address("lib/a.js"));
        assert_eq!(warning.is_some(), warns);
        assert!(warning.is_none_or(|warning| warning.contains("`lib`")));
    }
}

#[test]
fn typescript_miscounts_after_a_byte_order_mark_so_such_a_file_must_be_open() {
    let folder = Folder::with(&[("b.js", "\u{feff}old")]);
    let path = folder.path("a.js");
    let mut fake = Fake::start("tsc", &folder);
    fake.open(&path, 1, "old");
    let rename_b = |fake: &mut Fake, id| {
        fake.ask(id, &path, (0, 0), rename());
        let question = fake.expect("custom/projectInfo");
        fake.reply(&question, Value::Null);
        let question = fake.expect("textDocument/rename");
        fake.reply(&question, json!({ "changes": { folder.address("b.js"): [edit(0, 0, 3)] } }));
        fake.answer_to(id)
    };
    let Err(Failure::Failed(reason)) = rename_b(&mut fake, 1) else { panic!("the edit is in the wrong place") };
    assert!(reason.contains("Open that file"));
    fake.open(&folder.path("b.js"), 1, "\u{feff}old");
    assert!(rename_b(&mut fake, 2).is_ok());
}

/// Before that, it takes the code for that of the first edition, and rustfmt refuses all that is newer. The others know no editions.
#[test]
fn only_rust_analyzer_loads_the_project_before_it_reformats() {
    let format = LanguageAsk::Format { tab: 4, spaces: true };
    let folder = Folder::with(&[("build.zig", ""), ("compile_commands.json", "[]")]);
    for (server, file) in [("ruff", "a.py"), ("tsc", "a.js"), ("clangd", "a.c"), ("zls", "a.zig")] {
        let mut fake = Fake::start(server, &folder);
        fake.open(&folder.path(file), 1, "old");
        fake.ask(1, &folder.path(file), (0, 0), format.clone());
        fake.expect("textDocument/formatting");
    }
    let mut fake = Fake::start("rust-analyzer", &folder);
    fake.open(&folder.path("a.rs"), 1, "old");
    fake.ask(1, &folder.path("a.rs"), (0, 0), format);
    assert!(is_silent(&mut fake));
    fake.notify("experimental/serverStatus", json!({ "quiescent": true, "health": "ok" }));
    let question = fake.expect("textDocument/formatting");
    fake.reply(&question, Value::Null);
    assert_eq!(fake.answer_to(1), Ok(Response::Edits(vec![])));
}

#[test]
fn rust_analyzer_is_asked_once_it_is_quiet() {
    let folder = Folder::with(&[]);
    let (path, address) = (folder.path("a.rs"), folder.address("a.rs"));
    let mut fake = Fake::start("rust-analyzer", &folder);
    let status = |fake: &mut Fake, quiet: bool, health: &str, message: Value| {
        fake.notify("experimental/serverStatus", json!({ "quiescent": quiet, "health": health, "message": message }));
    };
    fake.open(&path, 1, "old");
    fake.ask(1, &path, (0, 0), rename());
    status(&mut fake, false, "ok", Value::Null);
    // It reports on many other tasks, which end long before it is ready.
    progress(&mut fake, "end", Value::Null);
    assert!(is_silent(&mut fake));
    status(&mut fake, true, "ok", Value::Null);
    fake.catch_up(&address);
    assert_eq!(finish_rename(&mut fake, 1, &address), None);

    for health in ["warning", "error"] {
        status(&mut fake, true, health, "no Cargo.toml".into());
        fake.ask(2, &path, (0, 0), rename());
        fake.catch_up(&address);
        let warning = finish_rename(&mut fake, 2, &address).unwrap();
        assert!(warning.contains("no Cargo.toml"), "{warning}");
    }

    // If it refuses, that problem is the likely reason.
    fake.ask(3, &path, (0, 0), rename());
    fake.catch_up(&address);
    let question = fake.expect("textDocument/rename");
    fake.reply_error(&question, -32602, "No references found");
    let Err(Failure::Failed(reason)) = fake.answer_to(3) else { panic!("it should fail") };
    assert!(reason.contains("No references found") && reason.contains("no Cargo.toml"), "{reason}");
}

/// The other document may use the name now, and a server that had not read it yet would leave it out without a word.
#[test]
fn a_rename_is_refused_if_any_open_document_changed_since() {
    let folder = Folder::with(&[]);
    let (path, address, other) = (folder.path("a.rs"), folder.address("a.rs"), folder.path("b.rs"));
    let mut fake = Fake::start("rust-analyzer", &folder);
    let nothing_to_change = json!({ "changes": {} });
    fake.open(&path, 1, "old");
    fake.open(&other, 1, "");

    // While the rename waits for the server to read the project.
    fake.ask(1, &path, (0, 0), rename());
    fake.sync(&other, 2, "old");
    fake.expect("textDocument/didChange");
    fake.notify("experimental/serverStatus", json!({ "quiescent": true, "health": "ok" }));
    fake.catch_up(&address);
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, nothing_to_change.clone());
    assert_eq!(fake.answer_to(1), Err(Failure::Stale));

    // While the server works on it. It may notice, and then answer about the newer text.
    fake.ask(2, &path, (0, 0), rename());
    fake.catch_up(&address);
    let question = fake.expect("textDocument/rename");
    fake.sync(&other, 3, "");
    fake.expect("textDocument/didChange");
    fake.reply_error(&question, CONTENT_MODIFIED, "content modified");
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, nothing_to_change.clone());
    assert_eq!(fake.answer_to(2), Err(Failure::Stale));

    // Closing a tab can throw away text that was not saved.
    fake.ask(3, &path, (0, 0), rename());
    fake.catch_up(&address);
    let question = fake.expect("textDocument/rename");
    fake.client().close(&other);
    fake.expect("textDocument/didClose");
    fake.reply(&question, nothing_to_change);
    assert_eq!(fake.answer_to(3), Err(Failure::Stale));

    // A document can be opened and changed before the server hears of it for the first time.
    fake.ask(4, &path, (0, 0), rename());
    fake.catch_up(&address);
    let question = fake.expect("textDocument/rename");
    fake.open(&other, 2, "old");
    fake.reply(&question, json!({ "changes": {} }));
    assert_eq!(fake.answer_to(4), Err(Failure::Stale));

    fake.ask(5, &path, (0, 0), rename());
    fake.catch_up(&address);
    assert_eq!(finish_rename(&mut fake, 5, &address), None);

    // Every other answer is still of use.
    fake.ask(6, &path, (0, 0), LanguageAsk::Definition);
    let question = fake.expect("textDocument/definition");
    fake.sync(&other, 3, "older");
    fake.expect("textDocument/didChange");
    fake.reply(&question, Value::Null);
    assert_eq!(fake.answer_to(6), Ok(Response::Locations(vec![])));
}

#[test]
fn a_question_that_a_change_interrupts_is_asked_again() {
    let folder = Folder::with(&[]);
    let (path, address) = (folder.path("a.rs"), folder.address("a.rs"));
    let mut fake = Fake::start("rust-analyzer", &folder);
    let quiet = |fake: &mut Fake, quiet: bool| {
        fake.notify("experimental/serverStatus", json!({ "quiescent": quiet, "health": "ok" }));
    };
    fake.open(&path, 1, "old");
    quiet(&mut fake, true);
    fake.ask(1, &path, (0, 0), rename());
    fake.catch_up(&address);
    let question = fake.expect("textDocument/rename");
    quiet(&mut fake, false);
    fake.reply_error(&question, CONTENT_MODIFIED, "content modified");
    assert!(is_silent(&mut fake));
    quiet(&mut fake, true);
    assert_eq!(finish_rename(&mut fake, 1, &address), None);

    // The other questions too, but not once the user has typed.
    let definition = (LanguageAsk::Definition, "textDocument/definition");
    for (file, (ask, method)) in [("b.rs", definition), ("c.rs", (LanguageAsk::Complete, "textDocument/completion"))] {
        let path = folder.path(file);
        fake.open(&path, 1, "old");
        fake.ask(2, &path, (0, 0), ask.clone());
        let question = fake.expect(method);
        fake.reply_error(&question, CONTENT_MODIFIED, "content modified");
        let again = fake.expect(method);
        assert_eq!(again["params"], question["params"]);
        fake.reply(&again, Value::Null);
        assert!(fake.answer_to(2).is_ok());

        fake.ask(3, &path, (0, 0), ask);
        let question = fake.expect(method);
        fake.sync(&path, 2, "older");
        fake.expect("textDocument/didChange");
        fake.reply_error(&question, CONTENT_MODIFIED, "content modified");
        assert_eq!(fake.answer_to(3), Err(Failure::Stale));
    }
}

/// The user sees this, so that nobody wonders why suggestions are missing.
#[test]
fn a_server_is_starting_until_it_has_loaded_the_project() {
    let folder = Folder::with(&[]);
    for server in ["rust-analyzer", "clangd", "zls"] {
        // Until it says something about this, it counts as ready, because it may never do so.
        let mut fake = Fake::start(server, &folder);
        let load = |fake: &mut Fake, is_loading: bool| match server {
            "rust-analyzer" => {
                fake.notify("experimental/serverStatus", json!({ "quiescent": !is_loading, "health": "ok" }));
            }
            _ => progress(fake, if is_loading { "begin" } else { "end" }, Value::Null),
        };
        // Each is said only once. It can load again, such as after a change of `Cargo.toml`.
        for (is_loading, state) in [(true, ToolState::Starting), (false, ToolState::Ready), (true, ToolState::Starting)]
        {
            load(&mut fake, is_loading);
            load(&mut fake, is_loading);
            assert_eq!(fake.next_news(), tool(server, state));
        }
    }
}

/// Whoever asks for the documentation wants to know now why there is none.
#[test]
fn documentation_that_is_missing_while_the_project_loads_does_not_mean_that_there_is_none() {
    let folder = Folder::with(&[]);
    let path = folder.path("a");
    let mut last_question = 0;
    let mut ask = |fake: &mut Fake, contents: Value| {
        last_question += 1;
        fake.ask(last_question, &path, (0, 0), LanguageAsk::Hover);
        let question = fake.expect("textDocument/hover");
        fake.reply(&question, contents);
        fake.answer_to(last_question)
    };
    let nothing = || Ok(Response::Documentation(String::new()));
    for server in ["rust-analyzer", "clangd", "ty"] {
        let mut fake = Fake::start(server, &folder);
        fake.open(&path, 1, "old");
        let reason = format!("{server} is still loading the project. Try again in a moment.");
        let still_loading = Err(Failure::Failed(reason));
        // Only rust-analyzer always loads something, even if it has not said so yet.
        let is_rust = server == "rust-analyzer";
        assert_eq!(ask(&mut fake, Value::Null), if is_rust { still_loading.clone() } else { nothing() });
        if server == "ty" {
            continue; // It never says anything about loading.
        }
        let load = |fake: &mut Fake, is_loading: bool| {
            match is_rust {
                true => fake.notify("experimental/serverStatus", json!({ "quiescent": !is_loading, "health": "ok" })),
                false => progress(fake, if is_loading { "begin" } else { "end" }, Value::Null),
            }
            fake.read_until_silence(); // It has heard that before the next question.
        };
        load(&mut fake, true);
        assert_eq!(ask(&mut fake, Value::Null), still_loading);
        assert_eq!(ask(&mut fake, json!({ "contents": "known" })), Ok(Response::Documentation("known".into())));
        load(&mut fake, false);
        assert_eq!(ask(&mut fake, Value::Null), nothing());
    }
}

/// rust-analyzer answers at once, also while it loads the project. It just finds nothing then.
#[test]
fn a_definition_that_is_not_found_while_the_project_loads_is_asked_for_again() {
    let folder = Folder::with(&[("a.rs", "old")]);
    let (path, address) = (folder.path("a.rs"), folder.address("a.rs"));
    let mut fake = Fake::start("rust-analyzer", &folder);
    let place = json!([{ "uri": address, "range": range(0, 0, 3) }]);
    let quiet = |fake: &mut Fake, quiet: bool| {
        fake.notify("experimental/serverStatus", json!({ "quiescent": quiet, "health": "ok" }));
    };
    let is_found = |answer: Result<Response, Failure>| match answer {
        Ok(Response::Locations(found)) => !found.is_empty(),
        other => panic!("{other:?}"),
    };
    fake.open(&path, 1, "old");
    // One that is found already does not wait.
    fake.ask(1, &path, (0, 0), LanguageAsk::Definition);
    let question = fake.expect("textDocument/definition");
    fake.reply(&question, place.clone());
    assert!(is_found(fake.answer_to(1)));

    fake.ask(2, &path, (0, 0), LanguageAsk::Definition);
    let question = fake.expect("textDocument/definition");
    let start = Instant::now();
    fake.reply(&question, json!([]));
    // After a pause it is asked for again, because it may be found long before everything is loaded.
    let question = fake.expect("textDocument/definition");
    assert!(start.elapsed() >= Duration::from_secs(1), "{:?}", start.elapsed());
    fake.reply(&question, json!([]));
    quiet(&mut fake, true);
    // The project is loaded once more while the server looks. The answer is from before and comes after the news.
    let question = fake.expect("textDocument/definition");
    quiet(&mut fake, false);
    quiet(&mut fake, true);
    fake.reply(&question, json!([]));
    let question = fake.expect("textDocument/definition");
    fake.reply(&question, place);
    assert!(is_found(fake.answer_to(2)));

    // Now there really is none. The server repeats that it is ready, as it does when its health changes.
    fake.ask(3, &path, (0, 0), LanguageAsk::Definition);
    let question = fake.expect("textDocument/definition");
    quiet(&mut fake, true);
    fake.reply(&question, json!([]));
    assert!(!is_found(fake.answer_to(3)));
}

/// Unlike after a rename, nothing is lost if the list lacks some. So it says that, and does not wait as long.
#[test]
fn uses_wait_for_the_project_but_not_for_ever() {
    let folder = Folder::with(&[("a.rs", "old")]);
    let (path, address) = (folder.path("a.rs"), folder.address("a.rs"));
    let mut fake = Fake::start("rust-analyzer", &folder);
    let quiet = |fake: &mut Fake, quiet: bool| {
        fake.notify("experimental/serverStatus", json!({ "quiescent": quiet, "health": "ok" }));
    };
    let place = json!([{ "uri": address, "range": range(0, 0, 3) }]);
    let warning = |answer: Result<Response, Failure>, lines: usize| match answer {
        Ok(Response::Uses { files, warning, .. }) if files.len() == lines => warning,
        other => panic!("{other:?}"),
    };
    fake.open(&path, 1, "old");
    quiet(&mut fake, false);
    fake.ask(1, &path, (0, 0), LanguageAsk::Uses);
    assert!(is_silent(&mut fake));
    let start = Instant::now();
    fake.catch_up(&address);
    assert!(start.elapsed() > Duration::from_secs(5), "{:?}", start.elapsed());
    let question = fake.expect("textDocument/references");
    fake.reply(&question, place.clone());
    let early = warning(fake.answer_to(1), 1).unwrap();
    assert!(early.contains("rust-analyzer is still loading the project"), "{early}");

    // That it finds nothing then means nothing, so it is asked again.
    fake.ask(2, &path, (0, 0), LanguageAsk::Uses);
    fake.catch_up(&address);
    let question = fake.expect("textDocument/references");
    fake.reply(&question, json!([]));
    let question = fake.expect("textDocument/references");
    quiet(&mut fake, true);
    fake.reply(&question, json!([]));
    let question = fake.expect("textDocument/references");
    fake.reply(&question, place.clone());
    assert_eq!(warning(fake.answer_to(2), 1), None);
}

/// The time after which a list may come early can pass before the server has even started.
#[test]
fn a_server_that_starts_slowly_is_still_asked_for_uses() {
    let folder = Folder::with(&[("a.py", "old")]);
    let mut fake = Fake::silent("ty", &folder, "");
    let hello = fake.expect("initialize");
    fake.sync(&folder.path("a.py"), 1, "old");
    fake.ask(1, &folder.path("a.py"), (0, 0), LanguageAsk::Uses);
    std::thread::sleep(Duration::from_secs(11));
    fake.reply(&hello, json!({ "capabilities": {} }));
    fake.expect("initialized");
    fake.expect("textDocument/didOpen");
    let question = fake.expect("textDocument/references");
    fake.reply(&question, Value::Null);
    assert!(matches!(fake.answer_to(1), Ok(Response::Uses { .. })));
}

#[test]
fn uses_come_with_a_warning_if_the_server_sees_only_a_part() {
    let folder = Folder::with(&[("part/build.zig", ".imports"), ("part/a.zig", "old")]);
    let (path, address) = (folder.path("part/a.zig"), folder.address("part/a.zig"));
    let mut fake = Fake::start("zls", &folder);
    fake.open(&path, 1, "old");
    fake.ask(1, &path, (0, 0), LanguageAsk::Uses);
    let (_, question) = fake.expect_made_up_file("textDocument/references", &address);
    fake.reply(&question, json!([]));
    progress(&mut fake, "end", "Success".into());
    let question = fake.expect("textDocument/references");
    assert_eq!(question["params"]["textDocument"]["uri"], address);
    fake.reply(&question, Value::Null);
    let answer = fake.answer_to(1);
    let Ok(Response::Uses { warning: Some(warning), .. }) = &answer else { panic!("{answer:?}") };
    assert!(warning.contains("Files in other modules") && warning.contains("Files outside `part`"), "{warning}");
}

#[test]
fn clangd_must_have_checked_every_open_document_and_read_the_project() {
    let folder = Folder::with(&[("a.c", "old")]);
    folder.write("compile_commands.json", json!([compile_command(&folder, "a.c")]).to_string());
    let (path, address) = (folder.path("a.c"), folder.address("a.c"));
    let mut fake = Fake::start("clangd", &folder);
    fake.open(&path, 1, "old");
    fake.open(&folder.path("b.c"), 1, "old");
    fake.ask(1, &path, (0, 0), rename());
    progress(&mut fake, "begin", Value::Null);
    no_problems(&mut fake, &address, 1);
    no_problems(&mut fake, &folder.address("b.c"), 2);
    progress(&mut fake, "report", "1/2".into());
    assert!(is_silent(&mut fake));
    progress(&mut fake, "end", Value::Null);
    assert_eq!(finish_rename(&mut fake, 1, &address), None);

    // Now a document it has not checked yet is what it waits for.
    fake.open(&folder.path("c.c"), 1, "old");
    fake.ask(2, &path, (0, 0), rename());
    assert!(is_silent(&mut fake));
    no_problems(&mut fake, &folder.address("c.c"), 3);
    assert_eq!(finish_rename(&mut fake, 2, &address), None);

    // And so is a newer text of one, until it has reported on that.
    fake.sync(&folder.path("c.c"), 2, "newer");
    fake.expect("textDocument/didChange");
    fake.ask(3, &path, (0, 0), rename());
    no_problems(&mut fake, &folder.address("c.c"), 3);
    assert!(is_silent(&mut fake));
    no_problems(&mut fake, &folder.address("c.c"), 4);
    assert_eq!(finish_rename(&mut fake, 3, &address), None);
}

/// What a build tool writes about one source file.
fn compile_command(folder: &Folder, file: &str) -> Value {
    json!({ "directory": folder.root(), "file": file, "command": format!("clang -c {file}") })
}

#[test]
fn clangd_warns_without_a_usable_compile_commands_file() {
    // The file is `sub/a.c`. All of this was measured with the real clangd.
    let cases: [(&[(&str, &str)], bool); 8] = [
        (&[], false),
        (&[("compile_commands.json", "[]")], false),
        (&[("compile_commands.json", "[{")], false),
        (&[("sub/compile_commands.json", "LIST")], true),
        (&[("build/compile_commands.json", "LIST")], true),
        (&[("sub/compile_commands.json", "[]"), ("compile_commands.json", "LIST")], false),
        (&[("sub/compile_commands.json", "[{"), ("compile_commands.json", "LIST")], true),
        (&[("compile_commands.json", "[]"), ("build/compile_commands.json", "LIST")], false),
    ];
    for (files, usable) in cases {
        let folder = Folder::with(&[("sub/a.c", "old")]);
        let list = json!([compile_command(&folder, "sub/a.c")]).to_string();
        for (name, text) in files {
            folder.write(name, text.replace("LIST", &list));
        }
        assert_eq!(waits_for_the_index(&folder), usable, "{files:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_pipe_instead_of_a_compile_commands_file_does_not_block_clangd() {
    let folder = Folder::with(&[("sub/a.c", "old")]);
    let pipe = folder.path("sub/compile_commands.json");
    assert!(std::process::Command::new("mkfifo").arg(pipe).status().unwrap().success());
    folder.write("compile_commands.json", json!([compile_command(&folder, "sub/a.c")]).to_string());
    assert!(waits_for_the_index(&folder));
}

#[test]
fn clangd_waits_only_for_a_list_that_it_accepts_and_that_names_a_file() {
    let folder = Folder::with(&[("sub/a.c", "old")]);
    let real = || compile_command(&folder, "sub/a.c");
    let with = |key: &str, value: Value| {
        let mut entry = real();
        entry[key] = value;
        entry
    };
    let without = |key: &str| {
        let mut entry = real();
        entry.as_object_mut().unwrap().remove(key);
        entry
    };
    let mut arguments = without("command");
    arguments["arguments"] = json!(["clang", "-c", "sub/a.c"]);
    let elsewhere = with("directory", folder.path("not on this computer").into());
    // This file exists, but only as seen from the folder in which the tests run.
    let mut relative = with("directory", ".".into());
    relative["file"] = "src/lib.rs".into();
    // Whether clangd ever says that it has finished was measured with the real one, for each of these.
    for (list, usable) in [
        (json!([real(), compile_command(&folder, "missing.c")]), true),
        (json!([elsewhere, real()]), true),
        (json!([arguments]), true),
        (json!([with("output", "a.o".into())]), true),
        (json!([elsewhere]), false),
        (json!([relative]), false),
        (json!([real(), {}]), false),
        (json!([{}]), false),
        (json!([without("command")]), false),
        (json!([without("directory")]), false),
        (json!([without("file")]), false),
        (json!([with("other", "x".into())]), false),
        (json!([with("file", "".into())]), false),
    ] {
        folder.write("compile_commands.json", list.to_string());
        assert_eq!(waits_for_the_index(&folder), usable, "{list}");
    }
}

/// Renames in `sub/a.c`. Returns whether that waits until clangd has read the project. If not, it must come with a warning.
fn waits_for_the_index(folder: &Folder) -> bool {
    let (path, address) = (folder.path("sub/a.c"), folder.address("sub/a.c"));
    let mut fake = Fake::start("clangd", folder);
    fake.open(&path, 1, "old");
    fake.ask(1, &path, (0, 0), rename());
    assert!(is_silent(&mut fake));
    no_problems(&mut fake, &address, 1);
    let mut questions = fake.read_until_silence();
    let waits = questions.is_empty();
    if waits {
        progress(&mut fake, "end", Value::Null);
        questions.push(fake.expect("textDocument/rename"));
    }
    let warning = answer_rename(&mut fake, 1, &questions[0], &address);
    assert_eq!(warning.is_some_and(|warning| warning.contains("compile_commands.json")), !waits);
    waits
}

#[test]
fn zls_is_first_asked_something_that_makes_it_load_the_project() {
    for (outcome, warns) in [("Success", false), ("Failed", true)] {
        // Of two projects, ZLS takes the outer one.
        let folder = Folder::with(&[("project/build.zig", ""), ("project/inner/build.zig", "")]);
        let (path, address) = (folder.path("project/inner/a.zig"), folder.address("project/inner/a.zig"));
        folder.write("project/inner/a.zig", "old");
        let mut fake = Fake::start("zls", &folder);
        fake.open(&path, 1, "old");
        fake.ask(1, &path, (0, 2), rename());
        // It loads the project only for a public name, so the question must not depend on what is under the caret.
        let (made_up, question) = fake.expect_made_up_file("textDocument/references", &address);
        assert_eq!(question["params"]["textDocument"]["uri"], made_up["uri"]);
        let caret = question["params"]["position"]["character"].as_u64().unwrap() as usize;
        assert!(made_up["text"].as_str().unwrap()[..caret].ends_with("pub const "));
        fake.reply(&question, json!([]));
        progress(&mut fake, "begin", Value::Null);
        assert!(is_silent(&mut fake));
        progress(&mut fake, "end", outcome.into());
        let warning = finish_rename(&mut fake, 1, &address).unwrap();
        assert_eq!(warning.contains("build.zig"), warns);
        // `zig build` would not show what is wrong outside the project, so that is always said too.
        assert!(warning.contains("Files outside `project`"), "{warning}");
    }
}

#[test]
fn zls_loads_the_project_again_if_zig_crashed() {
    // What it says after how many crashes, and whether the rename then comes with a warning.
    let broken = ("exited with code 1", "Failed", true);
    // Another program's code, and a folder that is named like a crash.
    let others = ("exited with code 30", "Failed", true);
    let named = ("exited with code 3\" exited with code 1", "Failed", true);
    for (crash, crashes, (end, outcome, warns)) in [
        ("terminated with signal ABRT", 1, ("", "Success", false)),
        ("exited with code 3", 19, ("", "Success", false)),
        ("terminated with signal ABRT", 0, broken),
        ("terminated with signal ABRT", 1, broken),
        ("terminated with signal ABRT", 0, others),
        ("terminated with signal ABRT", 0, named),
        // By now it is no accident.
        ("terminated with signal ABRT", 19, ("terminated with signal ABRT", "Failed", true)),
    ] {
        let folder = Folder::with(&[("project/build.zig", ""), ("project/a.zig", "old")]);
        let (path, address) = (folder.path("project/a.zig"), folder.address("project/a.zig"));
        let mut fake = Fake::start("zls", &folder);
        let load = |fake: &mut Fake, end: &str, outcome: &str| {
            progress(fake, "begin", Value::Null);
            let message =
                format!("build system server in \"/project\" {end} with stderr:\nterminated with signal ABRT");
            fake.notify("window/logMessage", json!({ "type": 1, "message": message }));
            progress(fake, "end", outcome.into());
        };
        fake.open(&path, 1, "old");
        fake.ask(1, &path, (0, 0), rename());
        let (_, question) = fake.expect_made_up_file("textDocument/references", &address);
        for turn in 0..crashes {
            // On a busy computer the first crash comes before the answer.
            if turn == 1 {
                fake.reply(&question, json!([]));
            }
            load(&mut fake, crash, "Failed");
            let saved = fake.expect("textDocument/didSave");
            assert_eq!(saved["params"]["textDocument"]["uri"], folder.address("project/build.zig"));
            assert!(is_silent(&mut fake));
        }
        if crashes < 2 {
            fake.reply(&question, json!([]));
        }
        load(&mut fake, end, outcome);
        let warning = finish_rename(&mut fake, 1, &address);
        assert_eq!(warning.is_some_and(|warning| warning.contains("could not load")), warns);
    }
}

#[test]
fn zls_does_not_wait_for_a_project_that_was_deleted_when_zig_crashed() {
    let folder = Folder::with(&[("one/build.zig", ""), ("one/a.zig", "old"), ("two/build.zig", ""), ("two/b.zig", "")]);
    let (path, address) = (folder.path("one/a.zig"), folder.address("one/a.zig"));
    let mut fake = Fake::start("zls", &folder);
    fake.open(&path, 1, "old");
    // ZLS never loaded the project of this one, so it would ignore that this is to be loaded again.
    fake.open(&folder.path("two/b.zig"), 1, "");
    fake.ask(1, &path, (0, 0), rename());
    let (_, question) = fake.expect_made_up_file("textDocument/references", &address);
    fake.reply(&question, json!([]));
    fs::remove_file(folder.path("one/build.zig")).unwrap();
    progress(&mut fake, "begin", Value::Null);
    let message = "build system server in \"/one\" terminated with signal ABRT\ncommand:";
    fake.notify("window/logMessage", json!({ "type": 1, "message": message }));
    progress(&mut fake, "end", "Failed".into());
    assert!(finish_rename(&mut fake, 1, &address).is_some());
}

#[test]
fn zls_without_zig_never_loads_a_project_so_the_rename_comes_with_a_warning() {
    for reason in ["zig executable could not be found", "zig standard library directory could not be resolved"] {
        let folder = Folder::with(&[("build.zig", ""), ("a.zig", "old")]);
        let (path, address) = (folder.path("a.zig"), folder.address("a.zig"));
        let mut fake = Fake::start("zls", &folder);
        let say = |fake: &mut Fake, message| {
            fake.notify("window/showMessage", json!({ "type": 2, "message": message }));
        };
        say(&mut fake, "something else");
        fake.open(&path, 1, "old");
        fake.ask(1, &path, (0, 0), rename());
        let (_, question) = fake.expect_made_up_file("textDocument/references", &address);
        fake.reply(&question, json!([]));
        assert!(is_silent(&mut fake));
        say(&mut fake, reason);
        let warning = finish_rename(&mut fake, 1, &address).unwrap();
        assert!(warning.contains("`zig` is on your PATH"), "{warning}");
    }
}

#[test]
fn zls_is_asked_at_once_where_there_is_no_project() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start("zls", &folder);
    // Without a project it does not matter that Zig is missing.
    fake.notify("window/showMessage", json!({ "type": 2, "message": "zig executable could not be found" }));
    fake.open(&folder.path("a.zig"), 1, "old");
    folder.write("a.zig", "old");
    fake.ask(1, &folder.path("a.zig"), (0, 0), rename());
    assert_eq!(finish_rename(&mut fake, 1, &folder.address("a.zig")), None);
}

fn unchecked_types(fake: &Fake) -> (Option<u64>, Option<UncheckedTypes>) {
    match fake.next_news() {
        ToUi::Event(Event::Diagnostics { version, unchecked_types, .. }) => (version, unchecked_types),
        other => panic!("{other:?}"),
    }
}

/// Reports no problems each time it is asked, until it is asked for the project.
fn project_question(fake: &mut Fake) -> Value {
    loop {
        let question = fake.read();
        match question["method"].as_str() {
            Some("textDocument/diagnostic") => fake.reply(&question, json!({ "items": [] })),
            Some("custom/projectInfo") => return question,
            _ => {}
        }
    }
}

#[test]
fn a_report_about_javascript_waits_until_the_project_is_known() {
    let folder = Folder::with(&[("jsconfig.json", r#"{"compilerOptions":{"checkJs":true}}"#)]);
    let path = folder.path("a.js");
    let about = |config: &str| json!({ "configFilePath": config });
    let typescript = json!({ "diagnosticProvider": { "identifier": "typescript" } });
    let mut fake = Fake::start_with("tsc", &folder, typescript.clone());
    fake.open(&path, 1, "old");
    let project = project_question(&mut fake);
    // What is known of the old text says nothing about the new one.
    fake.sync(&path, 2, "new");
    fake.expect("textDocument/didChange");
    fake.reply(&project, about(""));
    let mut version = 2;
    for (answer, expected) in [
        (about(&folder.path("jsconfig.json")), None),
        (about("jsconfig.json"), Some(UncheckedTypes::Unknown)),
        (Value::Null, Some(UncheckedTypes::Unknown)),
        (about(""), Some(UncheckedTypes::NoProject(0))),
    ] {
        let project = project_question(&mut fake);
        fake.reply(&project, answer);
        assert_eq!(unchecked_types(&fake), (Some(version), expected));
        version += 1;
        fake.sync(&path, version, &format!("new {version}"));
    }
    // Only a change of settings can mean another place for a new project file, or other settings.
    for (name, revision) in [("b.js", 0), ("package.json", 1), ("base.jsonc", 2)] {
        fake.client().changed_on_disk(&[folder.path(name)]);
        version += 1;
        fake.sync(&path, version, &format!("new {version}"));
        loop {
            let project = project_question(&mut fake);
            fake.reply(&project, about(""));
            let (reported, unchecked) = unchecked_types(&fake);
            if reported == Some(version) {
                break assert_eq!(unchecked, Some(UncheckedTypes::NoProject(revision)), "{name}");
            }
        }
    }

    // The answer comes after the tab was closed.
    fake.sync(&path, version + 1, "last");
    let project = project_question(&mut fake);
    fake.client().close(&path);
    fake.expect("textDocument/didClose");
    fake.reply(&project, about(""));
    fake.open(&path, 1, "again");
    let project = project_question(&mut fake);
    fake.reply(&project, about(&folder.path("jsconfig.json")));
    loop {
        if let (Some(1), unchecked) = unchecked_types(&fake) {
            break assert_eq!(unchecked, None);
        }
    }

    for file in ["a.js", "a.mjs", "a.cjs", "a.jsx"] {
        let mut fake = Fake::start_with("tsc", &folder, typescript.clone());
        fake.open(&folder.path(file), 1, "old");
        let project = project_question(&mut fake);
        fake.reply(&project, about(""));
        assert_eq!(unchecked_types(&fake), (Some(1), Some(UncheckedTypes::NoProject(0))), "{file}");
    }

    // No such question about other files or to other servers.
    for (server, file, identifier) in [
        ("tsc", "a.ts", "typescript"),
        ("tsc", "a.tsx", "typescript"),
        ("tsc", "a.js", "other"),
        ("ty", "a.js", "typescript"),
    ] {
        let provider = json!({ "diagnosticProvider": { "identifier": identifier } });
        let mut fake = Fake::start_with(server, &folder, provider);
        fake.open(&folder.path(file), 1, "old");
        let report = fake.expect("textDocument/diagnostic");
        fake.reply(&report, json!({ "items": [] }));
        assert_eq!(unchecked_types(&fake), (Some(1), None), "{server} {file}");
    }
}
