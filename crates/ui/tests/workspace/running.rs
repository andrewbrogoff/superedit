//! The window gets a command-line request while a question is up or another file still has the keyboard.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use gpui::EntityInputHandler;
use protocol::{Request, ToBackend};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use ui::real_folder;
use ui::running::{self, OpenFile};

fn post(state: &Path, request: &[u8], screen: &mut Screen) {
    claim(state, request, screen);
    screen.cx.run_until_parked();
}

fn claim(state: &Path, request: &[u8], screen: &mut Screen) {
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

    post(&state, json!({"path":other}).to_string().as_bytes(), &mut screen);
    screen.type_text("X");
    fake.work(&mut screen);
    screen.shows("one\ntXwo");
    assert_eq!(screen.texts().len(), 2);
    screen.wait(2000);
    post(&state, first.as_bytes(), &mut screen);
    assert_eq!(screen.caret(), 5);
    screen.shows("one\ntXwo");
    // The file worker took the request. The user acts before the window sees the answer.
    claim(&state, json!({"path":other}).to_string().as_bytes(), &mut screen);
    screen.press("left").shows("one\ntXwo");
    assert_eq!(screen.caret(), 4);
    assert!(fake.state().saved.is_empty());
    screen.kill();
}

#[test]
fn a_request_cannot_escape_the_folder_or_create_a_file_on_disk() {
    let state = empty_folder("guard");
    let dead = state.join("windows/0123456789abcdef");
    let unfinished = dead.with_extension("new");
    fs::create_dir_all(&unfinished).unwrap();
    fs::write(unfinished.join("lock"), "").unwrap();
    fs::create_dir_all(&dead).unwrap();
    fs::write(dead.join("lock"), "").unwrap();
    fs::write(dead.join("folder"), "").unwrap();
    let root = real_folder(&empty_folder("root"));
    let outside = state.join("outside");
    fs::write(&outside, "elsewhere").unwrap();
    let fake = Fake::default();
    let mut screen = Screen::open(fake.connect(), &state, root.to_str().unwrap());
    assert!(!dead.exists() && !unfinished.exists());
    screen.click("button:Do not trust");
    let bad = [outside.clone(), root.join("../other"), "relative".into(), root.clone()];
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
    let mut big = json!({"path":root.join("huge")}).to_string().into_bytes();
    big.resize(256 * 1024 + 1, b' ');
    post(&state, &big, &mut screen);
    fake.work(&mut screen);
    assert!(screen.texts().is_empty());
    let read = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { .. }, .. });
    assert!(!fake.state().received.iter().any(read));
    assert!(!screen.sees("button:Trust"));
    let new = root.join("new.txt");
    post(&state, json!({"path":new}).to_string().as_bytes(), &mut screen);
    fake.work(&mut screen);
    screen.shows("").type_text("mine");
    assert!(!new.exists() && fake.state().saved.is_empty());
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.state().disk[new.to_str().unwrap()], "mine");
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
