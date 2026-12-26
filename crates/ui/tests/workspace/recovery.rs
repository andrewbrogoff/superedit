//! Getting unsaved text back after the interface died, and the warning when that would not work.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::leave;
use gpui::Keystroke;
use protocol::ToBackend;
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn unsaved_text_comes_back_with_everything_that_was_done_to_it() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "one two"), ("b", "b"), ("c", "c")]);
    let mut screen = fake.open(&state_dir);
    fake.bring_back(&mut screen);
    for name in ["tree:a", "tree:b", "tree:c"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.type_text("x").press("ctrl-s"); // Saved.
    fake.work(&mut screen);
    screen.click("tab:b").type_text("x").press("ctrl-z"); // Undone, so there is nothing to bring back.
    screen
        .click("tab:a")
        .type_text("0 ")
        .press("ctrl-right shift-ctrl-right ctrl-x ctrl-z ctrl-z ctrl-shift-z")
        .press("end");
    screen.press("ctrl-v alt-insert").type_text("new");
    let texts = screen.texts();
    assert_eq!(texts, ["0 one two two", "b", "xc", "new"]);
    leave(screen, &state_dir);

    let mut screen = fake.open(&state_dir);
    assert_eq!(screen.texts(), ["new", "0 one two two", "b", "xc"]);
    assert!(screen.sees("●:a") && screen.sees("●:Untitled") && !screen.sees("●:b") && !screen.sees("●:c"));
    // The journal goes on from there, also after a second crash.
    screen.click("tab:a").type_text("!");
    let text = screen.text();
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    screen.click("tab:a").shows(&text).press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a").unwrap(), text);
    leave(screen, &state_dir);
    // A journal that was left behind would show the text that was saved, and not this.
    for (name, text) in [("a", "1"), ("b", "2"), ("c", "3")] {
        fake.write(name, Some(text));
    }
    assert_eq!(fake.open(&state_dir).texts(), ["new", "1", "2", "3"]);
}

/// The window dies when the save is on disk, but before the interface knows. More was typed since.
#[test]
fn a_crash_during_a_save_loses_nothing() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    fake.bring_back(&mut screen);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-s").type_text("2");
    fake.take_messages();
    fake.do_file_work();
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    assert!(screen.shows("12a").sees("changed on disk:a"), "the journal cannot know that this was our own save");
    leave(screen, &state_dir);

    // Without the typing, the disk holds exactly the text that comes back.
    fake.write("a", Some("12a"));
    let mut screen = fake.open(&state_dir);
    assert!(!screen.shows("12a").sees("●:a") && !screen.sees("changed on disk:a"));
    leave(screen, &state_dir);
    fake.write("a", Some("other"));
    assert_eq!(fake.open(&state_dir).texts(), ["other"], "nothing is left of the journal");
}

#[test]
fn after_a_save_the_journal_belongs_to_the_new_file() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-s").type_text("2");
    fake.work(&mut screen);
    screen.type_text("3").shows("123a");
    screen.kill();
    let mut screen = fake.open(&state_dir);
    assert!(!screen.shows("123a").sees("changed on disk:a"));
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a").unwrap(), "123a");
}

/// The text was safe in the file until that was deleted.
#[test]
fn the_text_of_a_deleted_file_survives_a_crash() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    fake.write("a", None);
    fake.work(&mut screen);
    screen.kill();
    let mut screen = fake.open(&state_dir);
    assert!(screen.shows("a").sees("not on disk:a"));
}

