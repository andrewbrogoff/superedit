//! Servers that break, hang or lie. Whatever they do, each question gets exactly one answer and nothing keeps running.

use crate::fake::{CONTENT_MODIFIED, Fake, LIMIT, edit, range, rename, tool};
use crate::folder::Folder;
use lsp::Client;
use protocol::content_length::{read_frame, write_frame};
use protocol::{Failure, LanguageAsk, Place, Response, ToUi, ToolCommand, ToolState};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::Shutdown;
use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::{Duration, Instant};
use text::Point;

fn failure_text(answer: Result<Response, Failure>) -> String {
    let Err(Failure::Failed(reason)) = answer else { panic!("{answer:?}") };
    reason
}

/// Starts rust-analyzer with four open questions: two that were asked, a rename that is being prepared, and one that waits.
fn with_open_questions(folder: &Folder, last_words: &str) -> (Fake, Value) {
    let mut fake = Fake::silent("rust-analyzer", folder, last_words);
    let hello = fake.expect("initialize");
    fake.reply(&hello, json!({ "capabilities": {} }));
    fake.expect("initialized");
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Ready));
    let path = folder.path("a.rs");
    fake.open(&path, 1, "old");
    fake.ask(1, &path, (0, 0), LanguageAsk::Complete);
    fake.ask(2, &path, (0, 0), LanguageAsk::Definition);
    fake.expect("textDocument/completion");
    let definition = fake.expect("textDocument/definition");
    fake.notify("experimental/serverStatus", json!({ "quiescent": true, "health": "ok" }));
    fake.ask(3, &path, (0, 0), rename());
    fake.expect_made_up_file("rust-analyzer/viewFileText", &folder.address("a.rs"));
    fake.notify("experimental/serverStatus", json!({ "quiescent": false, "health": "ok" }));
    fake.read_until_silence();
    assert_eq!(fake.next_news(), tool("rust-analyzer", ToolState::Starting));
    fake.ask(4, &path, (0, 0), rename());
    (fake, definition)
}

#[test]
fn a_server_that_breaks_is_given_up_and_every_question_is_answered_once() {
    type Trouble = fn(&mut Fake, &Value);
    let troubles: [(&str, Trouble); 10] = [
        ("last words", |_, _| {}),
        ("cannot read", |fake, _| fake.write_raw(b"Content-Length: 2\r\n\r\n{]")),
        ("cannot read", |fake, _| fake.write_raw(b"Content-Length: 99999999999\r\n\r\n")),
        ("cannot read", |fake, _| fake.write_raw(b"Content-Length: 10\r\n\r\n{")),
        ("cannot read", |fake, _| fake.write_raw(&[b'x'; 100_000])),
        ("cannot read", |fake, question| fake.reply(question, json!("nonsense"))),
        ("cannot read", |fake, _| fake.notify("textDocument/publishDiagnostics", json!({ "uri": 1 }))),
        ("cannot read", |fake, _| fake.notify("experimental/serverStatus", json!([]))),
        ("did not ask", |fake, _| fake.reply(&json!({ "id": 99 }), Value::Null)),
        ("did not ask", |fake, _| fake.reply(&json!({ "id": null }), Value::Null)),
    ];
    for (reason, trouble) in troubles {
        let folder = Folder::with(&[]);
        let (mut fake, question) = with_open_questions(&folder, "noise\nlast words\n");
        trouble(&mut fake, &question);
        fake.hang_up();

        let mut answered = vec![];
        let last_error = loop {
            match fake.next_news() {
                ToUi::Response { id, result } => answered.push((id, failure_text(result))),
                ToUi::Event(protocol::Event::Tool { state: ToolState::Stopped { last_error }, .. }) => {
                    break last_error;
                }
                other => panic!("{other:?}"),
            }
        };
        assert!(last_error.contains(reason), "{last_error} should say {reason}");
        answered.sort();
        assert_eq!(answered.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(answered.iter().all(|(_, text)| text.contains(&last_error)), "{answered:?}");

        // Later questions get the same answer, and nothing else is said.
        fake.sync(&folder.path("a.rs"), 1, "new");
        fake.ask(5, &folder.path("a.rs"), (0, 0), LanguageAsk::Complete);
        assert!(failure_text(fake.answer_to(5)).contains(&last_error));
        drop(fake.client.take());
        assert!(fake.news.recv().is_err());
    }
}

/// Some servers stop their work, others go on and answer all the same, or never do.
#[test]
fn a_cancelled_question_is_answered_at_once_and_what_the_server_still_says_is_ignored() {
    let folder = Folder::with(&[]);
    let (mut fake, definition) = with_open_questions(&folder, "");
    let mut told = vec![];
    for id in [2, 3, 4, 1, 1, 99] {
        fake.client().cancel(id);
        if told.len() < 4 {
            assert_eq!(fake.answer_to(id), Err(Failure::Stale));
        }
        told.push(fake.read_until_silence());
    }
    // The fourth was still waiting, and the last two are no open questions.
    assert_eq!(told.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 0, 1, 0, 0]);
    assert!(told.iter().flatten().all(|message| message["method"] == "$/cancelRequest"), "{told:?}");
    assert_eq!(told[0][0]["params"], json!({ "id": definition["id"] }));

    fake.reply(&definition, json!({ "uri": folder.address("a.rs"), "range": range(0, 0, 0) }));
    fake.reply_error(&json!({ "id": told[1][0]["params"]["id"] }), -32800, "cancelled");
    // Neither of the two renames goes on when the project is loaded.
    fake.notify("experimental/serverStatus", json!({ "quiescent": true, "health": "ok" }));
    fake.ask(5, &folder.path("a.rs"), (0, 0), LanguageAsk::Definition);
    let question = fake.expect("textDocument/definition");
    fake.reply(&question, json!({ "uri": folder.address("a.rs"), "range": range(0, 1, 1) }));
    let Ok(Response::Locations(found)) = fake.answer_to(5) else { panic!("there is no answer") };
    assert_eq!(found[0].start.utf16, 1);
}

