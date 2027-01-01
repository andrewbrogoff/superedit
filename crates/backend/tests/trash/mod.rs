//! Moving files to the trash, tried with a real one, but never with the user's. Each backend here runs in a process of its own, with a home of
//! its own and on a disk that only it can see. So even a broken one cannot reach the trash at the top of a real disk. If the system does
//! not let a test mount something, the backend does not start and the test fails. Windows and macOS have no way to do so, so nothing is tried there.

use crate::git::Home;
use crate::support::{Interface, names_in, save_request, saved, stamp, text_of};
use crate::{end, start};
use protocol::{Failure, Request, Response};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::{env, fs};

pub const TESTS: [(&str, fn()); 15] = [
    ("what_goes_to_the_trash_can_be_found_there", whole),
    ("a_folder_goes_whole_or_not_at_all", all_or_nothing),
    ("without_a_trash_nothing_is_gone", no_trash),
    ("what_took_the_place_of_a_file_stays", replaced),
    ("the_trash_waits_for_earlier_saves", after_saves),
    ("each_disk_has_its_own_trash", own_trash),
    ("a_public_per_user_trash_keeps_the_source", private_trash),
    ("a_private_trash_can_have_ordinary_desktop_children", ordinary_children),
    ("a_private_home_trash_link_still_works", home_link),
    ("nothing_is_copied_to_the_trash_of_another_disk", no_copy),
    ("what_is_mounted_in_a_folder_keeps_it_out_of_the_trash", mounted),
    ("a_mount_below_another_path_of_the_disk_counts_too", mounted_twice),
    ("the_trash_never_takes_itself_apart", itself),
    ("what_cannot_be_renamed_into_the_trash_is_explained", explained),
    ("a_part_of_a_disk_gets_no_trash_that_nobody_finds", subvolume),
];

fn identity(interface: &mut Interface, path: &Path) -> Result<String, Failure> {
    match interface.ask(Request::Identity { path: text_of(path) })? {
        Response::Identity(Some(identity)) => Ok(identity),
        other => Err(Failure::Failed(format!("{other:?}"))),
    }
}

pub fn trash(interface: &mut Interface, path: &Path) -> Result<Response, Failure> {
    let identity = identity(interface, path)?;
    interface.ask(Request::Trash { path: text_of(path), identity })
}

#[track_caller]
fn assert_refused(answer: &Result<Response, Failure>, reason: &str) {
    assert!(matches!(answer, Err(Failure::Failed(said)) if said.contains(reason)), "{answer:?}");
}

