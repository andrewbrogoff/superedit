//! What recovery gives back, after a crash at any moment and with files that are damaged.

mod damage;
mod session;

use damage::Crashed;
use journal::{Document, Journals};
use proptest::prelude::*;
use session::{document, let_write};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, thread};
use text::{Change, Edit, MAX_BYTES};

/// An empty state folder for one test.
fn state(test: &str) -> PathBuf {
    let state = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = fs::remove_dir_all(&state);
    state
}

/// The folder of the only journal, once everything so far is written.
fn only_journal(journals: &Journals, state: &Path) -> PathBuf {
    let_write(journals);
    let entries = fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    let folders: Vec<PathBuf> = entries.filter(|path| path.is_dir()).collect();
    assert_eq!(folders.len(), 1);
    folders[0].clone()
}

fn recover(journals: &Journals, folder: &str) -> Vec<Document<u64>> {
    let recovery = journals.recover(folder).unwrap();
    assert_eq!(recovery.damaged, Vec::<PathBuf>::new());
    recovery.documents.into_iter().map(|(document, _)| document).collect()
}

/// A change that adds `insert` at the start of a text.
fn typed(insert: &str) -> Change {
    let edits = vec![Edit { range: 0..0, insert: insert.into() }];
    Change { before: 0, after: 1, edits, removed: vec![String::new()] }
}

proptest! {
    // These are few, because each tries every byte of a file. The fuzz target `journal` tries far more sessions.
    #![proptest_config(ProptestConfig { cases: 8, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn a_journal_cut_at_any_byte_gives_a_text_that_was_on_screen(actions in prop::collection::vec(any::<u8>(), 0..30)) {
        let crashed = Crashed::new(&state("cut"), &actions);
        for length in 0..=crashed.bytes.len() {
            crashed.check_cut(length);
        }
    }

    #[test]
    fn damage_is_reported_and_kept(
        actions in prop::collection::vec(any::<u8>(), 0..30),
        garbage in prop::collection::vec(prop_oneof![Just(0), Just(b'\n'), Just(b'1'), any::<u8>()], 1..5),
        places in prop::collection::vec(any::<prop::sample::Index>(), 20),
    ) {
        let crashed = Crashed::new(&state("overwritten"), &actions);
        for place in places {
            crashed.check_overwritten(place.index(crashed.bytes.len()), &garbage);
        }
    }
}

#[test]
fn a_crash_while_a_journal_is_replaced_loses_nothing() {
    let first = state("replaced");
    let journals = Journals::new(&first);
    let mut journal = journals.create(document("old".into()));
    journal.append(&typed("still "));
    let folder = only_journal(&journals, &first);
    let old_bytes = fs::read(folder.join("0")).unwrap();
    let newer = Document { path: Some("/project/new name".into()), stamp: Some(8), ..document("new".into()) };
    journal.replace(newer.clone());
    let_write(&journals);
    let new_bytes = fs::read(folder.join("1")).unwrap();

    for length in 0..=new_bytes.len() {
        let crashed = state("replaced-crashed");
        let journals = Journals::new(&crashed);
        let folder = crashed.join("journals/some document");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("lock"), "").unwrap();
        fs::write(folder.join("0"), &old_bytes).unwrap();
        fs::write(folder.join("1"), &new_bytes[..length]).unwrap();
        let recovery = journals.recover::<u64>("/project").unwrap();
        assert!(recovery.damaged.is_empty(), "nothing was lost");
        let expected = if length == new_bytes.len() { newer.clone() } else { document("still old".into()) };
        assert_eq!(recovery.documents[0].0, expected, "after {length} bytes");
    }
}

#[test]
fn a_replaced_file_goes_away_once_the_new_one_is_synced() {
    let state = state("synced");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("old".into()));
    journal.replace(document("new".into()));
    journal.append(&typed("very "));
    while only_journal(&journals, &state).join("0").exists() {
        thread::sleep(Duration::from_millis(20));
    }
    drop(journal);
    assert_eq!(recover(&journals, "/project"), [document("very new".into())]);
}

/// The older file must stay, because the newer one may turn out to be damaged.
#[test]
fn a_sync_that_comes_after_the_journal_was_let_go_deletes_nothing() {
    let state = state("let-go");
    let journals = Journals::new(&state);
    // On a slow machine the sync can come first. Then there is no older file, so try again.
    let folder = loop {
        let mut journal = journals.create(document("old".into()));
        let folder = only_journal(&journals, &state);
        journal.replace(document("new".into()));
        drop(journal);
        let_write(&journals);
        if folder.join("0").exists() {
            break folder;
        }
        fs::remove_dir_all(folder).unwrap();
    };
    fs::write(folder.join("1"), "damaged\n").unwrap();
    // This is not the journal's own project, so it only looks.
    assert_eq!(journals.recover::<u64>("/other").unwrap().damaged.len(), 1);
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(recover(&journals, "/project"), [document("old".into())]);
}

