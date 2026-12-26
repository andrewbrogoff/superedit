//! Race the command's fallback against a window accepting files and then disappearing.
//! Each command must know which side took its request, even while other senders clean up.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use ui::running::{self, OpenFile};

fn listening(name: &str) -> (PathBuf, PathBuf, File) {
    let state = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&state);
    let inbox = state.join("windows/1234567890abcdef");
    fs::create_dir_all(&inbox).unwrap();
    let lock = File::create_new(inbox.join("lock")).unwrap();
    lock.lock().unwrap();
    fs::write(inbox.join("folder"), state.to_str().unwrap()).unwrap();
    (state, inbox, lock)
}

fn requests(inbox: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(inbox)
        .unwrap()
        .flatten()
        .map(|item| item.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "request"))
}

#[test]
fn a_stuck_window_does_not_get_a_file_that_the_caller_has_taken_back() {
    let (state, inbox, _lock) = listening("running-stuck");
    let now = Instant::now();
    assert!(!running::send(&state, Some(&state), None).unwrap());
    assert!(now.elapsed() >= Duration::from_millis(1500));
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 2);
}

#[test]
fn a_sweep_after_a_crash_cannot_take_a_request_away_from_its_sender() {
    let (state, inbox, lock) = listening("running-cleanup");
    let outside = state.with_file_name("outside");
    let file = OpenFile { path: outside.display().to_string(), point: None };
    assert!(!running::send(&state, Some(&state), Some(&file)).unwrap());
    // Another window has the parent open. The file belongs to the deeper one.
    let parent = inbox.with_file_name("0123456789abcdef");
    fs::create_dir(&parent).unwrap();
    let parent_lock = File::create_new(parent.join("lock")).unwrap();
    parent_lock.lock().unwrap();
    fs::write(parent.join("folder"), state.parent().unwrap().to_str().unwrap()).unwrap();
    // A folder opened through a link keeps that name in the tree.
    #[cfg(unix)]
    let opened = {
        let link = state.join("link");
        std::os::unix::fs::symlink(&state, &link).unwrap();
        fs::write(inbox.join("folder"), link.to_str().unwrap()).unwrap();
        link
    };
    #[cfg(not(unix))]
    let opened = state.clone();
    let inside = OpenFile { path: state.join("file").display().to_string(), point: None };
    thread::scope(|scope| {
        let sender = scope.spawn(|| running::send(&state, None, Some(&inside)).unwrap());
        let start = Instant::now();
        loop {
            if let Some(request) = requests(&inbox).next() {
                let sent: OpenFile = serde_json::from_slice(&fs::read(request).unwrap()).unwrap();
                assert_eq!(Path::new(&sent.path), opened.join("file"));
                break;
            }
            assert!(!sender.is_finished() && start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(2));
        }
        drop(lock);
        assert!(!running::send(&state, Some(&state), None).unwrap());
        assert!(!sender.join().unwrap());
    });
    fs::write(inbox.join("orphan.request"), "broken").unwrap();
    assert!(!running::send(&state, Some(&state), None).unwrap());
    assert!(!inbox.exists());
}

#[test]
fn a_thousand_requests_while_a_window_exits() {
    let (state, inbox, lock) = listening("running-race");
    let (done, answers) = mpsc::channel();
    let mut accepted = [false; 1000];
    thread::scope(|scope| {
        for number in 0..10 {
            let state = &state;
            let done = done.clone();
            scope.spawn(move || {
                for id in (number..1000).step_by(10) {
                    let path = state.join(id.to_string()).to_str().unwrap().into();
                    let file = OpenFile { path, point: None };
                    let took = running::send(state, Some(state), Some(&file)).unwrap();
                    done.send((id, took)).unwrap();
                }
            });
        }
        let start = Instant::now();
        let mut count = 0;
        while count < 500 {
            assert!(start.elapsed() < Duration::from_secs(60));
            for path in requests(&inbox) {
                let Ok(bytes) = fs::read(&path) else { continue };
                let file: OpenFile = serde_json::from_slice(&bytes).unwrap();
                let id = Path::new(&file.path).file_name().unwrap().to_str().unwrap().parse::<usize>().unwrap();
                if id == 0 {
                    // Give this request back at the caller's deadline. Either deletion can win.
                    thread::sleep(Duration::from_millis(1500));
                }
                if fs::remove_file(path).is_ok() {
                    assert!(!std::mem::replace(&mut accepted[id], true));
                    count += 1;
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        drop(lock);
    });
    drop(done);
    let mut total = 0;
    for (id, took) in answers {
        assert_eq!(took, accepted[id], "request {id}");
        total += 1;
    }
    assert_eq!(total, 1000);
}

#[cfg(unix)]
#[test]
fn the_first_and_next_command_use_the_same_link_as_the_tree() {
    let (state, inbox, _lock) = listening("directory-link");
    let project = ui::real_folder(&state);
    fs::create_dir(project.join("src")).unwrap();
    fs::write(project.join("src/file"), "original").unwrap();
    std::os::unix::fs::symlink("src", project.join("link")).unwrap();
    fs::create_dir(project.join(".git")).unwrap();
    fs::create_dir(project.join("cfg")).unwrap();
    std::os::unix::fs::symlink("../src/file", project.join("cfg/current")).unwrap();
    fs::write(inbox.join("folder"), project.to_str().unwrap()).unwrap();
    for name in ["link/file", "cfg/current", "link/new"] {
        let file = project.join(name);
        let first = superedit::window_to_open(&file, state.join("fresh")).unwrap().unwrap();
        assert_eq!(first.folder.as_ref(), Some(&project));
        let next = requested_path(&state, &inbox, &file);
        assert_eq!(next, file);
        assert_eq!(Path::new(&first.file.unwrap().path), next);
    }
}

#[cfg(unix)]
fn requested_path(state: &Path, inbox: &Path, file: &Path) -> PathBuf {
    thread::scope(|scope| {
        let sender = scope.spawn(|| superedit::window_to_open(file, state.to_owned()).unwrap().is_none());
        let sent = loop {
            if let Some(path) = requests(inbox).next() {
                let file: OpenFile = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                fs::remove_file(path).unwrap();
                break file;
            }
            assert!(!sender.is_finished());
            thread::sleep(Duration::from_millis(2));
        };
        assert!(sender.join().unwrap());
        PathBuf::from(sent.path)
    })
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_project_opens_with_its_target() {
    let (state, inbox, lock) = listening("file-link");
    let home = ui::real_folder(&state);
    let source = home.join("cfg/git");
    let target = home.join("dotfiles/git/config");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::create_dir(home.join("dotfiles/.git")).unwrap();
    fs::write(&target, "one\ntwo").unwrap();
    std::os::unix::fs::symlink("../../dotfiles/git/config", source.join("config")).unwrap();
    fs::write(inbox.join("folder"), source.to_str().unwrap()).unwrap();
    let open = || {
        let options = superedit::window_to_open(&source.join("config:2"), state.clone()).unwrap().unwrap();
        assert_eq!(options.folder, Some(home.join("dotfiles")));
        let file = options.file.unwrap();
        assert_eq!(Path::new(&file.path), target);
        assert_eq!(file.point.unwrap().line, 1);
    };
    open();
    fs::write(inbox.join("folder"), home.join("dotfiles").to_str().unwrap()).unwrap();
    assert_eq!(requested_path(&state, &inbox, &source.join("config:2")), target);
    drop(lock);
    open();
}
