//! What superedit says to a server that behaves, and what it makes of the replies. The test plays the server.

use crate::fake::{Fake, LIMIT, edit, range, rename, tool};
use crate::folder::Folder;
use protocol::{Base, Diagnostic, Event, Failure, FileEdits, FileMatches, LanguageAsk, Response, Severity};
use protocol::{Stamp, ToUi, ToolState};
use serde_json::{Value, json};
use text::Point;

/// The files a rename answer names, with what each edit is based on.
fn renamed(answer: Result<Response, Failure>) -> Vec<(String, Base)> {
    let Ok(Response::Rename { files, .. }) = answer else { panic!("{answer:?}") };
    files.into_iter().map(|FileEdits { path, base, .. }| (path, base)).collect()
}

/// The file, the number and the text of each line.
fn used_lines(answer: Result<Response, Failure>) -> Vec<(String, u32, String)> {
    let Ok(Response::Uses { files, .. }) = answer else { panic!("{answer:?}") };
    let lines =
        |file: FileMatches| file.lines.into_iter().map(move |line| (file.path.clone(), line.start.line, line.text));
    files.into_iter().flat_map(lines).collect()
}

fn failure_text(answer: Result<Response, Failure>) -> String {
    let Err(Failure::Failed(reason)) = answer else { panic!("{answer:?}") };
    reason
}

#[test]
fn a_document_is_opened_changed_saved_and_closed() {
    let folder = Folder::with(&[]);
    let (path, address) = (folder.path("a b.py"), folder.address("a b.py"));
    let mut fake = Fake::start("ty", &folder);

    let opened = fake.open(&path, 3, "one");
    let document = json!({ "uri": address, "languageId": "python", "version": 1, "text": "one" });
    assert_eq!(opened["params"], json!({ "textDocument": document }));

    fake.sync(&path, 4, "two");
    let changed = json!({ "textDocument": { "uri": address, "version": 2 }, "contentChanges": [{ "text": "two" }] });
    assert_eq!(fake.expect("textDocument/didChange")["params"], changed);

    let only_document = json!({ "textDocument": { "uri": address } });
    fake.client().saved(&path);
    assert_eq!(fake.expect("textDocument/didSave")["params"], only_document);
    fake.client().close(&path);
    assert_eq!(fake.expect("textDocument/didClose")["params"], only_document);

    // It is not open any more, so there is nothing to save or close, and new text opens it again.
    fake.client().saved(&path);
    fake.client().close(&path);
    fake.open(&path, 5, "three");
    fake.stop();
}

#[test]
fn each_language_is_named_the_way_its_server_expects() {
    let folder = Folder::with(&[]);
    for (server, language) in
        [("ty", "python"), ("tsc", "javascript"), ("rust-analyzer", "rust"), ("clangd", "cpp"), ("zls", "zig")]
    {
        let mut fake = Fake::start(server, &folder);
        assert_eq!(fake.open(&folder.path("file"), 1, "")["params"]["textDocument"]["languageId"], language);
        assert_eq!(fake.client().must_restart_before_rename(), matches!(server, "clangd" | "zls"));
    }
}

/// Each writes documentation in the form in which it can be read best without a program.
#[test]
fn each_server_is_asked_for_its_best_documentation() {
    let folder = Folder::with(&[]);
    let without_links = json!({ "hover": { "links": { "enable": false } } });
    for (server, form, options) in [
        ("ty", "plaintext", Value::Null),
        ("clangd", "plaintext", Value::Null),
        ("zls", "plaintext", Value::Null),
        ("tsc", "markdown", Value::Null),
        ("rust-analyzer", "markdown", without_links),
    ] {
        let mut fake = Fake::silent(server, &folder, "");
        let hello = &fake.expect("initialize")["params"];
        assert_eq!(hello["capabilities"]["textDocument"]["hover"]["contentFormat"], json!([form]), "{server}");
        assert_eq!(hello["initializationOptions"], options, "{server}");
    }
}

#[test]
fn what_happens_before_the_server_is_ready_is_not_lost() {
    let folder = Folder::with(&[("made.py", "")]);
    let (a, b) = (folder.path("a.py"), folder.path("b.py"));
    let mut fake = Fake::silent("ty", &folder, "");
    fake.client().changed_on_disk(&[folder.path("made.py")]);
    fake.sync(&a, 0, "old");
    fake.sync(&a, 1, "new");
    fake.sync(&b, 1, "closed");
    fake.client().close(&b);
    fake.ask(7, &a, (0, 0), LanguageAsk::Definition);

    let hello = fake.expect("initialize");
    assert_eq!(
        hello["params"]["rootUri"],
        lsp::address::from_path(folder.root().to_str().unwrap(), lsp::address::HERE).unwrap()
    );
    fake.reply(&hello, json!({ "capabilities": {} }));
    fake.expect("initialized");
    // The server may have read the folder before that file was made.
    let changes = json!([{ "uri": folder.address("made.py"), "type": 1 }]);
    assert_eq!(fake.expect("workspace/didChangeWatchedFiles")["params"]["changes"], changes);
    assert_eq!(fake.expect("textDocument/didOpen")["params"]["textDocument"]["text"], "new");
    let question = fake.expect("textDocument/definition");
    fake.reply(&question, Value::Null);
    assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));
    assert_eq!(fake.answer_to(7), Ok(Response::Locations(vec![])));
}

