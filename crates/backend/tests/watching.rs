//! What the interface hears when other programs change the open folder.

mod support;

use proptest::prelude::*;
use protocol::{Entry, Event, Request, Response, Stamp, ToolState};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use std::{array, fs, thread};
use support::{Interface, PATIENCE, empty_folder, stamp, text_of};

#[test]
fn history_keeps_up_to_128_paths_across_watcher_batches_and_saves() {
    let files: Vec<_> = (0..129).map(|n| PathBuf::from(n.to_string())).collect();
    for count in [1, 127, 128, 129] {
        for split in 0..count {
            let pending = files[..split].to_vec();
            let changes = backend::history_paths(pending, files[split..count].iter().cloned());
            assert_eq!(changes.as_deref(), (count <= 128).then_some(&files[..count]));
        }
    }
    // A missed batch cancels a partial list. An oversized batch need not even be copied.
    assert!(backend::history_paths(vec![files[0].clone()], std::iter::empty()).is_none());
    assert!(backend::history_paths(Vec::new(), files.iter().map(|_| panic!("copied"))).is_none());
}

/// What an interface knows about a folder if it only listens to the news: which entries each folder has, and each file's stamp.
#[derive(Default)]
struct Picture {
    folders: BTreeMap<String, Vec<Entry>>,
    stamps: HashMap<String, Option<Stamp>>,
}

impl Picture {
    /// Lists a folder and those inside it, as if the user had unfolded all of them.
    fn list(&mut self, interface: &mut Interface, folder: String) {
        self.folders.remove(&folder);
        // The folder may be gone again. Then news about its parent follows.
        let Ok(Response::Entries(entries)) = interface.ask(Request::ReadDir { path: folder.clone() }) else { return };
        for entry in entries.iter().filter(|entry| entry.is_dir) {
            self.list(interface, text_of(&Path::new(&folder).join(&entry.name)));
        }
        self.folders.insert(folder, entries);
    }

    fn hear(&mut self, interface: &mut Interface, event: Event) {
        match event {
            Event::DirChanged { path } => self.list(interface, path),
            Event::FileChanged { path, stamp } => {
                // This also means that every file known below this path is gone.
                self.stamps.retain(|known, _| !Path::new(known).starts_with(&path));
                self.stamps.insert(path, stamp);
            }
            Event::Tool { state: ToolState::Ready, .. } => {}
            other => panic!("unexpected news: {other:?}"),
        }
    }

    /// Fails if the news ends before it is enough.
    fn listen_until_right(&mut self, interface: &mut Interface, folder: &Path) {
        while !self.is_right(folder) {
            let event = interface.next_news();
            self.hear(interface, event);
            // Comparing with the disk is slow, so listen to everything there is before doing it again.
            while interface.has_news() {
                let event = interface.next_news();
                self.hear(interface, event);
            }
        }
    }

    /// Whether everything looks here as it does on the disk.
    fn is_right(&self, folder: &Path) -> bool {
        let is_there = |(path, stamp): (&String, &Option<Stamp>)| stamp.is_none() || Path::new(path).is_file();
        self.stamps.iter().all(is_there) && self.knows(folder)
    }

    /// Whether everything on the disk below `folder` is known here.
    fn knows(&self, folder: &Path) -> bool {
        let mut names = Vec::new();
        for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
            let path = entry.path();
            let is_dir = path.is_dir();
            let right = match is_dir {
                true => self.knows(&path),
                false => self.stamps.get(&text_of(&path)) == Some(&Some(Stamp::of(&fs::read(&path).unwrap()))),
            };
            if !right {
                return false;
            }
            names.push((!is_dir, entry.file_name().into_string().unwrap()));
        }
        names.sort();
        let known = self.folders.get(&text_of(folder)).into_iter().flatten();
        known.map(|entry| (!entry.is_dir, entry.name.clone())).eq(names)
    }
}

/// Something another program does. The numbers choose from a few names, so that the steps often meet.
#[derive(Clone, Debug)]
enum Step {
    Write {
        place: usize,
        text: String,
    },
    MakeFolder {
        place: usize,
    },
    Delete {
        place: usize,
    },
    Rename {
        from: usize,
        to: usize,
    },
    /// Moves a folder with a file in it into the project. The system reports only the folder.
    MoveIn {
        place: usize,
    },
}

const PLACES: [&str; 7] = ["a", "b", "a/a", "a/b", "b/a", "a/a/a", "a/a/b"];

