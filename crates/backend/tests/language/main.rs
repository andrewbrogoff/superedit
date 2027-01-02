//! Questions about code, through a real backend.
//!
//! In this file the test plays the language servers, so it can make them hang and die. [`real`] talks to the real ones.

mod environments;
mod fake;
mod project;
mod real;
#[path = "../support/mod.rs"]
mod support;
mod toolchains;

use fake::{Editor, Fake, NEWS, address, rename};
use protocol::{Event, Failure, LanguageAsk, Place, Request, Response, ToBackend, ToolState, UncheckedTypes};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs};
use support::{saved, text_of};
use text::Point;

fn failure_text(answer: Result<Response, Failure>) -> String {
    let Err(Failure::Failed(reason) | Failure::Unsupported(reason)) = answer else { panic!("{answer:?}") };
    reason
}

#[test]
fn a_server_starts_with_the_first_document_in_a_trusted_folder_and_never_before() {
    let mut editor = Editor::start("trust", &["ty", "clangd"]);
    let folder = editor.folder.clone();
    editor.interface.open(&folder, false);
    editor.sync("a.py", 1, "one");
    assert_eq!(editor.ask("a.py", LanguageAsk::Complete), Err(Failure::Untrusted));

    // The text from before the user trusted the folder counts.
    editor.interface.open(&folder, true);
    let mut ty = editor.server("ty");
    assert_eq!(ty.expect_text("textDocument/didOpen"), ("a.py".into(), "one".into()));
    editor.sync("b.py", 1, "two");
    assert_eq!(ty.expect_text("textDocument/didOpen"), ("b.py".into(), "two".into()));

    // Nobody has opened a C file. A question about one does not change that.
    assert_eq!(editor.ask("a.c", LanguageAsk::Complete), Err(Failure::Stale));
    drop(ty);
    assert_eq!(editor.end(), ["ty"]);
}

#[test]
fn an_agent_can_check_a_file_in_a_nonempty_folder() {
    let mut editor = Editor::start("agent-files", &["clangd"]);
    editor.write("a.c", "int x;");
    let header = file_with_two_names(&editor, "b.h");
    let open = Request::OpenAgentFolder { path: text_of(&editor.folder), chosen: vec![] };
    assert_eq!(editor.interface.ask(open), Ok(Response::Done));
    editor.sync("a.c", 1, "int x;");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name == "clangd"));
    assert!(matches!(event, Event::Tool { state: ToolState::Starting, .. }), "{event:?}");
    let mut server = editor.server("clangd");
    assert_eq!(server.expect_text("textDocument/didOpen"), ("a.c".into(), "int x;".into()));
    // A retry must announce a changed import once, before checking the next version.
    fs::write(header, "int y;").unwrap();
    editor.sync("a.c", 2, "int z;");
    let news = server.expect(NEWS);
    assert_eq!(news["params"]["changes"].as_array().unwrap().len(), 1);
    assert_eq!(files_in(&news), BTreeMap::from([(address(&editor.path("b.h")), true)]));
    assert_eq!(server.next()["method"], "textDocument/didClose");
    assert_eq!(server.expect_text("textDocument/didOpen"), ("a.c".into(), "int z;".into()));
    editor.close("a.c");
    assert_eq!(server.next()["method"], "textDocument/didClose");
    drop(server);
    assert_eq!(editor.end(), ["clangd"]);
}

/// On Linux, 16,384 paths of 2 KiB each can fill the agent's 32 MiB list exactly.
#[cfg(target_os = "linux")]
#[test]
fn an_agent_can_retry_when_the_file_names_fit_again() {
    let mut editor = Editor::start("agent-many-files", &["clangd"]);
    let mut folder = editor.folder.clone();
    while folder.as_os_str().len() + 255 < 2048 {
        folder.push("d".repeat(240));
    }
    fs::create_dir_all(&folder).unwrap();
    let width = 2048 - folder.as_os_str().len() - 3;
    let file = |number| folder.join(format!("{number:0width$}.c"));
    for number in 0..16_384 {
        fs::write(file(number), "").unwrap();
    }
    let extra = editor.folder.join("extra");
    fs::write(&extra, "").unwrap();
    let open = Request::OpenAgentFolder { path: text_of(&editor.folder), chosen: vec![] };
    assert_eq!(editor.interface.ask(open), Ok(Response::Done));
    let path = text_of(&file(0));
    assert_eq!(path.len(), 2048);
    let mut check = |version| {
        editor.sync(&path, version, "");
        editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name == "clangd"))
    };
    let first = check(1);
    assert!(
        matches!(&first, Event::Tool { state: ToolState::Stopped { last_error }, .. } if last_error.contains("Too many files")),
        "{first:?}"
    );
    fs::remove_file(extra).unwrap();
    assert!(matches!(check(2), Event::Tool { state: ToolState::Starting, .. }));
    // The watcher can start the server before the retry. Let it see the close before hanging up.
    let mut server = editor.server("clangd");
    server.expect("textDocument/didOpen");
    editor.close(&path);
    server.expect("textDocument/didClose");
    drop(server);
    let place = editor.place.clone();
    assert_eq!(editor.end(), ["clangd"]);
    fs::remove_dir_all(place).unwrap();
}

