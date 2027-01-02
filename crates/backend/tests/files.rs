//! Reading and saving files, through the same messages the interface sends.

mod support;

use proptest::prelude::*;
use protocol::{Entry, Failure, Request, Response, Stamp};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, thread};
use support::{Interface, empty_folder, names_in, save_request, saved, stamp, stamp_at, text_of};

fn read(interface: &mut Interface, path: &Path) -> Result<Response, Failure> {
    interface.ask(Request::ReadFile { path: text_of(path) })
}

fn is_failure_about(answer: &Result<Response, Failure>, words: &str) -> bool {
    matches!(answer, Err(Failure::Failed(reason) | Failure::Unsupported(reason)) if reason.contains(words))
}

/// Saves "b" over "a" in a file that is blocked for a moment, as a virus scanner on Windows does it.
///
/// `block` prepares the file, and `end_block` gets what that returned.
fn save_while_blocked<B>(file: &Path, block: impl Fn() -> B, end_block: impl Fn(B)) -> Result<Response, Failure> {
    let (mut interface, _end) = Interface::with_backend();
    // A save may give up after a second. If this machine is so slow that it did, the test starts again.
    for _ in 0..10 {
        fs::write(file, "a").unwrap();
        let expected = stamp_at(file, "a");
        let blocker = block();
        let start = Instant::now();
        let id = interface.request(save_request(file, "b", Some(expected)));
        // Time for a few tries to fail. A slow machine may get to none, which hides a mistake but fails no test.
        thread::sleep(Duration::from_millis(300));
        end_block(blocker);
        let answer = interface.answer(id);
        if !matches!(answer, Err(Failure::Failed(_))) || start.elapsed() < Duration::from_secs(1) {
            return answer;
        }
    }
    panic!("the save failed even after the block had ended");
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
    assert_eq!(
        read(&mut interface, &file),
        Ok(Response::File { text: text.into(), stamp: stamp(text), through_link: false })
    );
}

#[test]
fn the_size_limit_is_the_same_for_reading_and_saving() {
    let file = empty_folder("size").join("file.txt");
    let largest = "x".repeat(text::MAX_BYTES);
    let too_large = "x".repeat(text::MAX_BYTES + 1);
    let (mut interface, _end) = Interface::with_backend();

    assert!(interface.save(&file, &largest, None) == saved(&largest));
    assert!(
        read(&mut interface, &file)
            == Ok(Response::File { text: largest.clone(), stamp: stamp(&largest), through_link: false })
    );

    assert_eq!(interface.save(&file, &too_large, Some(stamp(&largest))), Err(Failure::TooLarge));
    assert!(fs::read_to_string(&file).unwrap() == largest);
    assert_eq!(interface.save(&file, "small", Some(stamp(&largest))), saved("small"));

    fs::write(&file, &too_large).unwrap();
    assert!(read(&mut interface, &file) == Ok(Response::Start { text: largest, stamp: stamp(&too_large) }));
    // Its stamp says nothing about what comes after the start, so not even the right one allows to replace it.
    let answer = interface.save(&file, "small", Some(stamp(&too_large)));
    assert!(is_failure_about(&answer, "has grown past the size"), "{answer:?}");
    assert!(fs::read_to_string(&file).unwrap() == too_large);
}

/// Wherever the limit falls, no character is cut in two, and nothing else is left out.
#[test]
fn the_start_of_a_large_file_ends_between_two_characters() {
    let file = empty_folder("start").join("file.txt");
    let (mut interface, _end) = Interface::with_backend();
    for character in ["x", "é", "€", "😀"] {
        for before in 0..character.len() {
            let text = "x".repeat(before) + &character.repeat(text::MAX_BYTES / character.len() + 1);
            fs::write(&file, &text).unwrap();
            let answer = read(&mut interface, &file);
            let Ok(Response::Start { text: start, stamp }) = answer else { panic!("{character} {before}") };
            assert!(text.starts_with(&start), "{character} {before}");
            assert_eq!(start.len(), before + (text::MAX_BYTES - before) / character.len() * character.len());
            assert_eq!(stamp, Stamp::of(&text.as_bytes()[..=text::MAX_BYTES]), "as the watcher tells it");
        }
    }
}