#[test]
fn questions_name_the_place_and_get_the_answer() {
    let folder = Folder::with(&[]);
    let (path, address) = (folder.path("a.py"), folder.address("a.py"));
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "x\nold\n");

    let place = json!({ "textDocument": { "uri": address }, "position": { "line": 1, "character": 2 } });
    fake.ask(1, &path, (1, 2), LanguageAsk::Complete);
    let question = fake.expect("textDocument/completion");
    assert_eq!(question["params"], place);
    fake.reply(&question, json!([]));
    assert_eq!(fake.answer_to(1), Ok(Response::Completions(vec![])));

    fake.ask(2, &path, (1, 2), LanguageAsk::Definition);
    let question = fake.expect("textDocument/definition");
    assert_eq!(question["params"], place);
    fake.reply_error(&question, -32603, "no idea");
    assert_eq!(fake.answer_to(2), Err(Failure::Failed("no idea".into())));

    fake.ask(3, &path, (1, 2), rename());
    let question = fake.expect("textDocument/rename");
    assert_eq!(question["params"]["newName"], "new");
    assert_eq!(question["params"]["position"], place["position"]);
    fake.reply(&question, json!({ "changes": { &address: [edit(1, 0, 3)] } }));
    assert_eq!(renamed(fake.answer_to(3)), [(path.clone(), Base::Version(1))]);

    fake.ask(4, &path, (1, 2), LanguageAsk::Format { tab: 2, spaces: false });
    let question = fake.expect("textDocument/formatting");
    assert_eq!(question["params"]["textDocument"], place["textDocument"]);
    assert_eq!(question["params"]["options"], json!({ "tabSize": 2, "insertSpaces": false }));
    // From the last to the first, as some servers send them.
    fake.reply(&question, json!([edit(1, 0, 3), edit(0, 0, 1)]));
    let Ok(Response::Edits(edits)) = fake.answer_to(4) else { panic!("there should be edits") };
    assert_eq!(edits.iter().map(|edit| (edit.start.line, edit.end.utf16)).collect::<Vec<_>>(), [(0, 1), (1, 3)]);

    fake.ask(5, &path, (1, 2), LanguageAsk::Hover);
    let question = fake.expect("textDocument/hover");
    assert_eq!(question["params"], place);
    fake.reply(&question, json!({ "contents": "about it" }));
    assert_eq!(fake.answer_to(5), Ok(Response::Documentation("about it".into())));

    fake.ask(6, &path, (1, 2), LanguageAsk::Uses);
    let question = fake.expect("textDocument/references");
    assert_eq!(question["params"]["position"], place["position"]);
    assert_eq!(question["params"]["context"], json!({ "includeDeclaration": true }));
    fake.reply(&question, json!([{ "uri": address, "range": range(1, 0, 3) }]));
    assert_eq!(used_lines(fake.answer_to(6)), [(path, 1, "old".into())]);
}

#[test]
fn a_question_about_other_text_than_the_newest_is_stale() {
    let folder = Folder::with(&[]);
    let (path, other) = (folder.path("a.py"), folder.path("b.py"));
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 2, "text");
    // Version 1 is gone, and the other document was never opened.
    fake.ask(1, &path, (0, 0), LanguageAsk::Complete);
    fake.ask(2, &other, (0, 0), LanguageAsk::Complete);
    assert_eq!(fake.answer_to(1), Err(Failure::Stale));
    assert_eq!(fake.answer_to(2), Err(Failure::Stale));
    assert!(fake.read_until_silence().is_empty());
}

#[test]
fn an_answer_is_stale_if_its_document_changed_or_closed_meanwhile() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.py");
    let mut fake = Fake::start("ty", &folder);
    let format = LanguageAsk::Format { tab: 4, spaces: true };
    let asks = [LanguageAsk::Complete, LanguageAsk::Definition, rename(), format, LanguageAsk::Uses];
    for (id, ask) in (1..).zip(asks) {
        fake.open(&path, 1, "text");
        fake.ask(id, &path, (0, 0), ask.clone());
        let question = fake.read();
        fake.sync(&path, 2, "text!");
        fake.expect("textDocument/didChange");
        fake.reply(&question, Value::Null);
        assert_eq!(fake.answer_to(id), Err(Failure::Stale));

        // The tab is closed and opened again with the same version number.
        fake.sync(&path, 1, "text");
        fake.expect("textDocument/didChange");
        fake.ask(id, &path, (0, 0), ask);
        let question = fake.read();
        fake.client().close(&path);
        fake.expect("textDocument/didClose");
        fake.open(&path, 1, "other text");
        fake.reply(&question, Value::Null);
        assert_eq!(fake.answer_to(id), Err(Failure::Stale));
        fake.client().close(&path);
        fake.expect("textDocument/didClose");
    }
}

#[test]
fn a_rename_is_stale_if_any_file_it_names_changed_meanwhile() {
    let folder = Folder::with(&[("a.py", "old"), ("b.py", "old"), ("c.py", "old")]);
    let (a, b, c) = (folder.path("a.py"), folder.path("b.py"), folder.path("c.py"));
    let mut fake = Fake::start("ty", &folder);
    fake.open(&a, 1, "old");
    fake.open(&b, 1, "old");
    let change = |names: [&str; 2]| json!({ "changes": { folder.address(names[0]): [edit(0, 0, 3)], folder.address(names[1]): [edit(0, 0, 3)] } });

    // Another open document was edited, then an unopened file changed on disk.
    fake.ask(1, &a, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.sync(&b, 2, "older");
    fake.expect("textDocument/didChange");
    fake.reply(&question, change(["a.py", "b.py"]));
    assert_eq!(fake.answer_to(1), Err(Failure::Stale));

    fake.ask(2, &a, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.client().changed_on_disk(std::slice::from_ref(&c));
    fake.expect("workspace/didChangeWatchedFiles");
    fake.reply(&question, change(["a.py", "c.py"]));
    assert_eq!(fake.answer_to(2), Err(Failure::Stale));

    // The same changes do no harm to a rename that does not name those files, or that was asked later.
    fake.ask(3, &a, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, change(["b.py", "c.py"]));
    let on_disk = Base::Disk(Stamp::of(b"old"));
    assert_eq!(renamed(fake.answer_to(3)), [(b, Base::Version(2)), (c, on_disk)]);
}

/// The list shows the newest text of each file. What the server says about an older one has no place in it.
#[test]
fn uses_are_shown_in_the_newest_text_or_left_out() {
    let folder = Folder::with(&[("a.py", "old"), ("b.py", "older on the disk"), ("c.py", "in c"), ("d.py", "in d")]);
    let path = |name: &str| folder.path(name);
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path("a.py"), 1, "old");
    fake.open(&path("b.py"), 1, "in b, not saved");
    let places =
        ["a.py", "b.py", "c.py", "d.py"].map(|name| json!({ "uri": folder.address(name), "range": range(0, 0, 3) }));
    fake.ask(1, &path("a.py"), (0, 0), LanguageAsk::Uses);
    let question = fake.expect("textDocument/references");
    fake.reply(&question, json!(places));
    let line = |name: &str, text: &str| (path(name), 0, text.to_owned());
    let all = [line("a.py", "old"), line("b.py", "in b, not saved"), line("c.py", "in c"), line("d.py", "in d")];
    assert_eq!(used_lines(fake.answer_to(1)), all);

    fake.ask(2, &path("a.py"), (0, 0), LanguageAsk::Uses);
    let question = fake.expect("textDocument/references");
    fake.sync(&path("b.py"), 2, "new");
    fake.expect("textDocument/didChange");
    fake.client().changed_on_disk(&[path("d.py")]);
    fake.expect("workspace/didChangeWatchedFiles");
    fake.reply(&question, json!(places));
    let answer = fake.answer_to(2);
    let Ok(Response::Uses { left_out, .. }) = &answer else { panic!("{answer:?}") };
    assert_eq!(*left_out, [("changed in the meantime".into(), 2)]);
    assert_eq!(used_lines(answer), [line("a.py", "old"), line("c.py", "in c")]);
}

#[test]
fn a_rename_stays_inside_the_open_folder() {
    let outside = Folder::with(&[("library.py", "old")]);
    let folder = Folder::with(&[("a.py", "old")]);
    let (path, new) = (folder.path("a.py"), folder.path("not saved yet.py"));
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "old");
    fake.open(&new, 1, "old");

    fake.ask(1, &path, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, json!({ "changes": { outside.address("library.py"): [edit(0, 0, 3)] } }));
    assert!(failure_text(fake.answer_to(1)).contains("outside the open folder"));

    // Two dots lead out as well.
    fake.ask(2, &path, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    let name = outside.root().file_name().unwrap().to_str().unwrap();
    let dots = folder.address(&format!("../{name}/library.py"));
    fake.reply(&question, json!({ "changes": { dots: [edit(0, 0, 3)] } }));
    assert!(failure_text(fake.answer_to(2)).contains("outside the open folder"));

    // A document that was never saved belongs to the folder it will be saved in.
    fake.ask(3, &path, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, json!({ "changes": { folder.address("not saved yet.py"): [edit(0, 0, 3)] } }));
    assert_eq!(renamed(fake.answer_to(3)), [(new, Base::Version(1))]);
}

/// Making a link needs special rights on Windows.
#[cfg(unix)]
#[test]
fn links_are_followed_before_a_rename_is_trusted() {
    let outside = Folder::with(&[("library.py", "old")]);
    let folder = Folder::with(&[("a.py", "old"), ("b.py", "old")]);
    std::os::unix::fs::symlink(outside.path("library.py"), folder.path("out.py")).unwrap();
    std::os::unix::fs::symlink(folder.path("a.py"), folder.path("same as a.py")).unwrap();
    std::os::unix::fs::symlink(folder.path("b.py"), folder.path("same as b.py")).unwrap();
    let path = folder.path("a.py");
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "old");
    // The last one names an open document, whose unsaved text must not be passed over.
    for (id, names, reason) in [
        (1, ["a.py", "out.py"], "outside the open folder"),
        (2, ["b.py", "same as b.py"], "another name"),
        (3, ["b.py", "same as a.py"], "another name"),
    ] {
        fake.ask(id, &path, (0, 0), rename());
        let question = fake.expect("textDocument/rename");
        let changes = names.map(|name| (folder.address(name), json!([edit(0, 0, 3)])));
        fake.reply(&question, json!({ "changes": serde_json::Map::from_iter(changes) }));
        assert!(failure_text(fake.answer_to(id)).contains(reason));
    }
}

