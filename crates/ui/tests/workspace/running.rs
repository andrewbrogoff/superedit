//! The window gets a command-line request while a question is up or another file still has the keyboard.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use crate::trust_back::{LOST, TRUSTED, take_back};
use gpui::EntityInputHandler;
use protocol::{Request, ToBackend};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use ui::real_folder;
use ui::running::{self, OpenFile};

pub fn post(state: &Path, request: &[u8], screen: &mut Screen) {
    claim(state, request, screen);
    screen.cx.run_until_parked();
}

pub fn claim(state: &Path, request: &[u8], screen: &mut Screen) {
    let inbox = fs::read_dir(state.join("windows")).unwrap().next().unwrap().unwrap().path();
    let path = inbox.join("sample.request");
    fs::write(&path, request).unwrap();
    let start = Instant::now();
    while path.exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        if !screen.cx.executor().tick() {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn a_question_keeps_the_keyboard_then_typing_wins_over_a_read() {
    let state = empty_folder("running");
    let root = real_folder(&empty_folder("named"));
    let file = root.join("first");
    let other = root.join("other");
    let fake = Fake::default();
    for (path, text) in [(&file, "one\ntwo"), (&other, "other")] {
        fs::write(path, text).unwrap();
        fake.state().disk.insert(path.display().to_string(), text.into());
    }
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    let first = json!({"path":file,"point":{"line":1,"utf16":1}}).to_string();
    post(&state, first.as_bytes(), &mut screen);
    fake.work(&mut screen);
    assert!(screen.texts().is_empty() && screen.sees("button:Trust"));
    #[cfg(unix)]
    let refused = {
        use std::os::unix::fs::PermissionsExt;
        let inbox = fs::read_dir(state.join("windows")).unwrap().next().unwrap().unwrap().path();
        let request = inbox.join("refused.request");
        fs::write(&request, json!({"path":other}).to_string()).unwrap();
        fs::set_permissions(&inbox, fs::Permissions::from_mode(0o500)).unwrap();
        (inbox, request)
    };
    screen.click("button:Do not trust").wait(500);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let (inbox, request) = refused;
        fs::set_permissions(inbox, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_file(request).unwrap();
    }
    fake.work(&mut screen);
    assert_eq!(screen.texts().len(), 1);
    screen.shows("one\ntwo");
    assert_eq!(screen.caret(), 5);

    let second = json!({"path":other,"point":{"line":0,"utf16":3}}).to_string();
    post(&state, second.as_bytes(), &mut screen);
    screen.type_text("X");
    fake.work(&mut screen);
    screen.shows("one\ntXwo");
    assert_eq!(screen.texts().len(), 2);
    assert!(!screen.cx.simulate_close());
    screen.click("button:Cancel").wait(2000);
    post(&state, first.as_bytes(), &mut screen);
    assert_eq!(screen.caret(), 5);
    screen.shows("one\ntXwo");
    // The file worker took the request. The user acts before the window sees the answer.
    claim(&state, json!({"path":other}).to_string().as_bytes(), &mut screen);
    screen.press("left").shows("one\ntXwo");
    assert_eq!(screen.caret(), 4);
    screen.click("tab:other").shows("other");
    assert_eq!(screen.caret(), 3);
    assert!(fake.state().saved.is_empty());
    screen.kill();
}

#[test]
fn starting_a_window_clears_only_abandoned_registrations() {
    let state = empty_folder("registrations");
    let dead = state.join("windows/0123456789abcdef");
    let unfinished = dead.with_file_name("0123456789abcdea");
    let starting = dead.with_file_name("0123456789abcdeb");
    let interrupted = dead.with_file_name("0123456789abcdec");
    fs::create_dir_all(&interrupted).unwrap();
    fs::write(interrupted.join("folder.new"), "partial").unwrap();
    fs::create_dir_all(&starting).unwrap();
    let lock = fs::File::create_new(starting.join("lock")).unwrap();
    lock.lock().unwrap();
    fs::create_dir_all(&unfinished).unwrap();
    fs::write(unfinished.join("lock"), "").unwrap();
    fs::create_dir_all(&dead).unwrap();
    fs::write(dead.join("lock"), "").unwrap();
    fs::write(dead.join("folder"), "").unwrap();
    let unrelated = dead.with_file_name("abc");
    fs::create_dir(&unrelated).unwrap();
    #[cfg(unix)]
    let linked = {
        let linked = dead.with_file_name("0123456789abcdee");
        fs::create_dir(&linked).unwrap();
        let other = state.join("other");
        fs::write(&other, "").unwrap();
        std::os::unix::fs::symlink(other, linked.join("lock")).unwrap();
        linked
    };
    let waiting = dead.with_file_name("0123456789abcded");
    fs::create_dir(&waiting).unwrap();
    fs::write(waiting.join("lock"), "").unwrap();
    let sender = fs::File::create_new(waiting.join("folder")).unwrap();
    sender.lock_shared().unwrap();
    let screen = Screen::open(Fake::default().connect(), &state, state.to_str().unwrap());
    assert!(!dead.exists() && !unfinished.exists() && !interrupted.exists());
    assert!(starting.join("lock").is_file());
    assert!(unrelated.is_dir());
    #[cfg(unix)]
    assert!(linked.join("lock").is_symlink());
    assert!(waiting.join("lock").is_file());
    screen.kill();
}

#[test]
fn a_request_cannot_escape_the_folder_or_create_a_file_on_disk() {
    let state = empty_folder("guard");
    let root = real_folder(&empty_folder("root"));
    let outside = state.join("outside");
    fs::write(&outside, "elsewhere").unwrap();
    let fake = Fake::default();
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    screen.click("button:Do not trust");
    let bad = [
        outside.clone(),
        root.join("../other"),
        "relative".into(),
        root.clone(),
        root.join("new/"),
        root.join("new/."),
    ];
    #[cfg(unix)]
    let bad = {
        let link = root.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        std::os::unix::fs::symlink(&state, root.join("parent")).unwrap();
        bad.into_iter().chain([link, root.join("parent/new")])
    };
    for path in bad {
        post(&state, json!({"path":path}).to_string().as_bytes(), &mut screen);
    }
    post(&state, b"{", &mut screen);
    post(&state, json!({"path":root.join("bad"),"trust":true}).to_string().as_bytes(), &mut screen);
    let new = root.join("new.txt");
    let mut request = serde_json::to_vec(&json!({"path":new})).unwrap();
    request.resize(256 * 1024 + 1, b' ');
    post(&state, &request, &mut screen);
    fake.work(&mut screen);
    assert!(screen.texts().is_empty());
    let read = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { .. }, .. });
    assert!(!fake.state().received.iter().any(read));
    assert!(!screen.sees("button:Trust"));
    // At the limit, the same request opens just one tab, even after an edit.
    request.pop();
    post(&state, &request, &mut screen);
    fake.work(&mut screen);
    screen.shows("").type_text("mine").wait(2000);
    post(&state, &request, &mut screen);
    assert_eq!(screen.texts(), ["mine"]);
    assert!(!new.exists() && fake.state().saved.is_empty());
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.state().disk[new.to_str().unwrap()], "mine");
    screen.kill();
}

