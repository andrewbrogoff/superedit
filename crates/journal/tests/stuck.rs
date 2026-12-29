//! A disk that is stuck, slow or broken. Typing goes on, the user can be told, and no text comes back that was never on the screen.
//!
//! The stuck disk is a pipe with the name of the next file of a journal. The writer waits as long as nobody reads it. What was read
//! is what the disk has got, and once the reader has gone, writing fails.
#![cfg(unix)]

mod session;

use journal::{Document, Journal, Journals};
use proptest::prelude::*;
use session::{act, document, let_write};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use text::{Buffer, Change, Edit, MAX_BYTES};

fn state(test: &str) -> PathBuf {
    let state = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stuck-disk").join(test);
    let _ = fs::remove_dir_all(&state);
    state
}

/// Starts a journal, and returns its folder too.
fn create(journals: &Journals, state: &Path, text: &str) -> (Journal, PathBuf) {
    let folders = || fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    let_write(journals);
    let known: Vec<_> = folders().collect();
    let journal = journals.create(document(text.into()));
    let_write(journals);
    let folder = folders().find(|folder| !known.contains(folder)).unwrap();
    (journal, folder)
}

// A child can briefly inherit the last reader of a pipe and let a write succeed after the reader has closed it.
static STARTING_PROGRAM: Mutex<()> = Mutex::new(());

fn make_pipe(path: &Path) {
    let _starting = STARTING_PROGRAM.lock().unwrap();
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

/// Reads a pipe until the writer closes it, but not more than `most` bytes.
fn read(pipe: PathBuf, most: u64) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        File::open(pipe).unwrap().take(most).read_to_end(&mut bytes).unwrap();
        bytes
    })
}

#[track_caller]
fn wait_until(is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(60), "it never happens");
        thread::sleep(Duration::from_millis(10));
    }
}

fn lock_of(folder: &Path) -> File {
    File::options().write(true).open(folder.join("lock")).unwrap()
}

fn typed(insert: &str) -> Change {
    let edits = vec![Edit { range: 0..0, insert: insert.into() }];
    Change { before: 0, after: 1, edits, removed: vec![String::new()] }
}

/// Recovers what was let go, as another window does.
fn recover(state: &Path) -> Vec<Document<u64>> {
    for folder in fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path()) {
        // `let_write` has locked it for a moment too, and a program that another test starts just then can hold on to that.
        if folder.is_dir() {
            let lock = lock_of(&folder);
            lock.lock().unwrap();
            lock.unlock().unwrap();
        }
    }
    let recovery = Journals::new(state).recover("/project").unwrap();
    assert_eq!(recovery.damaged, Vec::<PathBuf>::new());
    recovery.documents.into_iter().map(|(document, _)| document).collect()
}

/// One journal waits for a pipe. What is typed in the others then waits too.
#[test]
fn a_stuck_disk_keeps_nobody_waiting_and_gets_everything_later() {
    let state = state("later");
    let journals = Journals::new(&state);
    let (mut journal, _) = create(&journals, &state, "");
    let (mut other, other_folder) = create(&journals, &state, "other");
    let pipe = other_folder.join("1");
    make_pipe(&pipe);
    let begin = Instant::now();
    other.replace(document("other".into()));
    let mut buffer = Buffer::new("").unwrap();
    let changes = (0..1000).filter_map(|step: u32| act(&mut buffer, step as u8, (step / 7) as u8));
    changes.for_each(|change| assert!(journal.append(&change)));
    wait_until(|| journal.error().is_some());
    assert!(
        begin.elapsed() >= Duration::from_secs(1),
        "a disk that is slow for a moment is nothing to tell the user about"
    );
    assert_eq!(journal.error().unwrap(), "the disk takes too long");
    assert!(!journal.must_restart(), "it only has to wait, and another copy would wait too");

    read(pipe, u64::MAX);
    other.delete();
    let_write(&journals);
    assert_eq!(journal.error(), None);
    drop(journal);
    let_write(&journals);
    assert_eq!(recover(&state), [document(buffer.text())]);
}

