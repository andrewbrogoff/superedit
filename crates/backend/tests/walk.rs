//! Finding all files of a folder. What Git ignores is compared with Git itself in `process.rs`.

mod support;

#[cfg(unix)]
use protocol::{Event, Response};
use protocol::{Failure, Request};
use std::{env, fs, process};
use support::{Interface, empty_folder, text_of};

/// Without a repository, `.gitignore` still counts, but not one above the open folder. The other tests are inside of superedit's own
/// repository.
#[test]
fn a_folder_without_git_is_listed_by_the_same_rules() {
    let outside = env::temp_dir().join(format!("superedit-walk-{}", process::id()));
    let folder = outside.join("project");
    for name in
        ["src/main.rs", "node_modules/a.js", ".cache/b", "target/CACHEDIR.TAG", "target/c", "other/target/d", ".env"]
    {
        let file = folder.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    fs::write(outside.join(".gitignore"), "*\n").unwrap();
    fs::write(folder.join(".gitignore"), "node_modules\n").unwrap();
    fs::write(folder.join(".ignore"), "src\n").unwrap();
    let (mut interface, end) = Interface::with_backend();
    let found = interface.list(&folder);
    interface.end(end);
    fs::remove_dir_all(outside).unwrap();
    let names = [".env", ".gitignore", ".ignore", "other/target/d", "src/main.rs"];
    assert_eq!(found, (names.map(String::from).to_vec(), false));
}

#[test]
fn a_folder_that_is_not_there_cannot_be_listed() {
    let (mut interface, _end) = Interface::with_backend();
    let path = text_of(&empty_folder("walk-gone").join("gone"));
    let answer = interface.ask(Request::ListFiles { path: path.clone() });
    assert!(matches!(&answer, Err(Failure::Failed(reason)) if reason.starts_with(&path)), "{answer:?}");
}

#[cfg(unix)]
#[test]
fn only_files_that_can_be_opened_are_found() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink, net::UnixListener};
    let folder = empty_folder("walk-links");
    fs::create_dir(folder.join("inside")).unwrap();
    fs::write(folder.join("inside/file"), "").unwrap();
    for (target, link) in [("inside/file", "link"), ("inside", "folder"), ("nowhere", "broken"), (".", "endless")] {
        symlink(target, folder.join(link)).unwrap();
    }
    let _socket = UnixListener::bind(folder.join("socket")).unwrap();
    if cfg!(target_os = "linux") {
        fs::write(folder.join(std::ffi::OsStr::from_bytes(b"not unicode \xff")), "").unwrap();
    }
    let (mut interface, _end) = Interface::with_backend();
    assert_eq!(interface.list(&folder), (["inside/file", "link"].map(String::from).to_vec(), false));
}

