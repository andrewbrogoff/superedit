//! What superedit says to a server that behaves, and what it makes of the replies. The test plays the server.

use crate::fake::{Fake, LIMIT, edit, range, rename, tool};
use crate::folder::Folder;
use protocol::{Base, Diagnostic, Event, Failure, FileEdits, LanguageAsk, Response, Severity, Stamp, ToUi, ToolState};
use serde_json::{Value, json};
use text::Point;

/// The files a rename answer names, with what each edit is based on.
fn renamed(answer: Result<Response, Failure>) -> Vec<(String, Base)> {
    let Ok(Response::Rename { files, .. }) = answer else { panic!("{answer:?}") };
    files.into_iter().map(|FileEdits { path, base, .. }| (path, base)).collect()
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
    let document = json!({ "uri": address, "languageId": "python", "version": 3, "text": "one" });
    assert_eq!(opened["params"], json!({ "textDocument": document }));

    fake.sync(&path, 4, "two");
    let changed = json!({ "textDocument": { "uri": address, "version": 4 }, "contentChanges": [{ "text": "two" }] });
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
    fake.reply(&question, json!({ "changes": { address: [edit(1, 0, 3)] } }));
    assert_eq!(renamed(fake.answer_to(3)), [(path, Base::Version(1))]);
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
    for (id, ask) in [(1, LanguageAsk::Complete), (2, LanguageAsk::Definition), (3, rename())] {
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

fn shown(tool: &str, path: &str, messages: &[&str]) -> ToUi {
    let item = |message: &&str| Diagnostic {
        start: Point { line: 0, utf16: 0 },
        end: Point { line: 0, utf16: 1 },
        severity: Severity::Warning,
        message: message.to_string(),
        source: "test".into(),
    };
    ToUi::Event(Event::Diagnostics { tool: tool.into(), path: path.into(), items: messages.iter().map(item).collect() })
}

/// What rust-analyzer finds is about the text on the screen. What `cargo check` finds is about the saved text.
struct Rust {
    folder: Folder,
    fake: Fake,
    version: u64,
}

/// The third line is wrong.
const WRONG: &str = "one\ntwo\nwrong\n";

impl Rust {
    /// Opens `a.rs`, for which rust-analyzer has sent a problem in the third line.
    fn start(on_disk: &str, open: &str) -> Self {
        let folder = Folder::with(&[("a.rs", on_disk)]);
        let fake = Fake::start_with("rust-analyzer", &folder, json!({ "diagnosticProvider": {} }));
        let mut rust = Self { folder, fake, version: 0 };
        rust.edit(open);
        rust.send_problems(&[(2, 0, 5)]);
        rust
    }

    /// Changes the text, and answers the question for problems with none.
    fn edit(&mut self, text: &str) {
        self.version += 1;
        self.fake.sync(&self.folder.path("a.rs"), self.version, text);
        self.fake.expect(if self.version == 1 { "textDocument/didOpen" } else { "textDocument/didChange" });
        let question = self.fake.expect("textDocument/diagnostic");
        self.fake.reply(&question, json!({ "kind": "full", "items": [] }));
    }

    fn save(&mut self, text: &str) {
        self.folder.write("a.rs", text);
        self.fake.client().saved(&self.folder.path("a.rs"));
        self.fake.expect("textDocument/didSave");
    }

    /// Each has a line, and the columns where it starts and ends.
    fn send_problems(&mut self, places: &[(u32, u32, u32)]) {
        let problem =
            |&(line, start, end): &(u32, u32, u32)| json!({ "range": range(line, start, end), "message": "" });
        let problems: Vec<_> = places.iter().map(problem).collect();
        let sent = json!({ "uri": self.folder.address("a.rs"), "diagnostics": problems });
        self.fake.notify("textDocument/publishDiagnostics", sent);
    }

    /// The places that the interface is told next, each as line and column of the start and of the end.
    fn shown(&mut self) -> Vec<[u32; 4]> {
        let ToUi::Event(Event::Diagnostics { items, .. }) = self.fake.next_news() else { panic!("no problems") };
        items.iter().map(|item| [item.start.line, item.start.utf16, item.end.line, item.end.utf16]).collect()
    }
}

#[test]
fn problems_of_the_saved_text_are_shown_where_that_text_is_now() {
    for (text, expected) in [
        ("one\ntwo\nwrong\n!", Some([2, 0, 2, 5])),
        ("one\n\n\ntwo\nwrong\n", Some([4, 0, 4, 5])),
        ("wrong\n", Some([0, 0, 0, 5])),
        ("one\ntwo wrong\n", Some([1, 4, 1, 9])),
        ("one\ntwo\n😀 wrong\n", Some([2, 3, 2, 8])),
        ("one\ntwo\nwrong!\n", Some([2, 0, 2, 5])),
        ("one\ntwo\nwroXYng\n", Some([2, 0, 2, 7])),
        ("one\ntwo\nwr\nong\n", Some([2, 0, 3, 3])),
        ("one\ntwo\nwr\n", Some([2, 0, 2, 2])),
        ("one\ntwo\nwrought\n", Some([2, 0, 2, 7])),
        ("one\ntwo\nwro!", Some([2, 0, 2, 3])),
        ("one\ntong\n", Some([1, 1, 1, 4])),
        ("one\ntwo\nright\n", None),
        ("one\ntwo\n", None),
        ("", None),
    ] {
        let mut rust = Rust::start(WRONG, WRONG);
        assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
        rust.edit(text);
        assert_eq!(rust.shown(), Vec::from_iter(expected), "{text:?}");
        rust.edit(WRONG); // By Undo.
        assert_eq!(rust.shown(), [[2, 0, 2, 5]], "{text:?}");
    }
}

/// rust-analyzer sends the problems of all files again when any file is saved, and not always all at once.
#[test]
fn problems_of_the_saved_text_that_come_again_do_not_go_back() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    for lines in 1..=2 {
        rust.edit(&format!("{}{WRONG}", "\n".repeat(lines)));
        assert_eq!(rust.shown(), [[lines as u32 + 2, 0, lines as u32 + 2, 5]]);
    }
    rust.send_problems(&[(0, 0, 3), (2, 0, 5)]);
    assert_eq!(rust.shown(), [[2, 0, 2, 3], [4, 0, 4, 5]]);
    rust.send_problems(&[]);
    assert_eq!(rust.shown(), [[0; 4]; 0]);
    rust.send_problems(&[(2, 0, 5)]);
    assert_eq!(rust.shown(), [[4, 0, 4, 5]]);
}

#[test]
fn a_save_does_not_move_the_problems_until_the_tool_has_looked_again() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    let text = format!("\n{WRONG}");
    rust.edit(&text);
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.save(&text);
    // Seeing the save on the disk as well changes nothing.
    rust.edit(&format!("\n{text}"));
    assert_eq!(rust.shown(), [[4, 0, 4, 5]]);
    rust.fake.client().changed_on_disk(&[rust.folder.path("a.rs")]);
    rust.send_problems(&[(3, 0, 5), (3, 0, 1)]);
    assert_eq!(rust.shown(), [[4, 0, 4, 5], [4, 0, 4, 1]]);
}