#[test]
fn an_answer_that_comes_twice_ends_the_server() {
    let folder = Folder::with(&[]);
    let (mut fake, question) = with_open_questions(&folder, "");
    let place = json!({ "uri": folder.address("a.rs"), "range": range(0, 0, 0) });
    fake.reply(&question, place.clone());
    assert!(matches!(fake.answer_to(2), Ok(Response::Locations(_))));
    fake.reply(&question, place);
    fake.hang_up();
    // The other questions fail now. The second is not answered again.
    let mut failed = [fake.next_news(), fake.next_news(), fake.next_news()].map(|news| match news {
        ToUi::Response { id, result: Err(_) } => id,
        other => panic!("{other:?}"),
    });
    failed.sort_unstable();
    assert_eq!(failed, [1, 3, 4]);
    let end = fake.next_news();
    assert!(format!("{end:?}").contains("did not ask"), "{end:?}");
}

#[test]
fn a_server_that_refuses_to_start_is_given_up() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::silent("ty", &folder, "");
    let hello = fake.expect("initialize");
    fake.reply_error(&hello, -32603, "bad settings");
    fake.hang_up();
    let expected = ToolState::Stopped { last_error: "it refused to start: bad settings".into() };
    assert_eq!(fake.next_news(), tool("ty", expected));
}