/// A cloned repository can bring such a file as a link, and nobody has said yet that it can be trusted.
#[cfg(unix)]
#[test]
fn rules_that_never_end_or_need_too_much_memory_are_not_read() {
    let folder = empty_folder("walk-endless");
    let _open_again = support::OpenAgain(&folder);
    for name in ["pipe", "huge"] {
        fs::create_dir(folder.join(name)).unwrap();
        fs::write(folder.join(name).join("left out"), "").unwrap();
    }
    fs::write(folder.join("file"), "").unwrap();
    let rules = |count| format!("/left out\n{}", "#".repeat(count - "/left out\n".len()));
    fs::write(folder.join("huge/.gitignore"), rules((256 << 10) + 1)).unwrap();
    fs::create_dir(folder.join("long")).unwrap();
    fs::write(folder.join("long/.gitignore"), rules(256 << 10)).unwrap();
    fs::write(folder.join("long/left out"), "").unwrap();
    // Reading a pipe that nobody writes to waits for ever.
    let pipe = |path| assert!(process::Command::new("mkfifo").arg(path).status().unwrap().success());
    pipe(folder.join("pipe/.gitignore"));
    let (mut interface, _end) = Interface::with_backend();
    assert_eq!(interface.list(&folder), (vec!["file".into(), "long/.gitignore".into()], false));
    // The two folders are left out, and both the list and a search say how many.
    let left_out = |interface: &mut Interface| {
        let listed = interface.ask(Request::ListFiles { path: text_of(&folder) });
        let query = text::Query { text: "nothing".into(), ..Default::default() };
        let search = Request::Search { path: text_of(&folder), query, only: String::new(), unsaved: Vec::new() };
        (listed, interface.ask(search))
    };
    let both = |count| {
        let searched = Response::Searched { left_out: Vec::new(), unread: count, more: false };
        (Ok(Response::Paths { more: false, left_out: count }), Ok(searched))
    };
    assert_eq!(left_out(&mut interface), both(2));
    // Without the first rules, those of the folders in it do not count either.
    pipe(folder.join(".gitignore"));
    let found = ["file", "long/.gitignore", "long/left out"].map(String::from).to_vec();
    assert_eq!(interface.list(&folder), (found, false));
    assert_eq!(left_out(&mut interface), both(2));
    // A folder of another user is not read either.
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(folder.join("long"), fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(left_out(&mut interface), both(3));
}

/// The open folder is another copy of a repository, and the file that says where the rest is can only be read once somebody writes it.
#[cfg(unix)]
#[test]
fn a_long_walk_holds_up_no_other_request_and_a_new_one_ends_it() {
    let folder = empty_folder("walk-stuck");
    fs::write(folder.join(".git"), format!("gitdir: {}", text_of(&folder))).unwrap();
    let rest = folder.join("commondir");
    assert!(process::Command::new("mkfifo").arg(&rest).status().unwrap().success());
    let (mut interface, end) = Interface::with_backend();
    let first = interface.request(Request::ListFiles { path: text_of(&folder) });
    // This returns when the walk begins to read, so it is not over.
    let writer = fs::OpenOptions::new().write(true).open(&rest).unwrap();
    // No save here: it waits for the disk, which can take a minute on a busy computer.
    let other = empty_folder("walk-other");
    fs::write(other.join("new"), "text").unwrap();
    assert_eq!(interface.list(&other), (vec!["new".into()], false));
    assert!(!interface.is_answered(first));
    drop(writer);
    assert_eq!(interface.answer(first), Err(Failure::Stale));
    interface.end(end);
}

/// Makes a folder with many names, and says how it is listed: all messages with paths, and whether there are more.
#[cfg(unix)]
fn list_many(folder: &str, count: usize, name: impl Fn(usize) -> String) -> (Vec<Event>, bool) {
    let folder = empty_folder(folder);
    for start in (0..count).step_by(1000) {
        let first = folder.join(name(start));
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::write(&first, "").unwrap();
        // One more name for a file is made faster than one more file.
        (start + 1..count.min(start + 1000))
            .for_each(|number| fs::hard_link(&first, folder.join(name(number))).unwrap());
    }
    let (mut interface, end) = Interface::with_backend();
    let id = interface.request(Request::ListFiles { path: text_of(&folder) });
    let answer = interface.answer(id);
    let news = interface.news.drain(..).collect();
    interface.end(end);
    fs::remove_dir_all(folder).unwrap();
    let Ok(Response::Paths { more, .. }) = answer else { panic!("{answer:?}") };
    (news, more)
}

/// Making so many files takes too long on Windows. Nothing here depends on the system.
#[cfg(unix)]
#[test]
fn a_walk_ends_at_100_000_files() {
    let (news, more) = list_many("walk-many", 100_001, |number| format!("{}/{number}", number / 1000));
    let paths = |event| if let Event::Paths { paths, .. } = event { paths } else { Vec::new() };
    let found: Vec<_> = news.into_iter().flat_map(paths).collect();
    assert_eq!(
        (found.len(), found.iter().collect::<std::collections::BTreeSet<_>>().len(), more),
        (100_000, 100_000, true)
    );
}

/// Windows allows no such names.
#[cfg(unix)]
#[test]
fn long_paths_come_in_small_messages_up_to_a_limit() {
    // Each of the first characters needs six bytes in a message. With the comma, that makes 1 KiB for each path, so 255 of them fill
    // the 255 KiB of a message, and 32,768 the 32 MiB of the whole list.
    let above = "\u{1}".repeat(150);
    let (news, more) = list_many("walk-long", 33_000, |number| format!("{above}/{:02}/{number:0117}", number / 1000));
    let sizes = news.iter().map(|event| serde_json::to_vec(&protocol::ToUi::Event(event.clone())).unwrap().len());
    assert!(sizes.max().unwrap() <= 256 << 10);
    let paths = |event| if let Event::Paths { paths, .. } = event { paths.len() } else { 0 };
    let counts: Vec<_> = news.into_iter().map(paths).filter(|count| *count > 0).collect();
    let (last, full) = counts.split_last().unwrap();
    assert!(full.iter().all(|count| *count == 255), "{counts:?}");
    assert_eq!((255 * full.len() + last, more), (32_768, true));
}