/// The window reads the file through the backend, which makes the stamp of a file behind a link of its place too. The stamp of
/// a rename must be that one, or the window takes the file for changed.
#[cfg(unix)]
#[test]
fn a_rename_names_a_file_behind_a_link_with_the_stamp_of_that_file() {
    let folder = Folder::with(&[("a.py", "old"), ("b.py", "old")]);
    let (path, link) = (folder.path("a.py"), folder.path("link.py"));
    std::os::unix::fs::symlink(folder.path("b.py"), &link).unwrap();
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "old");
    fake.ask(1, &path, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, json!({ "changes": { folder.address("link.py"): [edit(0, 0, 3)] } }));
    let place = protocol::RealPlace::of(std::path::Path::new(&link)).unwrap();
    assert_ne!(Stamp::of_file(&place, b"old"), Stamp::of(b"old"));
    assert_eq!(renamed(fake.answer_to(1)), [(link, Base::Disk(Stamp::of_file(&place, b"old")))]);
}

#[cfg(unix)]
#[test]
fn a_change_to_a_file_is_also_a_change_to_every_link_that_leads_to_it() {
    use std::os::unix::fs::symlink;
    let folder = Folder::with(&[("a.py", "old"), ("b.py", "old"), ("c.py", "old")]);
    let (path, link) = (folder.path("a.py"), folder.path("link.py"));
    symlink(folder.path("b.py"), &link).unwrap();
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "old");
    // First the file behind the link changes. Then the link does, and is changed again before the answer arrives.
    for (id, changed, new_target) in [(1, folder.path("b.py"), "b.py"), (2, link.clone(), "c.py")] {
        fake.ask(id, &path, (0, 0), rename());
        let question = fake.expect("textDocument/rename");
        fake.client().changed_on_disk(&[changed]);
        fake.expect("workspace/didChangeWatchedFiles");
        std::fs::remove_file(&link).unwrap();
        symlink(folder.path(new_target), &link).unwrap();
        fake.reply(&question, json!({ "changes": { folder.address("link.py"): [edit(0, 0, 3)] } }));
        assert_eq!(fake.answer_to(id), Err(Failure::Stale));
    }
}

/// There, upper and lower case are the same name, so a server can name an open document in another spelling.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_document_that_is_open_in_another_spelling_is_not_read_from_disk() {
    let folder = Folder::with(&[("a.py", "old")]);
    let path = folder.path("a.py");
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "old, but not saved");
    fake.ask(1, &path, (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, json!({ "changes": { folder.address("A.PY"): [edit(0, 0, 3)] } }));
    assert!(failure_text(fake.answer_to(1)).contains("another name"));
}

#[test]
fn a_rename_in_a_file_we_could_not_open_is_refused() {
    let folder = Folder::with(&[]);
    folder.write("a.py", "old");
    folder.write("latin.py", b"old \xe9");
    folder.write("large.py", "old\n".repeat(text::MAX_BYTES / 4 + 1));
    folder.write("largest.py", "old\n".repeat(text::MAX_BYTES / 4));
    let path = folder.path("a.py");
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "old");
    let mut rename_in = |id, name: &str| {
        fake.ask(id, &path, (0, 0), rename());
        let question = fake.expect("textDocument/rename");
        fake.reply(&question, json!({ "changes": { folder.address(name): [edit(0, 0, 3)] } }));
        fake.answer_to(id)
    };
    assert!(failure_text(rename_in(1, "latin.py")).contains("not UTF-8"));
    assert!(failure_text(rename_in(2, "missing.py")).contains("cannot be read"));
    assert_eq!(rename_in(3, "large.py"), Err(Failure::TooLarge));
    assert_eq!(renamed(rename_in(4, "largest.py")).len(), 1);
    // Opening it would never end.
    #[cfg(unix)]
    {
        assert!(std::process::Command::new("mkfifo").arg(folder.path("pipe.py")).status().unwrap().success());
        assert!(failure_text(rename_in(5, "pipe.py")).contains("not a normal file"));
    }
}