fn whole() {
    let home = Home::isolated("trash");
    let (data, folder, outside) = (home.0.join("data"), home.0.join("project"), home.0.join("outside"));
    for folder in [folder.join("src/parts"), folder.join("again"), outside.clone()] {
        fs::create_dir_all(folder).unwrap();
    }
    let names = ["src/parts/a", "50% ü\n.txt", "again/src", "stays", "../outside/theirs"];
    names.iter().for_each(|name| fs::write(folder.join(name), name).unwrap());
    symlink(&outside, folder.join("link")).unwrap();
    symlink("nowhere", folder.join("broken")).unwrap();
    // A place without a summer time, so that the clock never goes back.
    let zone = ("TZ", "HERE-5:30");
    let now = || Command::new("date").env(zone.0, zone.1).arg("+%Y-%m-%dT%H:%M:%S").output().unwrap().stdout;
    let begin = now();
    let (child, mut interface) = start(at_home(&home).env(zone.0, zone.1));
    let ask = Request::Trash { path: text_of(&folder.join("stays")), identity: String::new() };
    assert_refused(&interface.ask(ask), "Open a folder first");
    // Ask from the parent first, so that even the paths we must refuse have the right identity.
    interface.open(&home.0, false);
    let project = identity(&mut interface, &folder).unwrap();
    let theirs = identity(&mut interface, &outside.join("theirs")).unwrap();
    let parent = identity(&mut interface, &outside).unwrap();
    interface.open(&folder, false);
    let inside = "choose a name inside the open folder";
    let missing = std::io::Error::from(rustix::io::Errno::NOENT).to_string();
    for (path, identity, reason) in [
        (folder.clone(), project, inside),
        (folder.join("link/theirs"), theirs, "the folder link is a link"),
        (folder.join("../outside"), parent, inside),
        (folder.join("missing"), String::new(), &missing),
    ] {
        let answer = interface.ask(Request::Trash { path: text_of(&path), identity });
        assert_refused(&answer, reason);
    }
    let ask = Request::Trash { path: text_of(&folder.join("caf\u{fffd}")), identity: String::new() };
    assert!(matches!(interface.ask(ask), Err(Failure::Unsupported(_))), "another file can look like it");
    // The second `src` must not replace the first one.
    for name in ["src", names[1], "again/src", "link", "broken"] {
        assert_eq!(trash(&mut interface, &folder.join(name)), Ok(Response::Done), "{name:?}");
    }
    end(child, interface);

    assert_eq!(names_in(&folder), ["again", "stays"]);
    assert_eq!(names_in(&folder.join("again")).len(), 0);
    assert_eq!(names_in(&outside), ["theirs"], "only the link to it went");
    let files = data.join("Trash/files");
    let gone = [names[1], "broken", "link", "src", "src.2"];
    assert_eq!(names_in(&files), gone);
    let mut notes = gone.map(|name| format!("{name}.trashinfo"));
    notes.sort();
    assert_eq!(names_in(&data.join("Trash/info")), notes);
    for (name, text) in [("src/parts/a", names[0]), (names[1], names[1]), ("src.2", names[2])] {
        assert_eq!(fs::read_to_string(files.join(name)).unwrap(), text);
    }
    assert_eq!(fs::read_link(files.join("link")).unwrap(), outside);
    let info = |name: &str| fs::read_to_string(data.join(format!("Trash/info/{name}.trashinfo"))).unwrap();
    let written = info("src.2");
    let start = format!("[Trash Info]\nPath={}\nDeletionDate=", folder.join("again/src").display());
    let date = written.strip_prefix(&start).expect(&written).as_bytes();
    assert!(date.len() == begin.len() && *begin <= *date && *date <= *now(), "{written}");
    assert!(info(names[1]).contains("/project/50%25%20%C3%BC%0A.txt\n"));
    assert_eq!(fs::metadata(data.join("Trash")).unwrap().mode() & 0o777, 0o700);
}

fn all_or_nothing() {
    let home = Home::isolated("trash-whole");
    let (folder, files) = (home.0.join("project"), home.0.join("data/Trash/files"));
    let long = "ü".repeat(127);
    let set_mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    for name in ["fine", "closed", &long] {
        fs::create_dir_all(folder.join(name).join("inner")).unwrap();
        fs::write(folder.join(name).join("inner/file"), name).unwrap();
        // Reading it would never end.
        assert!(Command::new("mkfifo").arg(folder.join(name).join("inner/pipe")).status().unwrap().success());
        set_mode(&folder.join(name).join("inner"), 0o555);
    }
    set_mode(&folder.join("closed"), 0o555);
    let (child, mut interface) = start(&mut at_home(&home));
    interface.open(&folder, false);
    for (name, new) in [("fine", "fine"), (&long, &long[..234])] {
        assert_eq!(trash(&mut interface, &folder.join(name)), Ok(Response::Done));
        assert_eq!(names_in(&files.join(new).join("inner")), ["file", "pipe"]);
        assert_eq!(fs::read_to_string(files.join(new).join("inner/file")).unwrap(), name);
    }
    // The system does not let a folder go elsewhere if it may not be changed.
    assert_refused(&trash(&mut interface, &folder.join("closed")), "denied");
    end(child, interface);
    assert_eq!(names_in(&folder.join("closed/inner")), ["file", "pipe"]);
    assert_eq!(names_in(&files).len(), 2);
    assert_eq!(names_in(&home.0.join("data/Trash/info")).len(), 2, "the note of what stayed is gone");
}

fn no_trash() {
    let home = Home::isolated("no-trash");
    let file = home.0.join("project/file");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "text").unwrap();
    // The settings are a file, so no folder can be made in there.
    let (child, mut interface) = start(at_home(&home).env("XDG_DATA_HOME", home.0.join("settings")));
    interface.open(file.parent().unwrap(), false);
    assert_refused(&trash(&mut interface, &file), "Not a directory");
    end(child, interface);
    assert_eq!(fs::read_to_string(file).unwrap(), "text");
}

