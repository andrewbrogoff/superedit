//! Reading and saving files, through the same messages the interface sends.

mod support;

use proptest::prelude::*;
use protocol::{Entry, Failure, Request, Response};
use std::fs;
use std::path::Path;
use support::{Interface, empty_folder, names_in, save_request, saved, stamp, text_of};

fn read(interface: &mut Interface, path: &Path) -> Result<Response, Failure> {
    interface.ask(Request::ReadFile { path: text_of(path) })
}

fn is_failure_about(answer: &Result<Response, Failure>, words: &str) -> bool {
    matches!(answer, Err(Failure::Failed(reason) | Failure::Unsupported(reason)) if reason.contains(words))
}

/// One step in the life of a file that both the user and another program change.
#[derive(Clone, Debug)]
enum Step {
    OtherProgramWrites(String),
    OtherProgramDeletes,
    Save { text: String, expected: Expected },
    RepeatLastSave,
}

#[derive(Clone, Copy, Debug)]
enum Expected {
    WhatIsThere,
    Nothing,
    SomethingElse,
}

fn any_step() -> impl Strategy<Value = Step> {
    // Few different texts, so that the disk often already holds the text to save.
    let text = || prop::sample::select(vec!["", "a", "b\r\n", "é\n"]).prop_map(String::from);
    let expected = prop::sample::select(vec![Expected::WhatIsThere, Expected::Nothing, Expected::SomethingElse]);
    prop_oneof![
        2 => text().prop_map(Step::OtherProgramWrites),
        1 => Just(Step::OtherProgramDeletes),
        4 => (text(), expected).prop_map(|(text, expected)| Step::Save { text, expected }),
        2 => Just(Step::RepeatLastSave),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    /// A save never overwrites something the interface has not seen, and saying it twice changes nothing.
    #[test]
    fn a_save_writes_only_over_the_expected_content(steps in prop::collection::vec(any_step(), 1..12)) {
        let folder = empty_folder("save-model");
        let file = folder.join("file.txt");
        let (mut interface, end) = Interface::with_backend();
        let mut disk: Option<String> = None;
        let mut last_save = None;

        for step in steps {
            let (text, expected) = match step {
                Step::OtherProgramWrites(text) => {
                    fs::write(&file, &text).unwrap();
                    disk = Some(text);
                    continue;
                }
                Step::OtherProgramDeletes => {
                    let _ = fs::remove_file(&file);
                    disk = None;
                    continue;
                }
                Step::Save { text, expected } => {
                    let expected = match expected {
                        Expected::WhatIsThere => disk.as_deref().map(stamp),
                        Expected::Nothing => None,
                        Expected::SomethingElse => Some(stamp("something else")),
                    };
                    (text, expected)
                }
                Step::RepeatLastSave => match last_save.clone() {
                    Some(save) => save,
                    None => continue,
                },
            };
            let allowed = disk.as_ref() == Some(&text) || disk.as_deref().map(stamp) == expected;
            let answer = interface.save(&file, &text, expected);
            if allowed {
                prop_assert_eq!(answer, saved(&text));
                disk = Some(text.clone());
            } else {
                prop_assert_eq!(answer, Err(Failure::Conflict));
            }
            prop_assert_eq!(fs::read_to_string(&file).ok(), disk.clone());
            prop_assert!(names_in(&folder).len() <= 1, "left behind: {:?}", names_in(&folder));
            last_save = Some((text, expected));
        }
        interface.end(end);
    }
}

#[test]
fn a_file_is_read_with_the_stamp_that_a_save_needs() {
    let file = empty_folder("read").join("file.txt");
    let text = "\u{feff}one\r\ntwo\rthree\n😀";
    fs::write(&file, text).unwrap();
    let (mut interface, _end) = Interface::with_backend();
    assert_eq!(read(&mut interface, &file), Ok(Response::File { text: text.into(), stamp: stamp(text) }));
}

#[test]
fn the_size_limit_is_the_same_for_reading_and_saving() {
    let file = empty_folder("size").join("file.txt");
    let largest = "x".repeat(text::MAX_BYTES);
    let too_large = "x".repeat(text::MAX_BYTES + 1);
    let (mut interface, _end) = Interface::with_backend();

    assert!(interface.save(&file, &largest, None) == saved(&largest));
    assert!(read(&mut interface, &file) == Ok(Response::File { text: largest.clone(), stamp: stamp(&largest) }));

    assert_eq!(interface.save(&file, &too_large, Some(stamp(&largest))), Err(Failure::TooLarge));
    assert!(fs::read_to_string(&file).unwrap() == largest);
    fs::write(&file, &too_large).unwrap();
    assert_eq!(read(&mut interface, &file), Err(Failure::TooLarge));
    // Another program made the file larger than we can open. That is a change like any other, and must not be overwritten.
    assert_eq!(interface.save(&file, "small", Some(stamp(&largest))), Err(Failure::Conflict));
}

#[test]
fn a_file_that_is_not_text_is_refused_with_a_reason() {
    let folder = empty_folder("not-text");
    fs::write(folder.join("image"), b"\x89PNG").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    let answer = read(&mut interface, &folder.join("image"));
    assert!(is_failure_about(&answer, "UTF-8"), "{answer:?}");
    let answer = read(&mut interface, &folder);
    assert!(is_failure_about(&answer, "not a normal file"), "{answer:?}");
    let answer = interface.save(&folder, "text", None);
    assert!(is_failure_about(&answer, "not a normal file"), "{answer:?}");
}

#[test]
fn a_folder_lists_folders_first_and_then_files() {
    let folder = empty_folder("list");
    for name in ["b", "d"] {
        fs::create_dir(folder.join(name)).unwrap();
    }
    for name in ["a", "c", ".hidden"] {
        fs::write(folder.join(name), "").unwrap();
    }
    let (mut interface, _end) = Interface::with_backend();
    let entry = |name: &str, is_dir| Entry { name: name.into(), is_dir };
    let expected = [entry("b", true), entry("d", true), entry(".hidden", false), entry("a", false), entry("c", false)];
    assert_eq!(interface.ask(Request::ReadDir { path: text_of(&folder) }), Ok(Response::Entries(expected.into())));

    let missing = text_of(&folder.join("missing"));
    let answer = interface.ask(Request::ReadDir { path: missing.clone() });
    assert!(is_failure_about(&answer, &missing), "{answer:?}");
}

#[test]
fn a_read_only_file_is_not_overwritten() {
    let folder = empty_folder("read-only");
    let file = folder.join("file.txt");
    fs::write(&file, "old").unwrap();
    let writable = fs::metadata(&file).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();

    let (mut interface, _end) = Interface::with_backend();
    let answer = interface.save(&file, "new", Some(stamp("old")));
    let same_text = interface.save(&file, "old", Some(stamp("old")));
    // Before any check can fail, so that the folder can be deleted on Windows.
    fs::set_permissions(&file, writable).unwrap();

    assert!(is_failure_about(&answer, "file.txt"), "{answer:?}");
    assert_eq!((fs::read_to_string(&file).unwrap(), names_in(&folder)), ("old".into(), vec!["file.txt".into()]));
    assert_eq!(same_text, saved("old"), "there was nothing to write");
}

#[test]
fn a_save_into_a_missing_folder_fails_and_creates_nothing() {
    let folder = empty_folder("missing-folder");
    let (mut interface, _end) = Interface::with_backend();
    let answer = interface.save(&folder.join("missing/file.txt"), "text", None);
    assert!(is_failure_about(&answer, "file.txt"), "{answer:?}");
    assert!(names_in(&folder).is_empty());
}

#[test]
fn a_file_with_the_longest_possible_name_can_be_saved() {
    let file = empty_folder("long").join("n".repeat(255));
    let (mut interface, _end) = Interface::with_backend();
    assert_eq!(interface.save(&file, "text", None), saved("text"));
}

/// A killed save leaves its temporary file behind, and another superedit may be using one at this moment.
#[test]
fn a_save_works_beside_temporary_files_of_others_and_leaves_them_alone() {
    let folder = empty_folder("temporary-files");
    let file = folder.join("a.txt");
    fs::write(&file, "old").unwrap();
    let others = [".a.txt.superedit-0", ".a.txt.superedit-1"].map(|name| folder.join(name));
    for other in &others {
        fs::write(other, "not ours").unwrap();
    }
    let (mut interface, _end) = Interface::with_backend();
    assert_eq!(interface.save(&file, "new", None), Err(Failure::Conflict));
    assert_eq!(interface.save(&file, "new", Some(stamp("old"))), saved("new"));
    assert_eq!(names_in(&folder).len(), 3, "{:?}", names_in(&folder));
    for other in &others {
        assert_eq!(fs::read_to_string(other).unwrap(), "not ours");
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
    use std::process::Command;

    #[test]
    fn saving_through_links_changes_the_file_and_keeps_the_links() {
        let folder = empty_folder("links");
        fs::create_dir(folder.join("real")).unwrap();
        fs::write(folder.join("real/file.txt"), "old").unwrap();
        symlink("real", folder.join("linked-folder")).unwrap();
        symlink("linked-folder/file.txt", folder.join("link")).unwrap();
        let (mut interface, _end) = Interface::with_backend();

        assert_eq!(interface.save(&folder.join("link"), "new", Some(stamp("old"))), saved("new"));
        assert_eq!(fs::read_to_string(folder.join("real/file.txt")).unwrap(), "new");
        assert!(folder.join("link").is_symlink() && folder.join("linked-folder").is_symlink());

        assert_eq!(interface.save(&folder.join("linked-folder/more.txt"), "more", None), saved("more"));
        assert_eq!(names_in(&folder.join("real")), ["file.txt", "more.txt"]);

        let entry = |name: &str, is_dir| Entry { name: name.into(), is_dir };
        let expected = [entry("linked-folder", true), entry("real", true), entry("link", false)];
        assert_eq!(interface.ask(Request::ReadDir { path: text_of(&folder) }), Ok(Response::Entries(expected.into())));
    }

    #[test]
    fn a_link_to_a_missing_file_is_not_replaced() {
        let folder = empty_folder("broken-link");
        symlink("missing", folder.join("link")).unwrap();
        let (mut interface, _end) = Interface::with_backend();
        let answer = interface.save(&folder.join("link"), "text", None);
        assert!(is_failure_about(&answer, "link"), "{answer:?}");
        assert!(folder.join("link").is_symlink());
    }

    #[test]
    fn a_script_stays_executable_and_a_secret_stays_private() {
        let folder = empty_folder("permissions");
        let (mut interface, _end) = Interface::with_backend();
        for mode in [0o755, 0o600] {
            let file = folder.join(format!("{mode:o}"));
            fs::write(&file, "old").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(interface.save(&file, "new", Some(stamp("old"))), saved("new"));
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, mode);
        }
    }

    #[test]
    fn a_file_shared_with_a_group_stays_shared_with_that_group() {
        let file = empty_folder("group").join("file.txt");
        fs::write(&file, "old").unwrap();
        let usual_group = fs::metadata(&file).unwrap().gid();
        let groups = Command::new("id").arg("-G").output().unwrap().stdout;
        let groups = String::from_utf8(groups).unwrap();
        // Someone in one group only has no other group to share with.
        let Some(group) = groups.split_whitespace().map(|id| id.parse().unwrap()).find(|id| *id != usual_group) else {
            return;
        };
        chown(&file, None, Some(group)).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

        let (mut interface, _end) = Interface::with_backend();
        assert_eq!(interface.save(&file, "new", Some(stamp("old"))), saved("new"));
        let found = fs::metadata(&file).unwrap();
        assert_eq!((found.gid(), found.mode() & 0o777), (group, 0o640));
    }

    /// The program that keeps us from replacing a file is often the one that is writing to it.
    #[test]
    fn a_change_made_while_the_file_cannot_be_replaced_is_not_lost() {
        let folder = empty_folder("blocked");
        let file = folder.join("file.txt");
        let ours = "x".repeat(1 << 20);
        let block = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
        let (mut interface, _end) = Interface::with_backend();
        loop {
            fs::write(&file, "old").unwrap();
            let id = interface.request(save_request(&file, &ours, Some(stamp("old"))));
            // The temporary file shows that the save is under way.
            while names_in(&folder).len() < 2 && fs::metadata(&file).unwrap().len() == 3 {}
            block(0o555);
            // If it is still there, the save has yet to replace the file, and now it cannot.
            let is_blocked = names_in(&folder).len() == 2;
            if is_blocked {
                // Time for a few tries to fail. A slow machine may get to none, which hides a mistake but fails no test.
                std::thread::sleep(std::time::Duration::from_millis(300));
                fs::write(&file, "theirs").unwrap();
            }
            block(0o755);
            let answer = interface.answer(id);
            if is_blocked {
                // On a very slow machine the save may have given up already. That is right too.
                assert!(matches!(answer, Err(Failure::Conflict | Failure::Failed(_))), "their text was overwritten");
                assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
                return;
            }
        }
    }

    #[test]
    fn a_folder_that_takes_no_new_files_is_an_error() {
        let folder = empty_folder("no-new-files");
        let file = folder.join("file.txt");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        let (mut interface, _end) = Interface::with_backend();
        let answer = interface.save(&file, "new", Some(stamp("old")));
        // Or `cargo clean` could not delete it.
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(answer, Err(Failure::Failed(_))), "{answer:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
    }

    /// Opening a pipe waits until another program opens its other end, which would block every later save.
    #[test]
    fn a_pipe_in_the_project_does_not_block_the_backend() {
        let pipe = empty_folder("pipe").join("pipe");
        assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        let (mut interface, _end) = Interface::with_backend();
        for answer in [read(&mut interface, &pipe), interface.save(&pipe, "text", None)] {
            assert!(is_failure_about(&answer, "not a normal file"), "{answer:?}");
        }
    }
}

/// Other systems do not allow such a name in the first place.
#[cfg(target_os = "linux")]
#[test]
fn a_file_whose_name_is_not_unicode_is_shown_and_opening_it_explains_why_not() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let folder = empty_folder("not-unicode");
    fs::write(folder.join(OsStr::from_bytes(b"caf\xe9.txt")), "").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    let name = "caf\u{fffd}.txt".to_string();
    let entries = vec![Entry { name: name.clone(), is_dir: false }];
    assert_eq!(interface.ask(Request::ReadDir { path: text_of(&folder) }), Ok(Response::Entries(entries)));
    let answer = read(&mut interface, &folder.join(name));
    assert!(is_failure_about(&answer, "not valid Unicode"), "{answer:?}");
}

/// Python, for one, opens files in a way that stops others from replacing them.
#[cfg(windows)]
#[test]
fn a_save_waits_for_a_program_that_has_the_file_open_for_a_moment() {
    use std::os::windows::fs::OpenOptionsExt;
    let file = empty_folder("open-elsewhere").join("file.txt");
    fs::write(&file, "old").unwrap();
    // 1 and 2 let others read and write. Leaving out 4 means that nobody may delete or replace the file.
    let other_program = fs::OpenOptions::new().read(true).share_mode(1 | 2).open(&file).unwrap();
    let (mut interface, _end) = Interface::with_backend();
    let id = interface.request(save_request(&file, "new", Some(stamp("old"))));
    // Our temporary file appears when the save is under way.
    let start = std::time::Instant::now();
    while names_in(file.parent().unwrap()).len() < 2 {
        assert!(start.elapsed() < support::PATIENCE);
    }
    drop(other_program);
    assert_eq!(interface.answer(id), saved("new"));
}