#[test]
fn servers_are_told_which_files_exist_now_and_which_are_gone() {
    let folder = Folder::with(&[("here.py", "")]);
    let mut fake = Fake::start("ty", &folder);
    fake.client().changed_on_disk(&[folder.path("here.py"), folder.path("gone.py")]);
    // 1 is "created" and 3 is "deleted".
    let changes = json!([
        { "uri": folder.address("here.py"), "type": 1 },
        { "uri": folder.address("gone.py"), "type": 3 },
    ]);
    assert_eq!(fake.expect("workspace/didChangeWatchedFiles")["params"], json!({ "changes": changes }));
}

#[test]
fn every_request_of_the_server_gets_a_reply() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start("ty", &folder);
    for (method, params) in [
        ("client/registerCapability", json!({ "registrations": [] })),
        ("client/unregisterCapability", json!({ "unregisterations": [] })),
        ("window/workDoneProgress/create", json!({ "token": 1 })),
        ("workspace/diagnostic/refresh", Value::Null),
    ] {
        fake.write(json!({ "jsonrpc": "2.0", "id": method, "method": method, "params": params }));
        assert_eq!(fake.read(), json!({ "jsonrpc": "2.0", "id": method, "result": null }));
    }
    fake.write(json!({ "jsonrpc": "2.0", "id": 5, "method": "workspace/applyEdit", "params": {} }));
    let reply = fake.read();
    assert_eq!((&reply["id"], &reply["error"]["code"]), (&json!(5), &json!(-32601)));
}

fn problem(line: u32, message: &str) -> Value {
    json!({ "range": range(line, 0, 1), "severity": 2, "message": message, "source": "test" })
}

/// What the interface hears of a tool that has looked at this version of the open document.
fn shown(tool: &str, path: &str, version: Option<u64>, messages: &[&str]) -> ToUi {
    let item = |message: &&str| Diagnostic {
        start: Point { line: 0, utf16: 0 },
        end: Point { line: 0, utf16: 1 },
        severity: Severity::Warning,
        message: message.to_string(),
        source: "test".into(),
        code: None,
    };
    let items = messages.iter().map(item).collect();
    ToUi::Event(Event::Diagnostics { unchecked_types: None, tool: tool.into(), path: path.into(), version, items })
}

#[test]
fn an_agent_reuses_a_report_only_for_the_same_text_and_unchanged_project() {
    let folder = Folder::with(&[]);
    let (path, uri) = (folder.path("a.c"), folder.address("a.c"));
    let mut fake = Fake::initialized("clangd", &folder, json!({}), true);
    assert_eq!(fake.next_news(), tool("clangd", ToolState::Ready));
    fake.open(&path, 10, "x");
    let unchecked =
        |version| ToUi::Event(Event::Unchecked { tool: "clangd".into(), path: path.clone(), version, items: vec![] });
    let publish = "textDocument/publishDiagnostics";
    fake.notify(publish, json!({"uri": uri, "version": 0, "diagnostics": [problem(0, "old")]}));
    fake.notify(publish, json!({"uri": uri, "diagnostics": []}));
    assert_eq!(fake.next_news(), unchecked(10));
    fake.sync(&path, 11, "x");
    assert_eq!(fake.next_news(), unchecked(11));
    fake.notify(publish, json!({"uri": uri, "version": 1, "diagnostics": [problem(0, "here")]}));
    assert_eq!(fake.next_news(), shown("clangd", &path, Some(11), &["here"]));
    fake.sync(&path, 12, "x");
    assert_eq!(fake.next_news(), shown("clangd", &path, Some(12), &["here"]));

    fake.sync(&path, 13, "y");
    fake.expect("textDocument/didClose");
    let opened = fake.expect("textDocument/didOpen");
    assert_eq!(opened["params"]["textDocument"]["text"], "y");
    fake.client().changed_on_disk(&[folder.path("b.h")]);
    fake.expect("workspace/didChangeWatchedFiles");
    fake.sync(&path, 14, "y");
    fake.expect("textDocument/didClose");
    fake.expect("textDocument/didOpen");
    fake.stop();
}

#[test]
fn an_agent_waits_for_a_new_report_when_an_import_changes() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.py");
    let mut fake = Fake::initialized("ty", &folder, json!({ "diagnosticProvider": {} }), true);
    assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));
    fake.open(&path, 1, "from lib import x");
    let first = fake.expect("textDocument/diagnostic");
    fake.reply(&first, json!({ "kind": "full", "items": [] }));
    assert_eq!(fake.next_news(), shown("ty", &path, Some(1), &[]));

    fake.client().changed_on_disk(&[folder.path("lib.py")]);
    fake.expect("workspace/didChangeWatchedFiles");
    let again = fake.expect("textDocument/diagnostic");
    let rechecking = Event::Rechecking { tool: "ty".into(), path: path.clone(), version: 1 };
    assert_eq!(fake.news.try_recv(), Ok(ToUi::Event(rechecking)));
    fake.reply(&again, json!({ "kind": "full", "items": [problem(0, "missing import")] }));
    assert_eq!(fake.next_news(), shown("ty", &path, Some(1), &["missing import"]));
    fake.stop();
}

#[test]
fn an_agent_retry_waits_for_the_last_refresh_even_on_unchanged_text() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.py");
    let mut fake = Fake::initialized("ty", &folder, json!({ "diagnosticProvider": {} }), true);
    assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));
    fake.open(&path, 1, "x");
    let first = fake.expect("textDocument/diagnostic");
    fake.reply(&first, json!({ "kind": "full", "items": [problem(0, "old")] }));
    assert_eq!(fake.next_news(), shown("ty", &path, Some(1), &["old"]));

    let refresh = json!({ "jsonrpc": "2.0", "id": "again", "method": "workspace/diagnostic/refresh" });
    fake.write(refresh.clone());
    let pending = fake.expect("textDocument/diagnostic");
    assert_eq!(fake.read()["id"], "again");
    fake.sync(&path, 2, "x");
    // Another refresh overtakes the pending answer. Neither old report can complete this retry.
    fake.write(refresh);
    assert_eq!(fake.read()["id"], "again");
    fake.reply(&pending, json!({ "kind": "full", "items": [problem(0, "early")] }));
    let latest = fake.expect("textDocument/diagnostic");
    fake.reply(&latest, json!({ "kind": "full", "items": [] }));
    for version in [1, 2] {
        let rechecking = Event::Rechecking { tool: "ty".into(), path: path.clone(), version };
        assert_eq!(fake.next_news(), ToUi::Event(rechecking));
    }
    assert_eq!(fake.next_news(), shown("ty", &path, None, &["early"]));
    assert_eq!(fake.next_news(), shown("ty", &path, Some(2), &[]));
    fake.stop();
}