#[test]
fn opening_and_discarding_a_missing_path_leaves_the_report_current() {
    let state = empty_folder("test-result");
    let root = real_folder(&empty_folder("test-root"));
    fs::create_dir(root.join("src")).unwrap();
    let fake = Fake::default();
    fake.state().disk.insert(root.join("src/lib.rs").display().to_string(), String::new());
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    screen.click("button:Trust");
    fake.work(&mut screen);
    screen.press("alt-shift-f10").click("button:Rust: cargo test");
    crate::test_signs::asked_of(protocol::TestRunner::Cargo, &fake, &mut screen);
    crate::test_signs::ends(&fake, &mut screen, vec![]);
    let name = Path::new("src").join("new.js");
    let file = root.join(&name);
    let note = format!("note:Out of date: {} has changed since the start.", name.display());
    for again in [false, true] {
        if again {
            screen.click("close:new.js").click("button:Discard");
            assert!(!screen.sees("tab:new.js"));
        }
        post(&state, json!({"path": file}).to_string().as_bytes(), &mut screen);
        fake.work(&mut screen);
        assert!(screen.sees("front:new.js"));
        assert!(!screen.sees(&note));
    }
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert!(fake.state().disk.contains_key(file.to_str().unwrap()) && screen.sees(&note));
    screen.kill();
}