/// The only test that waits for superedit's patience of 30 seconds to end. Everything that depends on it is here,
/// so the wait happens once.
#[test]
fn a_server_that_never_answers_does_not_keep_anyone_waiting() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.py");
    thread::scope(|scope| {
        scope.spawn(|| {
            // The agent can ask again while its server is still starting.
            let mut agent = Fake::launch("ty", &folder, "", true);
            let hello = agent.expect("initialize");
            // It never even starts.
            let fake = Fake::silent("ty", &folder, "");
            fake.sync(&path, 1, "old");
            fake.ask(1, &path, (0, 0), LanguageAsk::Complete);
            let mut news = [fake.next_news(), fake.next_news()].map(|news| format!("{news:?}"));
            news.sort();
            assert!(news[0].contains("did not start in time"), "{news:?}");
            assert!(news[1].contains("Response { id: 1, result: Err("), "{news:?}");

            // The window has given up. The agent's older request must still succeed.
            agent.reply(&hello, json!({ "capabilities": {} }));
            agent.expect("initialized");
            assert_eq!(agent.next_news(), tool("ty", ToolState::Ready));
            agent.stop();
        });
        scope.spawn(|| {
            let mut fake = Fake::start_with("ty", &folder, json!({ "diagnosticProvider": {} }));
            fake.open(&path, 1, "old");
            let about_problems = fake.expect("textDocument/diagnostic");
            fake.ask(1, &path, (0, 0), LanguageAsk::Complete);
            let late = fake.expect("textDocument/completion");
            assert!(failure_text(fake.answer_to(1)).contains("did not answer in time"));
            // The late answer is ignored, and the server can still be used.
            fake.reply(&late, json!([]));
            fake.ask(2, &path, (0, 0), LanguageAsk::Definition);
            let question = fake.expect("textDocument/definition");
            fake.reply(&question, Value::Null);
            assert_eq!(fake.answer_to(2), Ok(Response::Locations(vec![])));
            // Nobody waits for the problems, so they are as good now as they would have been then.
            fake.reply(&about_problems, json!({ "items": [] }));
            assert!(matches!(
                fake.next_news(),
                ToUi::Event(protocol::Event::Diagnostics { version: Some(1), items, .. }) if items.is_empty()
            ));
        });
        scope.spawn(|| {
            // The problems do not get lost because nobody knows the project.
            let about = json!({ "diagnosticProvider": { "identifier": "typescript" } });
            let mut fake = Fake::start_with("tsc", &folder, about);
            fake.open(&folder.path("a.js"), 1, "old");
            let about_problems = fake.expect("textDocument/diagnostic");
            fake.reply(&about_problems, json!({ "items": [] }));
            fake.expect("custom/projectInfo");
            assert!(matches!(
                fake.next_news(),
                ToUi::Event(protocol::Event::Diagnostics {
                    version: Some(1),
                    unchecked_types: Some(protocol::UncheckedTypes::Unknown),
                    ..
                })
            ));
        });
        scope.spawn(|| {
            // Asking again after an interruption does not start the wait again.
            let mut fake = Fake::start("rust-analyzer", &folder);
            fake.open(&path, 1, "old");
            let start = Instant::now();
            fake.ask(1, &path, (0, 0), LanguageAsk::Complete);
            let question = fake.expect("textDocument/completion");
            thread::sleep(Duration::from_secs(10));
            fake.reply_error(&question, CONTENT_MODIFIED, "content modified");
            fake.expect("textDocument/completion");
            assert!(failure_text(fake.answer_to(1)).contains("did not answer in time"));
            assert!(start.elapsed() < Duration::from_secs(38), "{:?}", start.elapsed());
        });
        scope.spawn(|| {
            // A rename that had to wait for the server still leaves it as much time to answer as any other question.
            let mut fake = Fake::start("clangd", &folder);
            fake.open(&path, 1, "old");
            fake.ask(1, &path, (0, 0), rename());
            thread::sleep(Duration::from_secs(10));
            let address = folder.address("a.py");
            fake.notify("textDocument/publishDiagnostics", json!({ "uri": address, "version": 1, "diagnostics": [] }));
            let question = fake.expect("textDocument/rename");
            thread::sleep(Duration::from_secs(21));
            fake.reply(&question, json!({ "changes": { address: [edit(0, 0, 3)] } }));
            assert!(fake.answer_to(1).is_ok());
        });
        // These answer at once, but never get ahead. One never takes in what changed on disk, for the other it changes for ever.
        for (gone, reason) in [(false, "still loading"), (true, "Stale")] {
            let (folder, path) = (&folder, &path);
            scope.spawn(move || {
                let mut fake = Fake::start("rust-analyzer", folder);
                fake.open(path, 1, "old");
                fake.notify("experimental/serverStatus", json!({ "quiescent": true, "health": "ok" }));
                fake.ask(1, path, (0, 0), rename());
                let connection = fake.output.try_clone().unwrap();
                let Fake { news, input, output, .. } = &mut fake;
                thread::scope(|scope| {
                    scope.spawn(move || {
                        while let Ok(Some(message)) = read_frame::<Value>(input) {
                            let is_view = message["method"] == "rust-analyzer/viewFileText";
                            let code = if is_view && gone { -32603 } else { CONTENT_MODIFIED };
                            let answer = json!({ "id": message["id"], "error": { "code": code, "message": "" } });
                            if !message["id"].is_null() {
                                let _ = write_frame(output, &answer);
                            }
                        }
                    });
                    let answer = news.recv_timeout(LIMIT);
                    connection.shutdown(Shutdown::Both).unwrap();
                    assert!(format!("{answer:?}").contains(reason), "{answer:?}");
                });
            });
        }
        for (server, text) in [("rust-analyzer", "still loading"), ("tsc", "still loading")] {
            let (folder, path) = (&folder, &path);
            scope.spawn(move || {
                // One never finishes loading, the other never says which project the file belongs to.
                let mut fake = Fake::start(server, folder);
                fake.open(path, 1, "old");
                fake.ask(1, path, (0, 0), rename());
                assert!(failure_text(fake.answer_to(1)).contains(text));
            });
        }
    });
}

