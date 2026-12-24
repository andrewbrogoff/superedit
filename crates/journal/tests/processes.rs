//! Journals of a real process that dies while the user types, of one whose disk is full, and of one that must not use much memory.
//!
//! Each test starts the test program again, for one test alone, to be that process.

mod session;

use journal::Journals;
use session::{act, document};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};
use text::Buffer;

/// Tells the started process where its state folder is, and that it is not the test itself.
const STATE: &str = "SUPEREDIT_TEST_STATE";

fn empty_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    folder
}

/// The step that the user takes at some moment. It looks random, but it is the same in both processes.
fn step(buffer: &mut Buffer, number: u32) -> Option<text::Change> {
    let [action, detail, ..] = number.wrapping_mul(0x9E37_79B9).to_be_bytes();
    act(buffer, action, detail)
}

/// Types until it is killed, and says after each step that the edit was accepted.
fn type_forever(state: &Path) {
    let journals = Journals::new(state).unwrap();
    let mut buffer = Buffer::new("").unwrap();
    let mut journal = journals.create(&document(buffer.text())).unwrap();
    for number in 0..u32::MAX {
        if let Some(change) = step(&mut buffer, number) {
            journal.append(&change).unwrap();
        }
        println!("\naccepted {number}");
        if number % 20 == 19 {
            // As after a save that newer edits have overtaken.
            journal.replace(&document(buffer.text())).unwrap();
        }
    }
}

#[test]
fn a_killed_process_loses_no_accepted_edit() {
    if let Some(state) = env::var_os(STATE) {
        return type_forever(Path::new(&state));
    }
    for steps_before_kill in [0, 1, 10, 19, 20, 100, 500, 1000] {
        let state = empty_folder("killed");
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "a_killed_process_loses_no_accepted_edit", "--nocapture"])
            .env(STATE, &state)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut accepted = lines.filter_map(|line| line.unwrap().strip_prefix("accepted ")?.parse::<u32>().ok());
        let mut last = accepted.nth(steps_before_kill).expect("the process types until it is killed");

        let journals = Journals::new(&state).unwrap();
        let recovery = journals.recover::<u64>("/project").unwrap();
        assert!(recovery.documents.is_empty() && recovery.damaged.is_empty(), "the process still has it open");
        child.kill().unwrap();
        child.wait().unwrap();
        // It went on while we were busy.
        last = accepted.last().unwrap_or(last);

        let mut buffer = Buffer::new("").unwrap();
        for number in 0..=last {
            step(&mut buffer, number);
        }
        let accepted = buffer.text();
        step(&mut buffer, last + 1);
        let being_accepted = buffer.text();
        // Windows can take a moment to free the locks of a process that ended.
        fs::File::options().write(true).open(only_journal(&state).join("lock")).unwrap().lock().unwrap();
        let (recovered, _journal) = journals.recover::<u64>("/project").unwrap().documents.remove(0);
        assert!([accepted, being_accepted].contains(&recovered.text), "killed after step {last}");
    }
}

/// The folder of the only journal.
fn only_journal(state: &Path) -> PathBuf {
    fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.is_dir()).unwrap()
}

/// Returns when everything written so far was synced, and files that are no longer needed were deleted.
#[cfg(unix)]
fn wait_for_sync(journals: &Journals, state: &Path) {
    let known = only_journal(state);
    let mut journal = journals.create(&document(String::new())).unwrap();
    journal.replace(&document(String::new())).unwrap();
    let mut folders = fs::read_dir(state.join("journals")).unwrap().map(|entry| entry.unwrap().path());
    let replaced = folders.find(|path| *path != known).unwrap().join("0");
    while replaced.exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    journal.delete().unwrap();
}

/// The system refuses to let this process write files beyond a small size, much like a full disk.
#[cfg(unix)]
fn write_too_much(state: &Path) {
    let journals = Journals::new(state).unwrap();
    let huge = document("x".repeat(1 << 20));
    assert!(journals.create(&huge).is_err());
    assert_eq!(fs::read_dir(state.join("journals")).unwrap().count(), 0, "nothing useless may stay");

    let mut buffer = Buffer::new("").unwrap();
    let mut journal = journals.create(&document(String::new())).unwrap();
    let mut type_word = |journal: &mut journal::Journal| {
        let change = buffer.insert("word ", text::Group::New).unwrap();
        (journal.append(&change), buffer.text())
    };
    type_word(&mut journal).0.unwrap();
    // A failed replacement does not stop a journal that works.
    assert!(journal.replace(&huge).is_err());
    type_word(&mut journal).0.unwrap();
    wait_for_sync(&journals, state);
    let mut on_disk = String::new();
    let unsaved = loop {
        match type_word(&mut journal) {
            (Ok(()), text) => on_disk = text,
            (Err(_), text) => break text,
        }
    };
    assert!(on_disk.len() > "word ".len());

    // The user was told once. The journal must not go on after a gap, not even with a change that would fit.
    let file = only_journal(state).join("0");
    let size = fs::metadata(&file).unwrap().len();
    type_word(&mut journal).0.unwrap();
    assert!(journal.replace(&huge).is_err());
    type_word(&mut journal).0.unwrap();
    assert_eq!(fs::metadata(&file).unwrap().len(), size);
    drop(journal);
    let mut recovery = journals.recover::<u64>("/project").unwrap();
    assert!(recovery.damaged.is_empty());
    let (recovered, mut journal) = recovery.documents.remove(0);
    assert_eq!(recovered.text, on_disk);

    // A complete new journal makes it work again.
    while type_word(&mut journal).0.is_ok() {}
    journal.replace(&document(unsaved.clone())).unwrap();
    journal.append(&Buffer::new(&unsaved).unwrap().insert("again ", text::Group::New).unwrap()).unwrap();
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
    let journals = Journals::new(state).unwrap();
    let mut journal = journals.create(&document("text".into())).unwrap();
    let huge = "x".repeat(2 << 20);
    let change = |range, insert: &str, removed: &str| text::Change {
        before: 0,
        after: 1,
        edits: vec![text::Edit { range, insert: insert.into() }],
        removed: vec![removed.into()],
    };
    journal.append(&change(0..0, "kept ", "")).unwrap();
    for _ in 0..25 {
        journal.append(&change(0..0, &huge, "")).unwrap();
        journal.append(&change(0..huge.len(), "", &huge)).unwrap();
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