fn any_step() -> impl Strategy<Value = Step> {
    let place = || 0..PLACES.len();
    prop_oneof![
        3 => (place(), "[xy]{0,2}").prop_map(|(place, text)| Step::Write { place, text }),
        3 => place().prop_map(|place| Step::MakeFolder { place }),
        1 => place().prop_map(|place| Step::Delete { place }),
        2 => (place(), place()).prop_map(|(from, to)| Step::Rename { from, to }),
        1 => place().prop_map(|place| Step::MoveIn { place }),
    ]
}

/// Steps that make no sense, such as writing a file into a missing folder, fail and change nothing.
fn carry_out(step: &Step, folder: &Path, outside: &Path) {
    let at = |place: &usize| folder.join(PLACES[*place]);
    let _ = match step {
        Step::Write { place, text } => fs::write(at(place), text),
        Step::MakeFolder { place } => fs::create_dir(at(place)),
        Step::Delete { place } => fs::remove_dir_all(at(place)).or_else(|_| fs::remove_file(at(place))),
        Step::Rename { from, to } => fs::rename(at(from), at(to)),
        Step::MoveIn { place } => {
            let new = outside.join("new");
            let _ = fs::create_dir_all(new.join("a"));
            let _ = fs::write(new.join("a/a"), "moved in");
            fs::rename(new, at(place))
        }
    };
}

proptest! {
    // Each step towards a shorter example of a failure can take all of `PATIENCE`, so there are only a few.
    #![proptest_config(ProptestConfig { cases: 40, max_shrink_iters: 3, ..ProptestConfig::default() })]

    /// Whatever other programs do, the news is enough to know every folder's entries and every file's content.
    #[test]
    fn an_interface_that_listens_knows_what_is_on_the_disk(steps in prop::collection::vec(any_step(), 1..30)) {
        let folder = empty_folder("model");
        let outside = empty_folder("model-outside");
        let (mut interface, end) = Interface::with_backend();
        interface.open(&folder, false);
        let mut picture = Picture::default();
        picture.list(&mut interface, text_of(&folder));

        // Listening in between matters: only a file that was heard of can be missed when it goes away.
        for some in steps.chunks(10) {
            some.iter().for_each(|step| carry_out(step, &folder, &outside));
            picture.listen_until_right(&mut interface, &folder);
        }
        interface.end(end);
    }
}

/// The backend looks into new folders while another program is still filling them. No file may slip through.
#[test]
fn files_made_while_the_backend_looks_at_their_new_folder_are_noticed() {
    let folder = empty_folder("busy");
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    let mut picture = Picture::default();
    picture.list(&mut interface, text_of(&folder));

    let backend_has_looked = AtomicBool::new(false);
    let start = Instant::now();
    thread::scope(|scope| {
        scope.spawn(|| {
            let folders: [_; 20] = array::from_fn(|number| folder.join(number.to_string()));
            folders.iter().for_each(|new| fs::create_dir(new).unwrap());
            for number in 0.. {
                folders.iter().for_each(|new| fs::write(new.join(number.to_string()), "").unwrap());
                // If the wait below fails, nobody sets this.
                if backend_has_looked.load(Ordering::Relaxed) || start.elapsed() > PATIENCE {
                    break;
                }
            }
        });
        let event = interface.wait_for(|event| !matches!(event, Event::Tool { .. }));
        picture.hear(&mut interface, event);
        backend_has_looked.store(true, Ordering::Relaxed);
    });
    picture.listen_until_right(&mut interface, &folder);
}

#[test]
fn a_deleted_file_is_reported_as_gone_even_if_a_file_took_the_place_of_its_folder() {
    let folder = empty_folder("gone");
    fs::create_dir(folder.join("a")).unwrap();
    fs::write(folder.join("a/file.txt"), "text").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);

    fs::remove_dir_all(folder.join("a")).unwrap();
    fs::write(folder.join("a"), "").unwrap();
    let file = folder.join("a/file.txt");
    interface.wait_for(|event| match event {
        Event::FileChanged { path, stamp: None } if Path::new(path) == file => true,
        // macOS may forget what was in a folder that is gone by the time it reports the changes.
        Event::FileChanged { path, .. } => cfg!(target_os = "macos") && file.parent() == Some(Path::new(path)),
        _ => false,
    });
}