#[test]
fn a_server_that_does_not_stop_is_killed() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::silent("ty", &folder, "stubborn");
    let hello = fake.expect("initialize");
    fake.reply(&hello, json!({ "capabilities": {} }));
    fake.expect("initialized");
    let path = folder.path("a.py");
    fake.open(&path, 1, "old");
    fake.ask(1, &path, (0, 0), LanguageAsk::Complete);
    fake.expect("textDocument/completion");
    assert_eq!(fake.next_news(), tool("ty", ToolState::Ready));

    let start = Instant::now();
    let client = fake.client.take().unwrap();
    let stopping = thread::spawn(move || client.stop());
    // Windows throws away what was not read before a program is killed.
    fake.expect("shutdown");
    stopping.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(20), "it should take two seconds");
    assert!(failure_text(fake.answer_to(1)).contains("was stopped"));
    // Only the end of the program closes this connection. How it looks from here differs between systems.
    let end = std::io::copy(&mut fake.input, &mut std::io::sink());
    let still_open = [ErrorKind::WouldBlock, ErrorKind::TimedOut];
    assert!(end.as_ref().err().is_none_or(|error| !still_open.contains(&error.kind())), "{end:?}");
}

#[test]
fn only_the_answer_to_shutdown_is_waited_for() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start_with("ty", &folder, json!({ "diagnosticProvider": {} }));
    fake.open(&folder.path("a.py"), 1, "old");
    let question = fake.expect("textDocument/diagnostic");
    fake.reply(&question, json!({ "items": [] }));
    assert!(fake.read_until_silence().is_empty());
    let start = Instant::now();
    // It asks for a refresh meanwhile, so the problems are asked for again. That question gets no answer.
    fake.stop();
    assert!(start.elapsed() < Duration::from_secs(20), "it should take a moment");
}

#[test]
fn a_server_that_is_still_starting_is_asked_nothing_before_it_must_end() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::silent("ty", &folder, "");
    fake.client.take().unwrap().stop();
    fake.expect("initialize");
    fake.expect("exit");
}

#[test]
fn a_server_that_behaves_is_asked_to_stop_before_its_input_closes() {
    let folder = Folder::with(&[]);
    // The helper checks the order.
    Fake::start("ty", &folder).stop();
}

#[test]
fn text_that_a_busy_server_has_not_read_yet_is_replaced_by_newer_text() {
    const VERSIONS: u64 = 200;
    let folder = Folder::with(&[]);
    let (path, other) = (folder.path("a.py"), folder.path("b.py"));
    let mut fake = Fake::start("ty", &folder);
    let large = "x".repeat(1 << 20);
    fake.open(&other, 1, "");
    fake.open(&path, 1, "");
    // The server reads nothing now, and no pipe holds 200 MiB. Questions in between must not keep old texts alive.
    for version in 2..=VERSIONS {
        fake.sync(&path, version, &large);
        let place = Place { path: path.clone(), version, point: Point { line: 0, utf16: 0 } };
        fake.client().request(version, place, LanguageAsk::Complete);
    }
    fake.sync(&other, 2, "short");
    fake.sync(&path, VERSIONS + 1, "last before closing");
    fake.client().close(&path);
    fake.sync(&path, 1, "opened again");
    fake.sync(&path, 2, "newest");
    fake.client().saved(&other);

    let mut messages = vec![];
    while messages.last().is_none_or(|last: &Value| last["method"] != "textDocument/didSave") {
        messages.push(fake.read());
    }
    let copies = messages.iter().filter(|message| message["params"]["contentChanges"][0]["text"] == *large).count();
    assert!(copies < VERSIONS as usize / 2, "{copies} copies were sent");
    // What the server knows in the end is right.
    messages.retain(|message| message["params"]["textDocument"]["uri"] == folder.address("a.py"));
    messages.retain(|message| message["method"] != "textDocument/completion");
    let texts = messages.iter().rev().take(4).map(|message| match &message["params"] {
        params if params["contentChanges"].is_null() => params["textDocument"]["text"].as_str(),
        params => params["contentChanges"][0]["text"].as_str(),
    });
    assert_eq!(texts.collect::<Vec<_>>(), [Some("newest"), Some("opened again"), None, Some("last before closing")]);
}