#[test]
fn an_agent_retries_a_failed_diagnostic_request_and_ignores_unversioned_pushes() {
    let folder = Folder::with(&[("a.py", "x")]);
    let path = folder.path("a.py");
    let mut fake = Fake::initialized("ty", &folder, json!({ "diagnosticProvider": {} }), true);
    assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));
    fake.open(&path, 7, "x");
    let first = fake.expect("textDocument/diagnostic");
    let old = json!({"uri": folder.address("a.py"), "diagnostics": [problem(0, "old")]});
    fake.notify("textDocument/publishDiagnostics", old);
    fake.reply_error(&first, -32603, "failed");
    let unchecked = Event::Unchecked { tool: "ty".into(), path: path.clone(), version: 7, items: vec![] };
    assert_eq!(fake.next_news(), ToUi::Event(unchecked));
    fake.sync(&path, 8, "x");
    let retry = fake.expect("textDocument/diagnostic");
    // The same text needs only the request already in flight.
    fake.sync(&path, 9, "x");
    fake.reply(&retry, json!({ "kind": "full", "items": [] }));
    assert!(fake.read_until_silence().is_empty());
    assert_eq!(fake.news.try_recv(), Ok(shown("ty", &path, Some(9), &[])));
    fake.stop();
}

#[test]
fn a_versioned_report_for_an_agent_stays_on_the_line_the_server_named() {
    let folder = Folder::with(&[("a.py", "new\nold\n")]);
    let path = folder.path("a.py");
    let mut fake = Fake::initialized("ty", &folder, json!({ "diagnosticProvider": {} }), true);
    assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));
    fake.open(&path, 7, "new\nold\n");
    let question = fake.expect("textDocument/diagnostic");

    // The first line on disk has moved to the second line in the text that the server checked.
    folder.write("a.py", "old\n");
    let sent = json!({ "uri": folder.address("a.py"), "version": 1, "diagnostics": [problem(0, "sent")] });
    fake.notify("textDocument/publishDiagnostics", sent);
    fake.reply(&question, json!({ "kind": "full", "items": [] }));
    assert_eq!(fake.next_news(), shown("ty", &path, None, &["sent"]));
    assert_eq!(fake.next_news(), shown("ty", &path, Some(7), &["sent"]));
    fake.stop();
}

#[test]
fn an_agent_waits_for_rust_analyzer_to_load_before_accepting_a_report() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.rs");
    let mut fake = Fake::initialized("rust-analyzer", &folder, json!({ "diagnosticProvider": {} }), true);
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Starting));
    fake.open(&path, 1, "text");
    let early = fake.expect("textDocument/diagnostic");
    fake.reply_error(&early, -32603, "still loading");
    fake.notify("experimental/serverStatus", json!({ "quiescent": true, "health": "ok" }));
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Ready));
    let current = fake.expect("textDocument/diagnostic");
    fake.reply(&current, json!({ "kind": "full", "items": [problem(0, "checked")] }));
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, Some(1), &["checked"]));
    fake.stop();
}

#[test]
fn a_crash_while_loading_keeps_the_versioned_push_but_not_the_early_answer() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.rs");
    let server = "rust-analyzer";
    let mut fake = Fake::initialized(server, &folder, json!({ "diagnosticProvider": {} }), true);
    assert_eq!(fake.next_news(), tool(server, ToolState::Starting));
    fake.open(&path, 7, "text");
    let pull = fake.expect("textDocument/diagnostic");
    let sent = json!({"uri": folder.address("a.rs"), "version": 1, "diagnostics": [problem(0, "known")]});
    fake.notify("textDocument/publishDiagnostics", sent);
    assert_eq!(fake.next_news(), shown(server, &path, None, &["known"]));
    fake.reply(&pull, json!({"kind":"full","items":[problem(0, "too early")]}));
    assert_eq!(fake.next_news(), shown(server, &path, None, &["known", "too early"]));
    fake.hang_up();
    assert!(matches!(fake.next_news(), ToUi::Event(Event::Unchecked { version: 7, items, .. })
        if items.len() == 1 && items[0].message == "known"));
    assert!(matches!(fake.next_news(), ToUi::Event(Event::Tool { state: ToolState::Stopped { .. }, .. })));
}

#[test]
fn problems_that_were_sent_and_asked_for_are_shown_together() {
    let folder = Folder::with(&[("a.rs", "text")]);
    let (path, address) = (folder.path("a.rs"), folder.address("a.rs"));
    let mut fake = Fake::start_with("rust-analyzer", &folder, json!({ "diagnosticProvider": {} }));
    fake.open(&path, 1, "text");
    let question = fake.expect("textDocument/diagnostic");
    assert_eq!(question["params"], json!({ "textDocument": { "uri": address } }));
    fake.reply(&question, json!({ "kind": "full", "items": [problem(0, "asked")] }));
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, Some(1), &["asked"]));

    let publish = |problems: Value| json!({ "uri": address.replace("a.rs", "%61.rs"), "diagnostics": problems });
    fake.notify("textDocument/publishDiagnostics", publish(json!([problem(0, "sent")])));
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, Some(1), &["sent", "asked"]));
    // The same problems again are no news.
    fake.notify("textDocument/publishDiagnostics", publish(json!([problem(0, "sent")])));

    // What was asked for goes away with the tab. What was sent is about the file, and stays until the server says otherwise.
    fake.client().close(&path);
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, None, &["sent"]));
    fake.notify("textDocument/publishDiagnostics", publish(json!([])));
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, None, &[]));
}

/// `x: str = 1` became `y: str = 1`. The interface took the problem off the screen together with the `x`.
#[test]
fn the_same_problems_are_news_after_an_edit() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.c");
    let mut fake = Fake::start("zls", &folder);
    let publish = |fake: &mut Fake, problems: Value| {
        let sent = json!({ "uri": folder.address("a.c"), "diagnostics": problems });
        fake.notify("textDocument/publishDiagnostics", sent);
    };
    fake.open(&path, 1, "x");
    publish(&mut fake, json!([problem(0, "wrong")]));
    assert_eq!(fake.next_news(), shown("zls", &path, Some(1), &["wrong"]));
    publish(&mut fake, json!([problem(0, "wrong")]));
    fake.sync(&path, 2, "y");
    fake.expect("textDocument/didChange");
    publish(&mut fake, json!([problem(0, "wrong")]));
    assert_eq!(fake.next_news(), shown("zls", &path, Some(2), &["wrong"]));
    publish(&mut fake, json!([]));
    assert_eq!(fake.next_news(), shown("zls", &path, Some(2), &[]));

    // That there are still none is news too, but only once: now the newest text was looked at.
    fake.sync(&path, 3, "z");
    fake.expect("textDocument/didChange");
    publish(&mut fake, json!([]));
    publish(&mut fake, json!([]));
    publish(&mut fake, json!([problem(0, "other")]));
    assert_eq!(fake.next_news(), shown("zls", &path, Some(3), &[]));
    assert_eq!(fake.next_news(), shown("zls", &path, Some(3), &["other"]));
}