#[test]
fn typing_or_composing_before_the_poll_keeps_the_keyboard() {
    for composing in [false, true] {
        let state = empty_folder("typing");
        let root = real_folder(&empty_folder("root"));
        let other = root.join("other");
        let fake = Fake::default();
        let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
        screen.click("button:Do not trust");
        let here = json!({"path":root.join("here"),"point":{"line":0,"utf16":0}}).to_string();
        post(&state, here.as_bytes(), &mut screen);
        screen.shows("");
        if composing {
            let editor = screen.workspace.read_with(&screen.cx, |workspace, _| workspace.editor().unwrap().clone());
            screen.cx.update(|window, cx| {
                editor.update(cx, |editor, cx| editor.replace_and_mark_text_in_range(None, "a", None, window, cx));
            });
            screen.wait(5000);
        } else {
            screen.type_text("a").shows("a");
        }
        post(&state, json!({"path":other}).to_string().as_bytes(), &mut screen);
        assert!(screen.sees("behind:other"));
        assert!(screen.sees(&format!("notice:You were typing. Opening {} in the background.", other.display())));
        if !composing {
            screen.type_text("b").shows("ab");
            post(&state, here.as_bytes(), &mut screen);
            assert!(screen.sees("notice:You were typing, so the caret stayed in place."));
            screen.type_text("c").shows("abc");
        }
        screen.kill();
    }
}

#[test]
fn who_thinks_in_a_field_of_the_search_keeps_the_keyboard() {
    let state = empty_folder("searching");
    let root = real_folder(&empty_folder("root"));
    let fake = Fake::default();
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    screen.click("button:Do not trust").press("ctrl-shift-f").type_text("on");
    screen.cx.update(|window, _| window.activate_window());
    for (field, letter) in [("Search:on", "e"), ("Only in:", "s")] {
        // Long after the last letter.
        screen.wait(5000);
        let file = json!({"path":root.join(letter)}).to_string();
        post(&state, file.as_bytes(), &mut screen);
        screen.type_text(letter);
        assert!(screen.sees(&format!("{field}{letter}")), "{field}");
        screen.press("tab");
    }
    screen.kill();
}

#[test]
fn a_rename_is_reported_to_the_caller_or_to_the_window_that_took_the_request() {
    let state = empty_folder("reject");
    let root = real_folder(&empty_folder("root"));
    let parent = root.join("src");
    fs::create_dir(&parent).unwrap();
    let fake = Fake::default();
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    let inbox = fs::read_dir(state.join("windows")).unwrap().next().unwrap().unwrap().path();
    let file = OpenFile { path: parent.join("file").display().to_string(), point: None };
    // One request is already waiting for the question. The next still belongs to its sender.
    post(&state, &serde_json::to_vec(&file).unwrap(), &mut screen);
    thread::scope(|scope| {
        let sender = scope.spawn(|| running::send(&state, None, Some(&file)));
        let start = Instant::now();
        let posted = |entry: fs::DirEntry| entry.path().extension().is_some_and(|ext| ext == "request");
        while !fs::read_dir(&inbox).unwrap().flatten().any(posted) {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(2));
        }
        fs::rename(&parent, root.join("moved")).unwrap();
        while !sender.is_finished() {
            screen.wait(500);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(sender.join().unwrap().is_err());
    });
    screen.click("button:Do not trust").wait(500);
    let error = parent.canonicalize().unwrap_err();
    assert!(screen.sees(&format!("notice:{} cannot be opened: {error}", file.path)));
    screen.kill();
}

