//! The small files in the state folder: the window does not wait for them, and what they hold does not get lost.

use crate::fake::{FOLDER, Fake, Repo, path};
use crate::screen::{Screen, empty_folder};
use std::fs::{self, File};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

const MESSAGES: &str = "commit-messages.json";
const TRUSTED: &str = "trusted-folders.json";

/// Waits until the file is there and holds these words.
#[track_caller]
pub fn wait_for_file(file: &Path, words: &str) {
    let start = Instant::now();
    while !fs::read_to_string(file).is_ok_and(|text| text.contains(words)) {
        assert!(start.elapsed().as_secs() < 60, "{} never held {words:?}", file.display());
        thread::sleep(Duration::from_millis(5));
    }
}

/// Opens a window in which the user can write a commit message.
fn open(state_dir: &Path) -> Screen {
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo = Some(Repo::default());
    fake.open(state_dir)
}

/// Trusts a folder, and returns what the file about that holds.
fn trust(state_dir: &Path) -> String {
    let _screen = open(state_dir);
    wait_for_file(&state_dir.join(TRUSTED), "true");
    fs::read_to_string(state_dir.join(TRUSTED)).unwrap()
}

/// Another window is writing for as long as the user types, and the last letters come just before the window closes.
#[test]
fn typing_does_not_wait_for_the_state_folder_but_the_end_of_the_window_does() {
    let state_dir = empty_folder("state-files");
    let mut screen = open(&state_dir);
    let other_window = File::create(state_dir.join(format!("{MESSAGES}.lock"))).unwrap();
    other_window.lock().unwrap();
    screen.press("ctrl-k").type_text("a message");
    assert!(!state_dir.join(MESSAGES).exists());
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(200));
            other_window.unlock().unwrap();
        });
        screen.kill();
    });
    assert!(fs::read_to_string(state_dir.join(MESSAGES)).unwrap().contains("a message"));
}

/// As on a full disk: the new file cannot be written.
#[test]
fn a_write_that_fails_leaves_the_old_answers() {
    let state_dir = empty_folder("state-files");
    let before = trust(&state_dir);
    fs::create_dir(state_dir.join(format!("{TRUSTED}.new"))).unwrap();
    let mut screen = Screen::open(Fake::default().connect(), &state_dir, &path("other"));
    screen.click("button:Trust").wait_until_sees("button:Dismiss", true);
    screen.kill();
    assert_eq!(fs::read_to_string(state_dir.join(TRUSTED)).unwrap(), before);
    assert!(!Screen::open(Fake::default().connect(), &state_dir, FOLDER).sees("button:Trust"));
}

#[cfg(unix)]
mod permissions {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Nobody knows which answers are in it, so a new file would throw them away.
    #[test]
    fn a_file_that_cannot_be_read_is_not_replaced() {
        let state_dir = empty_folder("state-files");
        let before = trust(&state_dir);
        let file = state_dir.join(TRUSTED);
        set_mode(&file, 0o000);
        let mut screen = Screen::open(Fake::default().connect(), &state_dir, &path("other"));
        screen.click("button:Trust").wait_until_sees("button:Dismiss", true);
        set_mode(&file, 0o600);
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
    }

    #[test]
    fn nobody_else_can_read_what_the_user_wrote() {
        let state_dir = empty_folder("state-files");
        trust(&state_dir);
        let mode = fs::metadata(state_dir.join(TRUSTED)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// As a virus scanner does it on Windows. Here, a folder in which no name can change does the same.
    #[test]
    fn a_file_that_is_blocked_for_a_moment_is_replaced_after_that() {
        let state_dir = empty_folder("state-files");
        let mut screen = open(&state_dir);
        screen.press("ctrl-k").type_text("a");
        wait_for_file(&state_dir.join(MESSAGES), "\"a\"");
        let new = state_dir.join(format!("{MESSAGES}.new")); // With it, only the change of the name is blocked.
        File::create(&new).unwrap();
        set_mode(&state_dir, 0o555);
        screen.type_text("b");
        thread::sleep(Duration::from_millis(300));
        assert!(!screen.sees("button:Dismiss"));
        set_mode(&state_dir, 0o755);
        wait_for_file(&state_dir.join(MESSAGES), "\"ab\"");

        // If it stays blocked, the user hears of it.
        File::create(&new).unwrap();
        set_mode(&state_dir, 0o555);
        screen.type_text("c").wait_until_sees("button:Dismiss", true);
        set_mode(&state_dir, 0o755);
    }
}
