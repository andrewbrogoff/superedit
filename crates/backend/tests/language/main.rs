//! Questions about code, through a real backend.
//!
//! In this file the test plays the language servers, so it can make them hang and die. [`real`] talks to the real ones.

mod fake;
mod real;
#[path = "../support/mod.rs"]
mod support;

use fake::{Editor, Fake, address, rename};
use protocol::{Event, Failure, LanguageAsk, Request, Response, ToolState};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use support::{saved, text_of};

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
fn each_file_goes_to_the_server_of_its_language() {
    let mut editor = Editor::trusted("languages", &["ty", "tsc", "rust-analyzer", "clangd", "zls"]);
    for (name, args, endings) in [
        ("ty", &["server"][..], &["py", "pyi"][..]),
        ("tsc", &["--lsp", "--stdio"], &["js", "mjs", "cjs", "jsx"]),
        ("rust-analyzer", &[], &["rs"]),
        (
            "clangd",
            &["--background-index", "--rename-file-limit=0"],
            &["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx"],
        ),
        ("zls", &[], &["zig"]),
    ] {
        let files: Vec<_> = endings.iter().map(|ending| format!("a.{ending}")).collect();
        editor.sync(&files[0], 1, "text");
        let mut server = editor.server(name);
        assert_eq!(server.args, args);
        assert_eq!(server.folder, editor.folder);
        assert_eq!(server.expect_text("textDocument/didOpen").0, files[0]);
        for file in &files[1..] {
            editor.sync(file, 1, "text");
            assert_eq!(&server.expect_text("textDocument/didOpen").0, file);
        }
    }
    editor.sync("notes.txt", 1, "text");
    let answer = editor.ask("notes.txt", LanguageAsk::Complete);
    assert!(matches!(&answer, Err(Failure::Unsupported(reason)) if reason.contains("notes.txt")), "{answer:?}");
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
        if let Event::Tool { name, state: ToolState::Missing { hint } } = event {
            told.push((name.clone(), hint.contains("not found")));
        }
        matches!(event, Event::Tool { state: ToolState::Starting, .. })
    });
    assert_eq!(told, [("ty".into(), true), ("ty".into(), false)]);
}

/// Listens to what a server is told about files on disk until all of this was said: which files are there now, and which are gone.
/// Returns everything that was said.
fn news_until(server: &mut Fake, expected: &BTreeMap<String, bool>) -> BTreeMap<String, bool> {
    let mut news = BTreeMap::new();
    while !expected.iter().all(|(file, is_there)| news.get(file) == Some(is_there)) {
        let changes = server.expect("workspace/didChangeWatchedFiles")["params"]["changes"].take();
        for change in changes.as_array().unwrap() {
            news.insert(change["uri"].as_str().unwrap().to_owned(), change["type"] == 1);
        }
    }
    news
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
    assert_eq!(ty.expect("textDocument/didSave")["params"]["textDocument"]["uri"], file);
    let is_there = BTreeMap::from([(file, true)]);
    assert_eq!(news_until(&mut ty, &is_there), is_there);

    editor.close("a.py");
    ty.expect("textDocument/didClose");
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
    editor.write("becomes_a_file", "text");
    editor.write("last.py", "text");

    let expected = [
        ("gone/a.py", false),
        ("gone/deep/b.py", false),
        ("gone/new.py", false),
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

    // Opening the folder again gives it another chance.
    editor.interface.open(&editor.folder.clone(), true);
    drop(editor.server("ty"));
    assert_eq!(editor.end().len(), 9);
}

/// Plays clangd until it is asked for a rename, and answers that. These are the open documents.
fn finish_rename(clangd: &mut Fake, documents: &[String]) {
    for path in documents {
        clangd.notify("textDocument/publishDiagnostics", json!({ "uri": address(path), "diagnostics": [] }));
    }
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