fn editing() -> (std::path::PathBuf, Fake, Screen, String) {
    let state = empty_folder("editing");
    let root = real_folder(&empty_folder("files"));
    let fake = Fake::default();
    fake.state().repo = Some(crate::fake::Repo::default());
    for name in ["here", "other"] {
        let file = root.join(name);
        fs::write(&file, name).unwrap();
        fake.state().disk.insert(file.display().to_string(), name.to_owned());
    }
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    screen.cx.update(|window, _| window.activate_window());
    screen.click("button:Trust");
    fake.settle(&mut screen);
    screen.double_click("tree:here");
    fake.work(&mut screen);
    screen.shows("here");
    (state, fake, screen, json!({"path":root.join("other"),"point":{"line":0,"utf16":3}}).to_string())
}

#[test]
fn a_terminal_keeps_a_command_until_enter() {
    for compose in [false, true] {
        let (state, fake, mut screen, other) = editing();
        screen.press("alt-7");
        let id = fake.terminals()[0];
        fake.respond(id, crate::terminals::started());
        screen.cx.run_until_parked();
        if compose {
            screen.cx.update(|window, cx| {
                screen
                    .workspace
                    .update(cx, |workspace, cx| workspace.replace_and_mark_text_in_range(None, "l", None, window, cx))
            });
            screen.wait(3000);
        } else {
            screen.type_text("l");
        }
        post(&state, other.as_bytes(), &mut screen);
        fake.work(&mut screen);
        screen.type_text("s");
        assert!(fake.told(id).contains(&protocol::TerminalAction::Input("s".into())));
        screen.press("enter");
        post(&state, other.as_bytes(), &mut screen);
        screen.shows("other");
        screen.kill();
    }
}

#[test]
fn unfinished_fields_keep_the_keyboard_during_a_pause() {
    for key in ["alt-insert", "shift-f6", "ctrl-k", "ctrl-f"] {
        let (state, fake, mut screen, other) = editing();
        if matches!(key, "alt-insert" | "shift-f6") {
            screen.click("tree:here");
        }
        screen.press(key).type_text("partial").wait(3000);
        assert!(screen.fields().iter().any(|[_, _, value]| value == "partial"), "{key}: {:?}", screen.fields());
        post(&state, other.as_bytes(), &mut screen);
        fake.work(&mut screen);
        screen.type_text("x");
        assert!(screen.fields().iter().any(|[_, _, value]| value == "partialx"), "{key}: {:?}", screen.fields());
        screen.click("tab:other").shows("other");
        assert_eq!(screen.caret(), 3, "{key}");
        screen.kill();
    }
}

#[test]
fn an_open_background_tab_receives_its_point_without_taking_the_keyboard() {
    let (state, fake, mut screen, other) = editing();
    screen.double_click("tree:other");
    fake.work(&mut screen);
    screen.type_text("x").press("ctrl-s ctrl-f4").click("tab:here").press("ctrl-f").type_text("he");
    post(&state, other.as_bytes(), &mut screen);
    fake.work(&mut screen); // The earlier save must no longer close the requested tab.
    screen.type_text("r");
    assert!(screen.fields().iter().any(|[_, _, value]| value == "her"));
    screen.click("tab:other").shows("xother");
    assert_eq!(screen.caret(), 3);
    screen.kill();
}

#[test]
fn reopening_the_active_tab_during_a_save_keeps_it_and_its_caret() {
    let (state, fake, mut screen, other) = editing();
    screen.double_click("tree:other");
    fake.work(&mut screen);
    screen.type_text("x").press("ctrl-s ctrl-f4 ctrl-f");
    post(&state, other.as_bytes(), &mut screen);
    fake.work(&mut screen);
    screen.press("escape").shows("xother");
    assert_eq!(screen.caret(), 1);
    screen.kill();
}