fn replaced() {
    let home = Home::isolated("trash-replaced");
    let (folder, data) = (home.0.join("project"), home.0.join("data"));
    fs::create_dir(&folder).unwrap();
    let (child, mut interface) = start(&mut at_home(&home));
    interface.open(&folder, false);
    let path = folder.join("a");
    // Some disks give the new file the number of the old one.
    for becomes_folder in [false, true] {
        fs::write(&path, "asked about").unwrap();
        let identity = identity(&mut interface, &path).unwrap();
        fs::remove_file(&path).unwrap();
        if becomes_folder {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, "another").unwrap();
        }
        let answer = interface.ask(Request::Trash { path: text_of(&path), identity });
        assert_refused(&answer, "it was replaced after you were asked");
        assert!(path.exists());
        assert_eq!(names_in(&data.join("Trash/files")).len() + names_in(&data.join("Trash/info")).len(), 0);
    }
    end(child, interface);
}

/// A save replaces the file. If the question came first, it would be about a file that is gone.
fn after_saves() {
    let home = Home::isolated("trash-saves");
    let file = home.0.join("project/file");
    fs::create_dir(file.parent().unwrap()).unwrap();
    let (child, mut interface) = start(&mut at_home(&home));
    interface.open(file.parent().unwrap(), false);
    let mut old = String::new();
    fs::write(&file, &old).unwrap();
    for size in 1..6 {
        let text = "x".repeat(size << 20);
        let save = interface.request(save_request(&file, &text, Some(stamp(&old))));
        let asked = identity(&mut interface, &file);
        assert_eq!(interface.answer(save), saved(&text));
        assert_eq!(asked, identity(&mut interface, &file));
        old = text;
    }
    end(child, interface);
}

/// A backend that sees `place` as a disk of its own, made by the script `mount`. Another script, `prepare`, begins at the top of it.
/// Afterwards, the backend has no more rights than any program of a user.
pub fn with_mount(home: &Home, place: &Path, mount: &str, prepare: &str) -> Command {
    let script = format!(
        "{mount} && cd \"$1\" && {prepare} && exec setpriv --bounding-set=-all --inh-caps=-all \"$0\" --backend"
    );
    let mut command = Command::new("unshare");
    command.args(["--user", "--map-root-user", "--mount", "sh", "-c", &script]);
    command.arg(env::current_exe().unwrap()).arg(place);
    command.env("HOME", &home.0).env_remove("XDG_DATA_HOME");
    command
}

/// The home itself becomes the disk, with a trash in `data`.
pub fn at_home(home: &Home) -> Command {
    let mut command = with_mount(home, &home.0, "mount --bind \"$1\" \"$1\"", "true");
    command.env("XDG_DATA_HOME", home.0.join("data"));
    command
}

/// Another disk than that of the home, which is gone when the backend ends. At first there is only `project/a`. Returns it too, as others
/// see it.
fn with_disk(home: &Home, prepare: &str) -> (Child, Interface, PathBuf) {
    let disk = home.0.join("disk");
    fs::create_dir(&disk).unwrap();
    let prepare = format!("mkdir project && echo mine > project/a && {prepare}");
    let (child, mut interface) = start(&mut with_mount(home, &disk, "mount -t tmpfs -o size=1m none \"$1\"", &prepare));
    interface.open(&disk.join("project"), false);
    let seen = PathBuf::from(format!("/proc/{}/root{}", child.id(), disk.display()));
    assert!(seen.join("project/a").exists());
    (child, interface, seen)
}