/// Otherwise the others would pile up behind it, until the disk is full. The system does not delete a folder as if it were a file.
#[test]
fn an_older_file_that_cannot_be_deleted_does_not_keep_the_others() {
    let state = state("stuck");
    let journals = Journals::new(&state);
    drop(journals.create(document("old".into())));
    let folder = only_journal(&journals, &state);
    fs::rename(folder.join("0"), folder.join("1")).unwrap();
    fs::create_dir(folder.join("0")).unwrap();
    let (_, mut journal) = journals.recover::<u64>("/project").unwrap().documents.pop().unwrap();
    journal.replace(document("new".into()));
    let start = Instant::now();
    while folder.join("1").exists() {
        assert!(start.elapsed() < Duration::from_secs(60), "the older file is still there");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The sync thread needs the lock while it deletes older files. It goes through the folders in their order, so most journals here are
/// let go while that thread is busy with them.
#[test]
fn a_journal_can_be_taken_as_soon_as_it_is_let_go() {
    let state = state("at-once");
    let journals = Journals::new(&state);
    let mut open = BTreeMap::new();
    for _ in 0..5 {
        let mut journal = journals.create(document("old".into()));
        for _ in 0..30 {
            journal.replace(document("new".into()));
        }
        let_write(&journals);
        let mut folders = fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path());
        open.insert(folders.find(|path| path.is_dir() && !open.contains_key(path)).unwrap(), journal);
    }
    for (folder, journal) in open {
        // This is how another window finds out whether a journal is in use. All of `recover` would take too long to notice.
        let lock = fs::File::options().write(true).open(folder.join("lock")).unwrap();
        let start = Instant::now();
        while folder.join("0").exists() {
            assert!(start.elapsed() < Duration::from_secs(60), "the first file stays in {}", folder.display());
            thread::yield_now();
        }
        drop(journal);
        let_write(&journals);
        lock.try_lock().unwrap();
    }
    assert_eq!(recover(&journals, "/project").len(), 5);
}

/// Only the file with the highest number counts, so nothing may come after the highest number there is.
#[test]
fn a_journal_that_cannot_be_replaced_goes_on() {
    let state = state("highest");
    let journals = Journals::new(&state);
    drop(journals.create(document("old".into())));
    let folder = only_journal(&journals, &state);
    fs::rename(folder.join("0"), folder.join(u64::MAX.to_string())).unwrap();
    let mut journal = journals.recover::<u64>("/project").unwrap().documents.remove(0).1;
    journal.replace(document("new".into()));
    journal.append(&typed("still "));
    let_write(&journals);
    assert_eq!(journal.error().unwrap(), "there is no higher number for a file");
    drop(journal);
    assert_eq!(recover(&journals, "/project"), [document("still old".into())]);
}

#[test]
fn a_journal_in_use_cannot_be_taken() {
    let state = state("in-use");
    let (one_window, other_window) = (Journals::new(&state), Journals::new(&state));
    let mut journal = one_window.create(document("mine".into()));
    let_write(&one_window);
    assert_eq!(recover(&other_window, "/project"), []);
    journal.replace(document("still mine".into()));
    let_write(&one_window);
    assert_eq!(recover(&other_window, "/project"), []);
    drop(journal);
    let_write(&one_window);

    let recovery = other_window.recover::<u64>("/project").unwrap();
    assert_eq!(recovery.documents[0].0, document("still mine".into()));
    assert_eq!(recover(&one_window, "/project"), [], "the other window has it now");
}

#[test]
fn each_folder_gets_its_own_documents_back() {
    let journals = Journals::new(&state("folders"));
    // Names that no file could have on some system, names that differ only in case, and documents without a name.
    let folders = ["/a".to_string(), "/A".into(), r"C:\con\*?".into(), "/\n".into(), "/é/".repeat(2000)];
    let paths = [None, None, Some("/a/b".to_string()), Some("/a_b".into()), Some("nul\0".into())];
    let mut expected = Vec::new();
    for folder in &folders {
        for (number, path) in paths.iter().enumerate() {
            let text = format!("{number}");
            expected.push(Document { folder: folder.clone(), path: path.clone(), stamp: None::<u64>, text });
        }
    }
    let open: Vec<_> = expected.iter().map(|document| journals.create(document.clone())).collect();
    drop(open);
    for (folder, expected) in folders.iter().zip(expected.chunks(paths.len())) {
        let mut found = recover(&journals, folder);
        found.sort_by(|one, other| one.text.cmp(&other.text));
        assert_eq!(found, expected);
    }
}

#[test]
fn windows_that_start_together_each_find_their_documents() {
    let state = state("together");
    let journals = Journals::new(&state);
    let folders = ["/one", "/two", "/three"];
    for folder in folders {
        journals.create(Document { folder: folder.into(), ..document("x".repeat(100_000)) });
    }
    let_write(&journals);
    for _ in 0..50 {
        thread::scope(|scope| {
            for folder in folders {
                let journals = Journals::new(&state);
                scope.spawn(move || {
                    assert_eq!(recover(&journals, folder).len(), 1, "{folder}");
                    assert!(journals.finish(Duration::MAX));
                });
            }
        });
    }
}

#[test]
fn one_bad_journal_does_not_hide_the_others() {
    let state = state("bad");
    let journals = Journals::new(&state);
    drop(journals.create(document("bad".into())));
    let bad = only_journal(&journals, &state);
    #[cfg(unix)]
    std::os::unix::fs::symlink("nowhere", bad.join("1")).unwrap();
    // A folder cannot be read as a file, on any system.
    fs::remove_file(bad.join("0")).unwrap();
    fs::create_dir(bad.join("0")).unwrap();
    let worse = bad.with_file_name("worse");
    fs::create_dir_all(worse.join("lock")).unwrap();
    drop(journals.create(document("good".into())));

    let mut recovery = journals.recover::<u64>("/project").unwrap();
    assert_eq!(recovery.documents.len(), 1);
    assert_eq!(recovery.documents[0].0, document("good".into()));
    recovery.damaged.sort();
    assert_eq!(recovery.damaged, [bad, worse]);
}

#[test]
fn a_journal_damaged_twice_leaves_two_copies() {
    let state = state("twice");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("text".into()));
    for damage in ["first\n", "second\n"] {
        drop(journal);
        let folder = only_journal(&journals, &state);
        let mut files = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
        let file = files.find(|path| !path.ends_with("lock")).unwrap();
        let content = fs::read_to_string(&file).unwrap();
        fs::write(&file, content + damage).unwrap();
        let mut recovery = journals.recover::<u64>("/project").unwrap();
        assert!(fs::read_to_string(&recovery.damaged[0]).unwrap().ends_with(damage));
        journal = recovery.documents.remove(0).1;
    }
    let copies = fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    assert_eq!(copies.filter(|path| path.extension().is_some_and(|extension| extension == "damaged")).count(), 2);
}