#[test]
fn a_damaged_journal_is_named() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").type_text("2");
    screen.kill();
    let folder = fs::read_dir(state_dir.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    let journal = folder.into_iter().find(|path| path.is_dir()).unwrap().join("0");
    let lines = fs::read_to_string(&journal).unwrap();
    fs::write(&journal, lines.replacen("{\"before\"", "{\"befor\"", 1)).unwrap();
    let mut screen = fake.open(&state_dir);
    screen.shows("1a");
    let kept = fs::read_dir(state_dir.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    let kept = kept.into_iter().find(|path| path.extension().is_some()).unwrap();
    let message = "Some unsaved text of an earlier crash is damaged. What is left is in";
    assert!(screen.sees(&format!("notice:{message} {}", kept.display())));
}

#[test]
fn without_a_journal_typing_goes_on_and_the_warning_ends_when_it_works_again() {
    let state_dir = empty_folder("recovery").join("state");
    fs::write(&state_dir, "").unwrap(); // This file is in the way of the folder.
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    let warning = warning(&state_dir);
    let could_not_look = |screen: &mut Screen| screen.sees("button:Dismiss");
    assert!(could_not_look(&mut screen));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    assert!(!screen.sees(&warning), "there is nothing to lose yet");
    screen.type_text("1").type_text("2").shows("12a");
    screen.wait_until_sees(&warning, true);
    screen.wait(10_000);
    assert!(screen.sees(&warning));

    fs::remove_file(&state_dir).unwrap();
    let start = std::time::Instant::now();
    while screen.type_text("3").wait(1_000).sees(&warning) {
        assert!(start.elapsed().as_secs() < 60, "typing must not put this off");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let text = screen.text();
    screen.kill();
    fake.open(&state_dir).shows(&text);
}

/// The warning about the journal of `a` while a file is at `state_dir`, with the reason that the system gives.
fn warning(state_dir: &Path) -> String {
    let reason = fs::create_dir_all(state_dir.join("journals")).unwrap_err();
    format!("notice:A crash would lose the unsaved text of a: {reason}")
}

/// As when the disk of the journals fails for a while. Nothing is typed meanwhile, so the window must find out by itself.
#[cfg(unix)]
#[test]
fn a_journal_that_fails_later_starts_again() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1");
    let folder = only_journal(&state_dir);
    fs::rename(&folder, state_dir.join("away")).unwrap();
    screen.type_text("2");
    let missing = fs::File::open(&folder).unwrap_err();
    // First the sync fails, and then every new start, until the folder is back.
    let warning = format!("notice:A crash would lose the unsaved text of a: {missing}");
    screen.wait_until_sees(&warning, true);
    fs::rename(state_dir.join("away"), &folder).unwrap();
    screen.wait_until_sees(&warning, false);
    screen.type_text("3");
    screen.kill();
    fake.open(&state_dir).shows("123");
}

/// The folder of the only journal, once its first file is there.
fn only_journal(state_dir: &Path) -> PathBuf {
    let start = std::time::Instant::now();
    loop {
        assert!(start.elapsed().as_secs() < 60, "there is no journal");
        let folders = fs::read_dir(state_dir.join("journals")).unwrap().map(|entry| entry.unwrap().path());
        if let Some(folder) = folders.into_iter().find(|folder| folder.join("0").exists()) {
            return folder;
        }
    }
}

/// Puts a pipe that nobody reads where the only journal will have its next file. That is a disk that is stuck. A journal gets another
/// file when something was typed during a save. Windows has no such pipes.
pub fn make_stuck(state_dir: &Path) -> PathBuf {
    let pipe = only_journal(state_dir).join("1");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    pipe
}

/// Opens a window whose disk is stuck, with the texts `12a` and `b`. Returns the pipe too.
#[cfg(unix)]
fn open_stuck(state_dir: &Path) -> (Fake, Screen, PathBuf) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let mut screen = fake.open(state_dir);
    for name in ["tree:b", "tree:a"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.type_text("1");
    let pipe = make_stuck(state_dir);
    screen.press("ctrl-s").type_text("2");
    fake.work(&mut screen);
    (fake, screen, pipe)
}

#[cfg(unix)]
#[test]
fn typing_goes_on_while_the_disk_is_stuck_and_everything_is_written_later() {
    let state_dir = empty_folder("recovery");
    let (fake, mut screen, pipe) = open_stuck(&state_dir);
    let warnings =
        ["a", "b"].map(|name| format!("notice:A crash would lose the unsaved text of {name}: the disk takes too long"));
    screen.type_text("3").shows("123a").click("tab:b").type_text("1").shows("1b");
    for warning in &warnings {
        screen.wait_until_sees(warning, true);
    }
    screen.type_text("2").shows("12b").press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("b").unwrap(), "12b", "saving does not need the journal");
    assert!(screen.sees(&warnings[0]) && !screen.sees(&warnings[1]));
    screen.type_text("3").shows("123b");
    screen.wait_until_sees(&warnings[1], true);

    // The disk goes on.
    let reader = std::thread::spawn(move || fs::read_to_string(pipe).unwrap());
    for warning in &warnings {
        screen.wait_until_sees(warning, false);
    }
    // What went through a pipe cannot be synced, so that journal starts once more.
    let last = "notice:A crash would lose the unsaved text of a: the last edits could not be put on the disk";
    screen.wait_until_sees(last, true);
    screen.wait_until_sees(last, false);
    assert_eq!(reader.join().unwrap().lines().count(), 2, "the whole text, and the letter after it");
    screen.kill();
    let mut texts = fake.open(&state_dir).texts();
    texts.sort();
    assert_eq!(texts, ["123a", "123b"]);
}

/// It waits for a while, and then it must end all the same. The time is for all documents together.
#[cfg(unix)]
#[test]
fn a_window_closes_even_if_the_disk_is_stuck() {
    let (_, screen, _) = open_stuck(&empty_folder("recovery"));
    let start = std::time::Instant::now();
    screen.kill();
    let time = start.elapsed().as_secs();
    assert!((5..12).contains(&time), "it took {time} seconds");
}