#[test]
fn text_that_waits_has_a_limit_and_nothing_follows_a_gap() {
    let state = state("limit");
    let journals = Journals::new(&state);
    let (mut journal, folder) = create(&journals, &state, "kept");
    let (mut other, other_folder) = create(&journals, &state, "");
    make_pipe(&other_folder.join("1"));
    other.replace(document(String::new())); // The disk is stuck from here on, so nothing gets away while this counts.
    let whole = document("x".repeat(MAX_BYTES));
    let large = "y".repeat(MAX_BYTES / 4);
    let edits = vec![Edit { range: 0..large.len(), insert: "also ".into() }];
    assert!(journal.append(&typed(&large)));
    assert!(journal.append(&Change { before: 1, after: 2, edits, removed: vec![large] }));
    for _ in 0..3 {
        assert!(journal.append(&typed("x")));
        other.replace(whole.clone());
        assert!(other.append(&typed("")));
    }
    // There is no room for another whole text, but still for letters. All that comes has to fit, not only what is there already.
    other.replace(whole);
    assert!(!other.append(&typed("wrong ")));
    assert!(journal.append(&typed("x")));
    assert!(!journal.append(&typed(&"too much ".repeat(MAX_BYTES / 18))));
    for journal in [&journal, &other] {
        assert_eq!(journal.error().unwrap(), "the disk takes too long");
        assert!(!journal.must_restart(), "what waits is written first");
    }
    let reader = read(other_folder.join("1"), u64::MAX);
    wait_until(|| reader.is_finished());
    let_write(&journals);
    assert!(journal.must_restart() && other.must_restart());
    assert!(!journal.append(&typed("wrong ")), "there is room again, but a change is missing");

    // The whole text cannot be written. So the next change must not follow the gap.
    fs::create_dir(folder.join("1")).unwrap();
    journal.replace(document("newer".into()));
    journal.append(&typed("wrong "));
    other.replace(document("newer".into()));
    assert!(other.append(&typed("even ")));
    let_write(&journals);
    assert!(journal.must_restart());
    assert_eq!(other.error(), None);
    fs::remove_dir(folder.join("1")).unwrap();
    other.delete();
    drop(journal);
    let_write(&journals);
    assert_eq!(recover(&state), [document("xxxxalso kept".into())]);
}

#[test]
fn finishing_writes_everything_and_lets_go() {
    let state = state("finish");
    let journals = Journals::new(&state);
    let (mut journal, _) = create(&journals, &state, "text");
    journal.append(&typed("last "));
    assert!(journals.finish(Duration::from_secs(60)));
    // The window may forget its documents only later.
    journal.append(&typed("ignored "));
    journal.delete();
    let_write(&journals);
    assert_eq!(recover(&state), [document("last text".into())]);
}

/// A program that is being started has all our open files for a moment, and so the locks too. The interface starts backends.
#[test]
fn starting_a_program_does_not_keep_a_journal_locked() {
    let state = state("starting");
    let is_done = AtomicBool::new(false);
    let locked = thread::scope(|scope| {
        scope.spawn(|| {
            while !is_done.load(Ordering::Relaxed) {
                let _starting = STARTING_PROGRAM.lock().unwrap();
                Command::new("true").status().unwrap();
            }
        });
        let still_locked = |_: &i32| {
            let journals = Journals::new(&state);
            let _journal = journals.create(document("text".into()));
            assert!(journals.finish(Duration::from_secs(60)));
            let folder = fs::read_dir(state.join("journals")).unwrap().next().unwrap().unwrap().path();
            let is_locked = lock_of(&folder).try_lock().is_err();
            fs::remove_dir_all(folder).unwrap();
            is_locked
        };
        let locked = (0..300).filter(still_locked).count();
        is_done.store(true, Ordering::Relaxed);
        locked
    });
    assert_eq!(locked, 0);
}

#[test]
fn finishing_does_not_wait_for_ever_and_the_journal_stays_locked_until_all_is_written() {
    let state = state("impatient");
    let journals = Journals::new(&state);
    let (mut journal, folder) = create(&journals, &state, "old");
    make_pipe(&folder.join("1"));
    journal.replace(document("new".into()));
    journal.append(&typed("very "));
    assert!(!journals.finish(Duration::from_millis(50)));
    assert!(lock_of(&folder).try_lock().is_err(), "it is still being written");

    let reader = read(folder.join("1"), u64::MAX);
    assert!(journals.finish(Duration::from_secs(60)));
    let bytes = reader.join().unwrap();
    fs::remove_file(folder.join("1")).unwrap();
    fs::write(folder.join("1"), bytes).unwrap();
    assert_eq!(recover(&state), [document("very new".into())]);
}

#[derive(Clone, Debug)]
enum Step {
    Act(u8, u8),
    Replace,
    /// As the interface does every two seconds.
    Look,
    /// The next whole text goes to a disk that is stuck, and that breaks after so many bytes.
    GetStuck(u64),
    /// The disk goes on.
    GoOn,
    /// Until this comes again, a new file cannot be made.
    Refuse,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        10 => (any::<u8>(), any::<u8>()).prop_map(|(action, detail)| Step::Act(action, detail)),
        2 => Just(Step::Replace),
        2 => Just(Step::Look),
        1 => prop_oneof![0..3000_u64, Just(u64::MAX)].prop_map(Step::GetStuck),
        1 => Just(Step::GoOn),
        1 => Just(Step::Refuse),
    ]
}

