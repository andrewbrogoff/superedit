//! Another folder in the same window, or none, with the real backend program and real files: what was typed is saved and comes back, and
//! no backend of an earlier folder is left. Only the window is the one that GPUI has for tests.

#[path = "../../ui/tests/workspace/screen.rs"]
#[allow(dead_code, reason = "the tests of `ui` need more of it")]
mod screen;

use futures::{SinkExt, channel::mpsc, executor::block_on};
use gpui::Entity;
use protocol::{Outbox, frame};
use screen::{Screen, empty_folder};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::{fs, io, thread};
use ui::{Link, Workspace};

/// Starts the backend program with a home folder of its own, and counts those that run.
fn connect(home: PathBuf, running: Arc<AtomicUsize>) -> impl Fn() -> io::Result<Link> {
    move || {
        let mut backend = Command::new(env!("CARGO_BIN_EXE_superedit"));
        backend.envs([("HOME", &home), ("USERPROFILE", &home), ("XDG_CONFIG_HOME", &home)]);
        let mut backend = backend.arg("--backend").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        running.fetch_add(1, Ordering::SeqCst);
        let (mut input, mut output) = (backend.stdin.take().unwrap(), backend.stdout.take().unwrap());
        let outbox = Arc::new(Outbox::new());
        let queue = outbox.clone();
        // The end of the input asks the backend to end.
        thread::spawn(
            move || while queue.next().is_some_and(|message| frame::write_frame(&mut input, &message).is_ok()) {},
        );
        let (mut send, receive) = mpsc::channel(16);
        let running = running.clone();
        thread::spawn(move || {
            while let Ok(Some(message)) = frame::read_frame(&mut output) {
                let _ = block_on(send.send(message)); // The window may be gone. The backend still has to be heard to its end.
            }
            backend.wait().unwrap();
            running.fetch_sub(1, Ordering::SeqCst);
        });
        Ok(Link { outbox, receive })
    }
}

/// Waits until something is so. The clock of the test window only moves when it is told to.
#[track_caller]
fn until(screen: &mut Screen, what: &str, is_so: impl Fn(&mut Screen) -> bool) {
    let start = Instant::now();
    while !is_so(screen) {
        assert!(start.elapsed() < Duration::from_secs(60), "this did not happen: {what}");
        thread::sleep(Duration::from_millis(5));
        screen.wait(5);
    }
}

/// Chooses a folder in the dialog of the system, and follows the window to the view of that folder once it is there.
fn choose(screen: &mut Screen, folder: &Path, answer: Option<&str>) {
    screen.press("alt-shift-o enter");
    screen.cx.simulate_path_prompt_response(|_| Some(vec![folder.into()]));
    screen.cx.run_until_parked();
    if let Some(answer) = answer {
        screen.click(answer);
    }
    let name = format!("folder:{}", folder.file_name().unwrap().to_str().unwrap());
    until(screen, &name, |screen| screen.sees(&name));
    screen.workspace = root(screen);
}

fn root(screen: &mut Screen) -> Entity<Workspace> {
    screen.cx.update(|window, _| window.root::<Workspace>().unwrap().unwrap())
}

#[test]
fn after_ten_other_folders_the_saved_text_is_back_and_one_backend_runs_and_none_behind_home() {
    let home = ui::real_folder(&empty_folder("folders"));
    let [first, second] = ["first", "second"].map(|name| home.join(name));
    [&first, &second].iter().for_each(|folder| fs::create_dir(folder).unwrap());
    fs::write(first.join("file"), "text\n").unwrap();
    let running = Arc::new(AtomicUsize::new(0));
    let state = home.join("state");
    let mut screen = Screen::open(connect(home.clone(), running.clone()), &state, first.to_str().unwrap());
    // The messages come from other threads, which the test window does not expect.
    screen.cx.executor().allow_parking();
    screen.click("button:Do not trust");
    until(&mut screen, "the tree", |screen| screen.sees("tree:file"));
    screen.double_click("tree:file");
    until(&mut screen, "the file", |screen| screen.texts() == ["text\n"]);
    screen.type_text("new ");

    choose(&mut screen, &second, Some("button:Save"));
    assert_eq!(fs::read_to_string(first.join("file")).unwrap(), "new text\n");
    screen.click("button:Do not trust");
    let trusted = state.join("trusted-folders.json");
    // Each view has a thread of its own that writes. Without its answer on the disk, a folder asks again when it comes back.
    let both = |kept: String| kept.contains("first") && kept.contains("second");
    until(&mut screen, "both answers", |_| fs::read_to_string(&trusted).is_ok_and(both));
    for round in 0..10 {
        choose(&mut screen, [&first, &second][round % 2], None);
        if round % 2 == 0 {
            until(&mut screen, "the tab", |screen| screen.texts() == ["new text\n"]);
        }
    }
    until(&mut screen, "the end of the other backends", |_| running.load(Ordering::SeqCst) == 1);

    choose(&mut screen, &first, None);
    until(&mut screen, "the tab", |screen| screen.texts() == ["new text\n"]);
    screen.type_text("more ").press("alt-shift-o down down down enter");
    screen.click("button:Save");
    // Nothing waits behind Home, and the folder comes back from there as it was left.
    until(&mut screen, "the end of all backends", |_| running.load(Ordering::SeqCst) == 0);
    assert_eq!(fs::read_to_string(first.join("file")).unwrap(), "new more text\n");
    screen.workspace = root(&mut screen);
    let line = format!("chosen:first:{}", first.display());
    until(&mut screen, &line, |screen| screen.sees("button:Open…") && screen.sees(&line));
    screen.press("enter");
    until(&mut screen, "the tab", |screen| screen.texts() == ["new more text\n"]);
    assert!(screen.sees("folder:first") && !screen.sees("button:Do not trust"));
    screen.kill();
    let start = Instant::now();
    while running.load(Ordering::SeqCst) > 0 {
        assert!(start.elapsed() < Duration::from_secs(60), "the last backend still runs");
        thread::sleep(Duration::from_millis(5));
    }
}