/// The length of a text. Of the changes that each hold all of it, five find room in what may wait for the disk.
#[cfg(unix)]
const LARGE: usize = 6_000_000;

/// Opens a window with the text `1b…` in front, which is so large that its last change found no room in what waits for a disk that is
/// stuck. Returns the folder of its journal, and the pipe on which the disk waits.
#[cfg(unix)]
fn open_full(state_dir: &Path) -> (Fake, Screen, PathBuf, PathBuf) {
    let large = format!("{}\n", "b".repeat(99)).repeat(LARGE / 100);
    let fake = Fake::with_files(&[("a", "a"), ("b", &large)]);
    let mut screen = fake.open(state_dir);
    for name in ["tree:b", "tree:a"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.type_text("1");
    let pipe = make_stuck(state_dir);
    screen.click("tab:b").type_text("1");
    // It has to be complete, because until then it takes room itself.
    let is_of_b = |folder: &PathBuf| {
        fs::metadata(folder.join("0")).is_ok_and(|file| file.len() > LARGE as u64) && !pipe.starts_with(folder)
    };
    let start = std::time::Instant::now();
    let folder = std::iter::repeat_with(|| fs::read_dir(state_dir.join("journals")).unwrap())
        .take_while(|_| start.elapsed().as_secs() < 60)
        .find_map(|folders| folders.map(|entry| entry.unwrap().path()).find(is_of_b))
        .unwrap();
    screen.click("tab:a").press("ctrl-s").type_text("2");
    fake.work(&mut screen);
    // Each of these six changes needs as much room as the large text. The last one brings it back, and is left out.
    screen.click("tab:b").press("ctrl-a").type_text("x");
    screen.press("ctrl-z ctrl-shift-z ctrl-z ctrl-shift-z ctrl-z");
    assert!(screen.text().starts_with("1bbb"));
    (fake, screen, folder, pipe)
}

/// The disk goes on, and has soon written all that waits.
#[cfg(unix)]
fn go_on(pipe: PathBuf) {
    std::thread::spawn(move || fs::read(pipe));
}

/// Waits until the first file of a journal holds so many large texts.
#[cfg(unix)]
fn wait_until_written(folder: &Path, texts: usize) {
    let start = std::time::Instant::now();
    while fs::metadata(folder.join("0")).unwrap().len() < (texts * LARGE) as u64 {
        assert!(start.elapsed().as_secs() < 60, "the writer has stopped");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(unix)]
#[test]
fn text_that_was_left_out_is_written_with_the_next_edit_once_there_is_room() {
    let state_dir = empty_folder("recovery");
    let (_fake, mut screen, folder, pipe) = open_full(&state_dir);
    screen.type_text("2");
    assert!(!folder.join("1").exists());
    go_on(pipe);
    // The clock of the window stands still, so it does not look at the journals by itself.
    let start = std::time::Instant::now();
    while !folder.join("1").exists() {
        assert!(start.elapsed().as_secs() < 60, "only the look at the journals brings it back");
        screen.type_text("3");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn text_that_was_left_out_is_written_when_the_window_closes() {
    let state_dir = empty_folder("recovery");
    let (fake, screen, folder, pipe) = open_full(&state_dir);
    let text = screen.text();
    go_on(pipe.clone());
    // The window does not wait for ever, and a slow machine could need longer for all of it. So this leaves only the last change to it.
    wait_until_written(&folder, 5);
    assert!(!folder.join("1").exists());
    screen.kill();
    let _ = fs::remove_file(pipe); // If it is still there, nobody could read it to the end.
    assert!(fake.open(&state_dir).texts().contains(&text));
}

/// The disk goes on for a while, but is stuck again when the journal starts anew.
#[cfg(unix)]
#[test]
fn a_new_start_that_hangs_does_not_hide_the_warning() {
    let state_dir = empty_folder("recovery");
    let (_fake, mut screen, folder, pipe) = open_full(&state_dir);
    let next = folder.join("1");
    assert!(std::process::Command::new("mkfifo").arg(&next).status().unwrap().success());
    go_on(pipe);
    let warning = "notice:A crash would lose the unsaved text of b: the disk takes too long";
    wait_until_written(&folder, 6);
    // At the first look the journal starts again. At the second one, that has hung for more than a second.
    for _ in 0..2 {
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(screen.wait(2_000).sees(warning));
    }
    go_on(next);
}

#[test]
fn journals_of_other_folders_and_windows_are_left_alone() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a"), ("inside/b", "b")]);
    let mut first = fake.open(&state_dir);
    first.double_click("tree:a");
    fake.work(&mut first);
    first.type_text("1");
    assert!(Fake::default().open(&state_dir).texts().is_empty(), "the first window still has it");
    first.kill();
    let other = Screen::open(Fake::default().connect(), &state_dir, &path("inside"));
    assert!(other.texts().is_empty());
    assert_eq!(Screen::open(fake.connect(), &state_dir, &format!("{FOLDER}/")).texts(), ["1a"]);
}

#[test]
fn the_journal_of_a_deleted_file_is_tried_again() {
    let state_dir = empty_folder("recovery").join("state");
    fs::write(&state_dir, "").unwrap();
    let warning = warning(&state_dir);
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    fake.write("a", None);
    fake.work(&mut screen);
    screen.wait_until_sees(&warning, true);
    fs::remove_file(&state_dir).unwrap();
    screen.wait_until_sees(&warning, false);
    screen.kill();
    fake.open(&state_dir).shows("a");
}

/// Two windows die that had the same file open. They leave `1fn` and `2fn`.
fn edit_twice(state_dir: &Path) {
    let windows = ["1", "2"].map(|letter| {
        let fake = Fake::with_files(&[("a.rs", "fn")]);
        let mut screen = fake.open(state_dir);
        screen.double_click("tree:a.rs");
        fake.work(&mut screen);
        screen.type_text(letter);
        screen
    });
    windows.into_iter().for_each(Screen::kill);
}

fn was_open_twice() -> String {
    format!("notice:{} was open twice. One of its unsaved texts is now a new document", path("a.rs"))
}

/// Two tabs for one file would only overwrite each other.
#[test]
fn a_second_text_of_the_same_file_becomes_a_new_document() {
    let state_dir = empty_folder("recovery");
    edit_twice(&state_dir);

    let fake = Fake::with_files(&[("a.rs", "fn")]);
    let mut screen = fake.open(&state_dir);
    let mut texts = screen.texts();
    texts.sort();
    assert_eq!(texts, ["1fn", "2fn"]);
    assert!(screen.sees("●:a.rs") && screen.sees("●:Untitled"));
    assert!(screen.sees(&was_open_twice()));
    // Closing one of them does not make the backend forget the other one.
    screen.click("tab:Untitled").press("ctrl-f4").click("button:Discard");
    fake.take_messages();
    let closed = |message: &ToBackend| matches!(message, ToBackend::Close { .. });
    assert!(!fake.state().received.iter().any(closed));
}

/// The document is still being read as Rust when its new name says that it is Python.
#[test]
fn a_new_language_does_not_get_the_colours_of_the_old_one() {
    const CODE: &str = "def f(): return None";
    let state_dir = empty_folder("recovery");
    edit_twice(&state_dir);
    let fake = Fake::with_files(&[("a.rs", "fn"), ("right.py", CODE)]);
    let mut screen = fake.open(&state_dir);
    screen.click("tab:Untitled").press("ctrl-a backspace").type_text(CODE.strip_suffix('e').unwrap()).press("ctrl-s");
    // The last key and the answer of the dialog arrive at the same moment.
    screen.cx.simulate_new_path_selection(|_| Some(path("new.py").into()));
    let key = Keystroke::parse("e").unwrap().with_simulated_ime();
    screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
    fake.work(&mut screen);
    let colours = |screen: &Screen| {
        screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().read(cx).syntax(0..CODE.len()))
    };
    let new = colours(screen.shows(CODE));
    screen.double_click("tree:right.py");
    fake.work(&mut screen);
    assert_eq!(new, colours(screen.shows(CODE)));
}

#[test]
fn a_second_text_stays_a_new_document_after_another_crash() {
    let state_dir = empty_folder("recovery");
    edit_twice(&state_dir);
    let fake = Fake::with_files(&[("a.rs", "fn")]);
    let mut screen = fake.open(&state_dir);
    let texts = ["tab:a.rs", "tab:Untitled"].map(|tab| screen.click(tab).text());
    screen.kill();
    let mut screen = fake.open(&state_dir);
    assert!(!screen.sees(&was_open_twice()));
    assert_eq!(["tab:a.rs", "tab:Untitled"].map(|tab| screen.click(tab).text()), texts);
    assert_eq!(screen.texts().len(), 2);
}

/// As when the disk is full just then. Without a backend, no answer starts the repair by chance.
#[cfg(unix)]
#[test]
fn the_new_journal_of_a_second_text_is_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let state_dir = empty_folder("recovery");
    edit_twice(&state_dir);
    let journals: Vec<_> =
        fs::read_dir(state_dir.join("journals")).unwrap().map(|entry| entry.unwrap().path()).collect();
    let allow = |mode| {
        for journal in journals.iter().filter(|path| path.is_dir()) {
            fs::set_permissions(journal, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    allow(0o500);
    let fake = Fake::default();
    fake.state().cannot_start = true;
    let mut screen = fake.open(&state_dir);
    let warning = "notice:A crash would lose the unsaved text of Untitled: Permission denied (os error 13)";
    screen.wait_until_sees(warning, true);
    allow(0o700);
    screen.wait_until_sees(warning, false);
}