/// Many tools build a new folder beside the old one, and then swap them.
#[test]
fn files_of_a_folder_that_was_swapped_for_another_are_reported_as_gone() {
    let folder = empty_folder("swapped");
    fs::create_dir(folder.join("a")).unwrap();
    fs::write(folder.join("a/old.txt"), "text").unwrap();
    fs::create_dir(folder.join("new")).unwrap();
    fs::write(folder.join("new/new.txt"), "text").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);

    fs::rename(folder.join("a"), folder.join("old")).unwrap();
    fs::rename(folder.join("new"), folder.join("a")).unwrap();
    let [a, new] = ["a", "a/new.txt"].map(|name| text_of(&folder.join(name)));
    interface.wait_for(|event| *event == Event::FileChanged { path: a.clone(), stamp: None });
    interface.wait_for(|event| *event == Event::FileChanged { path: new.clone(), stamp: Some(stamp("text")) });
}

/// Linux only: Windows does not let anyone rename the open folder, and macOS would not say that it was swapped.
#[cfg(target_os = "linux")]
#[test]
fn an_open_folder_that_was_swapped_for_an_empty_one_is_reported() {
    let folder = empty_folder("open-swapped");
    let new = empty_folder("open-swapped-new");
    fs::write(folder.join("file"), "").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::rename(&folder, empty_folder("open-swapped-old")).unwrap();
    fs::rename(new, &folder).unwrap();
    interface.wait_for(|event| *event == Event::FileChanged { path: text_of(&folder), stamp: None });
}

/// Makes a folder the way Cargo makes `target`: the mark is already in it when it gets its name.
fn make_cargo_target(target: &Path) {
    let unnamed = target.with_file_name("targetXYZ");
    fs::create_dir(&unnamed).unwrap();
    fs::write(unnamed.join("CACHEDIR.TAG"), "").unwrap();
    fs::rename(unnamed, target).unwrap();
}

#[test]
fn what_tools_write_for_themselves_is_not_reported() {
    let folder = empty_folder("ignored");
    let ignored =
        [".git", ".cache", ".zig-cache", "sub/.git", "target", "new-target/target"].map(|name| folder.join(name));
    for name in &ignored[..4] {
        fs::create_dir_all(name).unwrap();
    }
    // Cargo does not mark a folder that somebody else made for it.
    fs::create_dir(&ignored[4]).unwrap();
    fs::write(ignored[4].join(".rustc_info.json"), "").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);

    // A build that starts later makes its folder only then.
    fs::create_dir(folder.join("new-target")).unwrap();
    make_cargo_target(&ignored[5]);
    // The tree must show the new folder, though not what happens inside.
    let parent = text_of(&folder.join("new-target"));
    interface.wait_for(|event| *event == Event::DirChanged { path: parent.clone() });

    for name in &ignored {
        fs::create_dir(name.join("made")).unwrap();
        fs::write(name.join("made/file"), "").unwrap();
    }
    // News comes in the order of the changes, so nothing about the others can follow after this.
    let last = text_of(&folder.join("last"));
    fs::write(&last, "").unwrap();
    loop {
        match interface.next_news() {
            Event::FileChanged { path, .. } if path == last => break,
            Event::FileChanged { path, .. } | Event::DirChanged { path } => {
                let inside = ignored.iter().any(|name| Path::new(&path).starts_with(name));
                assert!(!inside, "{path} should be ignored");
            }
            _ => {}
        }
    }
}

#[test]
fn a_folder_that_only_looks_like_a_build_folder_is_watched() {
    // The open folder may itself be inside a folder that would be ignored.
    let folder = empty_folder("not-ignored/.cache/project");
    for name in ["target", "git"] {
        fs::create_dir(folder.join(name)).unwrap();
    }
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    for name in ["target/file", "git/file"] {
        let path = text_of(&folder.join(name));
        fs::write(&path, "text").unwrap();
        interface.wait_for(|event| *event == Event::FileChanged { path: path.clone(), stamp: Some(stamp("text")) });
    }
}

/// Only Linux says exactly what happened to a folder. macOS calls one that was made lately new with every change.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_that_only_got_other_permissions_is_not_reported() {
    use std::os::unix::fs::PermissionsExt;
    let folder = empty_folder("permissions");
    fs::create_dir(folder.join("sub")).unwrap();
    fs::write(folder.join("sub/file"), "").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::set_permissions(folder.join("sub"), fs::Permissions::from_mode(0o700)).unwrap();
    // It comes after everything that the first change could cause, because news of one moment is in the order of the names.
    let last = text_of(&folder.join("z last"));
    fs::write(&last, "").unwrap();
    let mut heard = Vec::new();
    interface.wait_for(|event| {
        heard.push(event.clone());
        matches!(event, Event::FileChanged { path, .. } if *path == last)
    });
    let sub = folder.join("sub");
    let about_sub = |event: &&Event| match event {
        Event::FileChanged { path, .. } | Event::DirChanged { path } => Path::new(path).starts_with(&sub),
        _ => false,
    };
    assert_eq!(heard.iter().find(about_sub), None);
}