#[test]
fn every_question_is_answered_once_when_the_server_stops_reading() {
    const QUESTIONS: u64 = 10_100;
    let folder = Folder::with(&[]);
    let path = folder.path("a.py");
    let fake = Fake::start("ty", &folder);
    // More than any pipe holds, so that all questions have to wait behind it.
    fake.sync(&path, 1, &"x".repeat(32 << 20));
    thread::scope(|scope| {
        let client = fake.client();
        let place = Place { path, version: 1, point: Point { line: 0, utf16: 0 } };
        scope.spawn(move || (1..=QUESTIONS).for_each(|id| client.request(id, place.clone(), LanguageAsk::Complete)));
        let mut answered = vec![];
        while answered.len() < QUESTIONS as usize {
            match fake.next_news() {
                ToUi::Response { id, result } => {
                    assert!(failure_text(result).contains("stopped reading"));
                    answered.push(id);
                }
                news => assert!(matches!(news, ToUi::Event(protocol::Event::Tool { .. })), "{news:?}"),
            }
        }
        answered.sort_unstable();
        assert!(answered.into_iter().eq(1..=QUESTIONS));
    });
}

#[test]
fn a_server_that_talks_but_never_listens_is_given_up() {
    let folder = Folder::with(&[]);
    let fake = Fake::start("ty", &folder);
    // Each request needs a reply that repeats its number, and nobody reads the replies.
    let number = "9".repeat(5_000);
    let request = json!({ "jsonrpc": "2.0", "id": number, "method": "test/unknown" });
    let last_error = thread::scope(|scope| {
        let mut output = fake.output.try_clone().unwrap();
        scope.spawn(move || while protocol::content_length::write_frame(&mut output, &request).is_ok() {});
        let news = fake.next_news();
        fake.hang_up();
        format!("{news:?}")
    });
    assert!(last_error.contains("stopped reading"), "{last_error}");
}

#[test]
fn a_definition_that_names_countless_places_does_not_block_anything() {
    let folder = Folder::with(&[]);
    let path = folder.path("a.py");
    let mut fake = Fake::start("ty", &folder);
    fake.open(&path, 1, "old");
    fake.ask(1, &path, (0, 0), LanguageAsk::Definition);
    let question = fake.expect("textDocument/definition");
    let place = json!({ "uri": folder.address("a.py"), "range": range(0, 0, 1) });
    fake.reply(&question, json!(vec![place; 1000]));
    let answer = fake.answer_to(1);
    let Ok(Response::Locations(places)) = answer else { panic!("{answer:?}") };
    assert_eq!(places.len(), 100);
}

#[test]
fn what_cannot_be_started_says_why() {
    let folder = Folder::with(&[]);
    let start = |name: &str, root: &str| {
        let command = ToolCommand { program: folder.path("missing-program"), args: vec![] };
        Client::start(name, &command, root.as_ref(), &vec![], None, sync_channel(1).0, false).err()
    };
    let root = folder.root().to_str().unwrap();
    let unknown = start("emacs", root);
    assert!(matches!(&unknown, Some(Failure::Failed(reason)) if reason.contains("emacs")), "{unknown:?}");
    // Only here it helps to install the program.
    let broken = start("clangd", root);
    assert!(matches!(&broken, Some(Failure::Unsupported(text)) if text.contains("could not be started")), "{broken:?}");
    for root in [&*folder.path("missing"), "relative"] {
        let failure = start("ty", root);
        assert!(matches!(&failure, Some(Failure::Failed(text)) if text.contains("is not a folder")), "{failure:?}");
    }
}

#[test]
fn news_that_nobody_reads_does_not_keep_the_server_from_stopping() {
    let folder = Folder::with(&[]);
    let mut fake = Fake::start("ty", &folder);
    drop(std::mem::replace(&mut fake.news, sync_channel(1).1));
    fake.open(&folder.path("a.py"), 1, "old");
    fake.ask(1, &folder.path("a.py"), (0, 0), rename());
    let question = fake.expect("textDocument/rename");
    fake.reply(&question, json!({ "changes": { folder.address("a.py"): [edit(0, 0, 3)] } }));
    fake.stop();
}