/// The program must not stop at such a journal when it starts.
#[test]
fn a_long_session_in_a_large_document_is_recovered() {
    let journals = Journals::new(&state("many-changes"));
    let mut journal = journals.create(document("x".repeat(MAX_BYTES / 2)));
    for _ in 0..20_000 {
        journal.append(&typed("y"));
    }
    drop(journal);
    let text = &recover(&journals, "/project")[0].text;
    assert!(text.len() == MAX_BYTES / 2 + 20_000 && text.starts_with("y") && text.ends_with("x"));
}

/// Without its folder, a file can be written but not synced: the names in the folder are part of it.
#[cfg(unix)]
#[test]
fn a_failed_sync_stops_the_journal_until_it_is_replaced() {
    let state = state("sync-failed");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("old".into()));
    let folder = only_journal(&journals, &state);
    fs::rename(&folder, state.join("elsewhere")).unwrap();
    // It is known without another edit, because the user may have stopped typing.
    journal.append(&typed("x"));
    let start = Instant::now();
    while journal.error().is_none() {
        assert!(start.elapsed() < Duration::from_secs(60), "nobody says that the disk is broken");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(journal.error().unwrap(), "the last edits could not be put on the disk");
    assert!(journal.must_restart());
    fs::rename(state.join("elsewhere"), &folder).unwrap();
    let size = fs::metadata(folder.join("0")).unwrap().len();
    journal.append(&typed("ignored"));
    let_write(&journals);
    assert_eq!(fs::metadata(folder.join("0")).unwrap().len(), size);

    journal.replace(document("new".into()));
    journal.append(&typed("very "));
    while folder.join("0").exists() {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(journal.error().is_none() && !journal.must_restart());
    journal.append(&typed("very "));
    drop(journal);
    assert_eq!(recover(&journals, "/project"), [document("very very new".into())]);
}

#[test]
fn a_deleted_journal_is_gone() {
    let state = state("deleted");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("old".into()));
    journal.replace(document("new".into()));
    let folder = only_journal(&journals, &state);
    journal.delete();
    let_write(&journals);
    assert!(!folder.exists());
    // Another window can look when only the lock is gone yet.
    fs::create_dir(folder).unwrap();
    assert_eq!(recover(&journals, "/project"), []);
}

