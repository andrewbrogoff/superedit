//! The window gets a command-line request while a question is up or another file still has the keyboard.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use protocol::{Request, ToBackend};
use serde_json::json;
use std::fs;
use std::path::Path;
use ui::real_folder;

fn post(state: &Path, request: &[u8], screen: &mut Screen) {
    let inbox = fs::read_dir(state.join("windows")).unwrap().next().unwrap().unwrap().path();
    let path = inbox.join("sample.request");
    fs::write(&path, request).unwrap();
    screen.wait(250);
    assert!(!path.exists());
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
    screen.click("button:Do not trust").wait(250);
    fake.work(&mut screen);
    screen.shows("one\ntwo");
    assert_eq!(screen.caret(), 5);

    post(&state, json!({"path":other}).to_string().as_bytes(), &mut screen);
    screen.type_text("X");
    fake.work(&mut screen);
    screen.shows("one\ntXwo");
    assert_eq!(screen.texts().len(), 2);
    post(&state, first.as_bytes(), &mut screen);
    assert_eq!(screen.caret(), 5);
    screen.shows("one\ntXwo");
    assert!(fake.state().saved.is_empty());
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
    let bad = vec![outside.clone(), root.join("../other"), "relative".into(), root.clone()];
    #[cfg(unix)]
    let bad = {
        let mut bad = bad;
        let link = root.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        bad.push(link);
        std::os::unix::fs::symlink(&state, root.join("parent")).unwrap();
        bad.push(root.join("parent/new"));
        bad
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
