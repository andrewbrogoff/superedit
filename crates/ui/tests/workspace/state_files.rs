//! The small files in the state folder: the window does not wait for them, and what they hold does not get lost.

use crate::fake::{FOLDER, Fake, Repo, path};
use crate::screen::{Screen, empty_folder};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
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

/// Closes a window that [`Fake::open`] has opened, and waits until the next one can find everything. The program itself waits only for five
/// seconds, which a disk with much to do does not always keep.
pub fn leave(screen: Screen, state_dir: &Path) {
    let start = Instant::now();
    while !has_marked(&screen, state_dir) {
        assert!(start.elapsed().as_secs() < 60, "the opening mark never came");
        thread::sleep(Duration::from_millis(5));
        screen.cx.run_until_parked();
    }
    screen.kill();
    wait_until_unmarked(state_dir);
}

/// An empty file can still be waiting for its first write. See the word before closing, unless the tabs are back already.
pub fn has_marked(screen: &Screen, state_dir: &Path) -> bool {
    screen.cx.read(|cx| screen.workspace.read(cx).is_back(cx)) || is_opening(state_dir)
}

/// Waits until it is written that all went well. This is the last thing of each write.
pub fn wait_until_unmarked(state_dir: &Path) {
    let start = Instant::now();
    while is_opening(state_dir) {
        assert!(start.elapsed().as_secs() < 60, "the last write never came");
        thread::sleep(Duration::from_millis(5));
    }
}

fn is_opening(state_dir: &Path) -> bool {
    marks(state_dir).iter().any(|mark| fs::metadata(mark).unwrap().len() > 0)
}

/// The files that say "opening", one for each window that can be opening a folder at the same time.
pub fn marks(state_dir: &Path) -> Vec<PathBuf> {
    match fs::read_dir(state_dir.join("opening")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        entries => entries.unwrap().map(|mark| mark.unwrap().path()).collect(),
    }
}

/// Opens a window in which the user can write a commit message. The answer about trust is on the disk already, so that nothing else has to
/// be written when the window ends.
fn open(state_dir: &Path) -> Screen {
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo = Some(Repo::default());
    let screen = fake.open(state_dir);
    wait_for_file(&state_dir.join(TRUSTED), "true");
    screen
}

/// Trusts a folder, and returns what the file about that holds.
fn trust(state_dir: &Path) -> String {
    open(state_dir);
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
    let end = Instant::now();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(200));
            other_window.unlock().unwrap();
        });
        screen.kill();
    });
    // A window does not wait longer than that, however slow the disk is. The rest is for a busy computer.
    let waited = end.elapsed().as_secs();
    assert!(waited < 20, "{waited} s");
    let has_waited = waited >= 5;
    assert!(has_waited || fs::read_to_string(state_dir.join(MESSAGES)).unwrap().contains("a message"));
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

    /// A folder in which no name can change. In the end it can again, also if the test fails, so that the next run can delete it.
    struct Blocked<'a>(&'a Path);

    impl<'a> Blocked<'a> {
        fn new(folder: &'a Path) -> Self {
            set_mode(folder, 0o555);
            Self(folder)
        }
    }

    impl Drop for Blocked<'_> {
        fn drop(&mut self) {
            set_mode(self.0, 0o755);
        }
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

    /// As a virus scanner does it on Windows.
    #[test]
    fn a_file_that_is_blocked_for_a_moment_is_replaced_after_that() {
        let state_dir = empty_folder("state-files");
        let mut screen = open(&state_dir);
        screen.press("ctrl-k").type_text("a");
        wait_for_file(&state_dir.join(MESSAGES), "\"a\"");
        let new = state_dir.join(format!("{MESSAGES}.new")); // With it, only the change of the name is blocked.
        let is_replaced = |text: &str| {
            File::create(&new).unwrap();
            let blocked = Blocked::new(&state_dir);
            screen.type_text("b");
            wait_for_file(&new, text);
            thread::sleep(Duration::from_millis(300)); // By then it wants to give the file its name.
            drop(blocked);
            while !fs::read_to_string(state_dir.join(MESSAGES)).unwrap().contains(text) {
                if screen.wait(500).sees("button:Dismiss") {
                    screen.click("button:Dismiss");
                    return false;
                }
            }
            true
        };
        // If the computer stalls for a second, the window is right to give up. That does not happen each time.
        assert!(["\"ab\"", "\"abb\"", "\"abbb\"", "\"abbbb\""].into_iter().any(is_replaced));

        // If it stays blocked, the user hears of it.
        File::create(&new).unwrap();
        let _blocked = Blocked::new(&state_dir);
        screen.type_text("c").wait_until_sees("button:Dismiss", true);
    }
}