#[test]
fn the_largest_document_is_recovered_and_a_larger_one_is_not() {
    let state = state("largest");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("x".repeat(MAX_BYTES - 1)));
    journal.append(&typed("y"));
    // No document gets this large, so this change was never on screen.
    journal.append(&typed("z"));
    drop(journal);
    let recovery = journals.recover::<u64>("/project").unwrap();
    let text = &recovery.documents[0].0.text;
    assert!(text.len() == MAX_BYTES && text.starts_with("yx"));
    assert_eq!(recovery.damaged.len(), 1);
    drop(recovery);

    fs::remove_dir_all(only_journal(&journals, &state)).unwrap();
    drop(journals.create(document("x".repeat(MAX_BYTES + 1))));
    let recovery = journals.recover::<u64>("/project").unwrap();
    assert!(recovery.documents.is_empty());
    assert_eq!(recovery.damaged.len(), 1);
}

/// Undo of a paste over a large text holds both texts. A few of those in a moment would leave no room for anything else.
#[test]
fn a_change_larger_than_any_text_needs_the_whole_text() {
    let journals = Journals::new(&state("large-change"));
    let mut journal = journals.create(document(String::new()));
    let largest = MAX_BYTES - size_of::<Edit>() - size_of::<String>();
    assert!(journal.append(&typed(&"x".repeat(largest))));
    assert!(!journal.append(&typed(&"y".repeat(largest + 1))));
    journal.replace(document("both".into()));
    assert!(journal.append(&typed("not ")));
    drop(journal);
    let_write(&journals);
    assert_eq!(recover(&journals, "/project"), [document("not both".into())]);
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_a_journal() {
    use std::os::unix::fs::PermissionsExt;
    let state = state("private");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("secret".into()));
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let folder = only_journal(&journals, &state);
    assert_eq!(mode(folder.join("0")), 0o600);
    journal.replace(document("secret".into()));
    let_write(&journals);
    assert_eq!(mode(folder.join("1")), 0o600);
    drop(journal);
    let_write(&journals);

    let file = fs::File::options().append(true).open(folder.join("1")).unwrap();
    std::io::Write::write_all(&mut &file, b"damage\n").unwrap();
    let recovery = journals.recover::<u64>("/project").unwrap();
    assert_eq!(mode(recovery.damaged[0].clone()), 0o600);
}

/// The first sync of a file works, a later one fails. The user must hear of it.
#[cfg(unix)]
#[test]
fn a_sync_that_fails_later_is_noticed_too() {
    let state = state("sync-failed-later");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("old".into()));
    let folder = only_journal(&journals, &state);
    journal.replace(document("new".into()));
    let start = Instant::now();
    while folder.join("0").exists() {
        assert!(start.elapsed() < Duration::from_secs(15), "the new file is never synced");
        thread::sleep(Duration::from_millis(20));
    }
    fs::rename(&folder, state.join("elsewhere")).unwrap();
    journal.append(&typed("x"));
    let start = Instant::now();
    while journal.error().is_none() {
        assert!(start.elapsed() < Duration::from_secs(15), "nobody says that the disk is broken");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(journal.error().unwrap(), "the last edits could not be put on the disk");
}

/// Files can be written, but the names of their folders cannot be synced. The interface then starts the journal again and again, also when
/// nobody types. The first file may be the only one that a power cut leaves, and the others must not fill the disk.
#[cfg(unix)]
#[test]
fn while_no_sync_works_only_the_oldest_and_the_newest_file_stay() {
    use std::os::unix::fs::PermissionsExt;
    let state = state("never-synced");
    let journals = Journals::new(&state);
    let mut journal = journals.create(document("old".into()));
    let folder = only_journal(&journals, &state);
    let allow = |mode| fs::set_permissions(&state, fs::Permissions::from_mode(mode)).unwrap();
    // Waits for these files, but not for ever, and returns those that are there.
    let wait_for = |files: &[&str]| {
        let start = Instant::now();
        loop {
            let names = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<_> = names.filter(|name| name != "lock").collect();
            names.sort();
            if names == files || start.elapsed() > Duration::from_secs(15) {
                return names;
            }
            thread::sleep(Duration::from_millis(20));
        }
    };
    allow(0o300);
    let found = ["1", "2", "3"].map(|newest| {
        journal.replace(document("new".into()));
        let_write(&journals);
        let start = Instant::now();
        while journal.error().is_none() && start.elapsed() < Duration::from_secs(15) {
            thread::sleep(Duration::from_millis(20));
        }
        wait_for(&["0", newest])
    });
    allow(0o700); // Before anything can fail, or the next run could not delete the folder.
    assert_eq!(found, [["0", "1"], ["0", "2"], ["0", "3"]]);
    journal.replace(document("newest".into()));
    let_write(&journals);
    assert_eq!(wait_for(&["4"]), ["4"]);
}