fn own_trash() {
    for (name, prepare, place) in [
        ("plain", "true", ".Trash-0"),
        ("shared", "mkdir -m 1777 .Trash", ".Trash/0"),
        ("shared-open-user", "mkdir -m 1777 .Trash && mkdir -m 755 .Trash/0", ".Trash-0"),
        ("not-safe", "mkdir -m 777 .Trash", ".Trash-0"),
        ("link", "mkdir -m 1777 other && ln -s other .Trash", ".Trash-0"),
        // The same disk at two places. The system renames nothing from one to the other.
        ("mounted-twice", "mkdir data && mount --bind data data && export XDG_DATA_HOME=\"$1/data\"", ".Trash-0"),
    ] {
        let home = Home::isolated(&format!("trash-{name}"));
        let (child, mut interface, disk) = with_disk(&home, prepare);
        let number = fs::metadata(disk.join("project/a")).unwrap().ino();
        assert_eq!(trash(&mut interface, &home.0.join("disk/project/a")), Ok(Response::Done), "{name}");
        assert_eq!(names_in(&disk.join("project")).len(), 0);
        assert_eq!(fs::metadata(disk.join(place).join("files/a")).unwrap().ino(), number, "{name}: a copy");
        for folder in ["", "files", "info"] {
            assert_eq!(fs::metadata(disk.join(place).join(folder)).unwrap().mode() & 0o777, 0o700, "{name}: {folder}");
        }
        if name == "shared-open-user" {
            assert_eq!(fs::metadata(disk.join(".Trash/0")).unwrap().mode() & 0o777, 0o755);
            assert!(names_in(&disk.join(".Trash/0")).is_empty());
        }
        let info = fs::read_to_string(disk.join(place).join("info/a.trashinfo")).unwrap();
        assert!(info.contains("\nPath=project/a\n"), "{name}: {info}");
        assert!(!home.0.join(".local").exists());
        end(child, interface);
    }
}

fn private_trash() {
    for mode in [0o755, 0o710, 0o701] {
        let home = Home::isolated(&format!("trash-public-home-{mode:o}"));
        let source = home.0.join("project/a");
        let trash_folder = home.0.join("data/Trash");
        fs::create_dir(source.parent().unwrap()).unwrap();
        fs::set_permissions(source.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&source, "mine").unwrap();
        fs::create_dir_all(trash_folder.join("files")).unwrap();
        fs::create_dir_all(trash_folder.join("info")).unwrap();
        fs::set_permissions(&trash_folder, fs::Permissions::from_mode(mode)).unwrap();
        let (child, mut interface) = start(&mut at_home(&home));
        interface.open(source.parent().unwrap(), false);
        let reason = format!("{}: the trash folder Trash is not private", text_of(&source));
        assert_eq!(trash(&mut interface, &source), Err(Failure::Failed(reason)));
        assert_eq!(fs::read_to_string(&source).unwrap(), "mine");
        assert_eq!(fs::metadata(&trash_folder).unwrap().mode() & 0o777, mode);
        assert_eq!(names_in(&trash_folder.join("files")).len() + names_in(&trash_folder.join("info")).len(), 0);
        end(child, interface);
    }
    for mode in [0o755, 0o710, 0o701] {
        let home = Home::isolated(&format!("trash-public-disk-{mode:o}"));
        let prepare = format!("chmod 700 project && mkdir -m {mode:o} .Trash-0");
        let (child, mut interface, disk) = with_disk(&home, &prepare);
        let source = home.0.join("disk/project/a");
        assert_refused(&trash(&mut interface, &source), "not private");
        assert_eq!(fs::read_to_string(disk.join("project/a")).unwrap(), "mine\n");
        assert_eq!(fs::metadata(disk.join(".Trash-0")).unwrap().mode() & 0o777, mode);
        assert_eq!(names_in(&disk.join(".Trash-0")).len(), 0);
        end(child, interface);
    }
}

