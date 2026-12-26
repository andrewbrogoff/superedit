//! Moving files to the trash, tried with a real one. The backend runs in a process of its own, because only that can be given a trash
//! that is not the user's. Windows and macOS have no way to do so, so nothing is tried there.

use crate::git::Home;
use crate::support::{Interface, names_in, text_of};
use crate::{end, start};
use protocol::{Failure, Request, Response};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::{fs, iter};

pub const TESTS: [(&str, fn()); 3] = [
    ("what_goes_to_the_trash_can_be_found_there", whole),
    ("without_a_trash_nothing_is_gone", no_trash),
    ("no_file_waits_for_the_trash", own_thread),
];

fn trash(interface: &mut Interface, path: &Path) -> Result<Response, Failure> {
    interface.ask(Request::Trash { path: text_of(path) })
}

fn whole() {
    let home = Home::new("trash", "");
    let (data, folder, outside) = (home.0.join("data"), home.0.join("project"), home.0.join("outside"));
    for folder in [folder.join("src/parts"), folder.join("again"), outside.clone()] {
        fs::create_dir_all(folder).unwrap();
    }
    let names = ["src/parts/a", "50% ü\n.txt", "again/src", "stays", "../outside/theirs"];
    names.iter().for_each(|name| fs::write(folder.join(name), name).unwrap());
    symlink(&outside, folder.join("link")).unwrap();
    symlink("nowhere", folder.join("broken")).unwrap();
    let (child, mut interface) = start(home.command().env("XDG_DATA_HOME", &data));
    assert!(trash(&mut interface, &folder.join("stays")).is_err(), "no folder is open");
    interface.open(&folder, false);
    for path in [folder.clone(), folder.join("link/theirs"), folder.join("../outside"), folder.join("missing")] {
        let answer = trash(&mut interface, &path);
        assert!(matches!(answer, Err(Failure::Failed(_))), "{}: {answer:?}", path.display());
    }
    // The second `src` must not replace the first one.
    for name in ["src", names[1], "again/src", "link", "broken"] {
        assert_eq!(trash(&mut interface, &folder.join(name)), Ok(Response::Done), "{name:?}");
    }
    end(child, interface);

    assert_eq!(names_in(&folder), ["again", "stays"]);
    assert_eq!(names_in(&folder.join("again")).len(), 0);
    assert_eq!(names_in(&outside), ["theirs"], "only the link to it went");
    let files = data.join("Trash/files");
    assert_eq!(names_in(&files), [names[1], "broken", "link", "src", "src.2"]);
    for (name, text) in [("src/parts/a", names[0]), (names[1], names[1]), ("src.2", names[2])] {
        assert_eq!(fs::read_to_string(files.join(name)).unwrap(), text);
    }
    assert_eq!(fs::read_link(files.join("link")).unwrap(), outside);
    let info = fs::read_to_string(data.join("Trash/info/src.2.trashinfo")).unwrap();
    assert!(info.contains(&format!("\nPath={}\n", folder.join("again/src").display())), "{info}");
    assert!(info.contains("\nDeletionDate=2"), "{info}");
}

fn no_trash() {
    let home = Home::new("no-trash", "");
    let file = home.0.join("project/file");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "text").unwrap();
    // The settings are a file, so no folder can be made in there.
    let (child, mut interface) = start(home.command().env("XDG_DATA_HOME", home.0.join("settings")));
    interface.open(file.parent().unwrap(), false);
    let answer = trash(&mut interface, &file);
    assert!(matches!(&answer, Err(Failure::Failed(reason)) if reason.contains("Not a directory")), "{answer:?}");
    end(child, interface);
    assert_eq!(fs::read_to_string(file).unwrap(), "text");
}

/// A trash on another disk gets a copy, which can take minutes.
fn own_thread() {
    let home = Home::new("trash-thread", "");
    let folder = home.0.join("project");
    fs::create_dir(&folder).unwrap();
    let (large, small) = (folder.join("large"), folder.join("small"));
    fs::write(&large, "x".repeat(text::MAX_BYTES)).unwrap();
    let (child, mut interface) = start(home.command().env("XDG_DATA_HOME", home.0.join("data")));
    interface.open(&folder, false);
    // One thread for both would always finish reading first. Two of them can do so too, but not every time.
    let was_first = (0..50).any(|_| {
        fs::write(&small, "").unwrap();
        let reads = iter::repeat_with(|| interface.request(Request::ReadFile { path: text_of(&large) }));
        let last = reads.take(5).last().unwrap();
        assert_eq!(trash(&mut interface, &small), Ok(Response::Done));
        let was_first = !interface.is_answered(last);
        interface.answer(last).unwrap();
        was_first
    });
    assert!(was_first);
    end(child, interface);
}
