//! What a server can do about a problem: how it is asked, and which of its offers reach the user.

use crate::fake::{Fake, edit, range};
use crate::folder::Folder;
use protocol::{Base, Failure, FixKind, LanguageAsk, Place, Response, ToUi};
use serde_json::{Value, json};
use std::fs::File;
use std::time::SystemTime;
use text::Point;

const ACTION: &str = "textDocument/codeAction";

/// A document that is open in a server, which has reported these problems.
struct Open {
    folder: Folder,
    fake: Fake,
    name: &'static str,
    last: u64,
    version: u64,
}

impl Open {
    fn with(server: &str, name: &'static str, files: &[(&str, &str)], problems: Value) -> Self {
        let folder = Folder::with(files);
        let is_asked = !["clangd", "zls"].contains(&server);
        let capabilities = if is_asked { json!({ "diagnosticProvider": {} }) } else { json!({}) };
        let mut fake = Fake::start_with(server, &folder, capabilities);
        fake.open(&folder.path(name), 1, files[0].1);
        if is_asked {
            let question = fake.expect("textDocument/diagnostic");
            fake.reply(&question, json!({ "kind": "full", "items": problems }));
        } else {
            fake.notify(PUBLISH, json!({ "uri": folder.address(name), "version": 1, "diagnostics": problems }));
        }
        Self { folder, fake, name, last: 0, version: 1 }
    }

    /// Asks at a place, and returns the question that the server gets.
    fn ask(&mut self, place: (u32, u32)) -> Value {
        self.send_question(place);
        self.fake.expect(ACTION)
    }

    fn send_question(&mut self, place: (u32, u32)) {
        self.last += 1;
        let point = Point { line: place.0, utf16: place.1 };
        let at = Place { path: self.folder.path(self.name), version: self.version, point };
        self.fake.client().request(self.last, at, LanguageAsk::Fixes { server: String::new() });
    }

    fn answer(&mut self) -> Result<Response, Failure> {
        loop {
            match self.fake.next_news() {
                ToUi::Response { id, result } if id == self.last => return result,
                ToUi::Response { id, .. } => panic!("an answer to {id}"),
                ToUi::Event(_) => {}
            }
        }
    }

    /// The titles of what is offered if the server answers with this.
    #[track_caller]
    fn offers(&mut self, place: (u32, u32), actions: Value) -> Vec<String> {
        let question = self.ask(place);
        self.fake.reply(&question, actions);
        titles(self.answer())
    }

    /// Checks that the user hears that rustc must first see the text, if the server answers with this.
    #[track_caller]
    fn assert_too_early(&mut self, place: (u32, u32), actions: Value) {
        let question = self.ask(place);
        self.fake.reply(&question, actions);
        let answer = self.answer();
        assert!(matches!(&answer, Err(Failure::Failed(reason)) if reason.contains("Save it")), "{answer:?}");
    }

    /// rust-analyzer says that rustc begins or ends, or how far it is.
    fn rustc_reports(&mut self, kind: &str, project: u32) {
        let token = format!("rust-analyzer/flycheck/{project}");
        let params = json!({ "token": token, "value": { "kind": kind, "title": "cargo check" } });
        self.fake.notify("$/progress", params);
        // Once this is answered, superedit has heard of it.
        let question = self.ask((0, 0));
        self.fake.reply(&question, Value::Null);
        let _ = self.answer();
    }

    /// rust-analyzer passes on a problem at the start of a line.
    fn rustc_says(&mut self, version: Value, line: u32) {
        let address = self.folder.address(self.name);
        self.fake.notify(PUBLISH, json!({ "uri": address, "version": version, "diagnostics": [problem(line, 0, 3)] }));
    }

    /// An action with these edits in the document itself.
    fn action(&self, title: &str, edits: Value) -> Value {
        action(title, json!({ "changes": { self.folder.address(self.name): edits } }))
    }
}

