//! Journals of a real process that dies while the user types, of one whose disk is full, and of one that must not use much memory.
//!
//! Each test starts the test program again, for one test alone, to be that process.

mod session;

use journal::Journals;
use session::{act, document, let_write};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, fs, thread};
use text::Buffer;

/// Tells the started process where its state folder is, and that it is not the test itself.
const STATE: &str = "SUPEREDIT_TEST_STATE";

fn empty_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    folder
}

/// How long after an edit it must be safe from a crash, while the disk works. The machines in CI are shared.
fn promise() -> Duration {
    Duration::from_millis(if env::var_os("CI").is_some() { 100 } else { 50 })
}

/// The step that the user takes at some moment. It looks random, but it is the same in both processes.
fn step(buffer: &mut Buffer, number: usize) -> Option<text::Change> {
    let [action, detail, ..] = (number as u32).wrapping_mul(0x9E37_79B9).to_be_bytes();
    act(buffer, action, detail)
}

/// Types until it is killed. Says after each step when that was, and now and then that all steps so far must be safe.
fn type_forever(state: &Path) {
    let journals = Journals::new(state);
    let mut buffer = Buffer::new("").unwrap();
    let mut journal = journals.create(document(buffer.text()));
    for number in 0..usize::MAX {
        if let Some(change) = step(&mut buffer, number) {
            journal.append(&change);
        }
        println!("\ntyped {}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
        if number % 20 == 19 {
            // As after a save that newer edits have overtaken.
            journal.replace(document(buffer.text()));
        }
        if number % 50 == 49 {
            let_write(&journals);
            println!("\nwritten");
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// Lets a process type so many steps and kills it. Returns whether everything typed longer ago than [`promise`] came back.
fn kill_after(steps: usize) -> bool {
    let state = empty_folder("killed");
    let mut child = Command::new(env::current_exe().unwrap())
        .args(["--exact", "a_killed_process_loses_only_the_last_moment", "--nocapture"])
        .env(STATE, &state)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // When each step was, and how many of them are known to be safe.
    let (mut typed, mut written) = (Vec::new(), 0);
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map(Result::unwrap);
    let mut note = |line: String, typed: &mut Vec<Duration>| {
        if let Some(time) = line.strip_prefix("typed ") {
            typed.push(Duration::from_nanos(time.parse().unwrap()));
        } else if line == "written" {
            written = typed.len();
        }
    };
    while typed.len() < steps {
        note(lines.next().expect("the process types until it is killed"), &mut typed);
    }
    let killed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    lines.for_each(|line| note(line, &mut typed));

    let mut buffer = Buffer::new("").unwrap();
    let mut texts = vec![buffer.text()];
    // The last step was perhaps not said any more.
    for number in 0..=typed.len() {
        step(&mut buffer, number);
        texts.push(buffer.text());
    }
    // Windows can take a moment to free the locks of a process that ended.
    for folder in fs::read_dir(state.join("journals")).into_iter().flatten() {
        if let Ok(lock) = fs::File::options().write(true).open(folder.unwrap().path().join("lock")) {
            lock.lock().unwrap();
            lock.unlock().unwrap();
        }
    }
    // A process that is killed very early has written nothing yet.
    let recovered = Journals::new(&state).recover::<u64>("/project").unwrap().documents.pop();
    let safe = recovered.map_or(0, |(document, _)| {
        let last = texts.iter().rposition(|text| *text == document.text);
        last.unwrap_or_else(|| panic!("{:?} was never on the screen", document.text))
    });
    assert!(safe >= written, "{written} steps were written, and only {safe} came back");
    let promised = typed.iter().filter(|time| **time + promise() < killed).count();
    println!("killed after {} steps: {promised} were promised, and {safe} came back", typed.len());
    safe >= promised
}

/// The promise is for a disk that works. Now and then a busy one is stuck for longer, so the best of three counts.
#[test]
fn a_killed_process_loses_only_the_last_moment() {
    if let Some(state) = env::var_os(STATE) {
        return type_forever(Path::new(&state));
    }
    for steps in [30, 70, 200, 500, 1000] {
        assert!(
            (0..3).any(|_| kill_after(steps)),
            "after {steps} steps, text was lost that was older than {:?}",
            promise()
        );
    }
}

/// The folder of the only journal.
#[cfg(unix)]
fn only_journal(state: &Path) -> PathBuf {
    fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.is_dir()).unwrap()
}

/// Returns when everything written so far was synced, and files that are no longer needed were deleted.
#[cfg(unix)]
fn wait_for_sync(journals: &Journals, state: &Path) {
    let known = only_journal(state);
    let mut journal = journals.create(document(String::new()));
    journal.replace(document(String::new()));
    let_write(journals);
    let mut folders = fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    let replaced = folders.find(|path| *path != known).unwrap().join("0");
    while replaced.exists() {
        thread::sleep(Duration::from_millis(20));
    }
    journal.delete();
}

/// The system refuses to let this process write files beyond a small size, much like a full disk.
#[cfg(unix)]
fn write_too_much(state: &Path) {
    let journals = Journals::new(state);
    let huge = document("x".repeat(1 << 20));
    let refused = journals.create(huge.clone());
    let_write(&journals);
    assert!(refused.error().is_some() && refused.must_restart());
    let folders = fs::read_dir(state.join("journals")).unwrap().filter(|entry| entry.as_ref().unwrap().path().is_dir());
    assert_eq!(folders.count(), 0, "nothing useless may stay");
    drop(refused);

    let mut buffer = Buffer::new("").unwrap();
    let mut journal = journals.create(document(String::new()));
    let mut type_word = |journal: &mut journal::Journal| {
        journal.append(&buffer.insert("word ", text::Group::New).unwrap());
        let_write(&journals);
        buffer.text()
    };
    type_word(&mut journal);
    let size = |file: &str| fs::metadata(only_journal(state).join(file)).unwrap().len();
    let before = size("0");
    // A failed replacement does not stop a journal that works.
    journal.replace(huge.clone());
    let text = type_word(&mut journal);
    assert!(journal.error().is_some() && size("0") > before);
    journal.replace(document(text));
    let_write(&journals);
    assert_eq!(journal.error(), None);
    wait_for_sync(&journals, state);
    let mut on_disk = String::new();
    let unsaved = loop {
        let text = type_word(&mut journal);
        if journal.error().is_some() {
            break text;
        }
        on_disk = text;
    };
    assert!(on_disk.len() > "word ".len() && journal.must_restart());

    // Nothing fits any more, so this only shows that failing again does no harm. That nothing follows a gap when the disk works again
    // is tested in `stuck`.
    let full = size("1");
    type_word(&mut journal);
    journal.replace(huge);
    type_word(&mut journal);
    assert_eq!(size("1"), full);
    drop(journal);
    let mut recovery = journals.recover::<u64>("/project").unwrap();
    assert!(recovery.damaged.is_empty());
    let (recovered, mut journal) = recovery.documents.remove(0);
    assert_eq!(recovered.text, on_disk);

    // A complete new journal makes it work again.
    while journal.error().is_none() {
        type_word(&mut journal);
    }
    journal.replace(document(unsaved.clone()));
    journal.append(&Buffer::new(&unsaved).unwrap().insert("again ", text::Group::New).unwrap());
    let_write(&journals);
    assert_eq!(journal.error(), None);
    drop(journal);
    let recovery = journals.recover::<u64>("/project").unwrap();
    assert_eq!(recovery.documents[0].0.text, format!("again {unsaved}"));
}

#[cfg(unix)]
#[test]
fn an_edit_that_cannot_be_written_stops_the_journal_until_it_is_replaced() {
    if let Some(state) = env::var_os(STATE) {
        return write_too_much(Path::new(&state));
    }
    // Without the trap, the system would end the process instead of refusing to write.
    let output = Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 64; exec \"$0\" \"$@\""])
        .arg(env::current_exe().unwrap())
        .args(["--exact", "an_edit_that_cannot_be_written_stops_the_journal_until_it_is_replaced", "--nocapture"])
        .env(STATE, empty_folder("limited"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Recovers a small document into which the user pasted 2 MiB and took it back, 25 times.
#[cfg(target_os = "linux")]
fn recover_a_long_journal(state: &Path) {
    let journals = Journals::new(state);
    let mut journal = journals.create(document("text".into()));
    let huge = "x".repeat(2 << 20);
    let change = |range, insert: &str, removed: &str| text::Change {
        before: 0,
        after: 1,
        edits: vec![text::Edit { range, insert: insert.into() }],
        removed: vec![removed.into()],
    };
    journal.append(&change(0..0, "kept ", ""));
    for _ in 0..25 {
        journal.append(&change(0..0, &huge, ""));
        journal.append(&change(0..huge.len(), "", &huge));
        let_write(&journals); // Otherwise more would wait than there is room for.
    }
    drop(journal);
    assert_eq!(journals.recover::<u64>("/project").unwrap().documents[0].0.text, "kept text");
    println!("{}", fs::read_to_string("/proc/self/status").unwrap());
}

/// If it needed more memory than there is, the text could never be recovered.
#[cfg(target_os = "linux")]
#[test]
fn a_long_journal_does_not_need_as_much_memory_as_it_is_long() {
    if let Some(state) = env::var_os(STATE) {
        return recover_a_long_journal(Path::new(&state));
    }
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "a_long_journal_does_not_need_as_much_memory_as_it_is_long", "--nocapture"])
        .env(STATE, empty_folder("long"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    let most =
        said.lines().find_map(|line| line.strip_prefix("VmHWM:")?.trim().strip_suffix(" kB")?.parse::<u32>().ok());
    assert!(most.expect(&said) < 60 * 1024, "{most:?} kB for a journal of 100 MiB");
}