#[test]
fn a_file_that_is_not_text_is_refused_with_a_reason() {
    let folder = empty_folder("not-text");
    let (mut interface, _end) = Interface::with_backend();
    let large = |end: &[u8]| [&vec![b'x'; text::MAX_BYTES - end.len()], end, b"more"].concat();
    let [data, encoding] = ["looks like data", "not text in UTF-8"];
    let files: [(Vec<u8>, &str); 9] = [
        (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".into(), data),
        // An archive of short texts is valid in UTF-8.
        (b"name\0\0\0\0text".into(), data),
        (large(b"\0"), data),
        (b"\xff\xfea\0b\0".into(), encoding),
        (b"\xfe\xff\0a\0b".into(), encoding),
        (b"caf\xe9".into(), encoding), // Latin-1, and also the start of a longer character that never ends.
        (b"caf\xe9s".into(), encoding),
        (large(b"caf\xe9s"), encoding),
        (large(b"\xff"), encoding),
    ];
    for (bytes, reason) in files {
        fs::write(folder.join("file"), &bytes).unwrap();
        let answer = read(&mut interface, &folder.join("file"));
        let start = String::from_utf8_lossy(&bytes[..bytes.len().min(20)]).into_owned();
        assert!(is_failure_about(&answer, reason), "{start:?}");
    }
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

    assert!(is_failure_about(&answer, "you may not change it"), "{answer:?}");
    assert_eq!((fs::read_to_string(&file).unwrap(), names_in(&folder)), ("old".into(), vec!["file.txt".into()]));
    assert_eq!(same_text, saved("old"), "there was nothing to write");
}

#[test]
fn a_save_into_a_missing_folder_fails_and_creates_nothing() {
    let folder = empty_folder("missing-folder");
    let (mut interface, _end) = Interface::with_backend();
    let answer = interface.save(&folder.join("missing/file.txt"), "text", None);
    assert!(is_failure_about(&answer, "its folder is gone"), "{answer:?}");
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
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
    use std::process::Command;

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A restore must not publish or remove another file that takes its temporary name during the write.
    #[test]
    fn a_restore_refuses_a_replaced_temporary_file() {
        struct OnFirstRead<F> {
            before: Option<F>,
            content: &'static [u8],
        }

        impl<F: FnOnce()> Read for OnFirstRead<F> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if let Some(before) = self.before.take() {
                    before();
                }
                self.content.read(buffer)
            }
        }

        let root = empty_folder("restore-replaced-temporary");
        let target = root.join("restored");
        let temporary = root.join(protocol::temporary_save_name("restored", 0));
        let aside = root.join("original-temporary");
        let replace = || {
            assert!(temporary.is_file());
            fs::rename(&temporary, &aside).unwrap();
            File::create_new(&temporary).unwrap().write_all(b"replacement").unwrap();
        };
        let content = OnFirstRead { before: Some(replace), content: b"restored" };
        let error = backend::create_whole(&root, &target, content, backend::Rights::Private).unwrap_err();
        assert!(error.to_string().contains("temporary file was replaced"), "{error}");
        assert!(!target.exists());
        assert_eq!(fs::read(&temporary).unwrap(), b"replacement");
        assert_eq!(fs::read(&aside).unwrap(), b"restored");
    }

    #[test]
    fn renaming_reports_the_systems_refusal_and_leaves_no_empty_file() {
        let root = empty_folder("rename disk/permissions");
        let protected = root.join("protected");
        fs::create_dir(&protected).unwrap();
        let (mut backend, end) = Interface::with_backend();
        backend.open(&root, false);
        for (from, to) in [("a", "protected/b"), ("protected/a", "b")] {
            let from = root.join(from);
            let to = root.join(to);
            fs::write(&from, "original").unwrap();
            set_mode(&protected, 0o555);
            let reason = fs::rename(&from, &to).unwrap_err().to_string();
            let answer = backend.ask(Request::Move { from: text_of(&from), to: text_of(&to), open: vec![] });
            set_mode(&protected, 0o755);
            assert!(is_failure_about(&answer, &reason), "{answer:?}");
            assert!(!to.exists());
            assert_eq!(fs::read_to_string(from).unwrap(), "original");
        }
        backend.end(end);
    }

    #[test]
    fn saving_through_links_changes_the_file_and_keeps_the_links() {
        let folder = empty_folder("links");
        fs::create_dir(folder.join("real")).unwrap();
        fs::write(folder.join("real/file.txt"), "old").unwrap();
        symlink("real", folder.join("linked-folder")).unwrap();
        symlink("linked-folder/file.txt", folder.join("link")).unwrap();
        let (mut interface, _end) = Interface::with_backend();
        let mut save = |name: &str, text: &str, expected| match interface.save(&folder.join(name), text, expected) {
            Ok(Response::Saved { stamp, .. }) => Some(stamp),
            answer => panic!("{name} was not saved: {answer:?}"),
        };

        // The stamp that a save gives back is the one for the next save, as the stamp is that reading the file gives.
        let after = save("link", "new", Some(stamp_at(&folder.join("link"), "old")));
        save("link", "newer", after);
        assert_eq!(fs::read_to_string(folder.join("real/file.txt")).unwrap(), "newer");
        assert!(folder.join("link").is_symlink() && folder.join("linked-folder").is_symlink());

        let after = save("linked-folder/more.txt", "more", None);
        save("linked-folder/more.txt", "and more", after);
        assert_eq!(names_in(&folder.join("real")), ["file.txt", "more.txt"]);

        let entry = |name: &str, is_dir| Entry { name: name.into(), is_dir };
        let expected = [entry("linked-folder", true), entry("real", true), entry("link", false)];
        assert_eq!(interface.ask(Request::ReadDir { path: text_of(&folder) }), Ok(Response::Entries(expected.into())));
    }

    /// Another program can put a link where a file or its folder was. Whoever saves without knowing that has seen another file.
    #[test]
    fn a_save_is_refused_if_the_file_or_its_folder_became_a_link_even_to_an_equal_file() {
        let folder = empty_folder("became-a-link");
        for name in ["sub/file.txt", "elsewhere/file.txt", "other.txt"] {
            fs::create_dir_all(folder.join(name).parent().unwrap()).unwrap();
            fs::write(folder.join(name), "same").unwrap();
        }
        let (mut interface, _end) = Interface::with_backend();
        interface.open(&folder, true);
        let look = |interface: &mut Interface, file: &Path| match read(interface, file) {
            Ok(Response::File { stamp, through_link, .. }) => (stamp, through_link),
            answer => panic!("{answer:?}"),
        };
        let file = folder.join("sub/file.txt");
        assert_eq!(look(&mut interface, &file), (stamp("same"), false));

        fs::rename(folder.join("sub"), folder.join("old")).unwrap();
        symlink("elsewhere", folder.join("sub")).unwrap();
        let behind_folder = look(&mut interface, &file);
        let was_file = folder.join("old/file.txt");
        fs::remove_file(&was_file).unwrap();
        symlink("../other.txt", &was_file).unwrap();
        let behind_file = look(&mut interface, &was_file);
        assert!(behind_folder.1 && behind_file.1, "both are read through a link");
        // In a folder that was opened through a link, no link leads to the file from there.
        interface.open(&folder.join("sub"), true);
        assert!(!look(&mut interface, &file).1 && !look(&mut interface, &was_file).1, "nor to a file outside it");

        for (path, now) in [(&file, behind_folder.0), (&was_file, behind_file.0)] {
            assert_eq!(interface.save(path, "mine", Some(stamp("same"))), Err(Failure::Conflict));
            assert_eq!(fs::read_to_string(path).unwrap(), "same");
            // Who has read the file through the link may write it, as after "Save mine" in the window.
            assert!(matches!(interface.save(path, "mine", Some(now)), Ok(Response::Saved { .. })));
        }
        let texts = ["elsewhere/file.txt", "other.txt"].map(|name| fs::read_to_string(folder.join(name)).unwrap());
        assert_eq!(texts, ["mine", "mine"]);
    }

    #[test]
    fn a_link_to_a_missing_file_is_not_replaced() {
        let folder = empty_folder("broken-link");
        symlink("missing", folder.join("link")).unwrap();
        let (mut interface, _end) = Interface::with_backend();
        let answer = interface.save(&folder.join("link"), "text", None);
        assert!(is_failure_about(&answer, "it is a link to a file that is gone"), "{answer:?}");
        assert!(folder.join("link").is_symlink());
    }

    #[test]
    fn a_script_stays_executable_and_a_secret_stays_private() {
        let folder = empty_folder("permissions");
        let (mut interface, _end) = Interface::with_backend();
        for mode in [0o755, 0o600] {
            let file = folder.join(format!("{mode:o}"));
            fs::write(&file, "old").unwrap();
            set_mode(&file, mode);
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
        set_mode(&file, 0o640);

        let (mut interface, _end) = Interface::with_backend();
        assert_eq!(interface.save(&file, "new", Some(stamp("old"))), saved("new"));
        let found = fs::metadata(&file).unwrap();
        assert_eq!((found.gid(), found.mode() & 0o777), (group, 0o640));
    }

    /// Saves `file` while the folder it is in takes no new files, and changes something before that ends.
    ///
    /// The save may look at any moment, so a change that takes two steps can be seen half done.
    fn save_while_closed(file: &Path, change: impl Fn()) -> Result<Response, Failure> {
        let folder = file.parent().unwrap();
        let open_folder = |()| {
            change();
            set_mode(folder, 0o755);
        };
        save_while_blocked(file, || set_mode(folder, 0o555), open_folder)
    }

    /// The program that keeps us from replacing a file is often the one that is writing to it.
    #[test]
    fn a_text_written_while_the_file_is_blocked_is_not_lost() {
        let file = empty_folder("blocked").join("file.txt");
        fs::write(&file, "").unwrap();
        assert_eq!(save_while_closed(&file, || fs::write(&file, "theirs").unwrap()), Err(Failure::Conflict));
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(
            save_while_closed(&file, || File::options().write(true).open(&file).unwrap().write_all(b"b").unwrap()),
            saved("b")
        );
    }

    #[test]
    fn a_file_made_private_while_it_is_blocked_stays_private() {
        let file = empty_folder("blocked-private").join("file.txt");
        fs::write(&file, "").unwrap();
        assert_eq!(save_while_closed(&file, || set_mode(&file, 0o600)), saved("b"));
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    }

    /// The stamp of a save names the file that was written. Here another program turns the link as soon as the text is there,
    /// to a file that holds the same. A stamp for which the save looks at the path again would name that one, and the next
    /// save would change it without a question.
    #[test]
    fn a_link_that_turns_right_after_a_save_makes_the_next_save_a_conflict() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let folder = empty_folder("turning-link");
        let (mut interface, _end) = Interface::with_backend();
        for round in 0..20 {
            let name = |part: &str| folder.join(format!("{part}-{round}"));
            let (seen, other, link) = (name("seen"), name("other"), name("link"));
            fs::write(&seen, "old").unwrap();
            fs::write(&other, "new").unwrap();
            symlink(&seen, &link).unwrap();
            let (read, written) = (stamp_at(&link, "old"), stamp_at(&link, "new"));
            let is_over = AtomicBool::new(false);
            let answer = thread::scope(|scope| {
                scope.spawn(|| {
                    let start = Instant::now();
                    while fs::read(&seen).unwrap_or_default() != b"new" && !is_over.load(Ordering::Relaxed) {
                        assert!(start.elapsed() < support::PATIENCE, "the save did not reach the file");
                        std::hint::spin_loop();
                    }
                    symlink(&other, name("turned")).unwrap();
                    fs::rename(name("turned"), &link).unwrap();
                });
                let answer = interface.save(&link, "new", Some(read));
                is_over.store(true, Ordering::Relaxed);
                answer
            });
            assert_eq!(answer, Ok(Response::Saved { version: 7, stamp: written }), "round {round}");
            assert_eq!(interface.save(&link, "newest", Some(written)), Err(Failure::Conflict), "round {round}");
            assert_eq!(fs::read_to_string(&other).unwrap(), "new");
        }
    }

    /// Each try looks at the link again. The file it leads to by now is not the one that the user has seen, even with the same text.
    #[test]
    fn a_link_that_leads_elsewhere_after_a_block_is_not_followed_there() {
        let folder = empty_folder("blocked-link");
        let [first, second] = ["first", "second"].map(|name| folder.join(name));
        for place in [&first, &second] {
            fs::create_dir(place).unwrap();
            fs::write(place.join("file.txt"), "a").unwrap();
        }
        let link = folder.join("link");
        let lead_to = |target: &str| {
            symlink(target, folder.join("new-link")).unwrap();
            fs::rename(folder.join("new-link"), &link).unwrap();
        };
        lead_to("first/file.txt");
        let block = || {
            lead_to("first/file.txt");
            set_mode(&first, 0o555);
        };
        let answer = save_while_blocked(&link, block, |()| lead_to("second/file.txt"));
        // Not before: a try that began before the link changed may still end at the first file.
        set_mode(&first, 0o755);
        assert_eq!(answer, Err(Failure::Conflict));
        let texts = [first, second].map(|place| fs::read_to_string(place.join("file.txt")).unwrap());
        assert_eq!(texts, ["a", "a"]);
    }

    /// Writing a large text takes time, in which another program can save too.
    #[test]
    fn a_text_written_during_a_save_is_not_lost() {
        let folder = empty_folder("meanwhile");
        let file = folder.join("file.txt");
        let ours = "x".repeat(1 << 20);
        let (mut interface, _end) = Interface::with_backend();
        // Their text can also arrive just after the last look. That cannot happen every time.
        let was_noticed = (0..200).any(|_| {
            fs::write(&file, "old").unwrap();
            let id = interface.request(save_request(&file, &ours, Some(stamp("old"))));
            support::wait_for_writing(&file, 3);
            fs::write(&file, "theirs").unwrap();
            interface.answer(id) == Err(Failure::Conflict)
        });
        assert!(was_noticed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(names_in(&folder), ["file.txt"]);
    }

    /// Whoever opens the temporary file while everyone may do so can read the text that is written into it afterwards.
    #[test]
    fn the_temporary_file_of_a_private_file_is_never_open_to_others() {
        let folder = empty_folder("private");
        let file = folder.join("file.txt");
        fs::write(&file, "0").unwrap();
        set_mode(&file, 0o600);
        let temporary = folder.join(".file.txt.superedit-0");
        thread::scope(|scope| {
            let saves = scope.spawn(|| {
                let (mut interface, _end) = Interface::with_backend();
                for round in 0..300 {
                    let new = (round + 1).to_string();
                    assert_eq!(interface.save(&file, &new, Some(stamp(&round.to_string()))), saved(&new));
                }
            });
            while !saves.is_finished() {
                if let Ok(found) = fs::metadata(&temporary) {
                    assert_eq!(found.mode() & 0o077, 0);
                }
            }
        });
    }

    #[test]
    fn a_new_file_gets_the_usual_rights() {
        let folder = empty_folder("new-file");
        let [ours, usual] = ["ours", "usual"].map(|name| folder.join(name));
        fs::write(&usual, "").unwrap();
        let (mut interface, _end) = Interface::with_backend();
        assert_eq!(interface.save(&ours, "text", None), saved("text"));
        assert_eq!(fs::metadata(ours).unwrap().mode(), fs::metadata(usual).unwrap().mode());
    }

    /// The text of a deleted private file must not appear in a file that everyone may read, not even for a moment.
    #[test]
    fn a_deleted_file_is_a_conflict_before_anything_is_created() {
        let folder = empty_folder("deleted");
        // Creating something here would be an error, and not a conflict.
        set_mode(&folder, 0o555);
        let (mut interface, _end) = Interface::with_backend();
        let answer = interface.save(&folder.join("file.txt"), "new", Some(stamp("old")));
        // Or `cargo clean` could not delete it.
        set_mode(&folder, 0o755);
        assert_eq!(answer, Err(Failure::Conflict));
    }

    #[test]
    fn a_folder_that_takes_no_new_files_is_an_error() {
        let folder = empty_folder("no-new-files");
        let file = folder.join("file.txt");
        fs::write(&file, "old").unwrap();
        set_mode(&folder, 0o555);
        let (mut interface, _end) = Interface::with_backend();
        let answer = interface.save(&file, "new", Some(stamp("old")));
        // Or `cargo clean` could not delete it.
        set_mode(&folder, 0o755);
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

/// Listing a folder of this size many times takes longer than one save. If the disk is slow, it is listed even more often.
#[test]
fn a_save_does_not_wait_until_large_folders_were_read() {
    let folder = empty_folder("large");
    for number in 0..500 {
        fs::write(folder.join(number.to_string()), "").unwrap();
    }
    let file = empty_folder("beside-large").join("file.txt");
    let (mut interface, _end) = Interface::with_backend();
    let is_first = ["30", "300", "3000"].into_iter().any(|count| {
        let lists = (0..count.parse().unwrap()).map(|_| interface.request(Request::ReadDir { path: text_of(&folder) }));
        let last = lists.last().unwrap();
        let _ = fs::remove_file(&file);
        assert_eq!(interface.save(&file, count, None), saved(count));
        !interface.is_answered(last)
    });
    assert!(is_first, "the save came last");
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
    // Its twin has the name that is shown. The user could mean either.
    for twin in [false, true] {
        let path = text_of(&folder.join(&name));
        if twin {
            fs::write(&path, "twin").unwrap();
        }
        interface.open(&folder, false);
        for request in [
            Request::ReadFile { path: path.clone() },
            Request::ReadDir { path: path.clone() },
            Request::Identity { path: path.clone() },
            Request::Move { from: path.clone(), to: text_of(&folder.join("new")), open: vec![] },
        ] {
            let answer = interface.ask(request);
            assert!(is_failure_about(&answer, "not valid Unicode"), "{answer:?}");
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1 + usize::from(twin));
    }
}

/// The interface closes the tabs of what is gone, so it must not take anything else for that.
#[cfg(unix)]
#[test]
fn only_what_is_missing_in_a_folder_that_can_be_read_is_gone() {
    use std::os::unix::fs::PermissionsExt;
    let folder = empty_folder("gone");
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::create_dir(folder.join("closed")).unwrap();
    fs::write(folder.join("closed/file"), "").unwrap();
    let mut ask = |name: &str| interface.ask(Request::Identity { path: text_of(&folder.join(name)) });
    assert!(matches!(ask("closed/file"), Ok(Response::Identity(Some(_)))));
    assert_eq!(ask("closed/missing"), Ok(Response::Identity(None)));
    assert!(ask("missing/file").is_err());
    fs::set_permissions(folder.join("closed"), fs::Permissions::from_mode(0o0)).unwrap();
    assert!(is_failure_about(&ask("closed/file"), "denied"));
    fs::set_permissions(folder.join("closed"), fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn an_identity_error_other_than_not_found_is_reported() {
    let folder = empty_folder("identity-long-name");
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    let path = folder.join("x".repeat(4096));
    assert!(matches!(interface.ask(Request::Identity { path: text_of(&path) }), Err(Failure::Failed(_))));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn trash_refuses_a_stale_identity() {
    let folder = empty_folder("trash-stale-identity");
    let file = folder.join("file");
    fs::write(&file, "stays").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    assert!(is_failure_about(
        &interface.ask(Request::Trash { path: text_of(&file), identity: String::new() }),
        "it was replaced after you were asked"
    ));
    assert_eq!(fs::read(&file).unwrap(), b"stays");
}

/// Python, for one, opens files in a way that stops others from replacing them.
#[cfg(windows)]
#[test]
fn a_save_waits_for_a_program_that_has_the_file_open_for_a_moment() {
    use std::os::windows::fs::OpenOptionsExt;
    let file = empty_folder("open-elsewhere").join("file.txt");
    // 1 and 2 let others read and write. Leaving out 4 means that nobody may delete or replace the file.
    let block = || fs::OpenOptions::new().read(true).share_mode(1 | 2).open(&file).unwrap();
    assert_eq!(save_while_blocked(&file, block, drop), saved("b"));
}

#[cfg(windows)]
#[test]
fn a_folder_gets_its_new_name_although_a_program_reads_in_it_for_a_moment() {
    let root = empty_folder("folder-read-elsewhere");
    let (from, to) = (root.join("from"), root.join("to"));
    fs::create_dir(&from).unwrap();
    fs::write(from.join("file"), "mine").unwrap();
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);
    let reader = fs::File::open(from.join("file")).unwrap();
    assert!(fs::rename(&from, &to).is_err(), "Windows allows it now, so nothing has to wait");
    let id = backend.request(Request::Move { from: text_of(&from), to: text_of(&to), open: vec![] });
    thread::sleep(Duration::from_millis(300));
    drop(reader);
    assert_eq!(backend.answer(id), Ok(Response::Done));
    assert_eq!(fs::read_to_string(to.join("file")).unwrap(), "mine");
}

#[cfg(windows)]
#[test]
fn moving_an_entry_does_not_require_read_access_to_it() {
    let root = empty_folder("move-without-read-access");
    let (from, to) = (root.join("from"), root.join("to"));
    fs::write(&from, "mine").unwrap();
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);
    let (unreadable, _) = winsafe::HFILE::CreateFile(
        &text_of(&from),
        winsafe::co::GENERIC::READ,
        Some(winsafe::co::FILE_SHARE::WRITE | winsafe::co::FILE_SHARE::DELETE),
        None,
        winsafe::co::DISPOSITION::OPEN_EXISTING,
        Default::default(),
        None,
        None,
        None,
    )
    .unwrap();
    assert!(fs::File::open(&from).is_err());
    assert_eq!(backend.ask(Request::Move { from: text_of(&from), to: text_of(&to), open: vec![] }), Ok(Response::Done));
    assert!(matches!(
        backend.ask(Request::CheckMove { from: text_of(&from), to: text_of(&to) }),
        Ok(Response::Identity(_))
    ));
    drop(unreadable);
    assert_eq!(fs::read_to_string(to).unwrap(), "mine");
}

#[test]
fn names_are_exclusive_even_for_empty_folders_and_hard_links() {
    let root = empty_folder("names");
    let (mut backend, _end) = Interface::with_backend();
    let path = |name: &str| text_of(&root.join(name));
    let create = |name: &str, folder| Request::Create { path: path(name), folder };
    let rename = |from: &str, to: &str| Request::Move { from: path(from), to: path(to), open: vec![] };
    assert!(backend.ask(create("a", false)).is_err());
    backend.open(&root, false);
    for (name, folder) in [("src/a", false), ("b", false), ("empty", true)] {
        assert_eq!(backend.ask(create(name, folder)), Ok(Response::Done));
        assert!(is_failure_about(&backend.ask(create(name, folder)), name.split('/').next_back().unwrap()));
    }
    fs::write(path("src/a"), "mine").unwrap();
    fs::hard_link(path("src/a"), path("link")).unwrap();
    for (from, to) in [("src/a", "link"), ("src/a", "b"), ("src", "empty")] {
        let answer = backend.ask(rename(from, to));
        assert!(answer.is_err(), "{from} to {to}: {answer:?}");
        #[cfg(windows)]
        assert!(is_failure_about(&answer, &winsafe::co::ERROR::ALREADY_EXISTS.to_string()), "{answer:?}");
    }
    assert_eq!(fs::read(path("b")).unwrap(), b"");
    assert_eq!(fs::read(path("link")).unwrap(), b"mine");
    if !root.join("src/A").exists() {
        fs::hard_link(path("src/a"), path("src/A")).unwrap();
        assert!(backend.ask(rename("src/a", "src/A")).is_err());
        fs::remove_file(path("src/A")).unwrap();
    }
    let check = |to: &str| Request::CheckMove { from: path("src/a"), to: path(to) };
    assert_eq!(backend.ask(check("link")), Err(Failure::Stale));
    assert_eq!(backend.ask(check("src/A")), Err(Failure::Stale));
    backend.news.clear();
    let id = backend.request(rename("src/a", "src/A"));
    assert_eq!(backend.answer(id), Ok(Response::Done));
    assert_eq!(names_in(&root.join("src")), ["A"]);
    let identity = backend.ask(check("src/A")).unwrap();
    assert!(backend.news.iter().any(|event| matches!(event, protocol::Event::Moving { id: of, identity: old }
        if *of == id && identity == Response::Identity(Some(old.clone())))));
    assert_ne!(backend.ask(check("b")).unwrap(), identity);
    assert_eq!(backend.ask(check("missing")), Err(Failure::Stale));
    assert!(is_failure_about(&backend.ask(rename("src", "src/inside")), "into itself"));
    for name in ["", "../outside", "a/../../outside", "a\0b"] {
        assert!(backend.ask(create(name, false)).is_err(), "{name:?}");
        assert!(backend.ask(rename("src/A", name)).is_err(), "{name:?}");
    }
    assert!(is_failure_about(&backend.ask(rename("src/A", "src/missing/A")), "there is no folder missing"));
    assert_eq!(fs::read(path("src/A")).unwrap(), b"mine");
}

#[cfg(unix)]
#[test]
fn a_hard_link_in_another_folder_cannot_be_a_case_change() {
    let root = empty_folder("case change across folders");
    fs::create_dir(root.join("first")).unwrap();
    fs::create_dir(root.join("second")).unwrap();
    let from = root.join("first/a");
    let to = root.join("second/A");
    fs::write(&from, "mine").unwrap();
    fs::hard_link(&from, root.join("second/a")).unwrap();
    let case_insensitive = to.exists();
    if !case_insensitive {
        fs::hard_link(&from, &to).unwrap();
    }
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);
    let answer = backend.ask(Request::Move { from: text_of(&from), to: text_of(&to), open: vec![] });
    assert!(is_failure_about(&answer, "exist"), "{answer:?}");
    assert_eq!(fs::read_to_string(&from).unwrap(), "mine");
    assert_eq!(fs::read_to_string(&to).unwrap(), "mine");
    assert_eq!(names_in(&root.join("second")), if case_insensitive { vec!["a"] } else { vec!["A", "a"] });
}

#[cfg(windows)]
#[test]
fn a_blocked_move_rechecks_the_open_files_before_trying_again() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = empty_folder("moving-open-file");
    let from = root.join("from");
    let destination = root.join("destination");
    let to = destination.join("to");
    fs::create_dir(&from).unwrap();
    fs::create_dir(&destination).unwrap();
    let file = from.join("open");
    fs::write(&file, "mine").unwrap();
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);

    // Hold the folder in place while a second program changes the name of an open file in it.
    let flags = winsafe::co::FILE_FLAG::BACKUP_SEMANTICS.raw();
    let reader = fs::File::options().read(true).share_mode(3).custom_flags(flags).open(&from).unwrap();
    let id = backend.request(Request::Move { from: text_of(&from), to: text_of(&to), open: vec![text_of(&file)] });
    backend.wait_for(|event| matches!(event, protocol::Event::Moving { id: of, .. } if *of == id));
    assert!(fs::rename(&destination, root.join("other-destination")).is_err());
    fs::rename(file, from.join("other")).unwrap();
    let answer = backend.answer(id);
    drop(reader);
    assert!(is_failure_about(&answer, "cannot be checked"), "{answer:?}");
    assert_eq!(fs::read_to_string(from.join("other")).unwrap(), "mine");
    assert!(!to.exists());
}