/// The user had not saved it when the last window closed, or was quick to type on while it was being saved.
#[test]
fn the_saved_text_is_the_one_on_the_disk() {
    let mut rust = Rust::start(WRONG, &format!("\n{WRONG}"));
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.edit(&format!("\n\n\n{WRONG}"));
    assert_eq!(rust.shown(), [[5, 0, 5, 5]]);
    rust.save(&format!("\n{WRONG}"));
    rust.send_problems(&[(3, 0, 5), (3, 0, 1)]);
    assert_eq!(rust.shown(), [[5, 0, 5, 5], [5, 0, 5, 1]]);
}

/// No text has such a place, but a server can say anything.
#[test]
fn a_problem_beyond_all_places_does_no_harm() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    rust.edit(&format!("\n{WRONG}"));
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.edit("\none\ntwo\nxwrong\n");
    assert_eq!(rust.shown(), [[3, 1, 3, 6]]);
    const MAX: u32 = u32::MAX;
    rust.send_problems(&[(MAX, 0, MAX), (2, 0, MAX)]);
    assert_eq!(rust.shown(), [[MAX, 0, MAX, MAX], [3, 1, 3, MAX]]);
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
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, &["asked"]));

    let publish = |problems: Value| json!({ "uri": address.replace("a.rs", "%61.rs"), "diagnostics": problems });
    fake.notify("textDocument/publishDiagnostics", publish(json!([problem(0, "sent")])));
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, &["sent", "asked"]));
    // The same problems again are no news.
    fake.notify("textDocument/publishDiagnostics", publish(json!([problem(0, "sent")])));

    // What was asked for goes away with the tab. What was sent is about the file, and stays until the server says otherwise.
    fake.client().close(&path);
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, &["sent"]));
    fake.notify("textDocument/publishDiagnostics", publish(json!([])));
    assert_eq!(fake.next_news(), shown("rust-analyzer", &path, &[]));
}