#[test]
fn each_file_goes_to_the_servers_of_its_language() {
    let mut editor = Editor::trusted("languages", &["ty", "ruff", "tsc", "rustup", "rust-analyzer", "clangd", "zls"]);
    let clangd = ("clangd", &["--background-index", "--rename-file-limit=0", "--limit-references=0"][..]);
    for (servers, endings) in [
        (&[("ty", &["server"][..]), ("ruff", &["server"])][..], &["py", "pyi"][..]),
        (&[("tsc", &["--lsp", "--stdio"])], &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"]),
        (&[("rust-analyzer", &[])], &["rs"]),
        (&[clangd], &["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx"]),
        (&[("zls", &[])], &["zig"]),
    ] {
        let files: Vec<_> = endings.iter().map(|ending| format!("a.{ending}")).collect();
        editor.sync(&files[0], 1, "text");
        let names = Vec::from_iter(servers.iter().map(|(name, _)| *name));
        let mut started = editor.servers(&names);
        for (server, (_, args)) in started.iter_mut().zip(servers) {
            assert_eq!(server.args, *args);
            assert_eq!(server.folder, editor.folder);
            assert_eq!(server.expect_text("textDocument/didOpen").0, files[0]);
        }
        for file in &files[1..] {
            editor.sync(file, 1, "text");
            started.iter_mut().for_each(|server| assert_eq!(&server.expect_text("textDocument/didOpen").0, file));
        }
    }
    editor.sync("notes.txt", 1, "text");
    for ask in [LanguageAsk::Complete, LanguageAsk::Hover, LanguageAsk::Format { tab: 4, spaces: true }] {
        let answer = editor.ask("notes.txt", ask);
        assert!(matches!(&answer, Err(Failure::Unsupported(reason)) if reason.contains("notes.txt")), "{answer:?}");
    }
}

/// Python has two servers. Ruff hears everything that ty does, but it is only asked to reformat.
#[test]
fn ruff_hears_what_happens_and_is_asked_only_to_reformat() {
    let mut editor = Editor::start("two", &["ty", "ruff"]);
    editor.interface.open(&editor.folder.clone(), false);
    editor.sync("a.py", 1, "one");
    // The answer shows that the backend has dealt with the text.
    assert_eq!(editor.ask("a.py", LanguageAsk::Complete), Err(Failure::Untrusted));
    assert!(editor.started.is_empty());

    editor.interface.open(&editor.folder.clone(), true);
    let mut servers = editor.servers(&["ty", "ruff"]);
    servers.iter_mut().for_each(|server| assert_eq!(server.expect_text("textDocument/didOpen").1, "one"));
    for (ask, method) in [
        (LanguageAsk::Complete, "completion"),
        (LanguageAsk::Definition, "definition"),
        (LanguageAsk::Hover, "hover"),
        (LanguageAsk::Uses, "references"),
        (rename(), "rename"),
    ] {
        editor.request("a.py", ask);
        servers[0].expect(&format!("textDocument/{method}"));
    }
    editor.request("a.py", LanguageAsk::Format { tab: 4, spaces: true });
    servers[1].expect("textDocument/formatting");
    editor.sync("a.py", 2, "two");
    let path = editor.folder.join("a.py");
    servers.iter_mut().for_each(|server| assert_eq!(server.expect_text("textDocument/didChange").1, "two"));
    assert_eq!(editor.interface.save(&path, "two", None), saved("two"));
    servers.iter_mut().for_each(|server| drop(server.expect("textDocument/didSave")));
    editor.close("a.py");
    servers.iter_mut().for_each(|server| drop(server.expect("textDocument/didClose")));
    // Neither of them stops by itself.
    assert_eq!(editor.end().len(), 2);
    servers.into_iter().for_each(Fake::wait_until_killed);
}

/// Reports one problem of a document, and waits until the interface has heard of it.
fn report(editor: &mut Editor, server: &mut Fake, name: &str) {
    let range = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
    let problem = json!({ "range": range, "message": format!("from {}", server.name), "code": "F401" });
    let path = editor.path(name);
    let sent = json!({ "uri": address(&path), "diagnostics": [problem] });
    server.notify("textDocument/publishDiagnostics", sent);
    let news =
        editor.interface.wait_for(|event| matches!(event, Event::Diagnostics { items, .. } if !items.is_empty()));
    let Event::Diagnostics { tool, path: about, items, .. } = news else { unreachable!() };
    assert_eq!((&tool, about, items.len()), (&server.name, path, 1));
    assert_eq!((&items[0].message, items[0].code.as_deref()), (&format!("from {}", server.name), Some("F401")));
}

#[test]
fn each_of_two_servers_works_without_the_other() {
    let mut editor = Editor::trusted("alone", &["ty", "ruff"]);
    editor.sync("a.py", 1, "text");
    let mut servers = editor.servers(&["ty", "ruff"]);
    let mut ruff = servers.pop().unwrap();
    let mut ty = servers.pop().unwrap();
    ty.expect("textDocument/didOpen");
    // Ruff never answers a question. A report shows just as well that it works, so it could end any number of times.
    for version in 2..=5 {
        ruff.expect("textDocument/didOpen");
        report(&mut editor, &mut ruff, "a.py");
        drop(ruff);
        editor.wait_for_end_of("ruff");
        report(&mut editor, &mut ty, "a.py");
        editor.sync("a.py", version, &format!("text {version}"));
        ty.expect("textDocument/didChange");
        ruff = editor.server("ruff");
    }
    drop(ruff);
    editor.wait_for_end_of("ruff");

    // Now it ends before it has said anything, until it is not started any more. ty does not mind.
    for version in 6..=7 {
        editor.sync("a.py", version, &format!("text {version}"));
        ty.expect("textDocument/didChange");
        drop(editor.silent_server());
        editor.wait_for_end_of("ruff");
    }
    editor.sync("a.py", 8, "last");
    ty.expect("textDocument/didChange");
    report(&mut editor, &mut ty, "a.py");
    drop(ty);
    assert_eq!(editor.end().iter().filter(|name| *name == "ruff").count(), 7);
}

#[test]
fn python_works_without_ruff() {
    let mut editor = Editor::trusted("no-ruff", &["ty"]);
    editor.sync("a.py", 1, "one");
    let missing =
        editor.interface.wait_for(|event| matches!(event, Event::Tool { state: ToolState::Missing { .. }, .. }));
    let Event::Tool { name, state: ToolState::Missing { hint } } = missing else { unreachable!() };
    assert!(name == "ruff" && hint.contains("uv tool install ruff"), "{name}: {hint}");
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");
    editor.sync("a.py", 2, "two");
    ty.expect("textDocument/didChange");
    report(&mut editor, &mut ty, "a.py");
}

#[test]
fn a_missing_server_is_told_once_and_used_as_soon_as_it_is_installed() {
    let mut editor = Editor::trusted("missing", &[]);
    for version in 1..=3 {
        editor.sync("a.py", version, "text");
        let reason = failure_text(editor.ask("a.py", LanguageAsk::Complete));
        assert!(reason.contains("ty was not found on PATH") && reason.contains("uv tool install ty"), "{reason}");
    }
    // Something with the right name that is no program is a new reason.
    fs::write(editor.program("ty"), "").unwrap();
    for _ in 0..2 {
        let reason = failure_text(editor.ask("a.py", LanguageAsk::Complete));
        assert!(reason.contains("could not be started") && reason.contains("uv tool install ty"), "{reason}");
    }
    fs::remove_file(editor.program("ty")).unwrap();
    editor.install("ty");
    editor.sync("a.py", 4, "new");
    let mut ty = editor.server("ty");
    assert_eq!(ty.expect_text("textDocument/didOpen").1, "new");

    let mut told = Vec::new();
    editor.interface.wait_for(|event| {
        // Ruff is missing too.
        if let Event::Tool { name, state: ToolState::Missing { hint } } = event
            && name == "ty"
        {
            told.push(hint.contains("not found"));
        }
        matches!(event, Event::Tool { state: ToolState::Starting, .. })
    });
    assert_eq!(told, [true, false]);
}

/// Listens to what a server is told about files on disk until all of this was said: which files are there now, and which are gone.
/// Returns everything that was said.
fn news_until(server: &mut Fake, expected: &BTreeMap<String, bool>) -> BTreeMap<String, bool> {
    let mut news = BTreeMap::new();
    while !expected.iter().all(|(file, is_there)| news.get(file) == Some(is_there)) {
        news.extend(files_in(&server.expect(NEWS)));
    }
    news
}

/// The files that one piece of news names, each with whether it is there now.
fn files_in(news: &Value) -> BTreeMap<String, bool> {
    let changes = news["params"]["changes"].as_array().unwrap();
    changes.iter().map(|change| (change["uri"].as_str().unwrap().to_owned(), change["type"] == 1)).collect()
}

#[test]
fn texts_saves_and_closed_tabs_reach_the_server() {
    let mut editor = Editor::trusted("texts", &["ty"]);
    // The document is beside the open folder, not in it.
    editor.folder = editor.place.clone();
    editor.sync("a.py", 1, "one");
    let mut ty = editor.server("ty");
    assert_eq!(ty.expect_text("textDocument/didOpen").1, "one");
    editor.sync("a.py", 2, "two");
    assert_eq!(ty.expect_text("textDocument/didChange").1, "two");

    // A save tells that there is a new file. Nothing else does, because the watcher does not look here.
    let path = editor.folder.join("a.py");
    assert_eq!(editor.interface.save(&path, "two", None), saved("two"));
    let file = address(&text_of(&path));
    let save = ty.next();
    assert_eq!(save["method"], "textDocument/didSave");
    assert_eq!(save["params"]["textDocument"]["uri"], file);
    let is_there = BTreeMap::from([(file, true)]);
    assert_eq!(news_until(&mut ty, &is_there), is_there);

    editor.close("a.py");
    assert_eq!(ty.next()["method"], "textDocument/didClose");
    editor.sync("a.py", 1, "again");
    assert_eq!(ty.expect_text("textDocument/didOpen").1, "again");
}

#[test]
fn every_file_in_a_folder_that_goes_away_is_announced() {
    let mut editor = Editor::start("folders", &["ty"]);
    let files = [
        "gone/a.py",
        "gone/deep/b.py",
        // Its name starts the same way, but it is not inside.
        "gone.py",
        "swapped/old.py",
        "swapped/both.py",
        "becomes_a_file/c.py",
        "target/made_by_cargo.py",
        "target/CACHEDIR.TAG",
        ".git/config.py",
    ];
    files.iter().for_each(|file| editor.write(file, "text"));
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("open.py", 1, "text");
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");

    // A file that is newer than the server goes away with its folder too.
    editor.write("gone/new.py", "text");
    news_until(&mut ty, &BTreeMap::from([(address(&editor.path("gone/new.py")), true)]));

    let away = editor.place.join("away");
    fs::create_dir(&away).unwrap();
    fs::create_dir(editor.place.join("other")).unwrap();
    fs::write(editor.place.join("other/both.py"), "text").unwrap();
    fs::write(editor.place.join("other/new.py"), "text").unwrap();
    for name in ["gone", "swapped", "becomes_a_file", "target", ".git"] {
        fs::rename(editor.folder.join(name), away.join(name)).unwrap();
    }
    fs::rename(editor.place.join("other"), editor.folder.join("swapped")).unwrap();
    editor.write("gone.py", "a new text for a file that stays");
    editor.write("becomes_a_file", "text");
    editor.write("last.py", "text");

    let expected = [
        ("gone/a.py", false),
        ("gone/deep/b.py", false),
        ("gone/new.py", false),
        ("gone.py", true),
        ("swapped/old.py", false),
        ("swapped/both.py", true),
        ("swapped/new.py", true),
        ("becomes_a_file/c.py", false),
        ("becomes_a_file", true),
        ("last.py", true),
    ];
    let expected: BTreeMap<_, _> = expected.map(|(name, is_there)| (address(&editor.path(name)), is_there)).into();
    assert_eq!(news_until(&mut ty, &expected), expected);
}

/// Freezes the backend, so that more changes pile up in the system than it keeps for a program.
#[cfg(target_os = "linux")]
#[test]
fn a_new_server_is_started_if_changes_were_lost() {
    let mut editor = Editor::trusted("lost", &["ty"]);
    editor.sync("a.py", 1, "text");
    let mut old = editor.server("ty");
    old.expect("textDocument/didOpen");

    let limit = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events").unwrap();
    editor.signal("-STOP");
    // Two files in turn, because the system counts equal changes in a row as one.
    for _ in 0..=limit.trim().parse().unwrap() {
        editor.write("one", "");
        editor.write("two", "");
    }
    // The news of this one is certainly lost.
    editor.write("folder/unseen.py", "text");
    editor.signal("-CONT");

    old.expect("shutdown");
    drop(old);
    let mut new = editor.server("ty");
    assert_eq!(new.expect_text("textDocument/didOpen").0, "a.py");
    // The files were listed again too, so a folder that goes away takes along what nobody saw coming.
    fs::rename(editor.folder.join("folder"), editor.place.join("away")).unwrap();
    news_until(&mut new, &BTreeMap::from([(address(&editor.path("folder/unseen.py")), false)]));
}

#[test]
fn a_server_that_ends_is_started_again_when_it_is_needed_but_not_for_ever() {
    let mut editor = Editor::trusted("ends", &["ty"]);
    editor.sync("a.py", 1, "text");
    editor.sync("b.py", 1, "text");

    // Each of these has answered a question before it ends, so there could be any number of them.
    for _ in 0..5 {
        let waiting = editor.request("a.py", LanguageAsk::Definition);
        let mut ty = editor.server("ty");
        assert_eq!(ty.expect_two_documents(), [("a.py".into(), "text".into()), ("b.py".into(), "text".into())]);
        let question = ty.expect("textDocument/definition");
        ty.reply(&question, Value::Null);
        assert_eq!(editor.interface.answer(waiting), Ok(Response::Locations(vec![])));

        let unanswered = editor.request("a.py", LanguageAsk::Complete);
        ty.expect("textDocument/completion");
        drop(ty);
        assert!(failure_text(editor.interface.answer(unanswered)).contains("ty is not running"));
        editor.wait_for_end_of("ty");
    }

    // These end before they have answered anything. A new text starts one just as well as a question.
    for version in 2..=4 {
        editor.sync("a.py", version, "text");
        drop(editor.silent_server());
        editor.wait_for_end_of("ty");
    }
    for version in 5..=6 {
        editor.sync("a.py", version, "text");
        assert!(failure_text(editor.ask("b.py", LanguageAsk::Complete)).contains("ty is not running"));
    }
    assert_eq!(editor.started.len(), 8);

    // Opening the folder again gives it another chance. A change on disk does not.
    editor.interface.open(&editor.folder.clone(), true);
    drop(editor.server("ty"));
    editor.wait_for_end_of("ty");
    editor.change_other_files();
    assert_eq!(editor.end().len(), 9);
}

#[test]
fn a_cancelled_question_is_not_asked_any_more() {
    let mut editor = Editor::trusted("cancel", &["clangd"]);
    editor.sync("a.c", 1, "text");
    let mut clangd = editor.server("clangd");
    clangd.expect("textDocument/didOpen");
    let asked = editor.request("a.c", LanguageAsk::Definition);
    let question = clangd.expect("textDocument/definition");
    editor.interface.send(&ToBackend::Cancel { id: asked });
    assert_eq!(editor.interface.answer(asked), Err(Failure::Stale));
    assert_eq!(clangd.expect("$/cancelRequest")["params"]["id"], question["id"]);

    // While clangd is replaced for a rename, nobody takes the next question, nor hears that both are over.
    let renamed = editor.request("a.c", rename());
    clangd.expect("shutdown");
    let waiting = editor.request("a.c", LanguageAsk::Definition);
    for id in [waiting, renamed] {
        editor.interface.send(&ToBackend::Cancel { id });
    }
    let mut clangd = editor.server("clangd");
    clangd.expect("textDocument/didOpen");
    assert_eq!(editor.interface.answer(waiting), Err(Failure::Stale));
    assert_eq!(editor.interface.answer(renamed), Err(Failure::Stale));
    let asked = editor.request("a.c", LanguageAsk::Complete);
    let question = clangd.expect("textDocument/completion");
    clangd.reply(&question, Value::Null);
    assert_eq!(editor.interface.answer(asked), Ok(Response::Completions(vec![])));
}

fn restart(editor: &mut Editor, name: &str) -> Result<Response, Failure> {
    editor.interface.ask(Request::RestartTool { name: name.into() })
}

#[test]
fn a_server_that_hangs_is_started_again_with_all_texts() {
    let mut editor = Editor::trusted("again", &["ty", "ruff"]);
    editor.sync("a.py", 1, "text");
    editor.sync("b.py", 1, "text");
    let mut both = editor.servers(&["ty", "ruff"]);
    let (_ruff, mut ty) = (both.remove(1), both.remove(0));
    ty.expect_two_documents();
    editor.sync("b.py", 2, "newer");
    ty.expect("textDocument/didChange");
    let asked = editor.request("a.py", LanguageAsk::Definition);
    ty.expect("textDocument/definition");

    assert_eq!(restart(&mut editor, "ty"), Ok(Response::Done));
    ty.expect("shutdown");
    // It needs two seconds to stop, and the user hears before that what happens.
    let is_starting = |event: &Event| matches!(event, Event::Tool { name, state: ToolState::Starting } if name == "ty");
    editor.interface.wait_for(is_starting); // The first one.
    editor.interface.wait_for(is_starting);
    assert!(ty.is_waiting());
    assert!(failure_text(editor.interface.answer(asked)).contains("ty was stopped"));
    // Nobody listens until it is gone. A question that is given up by then must not stand in the way of the start.
    let given_up = editor.request("a.py", LanguageAsk::Definition);
    editor.interface.send(&ToBackend::Cancel { id: given_up });
    assert_eq!(restart(&mut editor, "ty"), Ok(Response::Done));
    ty.wait_until_killed();
    assert_eq!(editor.interface.answer(given_up), Err(Failure::Stale));
    let mut ty = editor.server("ty");
    assert_eq!(ty.expect_two_documents(), [("a.py".into(), "text".into()), ("b.py".into(), "newer".into())]);

    assert_eq!(restart(&mut editor, "nobody"), Ok(Response::Done));
    editor.interface.open(&editor.folder.clone(), false);
    assert_eq!(restart(&mut editor, "ty"), Err(Failure::Untrusted));
    let mut started = editor.end();
    started.sort();
    assert_eq!(started, ["ruff", "ty", "ty"]);
}

#[test]
fn a_server_that_has_ended_too_often_gets_another_chance_but_no_more_than_the_first_time() {
    let mut editor = Editor::trusted("chance", &["clangd"]);
    for round in 0..2 {
        for version in 1..=3 {
            if version == 1 && round == 1 {
                assert_eq!(restart(&mut editor, "clangd"), Ok(Response::Done));
            } else {
                editor.sync("a.c", version, "text");
            }
            drop(editor.silent_server());
            editor.wait_for_end_of("clangd");
        }
        editor.sync("a.c", 1, "text");
        assert!(failure_text(editor.ask("a.c", LanguageAsk::Complete)).contains("clangd is not running"));
    }
    assert_eq!(editor.end().len(), 6);
}

#[test]
fn a_server_that_is_still_missing_is_told_once_more() {
    let mut editor = Editor::trusted("still", &[]);
    editor.sync("a.c", 1, "text");
    let is_missing = |event: &Event| matches!(event, Event::Tool { state: ToolState::Missing { .. }, .. });
    editor.interface.wait_for(is_missing);
    assert_eq!(restart(&mut editor, "clangd"), Ok(Response::Done));
    editor.interface.wait_for(is_missing);
    // Without a document there is nothing to start it for, and then nobody may be told that it starts.
    editor.close("a.c");
    assert_eq!(restart(&mut editor, "clangd"), Ok(Response::Done));
    let is_about_tool = |event: &Event| matches!(event, Event::Tool { .. });
    assert!(!editor.change_other_files().iter().any(is_about_tool));
}

/// Otherwise the status bar would say for ever that it starts.
#[test]
fn nobody_is_told_that_a_server_starts_if_it_is_not_needed_any_more() {
    for leaves in [false, true] {
        let mut editor = Editor::trusted("meanwhile", &["clangd"]);
        editor.sync("a.c", 1, "text");
        let mut clangd = editor.server("clangd");
        clangd.expect("textDocument/didOpen");
        assert_eq!(restart(&mut editor, "clangd"), Ok(Response::Done));
        clangd.expect("shutdown");
        // All this comes while the backend waits for the end of that one.
        if leaves {
            editor.interface.open(&editor.folder.clone(), false);
        } else {
            editor.close("a.c");
            assert_eq!(restart(&mut editor, "clangd"), Ok(Response::Done));
        }
        clangd.wait_until_killed();
        // The server says the first two by itself, and the wish to start it again is told at once.
        let mut told = Vec::new();
        editor.interface.wait_for(|event| {
            if let Event::Tool { name, state } = event
                && name == "clangd"
            {
                told.push(state.clone());
            }
            told.len() == 4
        });
        assert_eq!(told, [ToolState::Starting, ToolState::Ready, ToolState::Starting, ToolState::Ready]);
        assert_eq!(editor.end().len(), 1);
    }
}

/// Plays clangd until it is asked for a rename, and answers that. These are the open documents, in the order of their names.
fn finish_rename(clangd: &mut Fake, documents: &[String]) {
    clangd.find_no_problems(documents);
    let question = clangd.expect("textDocument/rename");
    clangd.reply_with_edit(&question);
}

#[test]
fn a_rename_gets_a_new_clangd_which_knows_the_newest_texts() {
    let mut editor = Editor::trusted("rename", &["clangd"]);
    editor.sync("a.c", 1, "a");
    editor.sync("b.c", 1, "old");
    let mut first = editor.server("clangd");
    first.expect("textDocument/didOpen");
    first.expect("textDocument/didOpen");
    editor.sync("b.c", 2, "new");
    first.expect("textDocument/didChange");
    editor.sync("c.c", 1, "c");
    first.expect("textDocument/didOpen");
    editor.close("c.c");
    first.expect("textDocument/didClose");

    let waiting = editor.request("a.c", LanguageAsk::Complete);
    first.expect("textDocument/completion");
    let id = editor.request("a.c", rename());
    // The question that the first server did not answer still gets an answer.
    assert!(failure_text(editor.interface.answer(waiting)).contains("clangd was stopped"));
    let shutdown = first.expect("shutdown");
    first.reply(&shutdown, Value::Null);
    first.expect("exit");
    drop(first);

    let mut second = editor.server("clangd");
    assert_eq!(second.expect_two_documents(), [("a.c".into(), "a".into()), ("b.c".into(), "new".into())]);
    finish_rename(&mut second, &[editor.path("a.c"), editor.path("b.c")]);
    let answer = editor.interface.answer(id);
    assert!(matches!(answer, Ok(Response::Rename { .. })), "{answer:?}");
    // A normal question does not need a new one.
    editor.request("a.c", LanguageAsk::Complete);
    second.expect("textDocument/completion");
    drop(second);
    assert_eq!(editor.end().len(), 2);
}

/// clangd would name places that are gone, and ZLS would leave the file out. The others, and an open document, need no new server.
#[test]
fn uses_get_a_new_server_only_if_it_has_lost_track_of_a_file() {
    for (server, file, other, read, loses_track) in [
        ("clangd", "a.c", "b.c", "compile_flags.txt", true),
        ("clangd", "a.c", "b.c", "header", true),
        ("clangd", "a.c", "b.c", "list.H", true),
        ("zls", "a.zig", "b.zig", "b.zig", true),
        ("ty", "a.py", "b.py", "b.py", false),
    ] {
        let mut editor = Editor::start(&format!("uses {read}"), &[server]);
        editor.write(file, "a");
        editor.write(other, "b");
        editor.interface.open(&editor.folder.clone(), true);
        editor.sync(file, 1, "a");
        let mut first = editor.server(server);
        first.expect("textDocument/didOpen");
        // It does not read what a build writes.
        for changed in [file, "b.o", read] {
            editor.write(changed, "changed");
            first.expect(NEWS);
            let id = editor.request(file, LanguageAsk::Uses);
            if changed == read && loses_track {
                first.expect("shutdown");
                drop(std::mem::replace(&mut first, editor.server(server)));
                first.expect("textDocument/didOpen");
            }
            first.find_no_problems(&[editor.path(file)]);
            let question = first.expect("textDocument/references");
            first.reply(&question, Value::Null);
            assert!(matches!(editor.interface.answer(id), Ok(Response::Uses { left_out, .. }) if left_out.is_empty()));
        }
        // A new server knows all files, until a tab is closed.
        editor.sync(other, 1, "b");
        first.expect("textDocument/didOpen");
        editor.close(other);
        first.expect("textDocument/didClose");
        editor.request(file, LanguageAsk::Uses);
        first.expect(if loses_track { "shutdown" } else { "textDocument/references" });
        drop(first);
    }
}

/// The user would lose what they wait for if clangd were stopped for a list.
#[test]
fn uses_wait_for_an_edit_before_they_get_a_new_server() {
    for (edit, folder) in [(rename(), "uses rename"), (LanguageAsk::Format { tab: 4, spaces: true }, "uses format")] {
        let mut editor = Editor::trusted(folder, &["clangd"]);
        editor.sync("a.c", 1, "a");
        drop(editor.server("clangd"));
        editor.wait_for_end_of("clangd");
        let edited = editor.request("a.c", edit);
        let mut first = editor.server("clangd");
        first.expect("textDocument/didOpen");
        first.find_no_problems(&[editor.path("a.c")]);
        let question = first.next();
        editor.write("b.c", "b");
        first.expect(NEWS);
        let [cancelled, asked] = [(); 2].map(|()| editor.request("a.c", LanguageAsk::Uses));
        editor.interface.send(&ToBackend::Cancel { id: cancelled });
        assert_eq!(editor.interface.answer(cancelled), Err(Failure::Stale));
        first.reply(&question, Value::Null);
        let answer = editor.interface.answer(edited);
        assert!(!format!("{answer:?}").contains("stopped"), "{answer:?}");
        first.expect_stop();
        let mut second = editor.server("clangd");
        second.expect("textDocument/didOpen");
        second.find_no_problems(&[editor.path("a.c")]);
        let question = second.expect("textDocument/references");
        second.reply(&question, Value::Null);
        assert!(matches!(editor.interface.answer(asked), Ok(Response::Uses { .. })));
    }
}

/// Everything that happens while a server is being stopped comes at once afterwards. The order must still be right.
#[test]
fn a_document_that_is_closed_and_opened_again_while_nobody_listens_is_a_new_one() {
    let mut editor = Editor::trusted("reopened", &["clangd"]);
    editor.sync("a.c", 1, "old");
    let mut first = editor.server("clangd");
    first.expect("textDocument/didOpen");
    editor.request("a.c", rename());
    first.expect("shutdown");
    editor.sync("a.c", 2, "never seen");
    editor.close("a.c");
    editor.sync("a.c", 1, "new");
    // The answer shows that the backend has read all of this.
    editor.interface.ask(Request::ReadDir { path: text_of(&editor.folder) }).unwrap();
    drop(first);

    let mut second = editor.server("clangd");
    // If it was quick to start, it hears of the old document too.
    while second.expect_text("textDocument/didOpen").1 != "new" {
        second.expect("textDocument/didClose");
    }
}

/// clangd does not react when it is asked to stop, so that takes two seconds. A slow machine can need as long for everything else,
/// but not each time.
#[test]
fn stopping_a_server_does_not_hold_up_the_other_languages() {
    let mut editor = Editor::trusted("stubborn", &["clangd", "ty"]);
    editor.sync("a.py", 1, "text");
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");
    editor.sync("a.c", 1, "text");
    let mut clangd = editor.server("clangd");
    clangd.expect("textDocument/didOpen");

    let was_free = (0..20).any(|_| {
        let renamed = editor.request("a.c", rename());
        clangd.expect("shutdown");
        let asked = editor.request("a.py", LanguageAsk::Definition);
        let question = ty.expect("textDocument/definition");
        ty.reply(&question, Value::Null);
        assert_eq!(editor.interface.answer(asked), Ok(Response::Locations(vec![])));
        let was_free = clangd.is_waiting();

        let mut next = editor.server("clangd");
        next.expect("textDocument/didOpen");
        finish_rename(&mut next, &[editor.path("a.c")]);
        assert!(editor.interface.answer(renamed).is_ok());
        std::mem::replace(&mut clangd, next).wait_until_killed();
        was_free
    });
    assert!(was_free);
}

/// Renames in a project that covers only a part of the open folder, once ZLS has said how loading it went. Returns the warning.
fn rename_in_a_part(editor: &mut Editor, outcome: &str) -> Option<String> {
    let id = editor.request("part/a.zig", rename());
    let mut zls = editor.server("zls");
    zls.expect("textDocument/didOpen");
    zls.expect("textDocument/didOpen");
    let question = zls.expect("textDocument/references");
    zls.expect("textDocument/didClose");
    zls.reply(&question, Value::Null);
    zls.notify("$/progress", json!({ "token": 1, "value": { "kind": "end", "message": outcome } }));
    let question = zls.expect("textDocument/rename");
    zls.reply_with_edit(&question);
    let answer = editor.interface.answer(id);
    let Ok(Response::Rename { warning, .. }) = answer else { panic!("{answer:?}") };
    warning
}

#[test]
fn the_note_about_other_parts_of_the_folder_comes_only_once() {
    let mut editor = Editor::start("notes", &["zls"]);
    editor.write("part/build.zig", "");
    editor.write("part/a.zig", "text");
    let first = editor.folder.clone();
    let second = editor.place.join("second");
    fs::create_dir_all(second.join("part")).unwrap();
    fs::write(second.join("part/build.zig"), "").unwrap();

    for (folder, is_new) in [(&first, true), (&second, true), (&first, false)] {
        editor.folder = folder.clone();
        editor.interface.open(folder, true);
        editor.sync("part/a.zig", 1, "text");
        drop(editor.server("zls"));
        let warnings = ["Failed", "Failed"].map(|outcome| rename_in_a_part(&mut editor, outcome).unwrap());
        assert_eq!(rename_in_a_part(&mut editor, "Success"), None);
        editor.close("part/a.zig");
        // That the project could not be loaded can be different each time, so it is always said.
        assert!(warnings.iter().all(|warning| warning.contains("could not load build.zig")), "{warnings:?}");
        let noted: Vec<_> = warnings.iter().map(|warning| warning.contains("Files outside `part`")).collect();
        assert_eq!(noted, [is_new, false], "{warnings:?}");
    }
}

/// A list that lacks something says so each time, because the user cannot see that in it.
#[test]
fn the_note_about_other_parts_of_the_folder_comes_with_each_list_of_uses() {
    let mut editor = Editor::trusted("uses note", &["tsc"]);
    editor.write("part/jsconfig.json", "{}");
    editor.sync("part/a.js", 1, "text");
    let mut tsc = editor.server("tsc");
    tsc.expect("textDocument/didOpen");
    for _ in 0..2 {
        let id = editor.request("part/a.js", LanguageAsk::Uses);
        let question = tsc.expect("custom/projectInfo");
        tsc.reply(&question, json!({ "configFilePath": editor.path("part/jsconfig.json") }));
        let question = tsc.expect("textDocument/references");
        tsc.reply(&question, Value::Null);
        let answer = editor.interface.answer(id);
        let Ok(Response::Uses { warning: Some(warning), .. }) = answer else { panic!("{answer:?}") };
        assert!(warning.contains("Files outside `part`"), "{warning}");
    }
}

/// These servers never stop by themselves, so all of them must be killed.
#[test]
fn no_server_is_left_after_another_folder_is_opened_or_the_backend_ends() {
    let mut editor = Editor::trusted("left", &["ty", "clangd"]);
    editor.sync("a.py", 1, "text");
    let mut first = editor.server("ty");
    first.expect("textDocument/didOpen");
    let asked = editor.request("a.py", LanguageAsk::Complete);
    first.expect("textDocument/completion");

    let second = editor.place.join("second");
    fs::create_dir(&second).unwrap();
    editor.interface.open(&second, true);
    assert!(failure_text(editor.interface.answer(asked)).contains("ty was stopped"));
    first.wait_until_killed();
    let mut ty = editor.server("ty");
    assert_eq!(ty.folder, second);
    ty.expect("textDocument/didOpen");
    editor.sync("a.c", 1, "text");
    let clangd = editor.server("clangd");

    editor.interface.open(&second, false);
    ty.wait_until_killed();
    clangd.wait_until_killed();
    assert_eq!(editor.ask("a.py", LanguageAsk::Complete), Err(Failure::Untrusted));

    editor.interface.open(&second, true);
    // Both are started at the same time, so either can be first.
    let last = [editor.silent_server(), editor.silent_server()];
    assert_eq!(editor.end().len(), 5);
    last.into_iter().for_each(Fake::wait_until_killed);
}

/// A server that was replaced for a rename is not one that ended.
#[test]
fn a_server_that_answered_ends_the_row_also_if_a_rename_replaced_it() {
    let mut editor = Editor::trusted("row", &["clangd"]);
    editor.sync("a.c", 1, "text");
    for _ in 0..3 {
        // This one ends before it has answered anything.
        drop(editor.silent_server());
        editor.wait_for_end_of("clangd");

        let waiting = editor.request("a.c", LanguageAsk::Complete);
        let mut clangd = editor.server("clangd");
        clangd.expect("textDocument/didOpen");
        let question = clangd.expect("textDocument/completion");
        clangd.reply(&question, Value::Null);
        assert_eq!(editor.interface.answer(waiting), Ok(Response::Completions(vec![])));
        editor.request("a.c", rename());
        let shutdown = clangd.expect("shutdown");
        clangd.reply(&shutdown, Value::Null);
    }
}

#[test]
fn the_files_of_the_next_folder_are_known_too() {
    let mut editor = Editor::trusted("next", &["ty"]);
    editor.sync("a.py", 1, "text");
    let mut first = editor.server("ty");
    first.expect("textDocument/didOpen");

    editor.folder = editor.place.join("next");
    editor.write("gone/b.py", "text");
    editor.interface.open(&editor.folder.clone(), true);
    first.wait_until_killed();
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");
    fs::rename(editor.folder.join("gone"), editor.place.join("away")).unwrap();
    news_until(&mut ty, &BTreeMap::from([(address(&editor.path("gone/b.py")), false)]));
}

#[test]
fn a_tab_that_was_closed_while_nobody_listened_stays_closed() {
    let mut editor = Editor::trusted("closed", &["clangd"]);
    editor.sync("a.c", 1, "text");
    let mut first = editor.server("clangd");
    first.expect("textDocument/didOpen");
    editor.request("a.c", rename());
    first.expect("shutdown");
    editor.sync("b.c", 1, "closed");
    editor.close("b.c");
    editor.interface.ask(Request::ReadDir { path: text_of(&editor.folder) }).unwrap();
    drop(first);

    let mut second = editor.server("clangd");
    second.expect("textDocument/didOpen");
    editor.request("a.c", LanguageAsk::Complete);
    // The rename waits until clangd has loaded the project, so this is the next thing it hears.
    second.expect("textDocument/completion");
}

/// The watcher needs a moment to notice a change. A rename in that moment must not be answered from the old text.
#[test]
fn a_rename_tells_the_server_first_what_changed_on_disk_a_moment_ago() {
    let mut editor = Editor::start("moment", &["ty"]);
    let others: Vec<_> = (0..500).map(|number| format!("others/{number}.py")).collect();
    others.iter().for_each(|file| editor.write(file, "text"));
    // The second time the folder is only just being opened, so nobody watches it yet.
    for (round, waits) in [("first", true), ("second", false)] {
        editor.write("changed.py", "text");
        editor.write("gone.py", "text");
        let opened =
            Request::OpenFolder { path: text_of(&editor.folder), trusted: true, chosen: Vec::new(), history: None };
        let opened = editor.interface.request(opened);
        if waits {
            editor.interface.answer(opened).unwrap();
        }
        editor.sync("a.py", 1, "text");
        let mut ty = editor.server("ty");
        ty.expect("textDocument/didOpen");

        let new = format!("{round}/new.py");
        let is_there = |file: &String| (address(&editor.path(file)), true);
        let mut expected: BTreeMap<_, _> = others.iter().chain([&new, &"changed.py".into()]).map(is_there).collect();
        expected.insert(address(&editor.path("gone.py")), false);
        others.iter().for_each(|file| editor.write(file, round));
        editor.write(&new, "text");
        fs::remove_file(editor.folder.join("gone.py")).unwrap();
        editor.write("changed.py", round);

        let id = editor.request("a.py", rename());
        let mut news = BTreeMap::new();
        let question = loop {
            let message = ty.next();
            if message["method"] != NEWS {
                break message;
            }
            news.extend(files_in(&message));
        };
        assert_eq!(question["method"], "textDocument/rename");
        assert_eq!(news, expected);

        // The watcher tells the same later. By then it is no news, and no reason to refuse the answer.
        if !waits {
            editor.interface.answer(opened).unwrap(); // Now the folder is watched.
        }
        editor.write("last.py", round);
        let last = BTreeMap::from([(address(&editor.path("last.py")), true)]);
        assert_eq!(news_until(&mut ty, &last), last);
        ty.reply_with_edit_of(&question, &address(&editor.path("changed.py")));
        let answer = editor.interface.answer(id);
        let Ok(Response::Rename { files, .. }) = &answer else { panic!("{answer:?}") };
        assert_eq!(files[0].path, editor.path("changed.py"));
    }
}

/// Makes a file with a second name outside the open folder. A change under that name is not seen by the watcher, so only the rename
/// itself can notice it. Returns the second name.
fn file_with_two_names(editor: &Editor, name: &str) -> PathBuf {
    editor.write(name, "text");
    let other_name = editor.place.join(name);
    fs::hard_link(editor.folder.join(name), &other_name).unwrap();
    other_name
}

/// Asks for a rename, which changes `b.py`. That file changes while the server thinks about it.
fn rename_too_late(editor: &mut Editor, ty: &mut Fake, other_name: &Path) {
    let id = editor.request("a.py", rename());
    let question = ty.expect("textDocument/rename");
    let longer = fs::read_to_string(other_name).unwrap() + " and more";
    fs::write(other_name, longer).unwrap();
    ty.reply_with_edit_of(&question, &address(&editor.path("b.py")));
    assert_eq!(editor.interface.answer(id), Err(Failure::Stale));
}

#[test]
fn a_rename_is_refused_if_a_file_it_changes_was_changed_since_the_question() {
    let mut editor = Editor::start("since", &["ty", "clangd"]);
    let python = file_with_two_names(&editor, "b.py");
    let c = file_with_two_names(&editor, "b.c");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.py", 1, "text");
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");
    rename_too_late(&mut editor, &mut ty, &python);

    // clangd is started for the rename, and may have read the file at any time since then.
    editor.sync("a.c", 1, "text");
    drop(editor.server("clangd"));
    let id = editor.request("a.c", rename());
    let mut clangd = editor.silent_server();
    fs::write(c, "another text").unwrap();
    clangd.begin();
    clangd.expect("textDocument/didOpen");
    clangd.find_no_problems(&[editor.path("a.c")]);
    let question = clangd.expect("textDocument/rename");
    clangd.reply_with_edit_of(&question, &address(&editor.path("b.c")));
    assert_eq!(editor.interface.answer(id), Err(Failure::Stale));
}

/// The places in such a file are those of a text that is gone. The text of an open document comes from the window.
#[test]
fn uses_leave_out_a_file_that_was_changed_since_the_question() {
    let mut editor = Editor::start("uses since", &["ty"]);
    let other_names = ["a.py", "b.py"].map(|name| file_with_two_names(&editor, name));
    editor.write("c.py", "text");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.py", 1, "text");
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");
    let range = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
    let places = ["a.py", "b.py", "c.py"].map(|name| json!({ "uri": address(&editor.path(name)), "range": range }));
    for (left, count) in [(&["a.py", "c.py"][..], 1), (&["a.py"], 2)] {
        let id = editor.request("a.py", LanguageAsk::Uses);
        let question = ty.expect("textDocument/references");
        // Windows tells the watcher of such a change too, once somebody opens the file. So the one of the question stays as it is there.
        let changed = &other_names[usize::from(cfg!(windows))..];
        changed.iter().for_each(|name| fs::write(name, "another text").unwrap());
        if count == 2 {
            editor.write("c.py", "changed where the watcher sees it");
            ty.expect(NEWS);
        }
        ty.reply(&question, json!(places));
        let answer = editor.interface.answer(id);
        let Ok(Response::Uses { files, left_out, .. }) = answer else { panic!("{answer:?}") };
        assert!(files.iter().map(|file| &file.path).eq(&left.iter().map(|name| editor.path(name)).collect::<Vec<_>>()));
        assert_eq!(left_out, [("changed in the meantime".into(), count)]);
    }
}

/// Each server is asked by its name. A fix in such a file would change a text that the server has never seen.
#[test]
fn a_fix_is_left_out_if_its_file_was_changed_since_the_question() {
    let mut editor = Editor::start("fixes", &["ty", "ruff"]);
    let other_name = file_with_two_names(&editor, "b.py");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.py", 1, "text");
    for mut server in editor.servers(&["ty", "ruff"]) {
        server.expect("textDocument/didOpen");
        report(&mut editor, &mut server, "a.py");
        let id = editor.request("a.py", LanguageAsk::Fixes { server: server.name.clone() });
        let question = server.expect("textDocument/codeAction");
        let range = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
        let fix = |name: &str| {
            let edit = json!({ "range": range, "newText": "x" });
            json!({ "title": name, "kind": "quickfix", "edit": { "changes": { address(&editor.path(name)): [edit] } } })
        };
        fs::write(&other_name, format!("changed for {}", server.name)).unwrap();
        server.reply(&question, json!([fix("b.py"), fix("a.py")]));
        let answer = editor.interface.answer(id);
        let Ok(Response::Fixes(fixes)) = answer else { panic!("{answer:?}") };
        assert_eq!(fixes.iter().map(|fix| &*fix.title).collect::<Vec<_>>(), ["a.py"], "{}", server.name);
    }
}

/// An answer that came too late is no sign that the server is broken.
#[test]
fn a_server_whose_answer_came_too_late_has_answered() {
    let mut editor = Editor::start("late", &["ty"]);
    let other_name = file_with_two_names(&editor, "b.py");
    editor.interface.open(&editor.folder.clone(), true);
    // After three in a row that did not answer, there would be no fourth.
    for version in 1..=4 {
        editor.sync("a.py", version, "text");
        let mut ty = editor.server("ty");
        ty.expect("textDocument/didOpen");
        if version == 1 {
            rename_too_late(&mut editor, &mut ty, &other_name);
        }
        drop(ty);
        editor.wait_for_end_of("ty");
    }
}

/// The server may have read the text in between, so it must read the file again.
#[test]
fn a_rename_tells_the_server_of_a_file_that_changed_and_changed_back() {
    let mut editor = Editor::trusted("back", &["ty"]);
    editor.sync("a.py", 1, "text");
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");
    for name in ["b.py", "last.py"] {
        // After the news of the second file there is no more to come of the first.
        editor.write(name, "known");
        news_until(&mut ty, &BTreeMap::from([(address(&editor.path(name)), true)]));
    }
    editor.write("b.py", "other");
    editor.write("b.py", "known");
    editor.request("a.py", rename());
    // On a slow computer there can be late news of the second file too.
    let mut news = BTreeMap::new();
    let mut message = ty.next();
    while message["method"] == NEWS {
        news.extend(files_in(&message));
        message = ty.next();
    }
    assert_eq!(message["method"], "textDocument/rename");
    assert_eq!(news.get(&address(&editor.path("b.py"))), Some(&true));
}

#[test]
fn no_server_is_started_once_the_backend_is_told_to_end() {
    let mut editor = Editor::trusted("over", &["clangd"]);
    editor.sync("a.c", 1, "text");
    let mut clangd = editor.server("clangd");
    clangd.expect("textDocument/didOpen");
    editor.request("a.c", rename());
    // It does not react, so stopping it takes two seconds. The end comes in the middle of that.
    clangd.expect("shutdown");
    assert_eq!(editor.end().len(), 1);
}

/// The end comes while the backend looks through a large folder, before it starts the first server.
///
/// Only Linux shows from outside which folders a program has open, and so when the backend has begun to look through this one.
#[cfg(target_os = "linux")]
#[test]
fn no_server_is_started_if_the_end_comes_while_the_folder_is_listed() {
    use std::time::{Duration, Instant};

    let start = |round: u32| {
        let mut editor = Editor::start(&format!("listed-{round}"), &["ty"]);
        (0..20_000).for_each(|number| editor.write(&format!("{number}.py"), ""));
        let folder = editor.folder.canonicalize().unwrap();
        let open_files = PathBuf::from(format!("/proc/{}/fd", editor.backend.id()));
        let is_listed = || {
            let mut files = fs::read_dir(&open_files).unwrap().flatten();
            files.any(|file| fs::read_link(file.path()).is_ok_and(|path| path == folder))
        };
        // After the answer to this, the watcher has looked through the folder and does not do it again.
        editor.interface.open(&editor.folder.clone(), true);
        editor.sync("a.py", 1, "text");
        let start = Instant::now();
        while !is_listed() && start.elapsed() < Duration::from_secs(5) {}
        // Frozen, it cannot finish before it is told to end.
        editor.signal("-STOP");
        let is_in_time = is_listed();
        editor.interface.close();
        editor.signal("-CONT");
        let started = editor.end();
        is_in_time.then_some(started)
    };
    // On a busy computer this test can look too late. Such a round says nothing.
    let started = (0..5).find_map(start).expect("the folder is seen while it is listed");
    assert!(started.is_empty(), "{started:?}");
}

/// The user's own command can be a program that only starts the server, such as `uv run ty server`.
#[test]
fn a_server_can_be_started_through_another_program() {
    let mut editor = Editor::start("launcher", &["uv"]);
    let settings = editor.program("uv").with_file_name(".config/superedit");
    fs::create_dir_all(&settings).unwrap();
    fs::write(settings.join("tools.json"), r#"{ "ty": ["uv", "run", "ty", "server"] }"#).unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.py", 1, "text");
    let mut launcher = editor.server("uv");
    assert_eq!(launcher.args, ["run", "ty", "server"]);
    assert_eq!(launcher.expect_text("textDocument/didOpen"), ("a.py".into(), "text".into()));
    drop(launcher);
    editor.end();
}

#[test]
fn how_to_install_a_server_is_only_said_if_that_would_help() {
    let mut editor = Editor::start("useless", &["ty"]);
    editor.folder = editor.place.join("missing");
    let opened =
        Request::OpenFolder { path: text_of(&editor.folder), trusted: true, chosen: Vec::new(), history: None };
    assert!(editor.interface.ask(opened).is_err());
    editor.sync("a.py", 1, "text");
    let reason = failure_text(editor.ask("a.py", LanguageAsk::Complete));
    assert!(reason.ends_with("is not a folder that can be opened."), "{reason}");
}

/// A server that is started for the text would have to be replaced at once for the rename.
#[test]
fn a_rename_that_comes_with_the_first_text_starts_one_server() {
    let mut editor = Editor::trusted("together", &["clangd"]);
    editor.sync("a.c", 1, "text");
    let mut first = editor.server("clangd");
    first.expect("textDocument/didOpen");
    editor.close("a.c");
    first.expect("textDocument/didClose");
    editor.interface.request(Request::OpenFolder {
        path: text_of(&editor.folder),
        trusted: true,
        chosen: Vec::new(),
        history: None,
    });
    // While it is being stopped, nobody takes the next two out of the inbox.
    first.expect("shutdown");
    editor.sync("a.c", 1, "text");
    let id = editor.request("a.c", rename());
    editor.interface.ask(Request::ReadDir { path: text_of(&editor.folder) }).unwrap();
    drop(first);

    let mut second = editor.server("clangd");
    second.expect("textDocument/didOpen");
    finish_rename(&mut second, &[editor.path("a.c")]);
    assert!(editor.interface.answer(id).is_ok());
    drop(second);
    assert_eq!(editor.end().len(), 2);
}

/// Checks what a new server was started with: the `.venv` of the open folder, or nothing else than superedit itself.
fn check_start(editor: &Editor, ty: &mut Fake, has_environment: bool, text: &str) {
    let programs = editor.program("ty").parent().unwrap().to_owned();
    let expected = if has_environment {
        let path = env::join_paths([editor.python().parent().unwrap(), &programs]).unwrap();
        [Some(editor.path(".venv")), Some(path.into_string().unwrap()), None]
    } else {
        [Some("relative".into()), Some(text_of(&programs)), None]
    };
    assert_eq!(ty.variables, expected);
    assert_eq!(ty.expect_text("textDocument/didOpen").1, text);
}

/// Ruff does not run Python, so only ty is started again.
#[test]
fn ty_gets_the_environment_of_the_folder_and_is_started_again_for_another_one() {
    let mut editor = Editor::trusted("an environment", &["ty", "ruff"]);
    editor.sync("a.py", 1, "text");
    let [mut ty, mut ruff] = <[Fake; 2]>::try_from(editor.servers(&["ty", "ruff"])).ok().unwrap();
    check_start(&editor, &mut ty, false, "text");
    check_start(&editor, &mut ruff, false, "text");

    // It appears, and is made again for another version, with exactly the same paths.
    for version in ["3.13", "3.14"] {
        editor.make_environment(version);
        ty.expect_stop();
        ty = editor.server("ty");
        check_start(&editor, &mut ty, true, "text");
    }
    // New libraries need no other server.
    editor.write(".venv/lib/library.py", "");
    news_until(&mut ty, &BTreeMap::from([(address(&editor.path(".venv/lib/library.py")), true)]));

    // But ty looks for the folder of all libraries only when it starts, and whoever makes the environment may need a while for that.
    fs::create_dir_all(editor.folder.join(LIBRARIES)).unwrap();
    ty.expect_stop();
    ty = editor.server("ty");
    check_start(&editor, &mut ty, true, "text");

    // Whoever deletes it may still be busy, so nobody is told until it is needed.
    fs::remove_file(editor.python()).unwrap();
    ty.expect_stop();
    let is_problem = |event: &Event| matches!(event, Event::Tool { state: ToolState::Stopped { .. }, .. });
    let mut news = editor.change_other_files();
    editor.make_environment("3.14");
    ty = editor.server("ty");
    check_start(&editor, &mut ty, true, "text");
    editor.interface.has_news();
    news.extend(editor.interface.news.drain(..));
    assert!(!news.iter().any(is_problem), "{news:?}");

    fs::remove_file(editor.python()).unwrap();
    ty.expect_stop();
    editor.sync("a.py", 2, "new text");
    let told = editor.interface.wait_for(is_problem);
    let Event::Tool { name, state: ToolState::Stopped { last_error } } = told else { unreachable!() };
    let environment = editor.path(".venv");
    assert!(name == "ty" && last_error.starts_with(&format!("The Python environment {environment} is broken")));
    assert_eq!(editor.ask("a.py", LanguageAsk::Complete), Err(Failure::Failed(last_error)));

    fs::remove_dir_all(environment).unwrap();
    ty = editor.server("ty");
    check_start(&editor, &mut ty, false, "new text");
    // Nobody has asked this one to stop.
    assert_eq!(ruff.expect_text("textDocument/didChange").1, "new text");
}

/// The folder of all libraries in an environment.
const LIBRARIES: &str = if cfg!(windows) { ".venv/Lib/site-packages" } else { ".venv/lib/python3.14/site-packages" };

/// conda writes no `pyvenv.cfg`, and ty refuses a `VIRTUAL_ENV` without one. It must not get the one of superedit either.
#[test]
fn an_environment_of_conda_is_as_good_as_any() {
    let mut editor = Editor::trusted("conda", &["ty"]);
    editor.write(".venv/conda-meta/history", "");
    let python = if cfg!(windows) { ".venv/python.exe" } else { ".venv/bin/python" };
    editor.write(python, "");
    editor.sync("a.py", 1, "text");
    let ty = editor.server("ty");
    let [virtual_env, path, prefix] = &ty.variables;
    assert_eq!((virtual_env, prefix), (&Some(String::new()), &Some(editor.path(".venv"))));
    let first = env::split_paths(path.as_ref().unwrap()).next().unwrap();
    assert_eq!(text_of(&first), text_of(Path::new(&editor.path(python)).parent().unwrap()));
}

/// Both environments say the same about themselves. ty gets the link each time, because a Python started elsewhere loses its libraries.
#[cfg(unix)]
#[test]
fn ty_is_started_again_when_a_link_leads_to_another_environment() {
    let mut editor = Editor::trusted("links", &["ty"]);
    let link = editor.folder.join(".venv");
    let [first, second] = ["first", "second"].map(|name| {
        editor.make_environment("3.14");
        fs::create_dir_all(editor.folder.join(LIBRARIES)).unwrap();
        let place = editor.place.join(name);
        fs::rename(&link, &place).unwrap();
        place
    });
    std::os::unix::fs::symlink(first, &link).unwrap();
    editor.sync("a.py", 1, "text");
    let mut ty = editor.server("ty");
    check_start(&editor, &mut ty, true, "text");
    // In one step, so that there is always one.
    std::os::unix::fs::symlink(second, editor.place.join("new")).unwrap();
    fs::rename(editor.place.join("new"), &link).unwrap();
    ty.expect_stop();
    ty = editor.server("ty");
    check_start(&editor, &mut ty, true, "text");
}

/// The user takes the trust away while the old ty needs a moment to stop.
#[test]
fn no_ty_is_started_for_another_environment_once_the_trust_is_gone() {
    let mut editor = Editor::trusted("trust gone", &["ty"]);
    editor.sync("a.py", 1, "text");
    let mut ty = editor.server("ty");
    ty.expect("textDocument/didOpen");
    editor.make_environment("3.14");
    ty.expect("shutdown");
    editor.interface.open(&editor.folder.clone(), false);
    drop(ty);
    editor.interface.open(&editor.folder.clone(), true);
    drop(editor.server("ty"));
    assert_eq!(editor.end().len(), 2);
}

/// The text was there before, so nothing else happens that would need the server.
#[test]
fn a_broken_environment_is_told_when_the_folder_is_opened() {
    let mut editor = Editor::start("broken", &["ty"]);
    editor.interface.open(&editor.folder.clone(), false);
    editor.sync("a.py", 1, "text");
    editor.make_environment("3.14");
    fs::remove_file(editor.folder.join(".venv/pyvenv.cfg")).unwrap();
    editor.interface.request(Request::OpenFolder {
        path: text_of(&editor.folder),
        trusted: true,
        chosen: Vec::new(),
        history: None,
    });
    editor.wait_for_end_of("ty");
    assert!(editor.end().is_empty());
}

/// Only Python itself, and what it runs, may come from the project.
#[test]
fn a_tool_of_ours_in_the_environment_of_a_stranger_is_never_started() {
    let mut editor = Editor::start("planted", &[]);
    editor.make_environment("3.14");
    Fake::install(editor.python().parent().unwrap(), "ty");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.py", 1, "text");
    let reason = failure_text(editor.ask("a.py", LanguageAsk::Complete));
    assert!(reason.contains("ty was not found on PATH"), "{reason}");
    assert!(editor.end().is_empty());
}

/// TypeScript itself must say what an inherited project file means, in a program of its own, and that one can hang.
#[test]
fn a_slow_look_at_the_javascript_settings_holds_up_nothing_but_the_problems() {
    let mut editor = Editor::start("slow-settings", &["tsc"]);
    let [config, other] = ["jsconfig.json", "other.json"].map(|name| {
        editor.write(name, r#"{ "extends": "./base.json" }"#);
        editor.path(name)
    });
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.js", 1, "one");
    let mut server = editor.silent_server();
    server.begin_with(json!({ "diagnosticProvider": { "identifier": "typescript" } }));
    let report = |server: &mut Fake, config: &str| {
        let question = server.expect("textDocument/diagnostic");
        server.reply(&question, json!({ "items": [] }));
        let question = server.expect("custom/projectInfo");
        server.reply(&question, json!({ "configFilePath": config }));
    };
    server.expect("textDocument/didOpen");
    report(&mut server, &config);
    let slow = editor.silent_server();
    assert!(slow.args.contains(&"--showConfig".into()), "{:?}", slow.args);

    // The reports on the next texts need no such look. They still come after the older one, and only the newest of them.
    for version in 2..=20 {
        editor.sync("a.js", version, &format!("next {version}"));
        server.expect("textDocument/didChange");
        report(&mut server, "");
        let at = Place { path: editor.path("a.js"), version, point: Point { line: 0, utf16: 0 } };
        let id = editor.interface.request(Request::Language { at, ask: LanguageAsk::Complete });
        let question = server.expect("textDocument/completion");
        server.reply(&question, json!([]));
        assert_eq!(editor.interface.answer(id), Ok(Response::Completions(vec![])));
        assert!(slow.is_waiting(), "the answer came only after the settings");
    }
    slow.print(r#"{ "compilerOptions": { "checkJs": false } }"#);
    for expected in [Some(1), Some(20)] {
        let event = editor.interface.wait_for(|event| matches!(event, Event::Diagnostics { version: Some(_), .. }));
        let Event::Diagnostics { version, unchecked_types, .. } = event else { unreachable!() };
        let is_settled = matches!(unchecked_types, Some(UncheckedTypes::Configure(_))) == (version == Some(1));
        assert!(version == expected && is_settled, "{version:?} {unchecked_types:?}");
    }

    // The server crashes in the meantime. Nothing that it said comes after that.
    editor.sync("a.js", 21, "the last");
    server.expect("textDocument/didChange");
    report(&mut server, &other);
    let slow = editor.silent_server();
    drop(server);
    let is_late = |event: &Event| {
        matches!(
            event,
            Event::Diagnostics { version: Some(21), .. } | Event::Tool { state: ToolState::Stopped { .. }, .. }
        )
    };
    let first = editor.interface.wait_for(is_late);
    assert!(matches!(first, Event::Diagnostics { .. }), "{first:?}");
    editor.wait_for_end_of("tsc");
    slow.wait_until_killed();

    // Nor does the next server wait for it, if the user wants one. What the old one said is taken back before that.
    editor.sync("a.js", 5, "five");
    let begin = |editor: &mut Editor| {
        let mut server = editor.silent_server();
        server.begin_with(json!({ "diagnosticProvider": { "identifier": "typescript" } }));
        server.expect("textDocument/didOpen");
        report(&mut server, &other);
        (server, editor.silent_server())
    };
    let (server, slow) = begin(&mut editor);
    let restarted = editor.interface.request(Request::RestartTool { name: "tsc".into() });
    server.expect_stop();
    slow.wait_until_killed();
    let (server, slow) = begin(&mut editor);
    assert_eq!(editor.interface.answer(restarted), Ok(Response::Done));
    editor.interface.wait_for(|event| matches!(event, Event::Diagnostics { version: Some(5), .. }));
    let event = editor.interface.wait_for(|event| matches!(event, Event::Diagnostics { .. }));
    assert!(matches!(event, Event::Diagnostics { version: None, unchecked_types: None, .. }), "{event:?}");

    // The end of the backend does not wait for it either.
    drop(server);
    assert_eq!(editor.end(), ["tsc"; 7]);
    slow.wait_until_killed();
}