#[cfg(unix)]
#[test]
fn names_cannot_escape_through_links() {
    let root = empty_folder("tree links");
    let outside = empty_folder("outside");
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);
    assert_eq!(backend.ask(Request::Create { path: text_of(&root.join("here")), folder: false }), Ok(Response::Done));
    for folder in [true, false] {
        assert!(backend.ask(Request::Create { path: text_of(&root.join("link/a/b")), folder }).is_err());
    }
    fs::write(outside.join("file"), "outside").unwrap();
    fs::write(root.join("file"), "inside").unwrap();
    for (from, to) in [("link/file", "moved"), ("file", "link/moved")] {
        assert!(
            backend
                .ask(Request::Move { from: text_of(&root.join(from)), to: text_of(&root.join(to)), open: vec![] })
                .is_err()
        );
    }
    assert_eq!(names_in(&outside), ["file"]);
    let through = Request::Create { path: text_of(&root.join("link/child")), folder: false };
    assert!(is_failure_about(&backend.ask(through), "is a link"));
}

#[cfg(unix)]
#[test]
fn naming_a_link_moves_only_the_link_even_if_broken() {
    let root = empty_folder("move links");
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);
    for target in [empty_folder("destination"), root.join("missing")] {
        std::os::unix::fs::symlink(&target, root.join("link")).unwrap();
        let new = root.join("renamed");
        let request = Request::Move { from: text_of(&root.join("link")), to: text_of(&new), open: vec![] };
        assert_eq!(backend.ask(request), Ok(Response::Done));
        assert_eq!(fs::read_link(&new).unwrap(), target);
        fs::remove_file(new).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn naming_on_unix_allows_its_own_names() {
    let root = empty_folder("native");
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);
    let from = text_of(&root.join("10:00/aux.c"));
    let to = text_of(&root.join("10:00/what?.txt"));
    assert_eq!(backend.ask(Request::Create { path: from.clone(), folder: false }), Ok(Response::Done));
    assert_eq!(backend.ask(Request::Move { from, to, open: vec![] }), Ok(Response::Done));
}