const PUBLISH: &str = "textDocument/publishDiagnostics";

fn action(title: &str, edit: Value) -> Value {
    json!({ "title": title, "kind": "quickfix", "edit": edit })
}

#[track_caller]
fn titles(answer: Result<Response, Failure>) -> Vec<String> {
    let Ok(Response::Fixes(fixes)) = answer else { panic!("{answer:?}") };
    fixes.into_iter().map(|fix| fix.title).collect()
}

fn problem(line: u32, start: u32, end: u32) -> Value {
    json!({ "range": range(line, start, end), "message": "wrong", "data": { "its": "own", "at": [line, start] } })
}

#[test]
fn a_server_gets_its_own_words_about_the_problems_at_the_caret() {
    let problems = [problem(0, 0, 3), problem(0, 3, 5), problem(0, 6, 7), problem(1, 0, 3)];
    let mut ruff = Open::with("ruff", "a.py", &[("a.py", "one two\nsix")], json!(problems));
    for (place, expected) in [((0, 3), &problems[..2]), ((0, 6), &problems[2..3]), ((1, 1), &problems[3..])] {
        let question = ruff.ask(place);
        let params = &question["params"];
        assert_eq!(params["context"], json!({ "diagnostics": expected, "triggerKind": 1 }));
        assert_eq!(params["range"], range(place.0, place.1, place.1));
        assert_eq!(params["textDocument"]["uri"], ruff.folder.address("a.py"));
        ruff.fake.reply(&question, Value::Null);
        assert_eq!(titles(ruff.answer()), [""; 0]);
    }
}

/// A server that may send edits later would offer fixes that turn out to be impossible, or commands.
#[test]
fn a_server_is_told_to_send_the_edits_at_once() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::silent("ruff", &folder, "");
    let hello = fake.expect("initialize");
    let understood = &hello["params"]["capabilities"]["textDocument"]["codeAction"];
    assert!(understood["codeActionLiteralSupport"].is_object() && understood["isPreferredSupport"] == true);
    assert!(understood["resolveSupport"].is_null() && understood["dataSupport"].is_null());
}

/// Ruff makes its edits from the report. One on an older text would damage the new one.
#[test]
fn a_question_waits_for_the_report_on_the_newest_text() {
    let mut ruff = Open::with("ruff", "a.py", &[("a.py", "one")], json!([problem(0, 0, 3)]));
    let path = ruff.folder.path("a.py");
    ruff.fake.sync(&path, 2, "x one");
    let asked = ruff.fake.read_until_silence();
    assert_eq!(asked.last().unwrap()["method"], "textDocument/diagnostic");
    let at = protocol::Place { path, version: 2, point: text::Point { line: 0, utf16: 2 } };
    ruff.last = 9;
    ruff.fake.client().request(9, at, LanguageAsk::Fixes { server: "ruff".into() });
    assert_eq!(ruff.fake.read_until_silence(), [Value::Null; 0]);
    ruff.fake.reply(&asked.last().unwrap().clone(), json!({ "kind": "full", "items": [problem(0, 2, 5)] }));
    let question = ruff.fake.expect(ACTION);
    assert_eq!(question["params"]["context"]["diagnostics"], json!([problem(0, 2, 5)]));
}

