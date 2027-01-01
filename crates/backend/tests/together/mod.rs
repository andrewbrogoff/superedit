//! A language server, Git and a debugged program, all at work in one backend. What each does alone is tried elsewhere.

use crate::debug::{accept, expect_end, failed, fake_with_program, is_end, launch, stack};
use crate::end;
use crate::fake_server::{Fake, fake_servers};
use crate::git::{Home, commit_request, make_hook_slow, stage, status};
use crate::support::{Interface, saved, text_of};
use protocol::{Event, Failure, GitRequest, LanguageAsk, Place, Request, Response, Snapshot, ToBackend};
use serde_json::{Value, json};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use std::{fs, thread};
use text::Point;

/// A backend with all three at work, and all of them stuck.
struct Busy {
    home: Home,
    project: PathBuf,
    child: Child,
    interface: Interface,
    servers: Receiver<Fake>,
    ty: Fake,
    /// The debugger and its program. Each hangs up when it ends.
    debugged: [TcpStream; 2],
    completion: u64,
    stack: u64,
    commit: u64,
}

fn complete(project: &Path) -> Request {
    let path = text_of(&project.join("a.py"));
    Request::Language { at: Place { path, version: 1, point: Point { line: 0, utf16: 0 } }, ask: LanguageAsk::Complete }
}

/// Opens a document, which starts a language server.
fn open_document(interface: &mut Interface, servers: &Receiver<Fake>, folder: &Path) -> Fake {
    let path = text_of(&folder.join("a.py"));
    interface.send(&ToBackend::Sync(Snapshot { path, version: 1, text: "text".into() }));
    let mut ty = servers.recv_timeout(crate::support::PATIENCE).expect("no server was started");
    ty.begin();
    assert_eq!(ty.folder, folder);
    ty.expect("textDocument/didOpen");
    ty
}

/// Lets one after the other get stuck. Those that are not stuck yet go on.
fn busy(name: &str) -> Busy {
    let start = Instant::now();
    let home = Home::new(name, "");
    let project = home.repository("project");
    let (address, servers) = fake_servers();
    let (listener, mut tools) = fake_with_program("stackTrace:freeze");
    tools["ty"] = json!([Fake::install(&home.0, "ty")]);
    home.set_tools(&tools);
    let (child, mut interface) = crate::start(home.command().env("FAKE_SERVER_PORT", address.port().to_string()));
    interface.open(&project, true);

    let mut ty = open_document(&mut interface, &servers, &project);
    let mut answer_completion = |interface: &mut Interface| {
        let id = interface.request(complete(&project));
        let question = ty.expect("textDocument/completion");
        ty.reply(&question, Value::Null);
        assert_eq!(interface.answer(id), Ok(Response::Completions(vec![])));
    };

    make_hook_slow(&project);
    fs::write(project.join("file"), "changed\n").unwrap();
    stage(&mut interface, &project.join("file"));
    let commit = commit_request(&mut interface);
    let commit = interface.request(commit);
    // The watcher tells what the hook does.
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));
    answer_completion(&mut interface);

    assert_eq!(interface.ask(launch("program")), Ok(Response::Done));
    let debugged = [accept(&listener), accept(&listener)];
    let stack = interface.request(stack());
    answer_completion(&mut interface);

    let completion = interface.request(complete(&project));
    ty.expect("textDocument/completion");
    assert_eq!(interface.save(&project.join("note"), "text", None), saved("text"));
    for (name, id) in [("completion", completion), ("stack", stack), ("commit", commit)] {
        assert!(!interface.is_answered(id), "the {name} was not stuck, {:?} after the start", start.elapsed());
    }
    Busy { home, project, child, interface, servers, ty, debugged, completion, stack, commit }
}

pub fn end_of_all() {
    let mut busy = busy("together-end");
    let start = Instant::now();
    busy.interface.close();
    while busy.child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(10));
    }
    let _ = busy.child.kill();
    assert!(busy.child.wait().unwrap().success(), "it did not end in time");
    busy.ty.wait_until_killed();
    busy.debugged.into_iter().for_each(expect_end);
    // `app` ends what Git has left running. Here nobody does.
    fs::write(busy.project.join("go"), "").unwrap();
}

/// Trust is taken away, or another folder is opened. Neither waits for what is stuck.
pub fn other_folder() {
    for (name, is_same) in [("together-untrusted", true), ("together-other", false)] {
        let Busy { home, project, child, mut interface, servers, ty, debugged, completion, stack: frames, commit } =
            busy(name);
        let folder = if is_same { project.clone() } else { home.repository("other") };
        interface.open(&folder, !is_same);
        assert_eq!(interface.answer(completion), failed("ty was stopped."));
        assert_eq!(interface.answer(frames), failed("the program was stopped"));
        ty.wait_until_killed();
        debugged.into_iter().for_each(expect_end);
        interface.wait_for(is_end);

        let other_ty = if is_same {
            for request in [complete(&project), Request::Git(GitRequest::Status), launch("program")] {
                assert_eq!(interface.ask(request), Err(Failure::Untrusted));
            }
            None
        } else {
            let mut other = open_document(&mut interface, &servers, &folder);
            // The first didOpen can be for the old tab. Hanging up then makes the new tab restart ty.
            other.expect("textDocument/didOpen");
            Some(other)
        };
        // The user asked for the commit while they trusted the folder. It is finished, and answered.
        assert!(!interface.is_answered(commit));
        fs::write(project.join("go"), "").unwrap();
        let answer = interface.answer(commit);
        assert_eq!(answer, Ok(Response::Done));
        if !is_same {
            assert_eq!(status(&mut interface), ("main".into(), vec![]));
        }
        assert!(servers.try_recv().is_err(), "{name}: a server was started again");
        drop(other_ty);
        end(child, interface);
    }
}