/// Where the next file of a journal will be. The writer must have nothing left to do.
fn next_file(folder: &Path) -> PathBuf {
    let files = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).filter(|path| !path.is_dir());
    let newest = files.filter_map(|path| path.file_name()?.to_str()?.parse::<u64>().ok()).max().unwrap();
    folder.join((newest + 1).to_string())
}

proptest! {
    // These are few, because a pipe is often closed only when the next sync has been tried.
    #![proptest_config(ProptestConfig { cases: 40, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn no_order_of_events_brings_back_a_text_that_was_never_there(steps in prop::collection::vec(step(), 1..100)) {
        let state = state("random");
        let journals = Journals::new(&state);
        let (mut journal, folder) = create(&journals, &state, "");
        let mut buffer = Buffer::new("").unwrap();
        let mut texts = vec![String::new()];
        // The pipe that nobody reads yet, and how much of it the disk will get.
        let mut stuck: Option<(PathBuf, u64)> = None;
        let mut readers = BTreeMap::new();
        for step in steps {
            match step {
                Step::Act(action, detail) => {
                    if let Some(change) = act(&mut buffer, action, detail) {
                        journal.append(&change);
                        texts.push(buffer.text());
                    }
                }
                Step::Replace => journal.replace(document(buffer.text())),
                Step::Look => {
                    if journal.must_restart() {
                        journal.replace(document(buffer.text()));
                    }
                }
                Step::GoOn => {
                    if let Some((pipe, most)) = stuck.take() {
                        readers.insert(pipe.clone(), read(pipe, most));
                    }
                }
                Step::GetStuck(_) | Step::Refuse if stuck.is_some() => {} // Nobody knows yet which file is the next.
                Step::GetStuck(most) => {
                    let_write(&journals);
                    let next = next_file(&folder);
                    if !next.exists() {
                        make_pipe(&next);
                        journal.replace(document(buffer.text()));
                        stuck = Some((next, most));
                    }
                }
                Step::Refuse => {
                    let_write(&journals);
                    let next = next_file(&folder);
                    if fs::remove_dir(&next).is_err() {
                        fs::create_dir(&next).unwrap();
                    }
                }
            }
        }
        readers.extend(stuck.map(|(pipe, most)| (pipe.clone(), read(pipe, most))));
        let_write(&journals);
        let is_well = journal.error().is_none() && readers.is_empty();
        assert!(journals.finish(Duration::from_secs(60)));

        // Now the disk has what was read from the pipes. One that broke at once was deleted, and there can be a file in its place.
        for (pipe, reader) in readers {
            let bytes = reader.join().unwrap();
            if fs::symlink_metadata(&pipe).is_ok_and(|found| found.file_type().is_fifo()) {
                fs::remove_file(&pipe).unwrap();
                fs::write(pipe, bytes).unwrap();
            }
        }
        let _ = fs::remove_dir(next_file(&folder));
        let found = recover(&state).remove(0).text;
        prop_assert!(texts.contains(&found), "{found:?} was never on the screen");
        prop_assert!(!is_well || Some(&found) == texts.last(), "{found:?} is not the last text, and nobody was told");
    }
}

/// A write fails, the disk works again, and the next change must not follow the one that is missing.
#[test]
fn nothing_follows_an_edit_that_could_not_be_written_even_if_the_disk_works_again() {
    let state = state("broken");
    let journals = Journals::new(&state);
    let (mut journal, folder) = create(&journals, &state, "old");
    thread::sleep(Duration::from_millis(1500)); // The sync thread is idle now, so the next sync is a second away.
    let pipe = folder.join("1");
    make_pipe(&pipe);
    let start = document("new".into());
    let first_line = serde_json::to_vec(&start).unwrap().len() as u64 + 1;
    let no_child = STARTING_PROGRAM.lock().unwrap();
    let reader = read(pipe.clone(), first_line);
    journal.replace(start);
    reader.join().unwrap(); // The disk took the whole text and broke.
    drop(no_child);
    journal.append(&typed("lost "));
    let_write(&journals);
    assert!(journal.must_restart(), "{:?}", journal.error());
    // The disk works again.
    let again = read(pipe.clone(), u64::MAX);
    let hold = File::options().write(true).open(&pipe).unwrap();
    journal.append(&typed("wrong "));
    let_write(&journals);
    drop(hold);
    drop(journal); // No look at the journals after this: recovery would read the pipe.
    assert_eq!(String::from_utf8(again.join().unwrap()).unwrap(), "", "a change followed one that was lost");
}