#[test]
fn a_background_request_keeps_its_point_when_the_old_tabs_come_back() {
    let (state, fake, mut previous, other) = editing();
    previous.double_click("tree:other");
    fake.work(&mut previous);
    previous.press("ctrl-end");
    crate::state_files::leave(previous, &state);

    let request: OpenFile = serde_json::from_str(&other).unwrap();
    let mut screen = Screen::empty(fake.connect(), &state);
    // Hold up the write that must finish before this window can restore its tabs.
    let lock = fs::File::create(state.join("theme.json.lock")).unwrap();
    lock.lock().unwrap();
    screen.click("button:Theme: Slate");
    screen.open_folder(Path::new(&request.path).parent().unwrap());
    screen.cx.update(|window, _| window.activate_window());
    screen.press("shift-escape alt-insert").type_text("mine");
    post(&state, other.as_bytes(), &mut screen);
    fake.work(&mut screen);
    screen.type_text("!").shows("mine!");
    lock.unlock().unwrap();
    fake.bring_back(&mut screen);
    screen.click("tab:other").shows("other");
    assert_eq!(screen.caret(), 3);
    screen.kill();
}

#[test]
fn a_request_for_the_file_that_the_debugger_is_reading_chooses_its_own_line() {
    let state = empty_folder("running-debug");
    let root = real_folder(&empty_folder("running-source"));
    let (first, other) = (root.join("first.py"), root.join("other.py"));
    let fake = Fake::default();
    for file in [&first, &other] {
        let text = "one\ntwo\nthree";
        fs::write(file, text).unwrap();
        fake.state().disk.insert(file.display().to_string(), text.into());
    }
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    screen.click("button:Trust");
    fake.settle(&mut screen);
    screen.cx.update(|window, _| window.activate_window());
    screen.double_click("tree:first.py");
    fake.work(&mut screen);
    screen.press("shift-f9");
    fake.say(protocol::Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(protocol::Response::Done), &mut screen);
    fake.say(protocol::Event::Stopped { thread: 1, reason: "breakpoint".into() }, &mut screen);
    let frame = protocol::Frame { id: 1, name: "main".into(), place: Some((other.display().to_string(), 2)) };
    fake.answer_debugging(Ok(protocol::Response::Frames(vec![frame])), &mut screen);
    let file = json!({"path":other,"point":{"line":1,"utf16":1}}).to_string();
    post(&state, file.as_bytes(), &mut screen);
    fake.take_messages();
    let read = |m: &&ToBackend| matches!(m, ToBackend::Request { body: Request::ReadFile { path }, .. } if Path::new(path) == other);
    assert_eq!(fake.state().received.iter().filter(read).count(), 1);
    fake.work(&mut screen);
    assert!(screen.sees("front:other.py"));
    assert_eq!(screen.paused_line(), Some(2));
    assert_eq!(screen.caret(), 5);
    screen.kill();
}

#[test]
fn a_poll_that_started_before_quit_cannot_take_a_request_after_it() {
    let (state, _fake, mut screen, other) = editing();
    screen.type_text("x");
    screen.cx.run_until_parked();
    let inbox = fs::read_dir(state.join("windows")).unwrap().next().unwrap().unwrap().path();
    let path = inbox.join("sample.request");
    fs::write(&path, other).unwrap();
    let start = Instant::now();
    // Let the window schedule the read, but keep the worker parked until the quit question opens.
    let executor = screen.cx.executor();
    let scheduler = executor.dispatcher().as_test().unwrap().scheduler();
    while scheduler.pending_task_counts().1 == 0 {
        assert!(start.elapsed() < Duration::from_secs(10));
        if !executor.tick() {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(!screen.cx.simulate_close());
    screen.cx.run_until_parked();
    assert!(path.exists());
    screen.click("button:Cancel");
    while path.exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        screen.wait(500);
        thread::sleep(Duration::from_millis(5));
    }
    screen.kill();
}

#[test]
fn a_window_that_may_quit_leaves_the_file_to_its_sender() {
    let (state, _fake, mut screen, other) = editing();
    screen.type_text("x");
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees("button:Discard"));
    left_to_sender(&state, &mut screen, &other);
    screen.click("button:Discard");
    assert!(!screen.is_open());
    screen.kill();
}