/// Not every server says so.
#[test]
fn problems_go_away_with_their_file() {
    let folder = Folder::with(&[("deleted.c", ""), ("open.c", ""), ("changed.c", "")]);
    let mut fake = Fake::start("zls", &folder);
    fake.open(&folder.path("open.c"), 1, "");
    for name in ["deleted.c", "open.c", "changed.c"] {
        let sent = json!({ "uri": folder.address(name), "diagnostics": [problem(0, "sent")] });
        fake.notify("textDocument/publishDiagnostics", sent);
        let version = (name == "open.c").then_some(1);
        assert_eq!(fake.next_news(), shown("zls", &folder.path(name), version, &["sent"]));
    }
    std::fs::remove_file(folder.path("deleted.c")).unwrap();
    std::fs::remove_file(folder.path("open.c")).unwrap(); // Its text is still there, in its tab.
    fake.client().changed_on_disk(&["changed.c", "open.c", "deleted.c"].map(|name| folder.path(name)));
    assert_eq!(fake.next_news(), shown("zls", &folder.path("deleted.c"), None, &[]));
    fake.client().close(&folder.path("open.c"));
    assert_eq!(fake.next_news(), shown("zls", &folder.path("open.c"), None, &[]));
}

#[test]
fn a_server_crash_does_not_withdraw_its_report_from_an_agent() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.py");
    let mut fake = Fake::initialized("ty", &folder, json!({"diagnosticProvider":{}}), true);
    assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));
    fake.open(&path, 1, "text");
    let question = fake.expect("textDocument/diagnostic");
    fake.reply(&question, json!({"kind":"full","items":[problem(0, "before crash")]}));
    assert_eq!(fake.next_news(), shown("ty", &path, Some(1), &["before crash"]));
    fake.hang_up();
    assert!(matches!(fake.next_news(), ToUi::Event(Event::Tool { state: ToolState::Stopped { .. }, .. })));
    fake.client.take().unwrap().stop();
    assert!(fake.news.try_recv().is_err());
}

#[test]
fn a_crash_before_the_reply_marks_only_known_problems_incomplete() {
    for (published, malformed) in [(false, false), (true, false), (true, true)] {
        let folder = Folder::with(&[]);
        let path = folder.path("a.py");
        let mut fake = Fake::initialized("ty", &folder, json!({"diagnosticProvider":{}}), true);
        assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));
        fake.open(&path, 7, "text");
        let pull = fake.expect("textDocument/diagnostic");
        if published {
            let sent = json!({"uri": folder.address("a.py"), "version": 1, "diagnostics": [problem(0, "known")]});
            fake.notify("textDocument/publishDiagnostics", sent);
            assert_eq!(fake.next_news(), shown("ty", &path, None, &["known"]));
        }
        if malformed {
            fake.reply(&pull, json!({"kind":"full","items":"not a list"}));
        } else {
            fake.hang_up();
        }
        if published {
            assert!(matches!(fake.next_news(), ToUi::Event(Event::Unchecked { tool, path: file, version: 7, items })
                if tool == "ty" && file == path && items.len() == 1 && items[0].message == "known"));
        }
        assert!(matches!(fake.next_news(), ToUi::Event(Event::Tool { state: ToolState::Stopped { .. }, .. })));
    }
}

/// The server that takes its place does not know what was on the screen.
#[test]
fn problems_go_away_with_the_server_that_found_them() {
    for is_stopped in [true, false] {
        let folder = Folder::with(&[]);
        let (path, other) = (folder.path("a.js"), folder.path("b.js"));
        let mut fake = Fake::start_with("tsc", &folder, json!({ "diagnosticProvider": {} }));
        fake.open(&path, 1, "text");
        let question = fake.expect("textDocument/diagnostic");
        fake.reply(&question, json!({ "kind": "full", "items": [problem(0, "asked")] }));
        assert_eq!(fake.next_news(), shown("tsc", &path, Some(1), &["asked"]));
        let sent = json!({ "uri": folder.address("b.js"), "diagnostics": [problem(0, "sent")] });
        fake.notify("textDocument/publishDiagnostics", sent);
        assert_eq!(fake.next_news(), shown("tsc", &other, None, &["sent"]));

        let news = std::mem::replace(&mut fake.news, std::sync::mpsc::sync_channel(1).1);
        if is_stopped {
            fake.stop();
        } else {
            fake.hang_up();
        }
        let mut gone = [news.recv_timeout(LIMIT).unwrap(), news.recv_timeout(LIMIT).unwrap()];
        gone.sort_by_key(|news| format!("{news:?}"));
        assert_eq!(gone, [shown("tsc", &path, None, &[]), shown("tsc", &other, None, &[])]);
    }
}

#[test]
fn how_bad_a_problem_is_who_found_it_and_the_name_of_the_rule_are_kept() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start("clangd", &folder);
    let with = |severity: Value| json!({ "range": range(0, 0, 1), "severity": severity, "message": "m" });
    let backwards = json!({ "range": range(0, 1, 0), "message": "m" });
    let problems =
        json!([with(json!(1)), with(json!(2)), with(json!(3)), with(json!(4)), with(Value::Null), backwards]);
    fake.notify("textDocument/publishDiagnostics", json!({ "uri": folder.address("a.c"), "diagnostics": problems }));
    let ToUi::Event(Event::Diagnostics { tool, path, items, .. }) = fake.next_news() else { panic!("no problems") };
    assert_eq!((tool, path), ("clangd".into(), folder.path("a.c")));
    assert!(items.iter().all(|item| item.source == "clangd"));
    let severities: Vec<_> = items.iter().map(|item| item.severity).collect();
    assert_eq!(severities, [Severity::Error, Severity::Warning, Severity::Info, Severity::Hint, Severity::Error]);

    // The rule has a name or a number, or none that we could show.
    let codes = [json!("F401"), json!(2322), json!(-1), json!(""), json!(["x"]), json!(true), Value::Null];
    let mut problems: Vec<_> =
        codes.map(|code| json!({ "range": range(0, 0, 1), "code": code, "message": "m" })).into();
    problems.push(json!({ "range": range(0, 0, 1), "message": "m" }));
    fake.notify("textDocument/publishDiagnostics", json!({ "uri": folder.address("a.c"), "diagnostics": problems }));
    let ToUi::Event(Event::Diagnostics { items, .. }) = fake.next_news() else { panic!("no problems") };
    let codes: Vec<_> = items.iter().map(|item| item.code.as_deref()).collect();
    assert_eq!(codes, [Some("F401"), Some("2322"), Some("-1"), None, None, None, None, None]);

    // rust-analyzer calls it a hint that no `mod` line names the file. But then the compiler never sees it, and the list leaves hints out.
    let unlinked = json!([{ "range": range(0, 0, 1), "severity": 4, "code": "unlinked-file", "message": "m" }]);
    fake.notify("textDocument/publishDiagnostics", json!({ "uri": folder.address("a.c"), "diagnostics": unlinked }));
    let ToUi::Event(Event::Diagnostics { items, .. }) = fake.next_news() else { panic!("no problems") };
    assert_eq!(items[0].severity, Severity::Warning);
}