fn ordinary_children() {
    let home = Home::isolated("trash-ordinary-home");
    let source = home.0.join("project/a");
    let trash_folder = home.0.join("data/Trash");
    fs::create_dir(source.parent().unwrap()).unwrap();
    fs::write(&source, "mine").unwrap();
    fs::create_dir_all(trash_folder.join("files")).unwrap();
    fs::create_dir_all(trash_folder.join("info")).unwrap();
    fs::set_permissions(&trash_folder, fs::Permissions::from_mode(0o700)).unwrap();
    for folder in ["files", "info"] {
        fs::set_permissions(trash_folder.join(folder), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (child, mut interface) = start(&mut at_home(&home));
    interface.open(source.parent().unwrap(), false);
    assert_eq!(trash(&mut interface, &source), Ok(Response::Done));
    assert_eq!(fs::read_to_string(trash_folder.join("files/a")).unwrap(), "mine");
    for folder in ["files", "info"] {
        assert_eq!(fs::metadata(trash_folder.join(folder)).unwrap().mode() & 0o777, 0o755);
    }
    end(child, interface);

    let home = Home::isolated("trash-ordinary-disk");
    let prepare = "mkdir -m 700 .Trash-0 && mkdir -m 755 .Trash-0/files .Trash-0/info";
    let (child, mut interface, disk) = with_disk(&home, prepare);
    assert_eq!(trash(&mut interface, &home.0.join("disk/project/a")), Ok(Response::Done));
    assert_eq!(fs::read_to_string(disk.join(".Trash-0/files/a")).unwrap(), "mine\n");
    for folder in ["files", "info"] {
        assert_eq!(fs::metadata(disk.join(".Trash-0").join(folder)).unwrap().mode() & 0o777, 0o755);
    }
    end(child, interface);
}

fn home_link() {
    for mode in [0o700, 0o755] {
        let home = Home::isolated(&format!("trash-home-link-{mode:o}"));
        let source = home.0.join("project/a");
        let data = home.0.join("data");
        let target = home.0.join("linked-trash");
        fs::create_dir(source.parent().unwrap()).unwrap();
        fs::write(&source, "mine").unwrap();
        fs::create_dir(&data).unwrap();
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(mode)).unwrap();
        symlink(&target, data.join("Trash")).unwrap();
        let (child, mut interface) = start(&mut at_home(&home));
        interface.open(source.parent().unwrap(), false);
        let answer = trash(&mut interface, &source);
        if mode == 0o700 {
            assert_eq!(answer, Ok(Response::Done));
            assert_eq!(fs::read_to_string(target.join("files/a")).unwrap(), "mine");
        } else {
            assert_refused(&answer, "not private");
            assert_eq!(fs::read_to_string(&source).unwrap(), "mine");
            assert_eq!(names_in(&target).len(), 0);
        }
        assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, mode);
        end(child, interface);
    }
}

fn no_copy() {
    for (name, prepare, reason) in [
        ("closed", "chmod 555 .", "Permission denied"),
        ("other-link", "mkdir -m 700 other && ln -s other .Trash-0", "Not a directory"),
        ("files-link", "mkdir -m 700 other .Trash-0 && ln -s ../other .Trash-0/files", "files there: Not a directory"),
        ("info-link", "mkdir -m 700 other .Trash-0 && ln -s ../other .Trash-0/info", "info there: Not a directory"),
        ("theirs", "mkdir .Trash-0 && mount --bind /usr .Trash-0", "belongs to someone else"),
    ] {
        let home = Home::isolated(&format!("trash-{name}"));
        let (child, mut interface, disk) = with_disk(&home, prepare);
        let answer = trash(&mut interface, &home.0.join("disk/project/a"));
        assert_refused(&answer, "its disk has no trash that you can write to");
        assert_refused(&answer, reason);
        assert_eq!(fs::read_to_string(disk.join("project/a")).unwrap(), "mine\n");
        assert_eq!(fs::read_dir(disk.join("other")).map_or(0, Iterator::count), 0, "nothing is left behind");
        assert!(!home.0.join(".local").exists());
        end(child, interface);
    }
}

/// Whoever empties the trash deletes all that is in there, also what belongs to another disk.
fn mounted() {
    let home = Home::isolated("trash-mounted");
    // The system writes some of these signs in another way in its list. The file `a` is only the beginning of it.
    let name = "a \\\t\n\u{e4}";
    let prepare = "f=\"project/$(printf 'a \\\\\\t\\n\\303\\244')\" && mkdir -p other \"$f/in/x\" && echo theirs > other/file && \
                   mount --bind other \"$f/in/x\"";
    let (child, mut interface, disk) = with_disk(&home, prepare);
    let mut go = |name: &str| trash(&mut interface, &home.0.join("disk/project").join(name));
    for name in [name.to_owned(), format!("{name}/in"), format!("{name}/in/x")] {
        assert_refused(&go(&name), "something else is mounted in it");
    }
    assert_eq!(go("a"), Ok(Response::Done));
    assert_eq!(fs::read_to_string(disk.join("project").join(name).join("in/x/file")).unwrap(), "theirs\n");
    end(child, interface);
}