fn left_to_sender(state: &Path, screen: &mut Screen, other: &str) {
    let file: OpenFile = serde_json::from_str(other).unwrap();
    thread::scope(|scope| {
        let sender = scope.spawn(|| running::send(state, None, Some(&file)));
        // Keep the virtual clock still. A pending check of a shell times out after two seconds.
        while !sender.is_finished() {
            if !screen.cx.executor().tick() {
                thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(!sender.join().unwrap().unwrap());
    });
}

#[test]
fn a_window_that_keeps_the_end_of_a_trust_leaves_the_request_to_the_caller() {
    let (state, _fake, mut screen, other) = editing();
    wait_for_file(&state.join(TRUSTED), "true");
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    take_back(&mut screen);
    assert!(!screen.cx.simulate_close());
    left_to_sender(&state, &mut screen, &other);
    assert!(screen.wait(6000).sees(LOST));
    left_to_sender(&state, &mut screen, &other);
    screen.click("button:Keep the window open");
    screen.kill();
}

#[test]
fn closing_a_window_with_a_program_leaves_the_request_to_the_caller() {
    let (state, fake, mut screen, other) = editing();
    screen.press("alt-7");
    let id = fake.terminals()[0];
    fake.respond(id, crate::terminals::started());
    screen.cx.run_until_parked();
    fake.state().programs = vec![(id, "cargo".into())];
    assert!(!screen.cx.simulate_close());
    left_to_sender(&state, &mut screen, &other);
    fake.work(&mut screen);
    assert!(screen.sees("question:End cargo in bash?"));
    left_to_sender(&state, &mut screen, &other);
    screen.click("button:Cancel");
    post(&state, other.as_bytes(), &mut screen);
    fake.work(&mut screen);
    screen.shows("other");
    screen.kill();
}

#[test]
fn closing_during_a_commit_leaves_the_request_to_the_caller() {
    let (state, fake, mut screen, other) = editing();
    let fake_path = fake.state().disk.keys().find(|path| path.ends_with("here")).unwrap().clone();
    fake.change_repo(&mut screen, |repo| {
        repo.files.push(protocol::FileStatus {
            path: fake_path,
            staged: Some(protocol::ChangeKind::Modified),
            unstaged: None,
        });
    });
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees("question:A commit is still running"));
    left_to_sender(&state, &mut screen, &other);
    screen.kill();
}

#[test]
fn leaving_for_an_external_command_ends_the_typing_pause() {
    for key in ["ctrl-f", "ctrl-k", "ctrl-e", ""] {
        let (state, fake, mut screen, other) = editing();
        if !key.is_empty() {
            screen.press(key);
        }
        screen.type_text("x");
        screen.cx.deactivate_window();
        post(&state, other.as_bytes(), &mut screen);
        fake.work(&mut screen);
        screen.shows("other");
        assert_eq!(screen.caret(), 3, "{key}");
        screen.kill();
    }
}

/// A second request proves the window checked its inbox while the first was locked.
#[test]
fn the_window_leaves_a_locked_request_for_the_sender() {
    let (state, fake, mut screen, other) = editing();
    let inbox = fs::read_dir(state.join("windows")).unwrap().next().unwrap().unwrap().path();
    let guard = fs::File::options().read(true).write(true).open(inbox.join("folder")).unwrap();
    guard.lock_shared().unwrap();
    let request = inbox.join("held.request");
    fs::write(&request, other).unwrap();
    let held = fs::File::options().read(true).write(true).open(&request).unwrap();
    held.lock().unwrap();
    post(&state, b"null", &mut screen);
    assert!(request.is_file());
    drop(held);
    post(&state, b"null", &mut screen);
    assert!(!request.try_exists().unwrap());
    fake.work(&mut screen);
    screen.shows("other");
    screen.kill();
}