/// Also run on a disk without exclusive rename: it must refuse the move and leave both names alone.
#[test]
fn renaming_never_replaces_an_existing_name() {
    let root = empty_folder("rename disk/project");
    let (mut backend, end) = Interface::with_backend();
    backend.open(&root, false);
    let name = |name: &str| text_of(&root.join(name));
    let rename = |from: &str, to: &str| Request::Move { from: name(from), to: name(to), open: vec![] };
    fs::create_dir(name("source")).unwrap();
    fs::create_dir(name("taken")).unwrap();
    fs::write(name("source/file"), "text").unwrap();
    fs::write(name("file"), "other").unwrap();
    assert!(backend.ask(rename("source", "taken")).is_err());
    assert!(backend.ask(rename("source/file", "file")).is_err());
    let answer = backend.ask(rename("source", "folder"));
    if is_failure_about(&answer, "cannot rename a file without the risk of replacing another one") {
        assert_eq!(fs::read_to_string(name("source/file")).unwrap(), "text");
        assert!(!root.join("folder").exists());
        assert_eq!(fs::read_to_string(name("file")).unwrap(), "other");
        backend.end(end);
        return;
    }
    assert_eq!(answer, Ok(Response::Done));
    assert_eq!(backend.ask(rename("folder/file", "moved")), Ok(Response::Done));
    assert_eq!(fs::read_to_string(name("moved")).unwrap(), "text");
    assert_eq!(fs::read_to_string(name("file")).unwrap(), "other");
    assert_eq!(names_in(&root), ["file", "folder", "moved", "taken"]);
    assert!(names_in(&root.join("folder")).is_empty());
    backend.end(end);
}