fn mounted_twice() {
    // At the second path is the whole disk, or only a part of it. What is mounted at the same place of another disk does not count.
    for (name, part, path) in [("whole", ".", "second/project"), ("part", "project", "second")] {
        let home = Home::isolated(&format!("trash-twice-{name}"));
        let prepare = format!(
            "mkdir -p project/part/dir project/free second && mount --bind {part} second && \
             mount -t tmpfs none {path}/part/dir && echo theirs > {path}/part/dir/file && \
             mkdir other && mount -t tmpfs none other && mkdir -p other/project/free && mount -t tmpfs none other/project/free"
        );
        let (child, mut interface, disk) = with_disk(&home, &prepare);
        let mut go = |name: &str| trash(&mut interface, &home.0.join("disk/project").join(name));
        assert_refused(&go("part"), "something else is mounted in it");
        assert_eq!(go("free"), Ok(Response::Done));
        assert_eq!(names_in(&disk.join("project")), ["a", "part"]);
        assert_eq!(fs::read_to_string(disk.join(path).join("part/dir/file")).unwrap(), "theirs\n");
        end(child, interface);
    }
}

/// Without its notes, nobody can bring back what is in the trash.
fn itself() {
    let home = Home::isolated("trash-itself");
    let (child, mut interface, disk) = with_disk(&home, "true");
    let top = home.0.join("disk");
    assert_eq!(trash(&mut interface, &top.join("project/a")), Ok(Response::Done));
    interface.open(&top, false);
    for name in [".Trash-0/info", ".Trash-0/files", ".Trash-0"] {
        assert_refused(&trash(&mut interface, &top.join(name)), "the trash needs it, or is in it");
        assert_eq!(names_in(&disk.join(".Trash-0/info")), ["a.trashinfo"], "{name}");
        assert_eq!(names_in(&disk.join(".Trash-0/files")), ["a"], "{name}");
    }
    end(child, interface);
}

fn explained() {
    for (name, prepare, folder, reason) in [
        // As in a container, whose files are changed in a layer above them.
        (
            "layers",
            "mkdir project/b up work && mount -t overlay none -o lowerdir=project,upperdir=up,workdir=work project",
            "b",
            "its file system would have to copy it to the trash",
        ),
        (
            "inside",
            "export XDG_DATA_HOME=\"$1/project/data\" && mkdir project/data",
            "data",
            "the trash needs it, or is in it",
        ),
        (
            "full",
            "mkdir project/b && ! cat /dev/zero > rest",
            "b",
            "the note about it cannot be written in the trash: No space left",
        ),
    ] {
        let home = Home::isolated(&format!("trash-{name}"));
        let (child, mut interface, disk) = with_disk(&home, prepare);
        assert_refused(&trash(&mut interface, &home.0.join("disk/project").join(folder)), reason);
        assert!(disk.join("project").join(folder).is_dir());
        for trash in [".Trash-0", "project/.Trash-0", "project/data/Trash"].map(|trash| disk.join(trash)) {
            assert!(!trash.exists() || names_in(&trash.join("files")).len() + names_in(&trash.join("info")).len() == 0);
        }
        end(child, interface);
    }
}

/// Btrfs has parts that look like other disks and are not mounted. Where the tests are on another file system, there is nothing to try.
fn subvolume() {
    let home = Home::isolated("trash-subvolume");
    let folder = home.0.join("project");
    let made = Command::new("btrfs").args(["subvolume", "create"]).arg(&folder).output();
    if !made.is_ok_and(|made| made.status.success()) {
        return;
    }
    fs::write(folder.join("a"), "mine").unwrap();
    let (child, mut interface) = start(&mut at_home(&home));
    interface.open(&folder, false);
    assert_refused(&trash(&mut interface, &folder.join("a")), "a part of the disk that has no trash of its own");
    end(child, interface);
    assert_eq!(names_in(&folder), ["a"]);
}