/// At most the one message that was being sent may still arrive, even in the middle of a long report.
#[test]
fn opening_another_folder_ends_the_news_about_the_first() {
    let [first, second, outside] = ["first", "second", "first-outside"].map(empty_folder);
    for number in 0..3000 {
        fs::write(outside.join(number.to_string()), "").unwrap();
    }
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&first, false);
    // All of it appears at once, so that the backend has thousands of files to report.
    fs::rename(outside, first.join("new")).unwrap();
    interface.wait_for(|event| matches!(event, Event::FileChanged { .. }));
    interface.open(&second, false);
    // The rest of the news came before the answer.
    interface.news.clear();

    let path = text_of(&second.join("file"));
    fs::write(&path, "").unwrap();
    let mut late = Vec::new();
    interface.wait_for(|event| {
        let is_last = matches!(event, Event::FileChanged { path: changed, .. } if *changed == path);
        if matches!(event, Event::FileChanged { path, .. } if Path::new(path).starts_with(&first)) {
            late.push(event.clone());
        }
        is_last
    });
    assert!(late.len() <= 1, "{} late messages", late.len());
}

#[test]
fn the_user_hears_that_the_open_folder_is_gone() {
    let folder = empty_folder("deleted-folder");
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::remove_dir_all(&folder).unwrap();
    let state = interface.wait_for(|event| matches!(event, Event::Tool { state: ToolState::Stopped { .. }, .. }));
    assert!(format!("{state:?}").contains("folder is gone"), "{state:?}");
}

#[test]
fn a_file_rewritten_in_place_is_reported() {
    let folder = empty_folder("rewritten");
    let path = text_of(&folder.join("file.txt"));
    fs::write(&path, "old").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::write(&path, "new").unwrap();
    interface.wait_for(|event| *event == Event::FileChanged { path: path.clone(), stamp: Some(stamp("new")) });
}

#[cfg(unix)]
#[test]
fn a_folder_opened_through_a_link_is_watched_but_links_inside_it_are_not_followed() {
    use std::os::unix::fs::symlink;
    let folder = empty_folder("linked");
    for name in ["real", "elsewhere"] {
        fs::create_dir(folder.join(name)).unwrap();
    }
    let link = folder.join("link");
    symlink("real", &link).unwrap();
    symlink("../elsewhere", link.join("inside")).unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&link, false);

    // News is sorted by name, so news from behind the link called "inside" would come before "last".
    let last = link.join("last");
    fs::write(folder.join("elsewhere/file"), "").unwrap();
    // Changes the link itself, but not where it leads.
    if cfg!(target_os = "linux") {
        assert!(std::process::Command::new("touch").arg("-h").arg(link.join("inside")).status().unwrap().success());
    }
    fs::write(&last, "").unwrap();
    // macOS may call the link itself new, because it was just made.
    let is_the_link = |path: &str| cfg!(target_os = "macos") && Path::new(path) == link.join("inside");
    let news = interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if !is_the_link(path)));
    assert_eq!(news, Event::FileChanged { path: text_of(&last), stamp: Some(support::stamp_at(&last, "")) });

    fs::write(folder.join("elsewhere/file"), "text").unwrap();
    let file_link = text_of(&link.join("to-a-file"));
    symlink("../elsewhere/file", &file_link).unwrap();
    let stamp = Some(support::stamp_at(Path::new(&file_link), "text"));
    interface.wait_for(|event| *event == Event::FileChanged { path: file_link.clone(), stamp });
}