/// This takes ten seconds.
#[test]
fn without_a_report_the_server_is_asked_all_the_same_but_nothing_old_is_said() {
    let mut ruff = Open::with("ruff", "a.py", &[("a.py", "one")], json!([problem(0, 0, 3)]));
    let path = ruff.folder.path("a.py");
    ruff.fake.sync(&path, 2, "x one");
    ruff.fake.read_until_silence();
    let at = protocol::Place { path, version: 2, point: text::Point { line: 0, utf16: 2 } };
    for (id, actions, is_known) in [(1, ruff.action("x", json!([edit(0, 0, 1)])), true), (2, Value::Null, false)] {
        ruff.last = id;
        ruff.fake.client().request(id, at.clone(), LanguageAsk::Fixes { server: "ruff".into() });
        let question = ruff.fake.expect(ACTION);
        assert_eq!(question["params"]["context"]["diagnostics"], json!([]));
        ruff.fake.reply(&question, if is_known { json!([actions]) } else { actions });
        match ruff.answer() {
            Ok(Response::Fixes(fixes)) => assert!(is_known && fixes.len() == 1),
            // Nobody knows whether there is nothing to do.
            Err(Failure::Failed(reason)) => assert!(!is_known && reason.contains("still loading"), "{reason}"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn only_changes_of_text_are_offered_and_the_best_comes_first() {
    let mut ty = Open::with("ty", "a.py", &[("a.py", "one two")], json!([]));
    let good = ty.action("good", json!([edit(0, 0, 3)]));
    let with = |title: &str, field: &str, value: Value| {
        let mut action = good.clone();
        (action["title"], action[field]) = (json!(title), value);
        action
    };
    let address = ty.folder.address("a.py");
    let makes_file = json!({ "documentChanges": [{ "kind": "create", "uri": ty.folder.address("new.py") }] });
    let old =
        json!({ "documentChanges": [{ "textDocument": { "uri": address, "version": 99 }, "edits": [edit(0, 0, 3)] }] });
    let actions = json!([
        { "title": "a plain command", "command": "run.it", "arguments": [] },
        with("extract", "kind", json!("refactor.extract")),
        with("no kind", "kind", json!("")),
        good.clone(),
        good,
        with("preferred", "isPreferred", json!(true)),
        with("a preferred change", "kind", json!("refactor")),
        with("sort imports", "kind", json!("source.organizeImports")),
        with("fix all", "kind", json!("source")),
        with("with a command", "command", json!({ "title": "x", "command": "run.it" })),
        with("not now", "disabled", json!({ "reason": "x" })),
        action("makes a file", makes_file),
        action("for an older text", old),
        ty.action("nowhere", json!([edit(7, 0, 3)])),
        ty.action("twice the same text", json!([edit(0, 0, 3), edit(0, 2, 4)])),
        ty.action("nothing", json!([])),
        { "title": "later", "kind": "quickfix", "data": 1 },
        "not even an action",
        ty.action(&format!("  two\nlines \u{1b}[31m {}", "x".repeat(10_000)), json!([edit(0, 4, 7)])),
    ]);
    let question = ty.ask((0, 0));
    ty.fake.reply(&question, actions);
    let Ok(Response::Fixes(fixes)) = ty.answer() else { panic!() };
    let found: Vec<_> = fixes.iter().map(|fix| (&*fix.title, fix.kind)).collect();
    let long = format!("two lines [31m {}", "x".repeat(200 - 15));
    use FixKind::{Other, Preferred, Quick};
    let expected = [("preferred", Preferred), ("good", Quick), (&long, Quick), ("extract", Other), ("no kind", Other)];
    assert_eq!(found[..5], expected);
    assert_eq!(found[5..], [("a preferred change", Other)]);
    assert!(fixes.iter().all(|fix| fix.files[0].base == Base::Version(1) && fix.files[0].edits.len() == 1));
}

#[test]
fn of_very_many_fixes_the_best_are_offered() {
    let mut ty = Open::with("ty", "a.py", &[("a.py", "one")], json!([]));
    let mut actions: Vec<_> = (0..500).map(|n| ty.action(&n.to_string(), json!([edit(0, 0, 3)]))).collect();
    actions[499]["isPreferred"] = json!(true);
    let offers = ty.offers((0, 0), json!(actions));
    assert_eq!((offers.len(), &*offers[0], &*offers[1], &*offers[99]), (100, "499", "0", "98"));
}

#[test]
fn a_fix_stays_inside_the_open_folder_and_in_the_text_that_it_is_for() {
    let outside = Folder::with(&[("library.py", "one")]);
    let files = [("a.py", "one"), ("b.py", "one"), ("latin.py", "one")];
    let mut ty = Open::with("ty", "a.py", &files, json!([]));
    ty.folder.write("latin.py", b"one \xe9");
    let in_file = |address: String| action(&address, json!({ "changes": { address.clone(): [edit(0, 0, 3)] } }));
    let there = ty.folder.address("b.py");
    let actions =
        json!([in_file(outside.address("library.py")), in_file(there.clone()), in_file(ty.folder.address("latin.py"))]);
    assert_eq!(ty.offers((0, 0), actions.clone()), [there]);

    // The same question after the text has changed.
    let question = ty.ask((0, 0));
    ty.fake.sync(&ty.folder.path("a.py"), 2, "other");
    ty.fake.read_until_silence();
    ty.fake.reply(&question, actions);
    assert_eq!(ty.answer(), Err(Failure::Stale));
}

#[test]
fn a_server_that_loses_track_of_files_changes_only_the_one_in_front() {
    for server in ["clangd", "zls"] {
        let name = if server == "zls" { "a.zig" } else { "a.c" };
        let mut open = Open::with(server, name, &[(name, "one"), ("b.h", "one")], json!([problem(0, 0, 3)]));
        let elsewhere = action("elsewhere", json!({ "changes": { open.folder.address("b.h"): [edit(0, 0, 3)] } }));
        let here = open.action("here", json!([edit(0, 0, 3)]));
        assert_eq!(open.offers((0, 0), json!([elsewhere, here])), ["here"], "{server}");
    }
}

/// TypeScript does not count the mark, so its edits would be off by one.
#[test]
fn a_file_with_a_byte_order_mark_is_not_changed() {
    let files = [("a.ts", "one"), ("b.ts", "\u{feff}one"), ("c.ts", "one")];
    let mut tsc = Open::with("tsc", "a.ts", &files, json!([]));
    let in_file = |name: &str| {
        let mut action = action(name, json!({ "changes": { tsc.folder.address(name): [edit(0, 0, 3)] } }));
        action["diagnostics"] = json!([problem(0, 0, 3)]);
        action
    };
    let actions = json!([in_file("b.ts"), in_file("c.ts")]);
    assert_eq!(tsc.offers((0, 0), actions), ["c.ts"]);
}

/// rust-analyzer passes on what rustc said about the saved text, without a version. It can say so late, when another text has been saved.
#[test]
fn a_fix_of_rustc_is_offered_only_while_its_text_is_on_the_screen() {
    for (on_disk, version, others_too, has_seen) in [
        ("one", Value::Null, false, true),
        ("one", json!(1), false, true),
        ("one", json!(0), false, false),
        ("one!", json!(1), false, false),
        ("one", json!(1), true, true),
        ("one!", json!(1), true, false),
    ] {
        let mut rust = Open::with("rust-analyzer", "a.rs", &[("a.rs", "one"), ("b.rs", "one")], json!([]));
        rust.folder.write("a.rs", on_disk);
        rust.rustc_reports("begin", 0);
        rust.rustc_says(version.clone(), 0);
        let mut of_rustc = rust.action("rustc", json!([edit(0, 0, 3)]));
        if others_too {
            of_rustc["edit"]["changes"][rust.folder.address("b.rs")] = json!([edit(0, 0, 3)]);
        }
        let document = json!({ "uri": rust.folder.address("a.rs"), "version": 1 });
        let own = action("own", json!({ "documentChanges": [{ "textDocument": document, "edits": [edit(0, 0, 3)] }] }));
        let is_offered = has_seen && !others_too;
        let expected = if is_offered { &["rustc", "own"][..] } else { &["own"] };
        assert_eq!(rust.offers((0, 0), json!([of_rustc, own])), expected, "{on_disk} {version} {others_too}");

        // If that was all, the user hears what helps. Saving does not help if rustc's fix changes other files too.
        if has_seen {
            assert_eq!(rust.offers((0, 0), json!([of_rustc])).len(), usize::from(is_offered), "{version} {others_too}");
        } else {
            rust.assert_too_early((0, 0), json!([of_rustc]));
        }
    }
}

/// What rustc found in one text can arrive after another one was saved, and rust-analyzer then says that it is about the new one. With
/// two projects in the folder, it does not say either which of them has looked.
#[test]
fn a_fix_of_rustc_from_before_a_save_is_not_offered() {
    let mut rust = Open::with("rust-analyzer", "a.rs", &[("a.rs", "one")], json!([]));
    let of_rustc = json!([rust.action("rustc", json!([edit(0, 0, 3)]))]);
    let mut is_offered = |steps: &[(&str, u32)]| {
        for (step, project) in steps {
            if *step == "save" {
                let file = File::options().write(true).open(rust.folder.path("a.rs")).unwrap();
                file.set_modified(SystemTime::now()).unwrap();
            } else {
                rust.rustc_reports(step, *project);
            }
        }
        rust.rustc_says(json!(1), 0);
        let question = rust.ask((0, 0));
        rust.fake.reply(&question, of_rustc.clone());
        rust.answer().is_ok()
    };
    assert!(is_offered(&[("save", 0), ("begin", 0), ("report", 0)]));
    assert!(!is_offered(&[("save", 0)]));
    assert!(!is_offered(&[("begin", 1), ("end", 0)]));
    assert!(!is_offered(&[("begin", 0), ("end", 0), ("report", 1)]));
    assert!(is_offered(&[("end", 1), ("begin", 0)]));
    assert!(is_offered(&[("save", 0), ("begin", 0)]), "the same project looks again");
}

/// rust-analyzer then knows of no problem at the caret, because it does not follow the text as the window does.
#[test]
fn a_problem_of_rustc_that_moved_is_not_called_hopeless() {
    let mut rust = Open::with("rust-analyzer", "a.rs", &[("a.rs", "one\ntwo")], json!([]));
    rust.rustc_reports("begin", 0);
    rust.rustc_says(json!(1), 1);
    rust.fake.sync(&rust.folder.path("a.rs"), 2, "// why\none\ntwo");
    rust.fake.expect("textDocument/didChange");
    let question = rust.fake.expect("textDocument/diagnostic");
    rust.fake.reply(&question, json!({ "kind": "full", "items": [] }));
    rust.version = 2;
    rust.assert_too_early((2, 1), json!([]));
    assert_eq!(rust.offers((1, 1), json!([])), [""; 0]);
}

/// TypeScript calls it a fix too. But it does not say which problem it solves, because it is about the whole file.
#[test]
fn typescript_offers_nothing_for_the_whole_file() {
    let mut tsc = Open::with("tsc", "a.ts", &[("a.ts", "one")], json!([problem(0, 0, 3)]));
    let mut import = tsc.action("import one", json!([edit(0, 0, 3)]));
    import["diagnostics"] = json!([problem(0, 0, 3)]);
    let mut nothing = tsc.action("for no problem", json!([edit(0, 0, 3)]));
    nothing["diagnostics"] = json!([]);
    let all = tsc.action("import all", json!([edit(0, 0, 3)]));
    assert_eq!(tsc.offers((0, 0), json!([all, nothing, import])), ["import one"]);
}

/// It does so if one of them would make a file, and says it in words that nobody understands.
#[test]
fn a_server_that_refuses_offers_nothing() {
    let mut rust = Open::with("rust-analyzer", "a.rs", &[("a.rs", "mod b;")], json!([]));
    let question = rust.ask((0, 0));
    rust.fake.reply_error(&question, -32803, "Client does not support create capability.");
    assert_eq!(titles(rust.answer()), [""; 0]);
    let question = rust.ask((0, 0));
    rust.fake.reply_error(&question, -32603, "it broke");
    assert_eq!(rust.answer(), Err(Failure::Failed("it broke".into())));
}

#[test]
fn of_zls_a_word_in_front_of_the_problem_can_have_more_than_one_blank_behind_it() {
    let text = "fn f(\n    a: u8,\n    b: u8,\n) void {\n    var \t x = 1;\n}";
    let (a, b, x) = (problem(1, 4, 5), problem(2, 4, 5), problem(4, 10, 11));
    let mut zls = Open::with("zls", "a.zig", &[("a.zig", text)], json!([a, b, x]));
    let remove = |from: [u32; 2], to: [u32; 2]| {
        let place = |[line, character]: [u32; 2]| json!({ "line": line, "character": character });
        json!([{ "range": { "start": place(from), "end": place(to) }, "newText": "" }])
    };
    let actions = json!([
        zls.action("remove a", remove([0, 5], [2, 0])),
        zls.action("remove b", remove([1, 9], [2, 9])),
        zls.action("const", json!([edit(4, 4, 7)])),
        zls.action("far away", json!([edit(4, 0, 2)])),
    ]);
    for (caret, expected) in [((1, 4), "remove a"), ((2, 4), "remove b"), ((4, 10), "const")] {
        assert_eq!(zls.offers(caret, actions.clone()), [expected]);
    }
}

/// ZLS always names what it can do in the whole file.
#[test]
fn of_zls_only_the_fixes_for_the_problem_at_the_caret_are_offered() {
    let text = "fn f(a: u8, b: u8) void {\n    const 😀c = 1;\n    var d = 2;\n}\nfn g(b: u8) void {\n}\n";
    let (a, b, c) = (problem(0, 5, 6), problem(0, 12, 13), problem(1, 10, 13));
    let (d, second_b) = (problem(2, 8, 9), problem(4, 5, 6));
    let mut zls = Open::with("zls", "a.zig", &[("a.zig", text)], json!([a, b, c, d, second_b]));
    let insert = |line, column, text: &str| json!([{ "range": range(line, column, column), "newText": text }]);
    let mut actions = vec![
        // In another order than that of the text.
        zls.action("discard", insert(4, 18, "\n    _ = b; // g")),
        zls.action("discard", insert(0, 25, "\n    _ = a; // a")),
        zls.action("discard", insert(0, 25, "\n    _ = b; // b")),
        zls.action("discard", insert(1, 18, "\n    _ = 😀c; // c")),
        zls.action("remove", json!([edit(0, 5, 12)])),
        zls.action("remove", json!([edit(0, 10, 17)])),
        zls.action("remove", json!([edit(4, 5, 10)])),
        zls.action("const", json!([edit(2, 4, 7)])),
    ];
    let mut other = zls.action("change the quotes", json!([edit(5, 0, 1)]));
    other["kind"] = json!("refactor");
    actions.push(other);
    for (caret, expected) in [
        ((0, 5), &["remove 5", "discard _ = a; // a", "change the quotes 0"][..]),
        ((0, 12), &["remove 10", "discard _ = b; // b", "change the quotes 0"]),
        ((1, 11), &["discard _ = 😀c; // c", "change the quotes 0"]),
        ((2, 9), &["const 4", "change the quotes 0"]),
        ((4, 6), &["remove 5", "discard _ = b; // g", "change the quotes 0"]),
        ((3, 0), &["change the quotes 0"]),
    ] {
        let question = zls.ask(caret);
        zls.fake.reply(&question, json!(actions));
        let Ok(Response::Fixes(fixes)) = zls.answer() else { panic!() };
        let show = |fix: &protocol::Fix| match &fix.files[0].edits[0] {
            edit if edit.insert == "new" => format!("{} {}", fix.title, edit.start.utf16),
            edit => format!("{} {}", fix.title, edit.insert.trim()),
        };
        assert_eq!(fixes.iter().map(show).collect::<Vec<_>>(), expected, "{caret:?}");
    }
}