#[cfg(unix)]
#[test]
fn a_relative_link_can_change_its_name_but_not_its_folder() {
    let root = empty_folder("relative link");
    let (mut backend, _end) = Interface::with_backend();
    backend.open(&root, false);
    let name = |name: &str| text_of(&root.join(name));
    let rename = |from: &str, to: &str| Request::Move { from: name(from), to: name(to), open: vec![] };
    fs::create_dir(name("sub")).unwrap();
    fs::write(name("target"), "one").unwrap();
    fs::write(name("sub/target"), "two").unwrap();
    std::os::unix::fs::symlink("target", name("link")).unwrap();
    assert_eq!(backend.ask(rename("link", "same")), Ok(Response::Done));
    assert!(is_failure_about(&backend.ask(rename("same", "sub/link")), "relative link"));
    assert_eq!(fs::read_to_string(name("same")).unwrap(), "one");
    assert!(!Path::new(&name("sub/link")).exists());
    std::os::unix::fs::symlink(name("target"), name("absolute")).unwrap();
    assert_eq!(backend.ask(rename("absolute", "sub/absolute")), Ok(Response::Done));
    assert_eq!(fs::read_to_string(name("sub/absolute")).unwrap(), "one");

    let move_folder = |file| Request::Move { from: name("sub"), to: name("moved"), open: vec![name(file)] };
    std::os::unix::fs::symlink(".", name("sub/back")).unwrap();
    for file in ["sub/back/target", "sub/absolute"] {
        assert!(is_failure_about(&backend.ask(move_folder(file)), "reached through a link"), "{file}");
    }
    assert!(is_failure_about(&backend.ask(move_folder("sub/gone")), "cannot be checked"));
    assert_eq!(backend.ask(move_folder("sub/target")), Ok(Response::Done));
}

