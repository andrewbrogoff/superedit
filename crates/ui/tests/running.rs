//! Race the command's fallback against a window accepting files and then disappearing.
//! Each command must know which side took its request, even while other senders clean up.

#[path = "shared/inbox.rs"]
mod inbox;

use inbox::{listening, requests};
use std::fs::{self, File};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use ui::running::{self, OpenFile};

#[test]
fn a_new_window_prefers_the_deepest_recent_folder_and_keeps_the_file_name() {
    let (_home, state, _, _lock) = listening("running-folder");
    let project = ui::real_folder(&state).join("project");
    let source = project.join("src");
    let child = source.join("child");
    fs::create_dir_all(&child).unwrap();
    fs::write(project.join(".git"), "worktree").unwrap();
    let path = child.join("Example.rs");
    let mut file = OpenFile { path: path.display().to_string(), point: None };
    assert_eq!(file.for_new_window(&state).unwrap(), project);
    assert_eq!(Path::new(&file.path), path);
    fs::write(&path, "").unwrap();
    let recent = serde_json::json!([{"path":project}, {"path":source}]);
    fs::write(state.join("folders.json"), recent.to_string()).unwrap();
    assert_eq!(file.for_new_window(&state).unwrap(), source);
    assert_eq!(Path::new(&file.path), path);
    let other_case = child.join("example.rs");
    if other_case.exists() {
        assert_eq!(ui::disk_spelling(&other_case), path);
    }
}

#[cfg(unix)]
#[test]
fn a_new_file_uses_the_resolved_parent_for_its_window() {
    let (_home, state, _, _lock) = listening("running-parent");
    let project = ui::real_folder(&state);
    fs::create_dir(project.join("src")).unwrap();
    fs::create_dir(project.join(".git")).unwrap();
    let path = project.join("src/../new");
    let mut file = OpenFile { path: path.display().to_string(), point: None };
    assert_eq!(file.for_new_window(&state).unwrap(), project);
    assert_eq!(Path::new(&file.path), project.join("new"));
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn disk_spelling_keeps_the_callers_path_on_case_sensitive_systems() {
    let path = Path::new("src/./Example.rs");
    assert_eq!(ui::disk_spelling(path).as_os_str(), path.as_os_str());
}

#[test]
fn a_file_request_rejects_a_directory_and_preserves_lookup_errors() {
    use std::io::ErrorKind;

    let (_home, state, inbox, _lock) = listening("running-directory");
    let refusal = |path: &Path| {
        let file = OpenFile { path: path.display().to_string(), point: None };
        running::send(&state, None, Some(&file)).unwrap_err().kind()
    };
    assert_eq!(refusal(&inbox), ErrorKind::InvalidInput);
    assert_eq!(refusal(&inbox.join("folder/child")), ErrorKind::NotADirectory);
    #[cfg(unix)]
    assert_eq!(refusal(&inbox.join("x".repeat(4096))), ErrorKind::InvalidFilename);
}

#[test]
fn a_stuck_window_does_not_get_a_file_that_the_caller_has_taken_back() {
    let (_home, state, inbox, _lock) = listening("running-stuck");
    let relative = OpenFile { path: "file".into(), point: None };
    assert!(!running::send(&state, None, Some(&relative)).unwrap());
    assert!(!running::send(&state, None, None).unwrap());
    let now = Instant::now();
    assert!(!running::send(&state, Some(&state), None).unwrap());
    assert!(now.elapsed() >= Duration::from_millis(1500));
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 2);
}

#[test]
fn a_sweep_after_a_crash_cannot_take_a_request_away_from_its_sender() {
    let (_home, state, inbox, lock) = listening("running-cleanup");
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
    let (_home, state, inbox, lock) = listening("running-race");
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
                    // Give this request back at the caller's deadline. Either side can take the lock first.
                    thread::sleep(Duration::from_millis(1500));
                }
                if inbox::accept(&path).is_ok() {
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

#[test]
fn a_failed_withdrawal_is_not_an_answer_from_the_window() {
    let (_home, state, inbox, _lock) = listening("running-blocked");
    thread::scope(|scope| {
        let sender = scope.spawn(|| running::send(&state, Some(&state), None));
        let request = wait_for_request(&inbox, &sender);
        let held = File::options().read(true).write(true).open(&request).unwrap();
        held.lock().unwrap();
        assert_eq!(sender.join().unwrap().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert!(request.is_file());
    });
}

fn wait_for_request(inbox: &Path, sender: &thread::ScopedJoinHandle<'_, std::io::Result<bool>>) -> std::path::PathBuf {
    let start = Instant::now();
    loop {
        if let Some(path) = requests(inbox).next() {
            return path;
        }
        assert!(!sender.is_finished() && start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(unix)]
#[test]
fn a_temporary_denial_does_not_decide_who_took_the_request() {
    use std::os::unix::fs::PermissionsExt;

    let (_home, state, inbox, _lock) = listening("running-denied");
    for accept in [true, false] {
        thread::scope(|scope| {
            let sender = scope.spawn(|| running::send(&state, Some(&state), None));
            let request = wait_for_request(&inbox, &sender);
            // Deny access during polling, then in a second run through the first withdrawal attempt.
            let original = inbox.metadata().unwrap().permissions();
            fs::set_permissions(&inbox, fs::Permissions::from_mode(0o600)).unwrap();
            thread::sleep(Duration::from_millis(if accept { 100 } else { 1600 }));
            fs::set_permissions(&inbox, original).unwrap();
            if accept {
                assert!(!sender.is_finished());
                inbox::accept(&request).unwrap();
            }
            assert_eq!(sender.join().unwrap().unwrap(), accept);
            assert!(!request.try_exists().unwrap());
        });
    }
}