/// Plays clangd for `a.c`, which says about each text what the test wants. A text is known by the number that it was sent with.
struct Clangd {
    folder: Folder,
    fake: Fake,
    version: u64,
}

impl Clangd {
    fn start() -> Self {
        let folder = Folder::with(&[("a.c", "")]);
        let fake = Fake::start("clangd", &folder);
        Self { folder, fake, version: 0 }
    }

    /// Changes the text, and returns its number.
    fn sync(&mut self, text: &str) -> Value {
        self.version += 1;
        self.fake.sync(&self.folder.path("a.c"), self.version, text);
        let message =
            self.fake.expect(if self.version == 1 { "textDocument/didOpen" } else { "textDocument/didChange" });
        message["params"]["textDocument"]["version"].clone()
    }

    fn close(&mut self) {
        self.fake.client().close(&self.folder.path("a.c"));
        self.fake.expect("textDocument/didClose");
        self.version = 0;
    }

    fn report(&mut self, number: &Value, messages: &[&str]) {
        let problems: Vec<_> = messages.iter().map(|message| problem(0, message)).collect();
        let sent = json!({ "uri": self.folder.address("a.c"), "version": number, "diagnostics": problems });
        self.fake.notify("textDocument/publishDiagnostics", sent);
    }

    /// The interface hears this about the newest text, and nothing else.
    #[track_caller]
    fn shows(&mut self, messages: &[&str]) {
        let expected = shown("clangd", &self.folder.path("a.c"), Some(self.version), messages);
        assert_eq!(self.fake.next_news(), expected);
        self.shows_nothing_new();
    }

    #[track_caller]
    fn shows_nothing_new(&mut self) {
        self.fake.read_until_silence();
        assert_eq!(self.fake.news.try_recv().ok(), None);
    }
}

/// The window says which tools have reported on the newest text, so a report about any other one must not count as such.
#[test]
fn a_report_is_shown_only_with_the_text_that_it_names() {
    let mut clangd = Clangd::start();
    let first = clangd.sync("1");
    let second = clangd.sync("2");
    // The older text, numbers that are none of ours, and none at all, which clangd sends when a tab is closed.
    for number in [&first, &json!(-1), &json!(i64::MAX), &Value::Null] {
        clangd.report(number, &["other text"]);
    }
    clangd.shows_nothing_new();
    clangd.report(&second, &["wrong"]);
    clangd.shows(&["wrong"]);
    // One that comes too late does not take the newer one off the screen.
    clangd.report(&first, &[]);
    clangd.shows_nothing_new();

    // The next one who opens the file has a new text, about which nothing is known. What was said about the closed one can still arrive.
    clangd.close();
    assert_eq!(clangd.fake.next_news(), shown("clangd", &clangd.folder.path("a.c"), None, &["wrong"]));
    let third = clangd.sync("1");
    for number in [&first, &second, &Value::Null] {
        clangd.report(number, &[]);
    }
    clangd.shows_nothing_new();
    clangd.report(&third, &[]);
    clangd.shows(&[]);
}

/// clangd says nothing about a text that is the same as the last one it has read, such as after a typo and Undo.
#[test]
fn a_report_counts_again_when_its_text_is_back() {
    let mut clangd = Clangd::start();
    let first = clangd.sync("one");
    clangd.report(&first, &["wrong"]);
    clangd.shows(&["wrong"]);
    clangd.sync("one!");
    clangd.shows_nothing_new();
    clangd.sync("one");
    clangd.shows(&["wrong"]);

    // It can also arrive only after Undo, and then names the text as it was called before.
    let second = clangd.sync("two");
    clangd.sync("two!");
    clangd.sync("two");
    clangd.report(&second, &["also wrong"]);
    clangd.shows(&["also wrong"]);
    // Or in between.
    let third = clangd.sync("three");
    clangd.sync("three!");
    clangd.report(&third, &[]);
    clangd.shows_nothing_new();
    clangd.sync("three");
    clangd.shows(&[]);
}

/// An answer about the closed document says nothing about the new one.
#[test]
fn a_late_answer_does_not_erase_the_problems_of_a_tab_that_was_opened_again() {
    let folder = Folder::with(&[("a.js", "")]);
    let (path, other) = (folder.path("a.js"), folder.path("b.js"));
    let mut fake = Fake::start_with("tsc", &folder, json!({ "diagnosticProvider": {} }));
    let nothing = || json!({ "kind": "full", "items": [] });
    fake.open(&other, 1, "text");
    let about_other = fake.expect("textDocument/diagnostic");
    fake.open(&path, 1, "text");
    let late = fake.expect("textDocument/diagnostic");
    fake.client().close(&path);
    fake.expect("textDocument/didClose");
    fake.open(&path, 1, "text");
    let question = fake.expect("textDocument/diagnostic");
    fake.reply(&question, json!({ "kind": "full", "items": [problem(0, "real")] }));
    assert_eq!(fake.next_news(), shown("tsc", &path, Some(1), &["real"]));
    fake.reply(&late, nothing());
    // The question about the other document is still open, and is asked once more because of all that happened since.
    fake.reply(&about_other, nothing());
    let about_other = fake.expect("textDocument/diagnostic");
    fake.reply(&about_other, nothing());
    assert_eq!(fake.next_news(), shown("tsc", &other, Some(1), &[]));
}

#[test]
fn an_answer_about_an_older_text_does_not_count_as_a_look() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.js");
    let mut fake = Fake::start_with("tsc", &folder, json!({ "diagnosticProvider": {} }));
    let answer = |fake: &mut Fake, question: &Value, message: &str| {
        fake.reply(question, json!({ "kind": "full", "items": [problem(0, message)] }));
    };
    fake.open(&path, 1, "text");
    let question = fake.expect("textDocument/diagnostic");
    fake.sync(&path, 2, "text 2");
    fake.expect("textDocument/didChange");
    answer(&mut fake, &question, "old");
    assert_eq!(fake.next_news(), shown("tsc", &path, None, &["old"]));
    let question = fake.expect("textDocument/diagnostic");
    answer(&mut fake, &question, "new");
    assert_eq!(fake.next_news(), shown("tsc", &path, Some(2), &["new"]));

    // What it could not answer it has not looked at.
    fake.sync(&path, 3, "text 3");
    fake.expect("textDocument/didChange");
    let question = fake.expect("textDocument/diagnostic");
    fake.reply_error(&question, -32802, "try later");
    assert!(fake.read_until_silence().is_empty());
    fake.sync(&path, 4, "text 4");
    fake.expect("textDocument/didChange");
    let question = fake.expect("textDocument/diagnostic");
    answer(&mut fake, &question, "newer");
    assert_eq!(fake.next_news(), shown("tsc", &path, Some(4), &["newer"]));
}