#[test]
fn javascript_settings_need_trust_and_a_new_file_in_the_confirmed_folder() {
    let root = empty_folder("javascript-settings");
    let (mut backend, end) = Interface::with_backend();
    let file = root.join("sub/src/a.js");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "").unwrap();
    let add = |path: &str| Request::CheckJavaScript { file: text_of(&file), path: text_of(&root.join(path)) };
    let is_refused = |answer| is_failure_about(&answer, "the project files have changed");
    backend.open(&root, false);
    assert_eq!(backend.ask(add("jsconfig.json")), Err(Failure::Untrusted));
    assert!(!root.join("jsconfig.json").exists());
    backend.open(&root, true);
    assert!(is_refused(backend.ask(add("sub/jsconfig.json"))));
    assert_eq!(backend.ask(add("jsconfig.json")), Ok(Response::Done));
    assert_eq!(fs::read_to_string(root.join("jsconfig.json")).unwrap(), protocol::JSCONFIG);
    #[cfg(unix)]
    {
        // Others who work in the project can read it like the rest.
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode(&root.join("jsconfig.json")), mode(&file));
    }
    fs::write(root.join("jsconfig.json"), "mine").unwrap();
    assert!(is_refused(backend.ask(add("jsconfig.json"))));
    // It also covers this package, so a file of its own would take the package away from it.
    fs::write(root.join("sub/package.json"), "{}").unwrap();
    assert!(is_refused(backend.ask(add("sub/jsconfig.json"))));
    assert_eq!(fs::read_to_string(root.join("jsconfig.json")).unwrap(), "mine");
    fs::remove_file(root.join("jsconfig.json")).unwrap();
    assert!(is_refused(backend.ask(add("jsconfig.json"))));
    // The same goes for a tsconfig.json, but beside it there is room.
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    assert!(is_refused(backend.ask(add("sub/jsconfig.json"))));
    assert_eq!(backend.ask(add("jsconfig.json")), Ok(Response::Done));
    fs::remove_file(root.join("jsconfig.json")).unwrap();
    fs::rename(root.join("tsconfig.json"), root.join("sub/tsconfig.json")).unwrap();
    assert_eq!(backend.ask(add("sub/jsconfig.json")), Ok(Response::Done));
    fs::remove_file(root.join("sub/jsconfig.json")).unwrap();
    fs::remove_file(root.join("sub/tsconfig.json")).unwrap();
    // Without them each package gets its own.
    fs::write(root.join("package.json"), "{}").unwrap();
    assert!(is_refused(backend.ask(add("jsconfig.json"))));
    assert_eq!(backend.ask(add("sub/jsconfig.json")), Ok(Response::Done));
    assert!(!root.join("jsconfig.json").exists());

    // What the new file leaves out depends on its own place.
    let beside = |file: &str| {
        let (file, path) = (root.join("sub/build/own").join(file), root.join("sub/build/own/jsconfig.json"));
        Request::CheckJavaScript { file: text_of(&file), path: text_of(&path) }
    };
    fs::create_dir_all(root.join("sub/build/own")).unwrap();
    fs::write(root.join("sub/build/own/package.json"), "{}").unwrap();
    fs::remove_file(root.join("sub/jsconfig.json")).unwrap();
    assert!(is_refused(backend.ask(beside("dist/a.js"))));
    // TypeScript takes only one of two files with the same name.
    fs::write(root.join("sub/build/own/a.js"), "").unwrap();
    assert!(is_refused(backend.ask(beside("a.jsx"))));
    assert_eq!(backend.ask(beside("a.js")), Ok(Response::Done));
    fs::write(root.join("sub/jsconfig.json"), "{}").unwrap();

    // Nothing of ours goes into a package, outside the folder, or below a project file outside the folder.
    fs::remove_file(root.join("sub/jsconfig.json")).unwrap();
    let ask = |file: &Path, path: &Path| Request::CheckJavaScript { file: text_of(file), path: text_of(path) };
    let package = root.join("node_modules/p");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("package.json"), "{}").unwrap();
    assert!(is_refused(backend.ask(ask(&package.join("a.js"), &package.join("jsconfig.json")))));
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    backend.open(&root.join("sub"), true);
    assert!(is_refused(backend.ask(ask(&root.join("b.js"), &root.join("jsconfig.json")))));
    assert!(is_refused(backend.ask(add("sub/jsconfig.json"))));
    assert!(is_refused(backend.ask(add("jsconfig.json"))));
    // A package.json out there has no say.
    fs::remove_file(root.join("tsconfig.json")).unwrap();
    fs::remove_file(root.join("sub/package.json")).unwrap();
    assert_eq!(backend.ask(add("sub/jsconfig.json")), Ok(Response::Done));
    backend.end(end);
}

#[cfg(unix)]
#[test]
fn javascript_settings_are_not_written_through_a_link() {
    use std::os::unix::fs::symlink;
    let root = empty_folder("javascript-settings-links");
    let (inside, outside) = (root.join("open"), root.join("outside"));
    fs::create_dir_all(&inside).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("package.json"), "{}").unwrap();
    let (mut backend, end) = Interface::with_backend();
    backend.open(&inside, true);
    let add = |file: &str, path: &str| Request::CheckJavaScript {
        file: text_of(&inside.join(file)),
        path: text_of(&inside.join(path)),
    };
    symlink(&outside, inside.join("linked")).unwrap();
    assert!(backend.ask(add("linked/a.js", "linked/jsconfig.json")).is_err());
    symlink(outside.join("new.json"), inside.join("jsconfig.json")).unwrap();
    assert!(backend.ask(add("a.js", "jsconfig.json")).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    backend.end(end);
}