/// `x: str = 1` became `y: str = 1`. The interface took the problem off the screen together with the `x`.
#[test]
fn the_same_problems_are_news_after_an_edit() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.c");
    let mut fake = Fake::start("clangd", &folder);
    let publish = |fake: &mut Fake, problems: Value| {
        let sent = json!({ "uri": folder.address("a.c"), "diagnostics": problems });
        fake.notify("textDocument/publishDiagnostics", sent);
    };
    fake.open(&path, 1, "x");
    publish(&mut fake, json!([problem(0, "wrong")]));
    assert_eq!(fake.next_news(), shown("clangd", &path, &["wrong"]));
    publish(&mut fake, json!([problem(0, "wrong")]));
    fake.sync(&path, 2, "y");
    fake.expect("textDocument/didChange");
    publish(&mut fake, json!([problem(0, "wrong")]));
    assert_eq!(fake.next_news(), shown("clangd", &path, &["wrong"]));
    publish(&mut fake, json!([]));
    assert_eq!(fake.next_news(), shown("clangd", &path, &[]));

    // That there are still none is never news.
    fake.sync(&path, 3, "z");
    fake.expect("textDocument/didChange");
    publish(&mut fake, json!([]));
    publish(&mut fake, json!([problem(0, "other")]));
    assert_eq!(fake.next_news(), shown("clangd", &path, &["other"]));
}

/// Not every server says so.
#[test]
fn problems_go_away_with_their_file() {
    let folder = Folder::with(&[("deleted.c", ""), ("open.c", ""), ("changed.c", "")]);
    let mut fake = Fake::start("clangd", &folder);
    fake.open(&folder.path("open.c"), 1, "");
    for name in ["deleted.c", "open.c", "changed.c"] {
        let sent = json!({ "uri": folder.address(name), "diagnostics": [problem(0, "sent")] });
        fake.notify("textDocument/publishDiagnostics", sent);
        assert_eq!(fake.next_news(), shown("clangd", &folder.path(name), &["sent"]));
    }
    std::fs::remove_file(folder.path("deleted.c")).unwrap();
    std::fs::remove_file(folder.path("open.c")).unwrap(); // Its text is still there, in its tab.
    fake.client().changed_on_disk(&["changed.c", "open.c", "deleted.c"].map(|name| folder.path(name)));
    assert_eq!(fake.next_news(), shown("clangd", &folder.path("deleted.c"), &[]));
    fake.client().close(&folder.path("open.c"));
    assert_eq!(fake.next_news(), shown("clangd", &folder.path("open.c"), &[]));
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
        assert_eq!(fake.next_news(), shown("tsc", &path, &["asked"]));
        let sent = json!({ "uri": folder.address("b.js"), "diagnostics": [problem(0, "sent")] });
        fake.notify("textDocument/publishDiagnostics", sent);
        assert_eq!(fake.next_news(), shown("tsc", &other, &["sent"]));

        let news = std::mem::replace(&mut fake.news, std::sync::mpsc::sync_channel(1).1);
        if is_stopped {
            fake.stop();
        } else {
            fake.hang_up();
        }
        let mut gone = [news.recv_timeout(LIMIT).unwrap(), news.recv_timeout(LIMIT).unwrap()];
        gone.sort_by_key(|news| format!("{news:?}"));
        assert_eq!(gone, [shown("tsc", &path, &[]), shown("tsc", &other, &[])]);
    }
}

#[test]
fn how_bad_a_problem_is_and_who_found_it_are_kept() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start("clangd", &folder);
    let with = |severity: Value| json!({ "range": range(0, 0, 1), "severity": severity, "message": "m" });
    let backwards = json!({ "range": range(0, 1, 0), "message": "m" });
    let problems =
        json!([with(json!(1)), with(json!(2)), with(json!(3)), with(json!(4)), with(Value::Null), backwards]);
    fake.notify("textDocument/publishDiagnostics", json!({ "uri": folder.address("a.c"), "diagnostics": problems }));
    let ToUi::Event(Event::Diagnostics { tool, path, items }) = fake.next_news() else { panic!("no problems") };
    assert_eq!((tool, path), ("clangd".into(), folder.path("a.c")));
    assert!(items.iter().all(|item| item.source == "clangd"));
    let severities: Vec<_> = items.iter().map(|item| item.severity).collect();
    assert_eq!(severities, [Severity::Error, Severity::Warning, Severity::Info, Severity::Hint, Severity::Error]);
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