#[test]
fn an_answer_from_a_project_that_is_still_loading_does_not_count_as_a_look() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.rs");
    let mut fake = Fake::start_with("rust-analyzer", &folder, json!({ "diagnosticProvider": {} }));
    let nothing = json!({ "kind": "full", "items": [] });
    let quiet = |fake: &mut Fake, quiet: bool| {
        fake.notify("experimental/serverStatus", json!({ "quiescent": quiet, "health": "ok" }));
    };
    quiet(&mut fake, false);
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Starting));
    fake.open(&path, 1, "text");
    let question = fake.expect("textDocument/diagnostic");
    fake.reply(&question, nothing.clone());
    assert!(fake.read_until_silence().is_empty());
    quiet(&mut fake, true);
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Ready));
    let question = fake.expect("textDocument/diagnostic");
    fake.reply(&question, nothing);
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, Some(1), &[]));

    // When the project is loaded anew, what was said before no longer counts, also if the server then has no answer.
    quiet(&mut fake, false);
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Starting));
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, None, &[]));
    quiet(&mut fake, true);
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Ready));
    let question = fake.expect("textDocument/diagnostic");
    fake.reply_error(&question, -32802, "try later");
    assert!(fake.read_until_silence().is_empty());
    assert!(fake.news.try_recv().is_err());
}

/// They say it only once for each text, so nobody would say it again after the project is loaded.
#[test]
fn a_server_that_is_not_asked_is_believed_also_after_it_has_loaded_the_project_again() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.zig");
    let mut fake = Fake::start("zls", &folder);
    fake.open(&path, 1, "text");
    fake.notify("textDocument/publishDiagnostics", json!({ "uri": folder.address("a.zig"), "diagnostics": [] }));
    assert_eq!(fake.next_news(), shown("zls", &path, Some(1), &[]));
    for (kind, state) in [("begin", ToolState::Starting), ("end", ToolState::Ready)] {
        fake.notify("$/progress", json!({ "token": "loading", "value": { "kind": kind } }));
        assert_eq!(fake.next_news(), tool("zls", state));
    }
    assert!(fake.read_until_silence().is_empty());
    assert!(fake.news.try_recv().is_err());
}

/// Ruff looks at each file on its own. So a change in one is no reason to ask about all the others.
#[test]
fn a_server_that_looks_at_each_file_alone_is_asked_only_about_the_one_that_changed() {
    let folder = Folder::with(&[]);
    let capabilities = json!({ "diagnosticProvider": { "interFileDependencies": false } });
    let mut fake = Fake::start_with("ruff", &folder, capabilities);
    let mut asks_about = |names: &[&str], cause: &dyn Fn(&mut Fake)| {
        cause(&mut fake);
        let mut questions = fake.read_until_silence();
        questions.retain(|message| message["method"] == "textDocument/diagnostic");
        let mut asked: Vec<_> =
            questions.iter().map(|question| question["params"]["textDocument"]["uri"].clone()).collect();
        asked.sort_unstable_by_key(Value::to_string);
        assert_eq!(asked, names.iter().map(|name| json!(folder.address(name))).collect::<Vec<_>>());
        questions.iter().for_each(|question| fake.reply(question, json!({ "kind": "full", "items": [] })));
    };
    for (name, version) in [("a.py", 1), ("b.py", 1), ("a.py", 2), ("b.py", 2)] {
        asks_about(&[name], &|fake| fake.sync(&folder.path(name), version, "text"));
    }
    // This can be its configuration.
    asks_about(&["a.py", "b.py"], &|fake| fake.client().changed_on_disk(&[folder.path("ruff.toml")]));
}

#[test]
fn a_change_anywhere_asks_for_all_problems_again_but_one_at_a_time() {
    let folder = Folder::with(&[]);
    let (a, b) = (folder.path("a.js"), folder.path("b.js"));
    let mut fake = Fake::start_with("tsc", &folder, json!({ "diagnosticProvider": {} }));
    let nothing = || json!({ "kind": "full", "items": [] });

    fake.open(&a, 1, "text");
    let about_a = fake.expect("textDocument/diagnostic");
    // While that question is open, more changes to the same document ask nothing.
    fake.sync(&a, 2, "text 2");
    fake.expect("textDocument/didChange");
    fake.sync(&a, 3, "text 3");
    fake.expect("textDocument/didChange");
    assert!(fake.read_until_silence().is_empty());
    // Its answer is about old text, so it is asked once more, and only once.
    fake.reply(&about_a, nothing());
    let about_a = fake.expect("textDocument/diagnostic");
    fake.reply(&about_a, nothing());
    assert!(fake.read_until_silence().is_empty());

    let mut asks_about = |names: &[&str], cause: &dyn Fn(&mut Fake)| {
        cause(&mut fake);
        let mut questions = fake.read_until_silence();
        questions.retain(|message| message["method"] == "textDocument/diagnostic");
        let mut asked: Vec<_> =
            questions.iter().map(|question| question["params"]["textDocument"]["uri"].as_str()).collect();
        asked.sort_unstable();
        let expected: Vec<_> = names.iter().map(|name| folder.address(name)).collect();
        assert_eq!(asked, expected.iter().map(|address| Some(&**address)).collect::<Vec<_>>());
        // A server may fail to answer. That is no reason to ask again.
        for question in &questions {
            fake.reply_error(question, -32802, "try later");
        }
        assert!(fake.read_until_silence().is_empty());
    };
    asks_about(&["a.js", "b.js"], &|fake| fake.sync(&b, 1, "text"));
    asks_about(&["a.js", "b.js"], &|fake| fake.client().changed_on_disk(&[folder.path("c.js")]));
    asks_about(&["a.js", "b.js", "c.js"], &|fake| fake.sync(&folder.path("c.js"), 1, "not saved"));
    asks_about(&["a.js", "b.js"], &|fake| fake.client().close(&folder.path("c.js")));
    asks_about(&["a.js", "b.js"], &|fake| {
        fake.write(json!({ "jsonrpc": "2.0", "id": 1, "method": "workspace/diagnostic/refresh" }))
    });
}
