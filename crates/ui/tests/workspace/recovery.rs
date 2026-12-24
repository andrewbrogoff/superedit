//! Getting unsaved text back after the interface died, and the warning when that would not work.

use crate::fake::{FOLDER, Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::Keystroke;
use protocol::ToBackend;
use std::fs;

#[test]
fn unsaved_text_comes_back_with_everything_that_was_done_to_it() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "one two"), ("b", "b"), ("c", "c")]);
    let mut screen = fake.open(&state_dir);
    for name in ["tree:a", "tree:b", "tree:c"] {
        screen.click(name);
        fake.work(&mut screen);
    }
    screen.type_text("x").press("ctrl-s"); // Saved.
    fake.work(&mut screen);
    screen.click("tab:b").type_text("x").press("ctrl-z"); // Undone, so there is nothing to bring back.
    screen.click("tab:a").type_text("0 ").press("ctrl-right shift-ctrl-right ctrl-x ctrl-z ctrl-z ctrl-y").press("end");
    screen.press("ctrl-v ctrl-n").type_text("new");
    let texts = screen.texts();
    assert_eq!(texts, ["0 one two two", "b", "xc", "new"]);
    screen.kill();

    let mut screen = fake.open(&state_dir);
    let mut found = screen.texts();
    found.sort();
    assert_eq!(found, ["0 one two two", "new"]);
    assert!(screen.sees("●:a") && screen.sees("●:Untitled"));
    // The journal goes on from there, also after a second crash.
    screen.click("tab:a").type_text("!");
    let text = screen.text();
    screen.kill();
    let mut screen = fake.open(&state_dir);
    screen.click("tab:a").shows(&text).press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a").unwrap(), text);
    screen.kill();
    assert_eq!(fake.open(&state_dir).texts(), ["new"]);
}

/// The window dies when the save is on disk, but before the interface knows. More was typed since.
#[test]
fn a_crash_during_a_save_loses_nothing() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    screen.click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-s").type_text("2");
    fake.take_messages();
    fake.do_file_work();
    screen.kill();
    let mut screen = fake.open(&state_dir);
    assert!(screen.shows("12a").sees("changed on disk:a"), "the journal cannot know that this was our own save");
    screen.kill();

    // Without the typing, the disk holds exactly the text that comes back.
    fake.write("a", Some("12a"));
    let mut screen = fake.open(&state_dir);
    assert!(!screen.shows("12a").sees("●:a") && !screen.sees("changed on disk:a"));
    screen.kill();
    assert!(fake.open(&state_dir).texts().is_empty());
}

#[test]
fn after_a_save_the_journal_belongs_to_the_new_file() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    screen.click("tree:a");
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
    screen.click("tree:a");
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
    screen.click("tree:a");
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
    let could_not_look = |screen: &mut Screen| screen.sees("button:Dismiss");
    assert!(could_not_look(&mut screen));
    screen.click("tree:a");
    fake.work(&mut screen);
    assert_eq!(warnings(&mut screen, &state_dir), 0, "there is nothing to lose yet");
    screen.type_text("1").type_text("2").shows("12a");
    assert_eq!(warnings(&mut screen, &state_dir), 1);
    screen.wait(10_000);
    assert_eq!(warnings(&mut screen, &state_dir), 1);

    fs::remove_file(&state_dir).unwrap();
    screen.wait(1_000).type_text("3").wait(1_000);
    assert_eq!(warnings(&mut screen, &state_dir), 0, "typing must not put this off");
    screen.kill();
    fake.open(&state_dir).shows("123a");
}

/// Counts the warnings about the journal of `a`, with the reason that the system gives if `state_dir` is a file.
fn warnings(screen: &mut Screen, state_dir: &std::path::Path) -> usize {
    let reason = fs::create_dir_all(state_dir.join("journals")).err();
    let _ = fs::remove_dir(state_dir.join("journals")); // Only an empty one, so nothing of the program is lost.
    let texts = reason.map(|reason| format!("notice:A crash would lose the unsaved text of a: {reason}"));
    texts.iter().filter(|text| screen.sees(text)).count()
}

/// As when the disk of the journals fails for a while. The journal is told by its thread, which works about once a second.
#[cfg(unix)]
#[test]
fn a_journal_that_fails_later_starts_again() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "")]);
    let mut screen = fake.open(&state_dir);
    screen.click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1");
    let folder = fs::read_dir(state_dir.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    let folder = folder.into_iter().find(|path| path.is_dir()).unwrap();
    fs::rename(&folder, state_dir.join("away")).unwrap();
    let reason = "notice:A crash would lose the unsaved text of a: the last edits could not be put on the disk";
    let start = std::time::Instant::now();
    while !screen.sees(reason) {
        assert!(start.elapsed().as_secs() < 60);
        screen.type_text("2");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    screen.wait(2_000);
    let missing = fs::File::open(&folder).unwrap_err();
    assert!(screen.sees(&format!("notice:A crash would lose the unsaved text of a: {missing}")));
    fs::rename(state_dir.join("away"), &folder).unwrap();
    screen.wait(2_000);
    assert!(!screen.sees(&format!("notice:A crash would lose the unsaved text of a: {missing}")));
    screen.type_text("3");
    let text = screen.text();
    screen.kill();
    fake.open(&state_dir).shows(&text);
}

#[test]
fn journals_of_other_folders_and_windows_are_left_alone() {
    let state_dir = empty_folder("recovery");
    let fake = Fake::with_files(&[("a", "a"), ("inside/b", "b")]);
    let mut first = fake.open(&state_dir);
    first.click("tree:a");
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
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&state_dir);
    screen.click("tree:a");
    fake.work(&mut screen);
    fake.write("a", None);
    fake.work(&mut screen);
    assert_eq!(warnings(&mut screen, &state_dir), 1);
    fs::remove_file(&state_dir).unwrap();
    screen.wait(2_000);
    assert_eq!(warnings(&mut screen, &state_dir), 0);
    screen.kill();
    fake.open(&state_dir).shows("a");
}

/// Two windows die that had the same file open. They leave `1fn` and `2fn`.
fn edit_twice(state_dir: &std::path::Path) {
    let windows = ["1", "2"].map(|letter| {
        let fake = Fake::with_files(&[("a.rs", "fn")]);
        let mut screen = fake.open(state_dir);
        screen.click("tree:a.rs");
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
    screen.click("tab:Untitled").press("ctrl-w").click("button:Discard");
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
        screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().read(cx).colours(0..CODE.len()))
    };
    let new = colours(screen.shows(CODE));
    screen.click("tree:right.py");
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
    allow(0o700);
    let warning = "notice:A crash would lose the unsaved text of Untitled: Permission denied (os error 13)";
    assert!(screen.sees(warning));
    assert!(!screen.wait(2_000).sees(warning));
}