/// The window must hear of it. Otherwise it would save into a file that the user has never seen.
#[cfg(unix)]
#[test]
fn a_file_that_became_a_link_to_an_equal_file_is_reported_as_changed() {
    let temporary = tempfile::tempdir().unwrap();
    let folder = temporary.path().canonicalize().unwrap();
    let file = folder.join("file");
    for name in ["file", "other"] {
        fs::write(folder.join(name), "same").unwrap();
    }
    let (mut interface, end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("other", &file).unwrap();
    let is_there =
        |event: &Event| matches!(event, Event::FileChanged { path, stamp: Some(_) } if Path::new(path) == file);
    let news = interface.wait_for(is_there);
    assert_eq!(news, Event::FileChanged { path: text_of(&file), stamp: Some(support::stamp_at(&file, "same")) });
    assert_ne!(support::stamp_at(&file, "same"), stamp("same"));
    interface.end(end);
}

/// On some systems `/home` is a link, so this is where all projects are.
#[cfg(unix)]
#[test]
fn a_folder_below_a_link_is_watched() {
    let folder = empty_folder("below-a-link");
    fs::create_dir_all(folder.join("real/project/a")).unwrap();
    std::os::unix::fs::symlink("real", folder.join("link")).unwrap();
    let project = folder.join("link/project");
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&project, false);
    for name in ["file", "a/file"] {
        let path = text_of(&project.join(name));
        fs::write(&path, "text").unwrap();
        let stamp = Some(support::stamp_at(Path::new(&path), "text"));
        interface.wait_for(|event| *event == Event::FileChanged { path: path.clone(), stamp });
    }
}

/// The system still has news about what was in the folder when a link is there already.
#[cfg(unix)]
#[test]
fn a_link_that_takes_the_place_of_a_folder_leads_nowhere() {
    let folder = empty_folder("replaced-by-link");
    let outside = empty_folder("replaced-by-link-outside");
    for (parent, file) in [(folder.join("a/b"), "old"), (outside.join("b"), "private")] {
        fs::create_dir_all(&parent).unwrap();
        fs::write(parent.join(file), "").unwrap();
    }
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::remove_dir_all(folder.join("a")).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("a")).unwrap();

    for name in ["last-1", "last-2"] {
        // News is sorted by name, so news from behind the link would come before this.
        let last = text_of(&folder.join(name));
        fs::write(&last, "").unwrap();
        loop {
            match interface.next_news() {
                Event::FileChanged { path, .. } if path == last => break,
                Event::FileChanged { path, .. } | Event::DirChanged { path } => {
                    assert!(!path.ends_with("private"), "{path} is outside the open folder");
                }
                _ => {}
            }
        }
        fs::write(outside.join("b/private"), "new").unwrap();
    }
}

/// A file that does not fit into a document still counts as changed, so an open tab can say so.
#[test]
fn a_file_that_grows_too_large_is_reported() {
    let folder = empty_folder("huge");
    let file = folder.join("file.txt");
    fs::write(&file, "small").unwrap();
    let outside = empty_folder("huge-outside").join("file.txt");
    fs::write(&outside, vec![b'x'; text::MAX_BYTES * 2]).unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::rename(outside, &file).unwrap();
    let news = interface.wait_for(|event| matches!(event, Event::FileChanged { .. }));
    assert!(matches!(news, Event::FileChanged { stamp: Some(new), .. } if new != stamp("small")), "{news:?}");
}

/// Reading a pipe waits until another program writes to it, so looking at this one would end all news.
#[cfg(unix)]
#[test]
fn a_pipe_made_in_the_folder_does_not_stop_the_news() {
    let folder = empty_folder("new-pipe");
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    assert!(std::process::Command::new("mkfifo").arg(folder.join("a-pipe")).status().unwrap().success());
    let file = folder.join("file.txt");
    fs::write(&file, "").unwrap();
    let news = interface.wait_for(|event| matches!(event, Event::FileChanged { .. }));
    assert_eq!(news, Event::FileChanged { path: text_of(&file), stamp: Some(stamp("")) });
}

/// Only Linux needs the right to read each folder.
#[cfg(target_os = "linux")]
#[test]
fn the_user_hears_about_a_folder_that_cannot_be_watched() {
    use std::os::unix::fs::PermissionsExt;
    let folder = empty_folder("unreadable");
    let [closed, open] = ["closed", "open"].map(|name| folder.join(name));
    fs::create_dir(&open).unwrap();
    fs::create_dir(&closed).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let (mut interface, _end) = Interface::with_backend();
    interface.open(&folder, false);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();

    let state = interface.wait_for(|event| matches!(event, Event::Tool { .. }));
    let Event::Tool { state: ToolState::Stopped { last_error }, .. } = &state else { panic!("no warning: {state:?}") };
    assert!(last_error.contains("may be missed") && last_error.contains(&text_of(&closed)), "{last_error}");
    // The rest of the folder is still watched.
    let path = text_of(&open.join("file.txt"));
    fs::write(&path, "").unwrap();
    interface.wait_for(|event| *event == Event::FileChanged { path: path.clone(), stamp: Some(stamp("")) });
}
