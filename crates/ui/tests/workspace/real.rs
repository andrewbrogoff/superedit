//! A few plain stories with the real backend, real files and real pipes.

use crate::folders::root;
use crate::screen::{Screen, empty_folder};
use futures::{SinkExt, channel::mpsc, executor::block_on};
use gpui::{ScrollDelta, ScrollEvent, point, px};
use protocol::{Outbox, Request, ToBackend, ToUi, frame};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, io, thread};
use ui::Link;

/// How long a test waits for something that must happen, however slow the machine is.
pub const PATIENCE: Duration = Duration::from_secs(60);

type Last = Arc<Mutex<Option<Connection>>>;

struct Connection {
    outbox: Arc<Outbox>,
    /// Requests to start watching the folder, including the one after choosing Trust.
    opening: Arc<Mutex<Vec<u64>>>,
}

/// Runs the real backend on threads of this process, at the end of two pipes.
fn connect(last: Last) -> impl Fn() -> io::Result<Link> {
    move || {
        let (backend_input, mut to_backend) = io::pipe()?;
        let (mut from_backend, mut backend_output) = io::pipe()?;
        thread::spawn(move || {
            backend::run(backend_input, move |message| frame::write_frame(&mut backend_output, message))
        });
        let connection = Connection { outbox: Arc::new(Outbox::new()), opening: Arc::default() };
        let queue = connection.outbox.clone();
        let opening = connection.opening.clone();
        thread::spawn(move || {
            while let Some(message) = queue.next() {
                if let ToBackend::Request { id, body: Request::OpenFolder { .. } } = &message {
                    opening.lock().unwrap().push(*id);
                }
                frame::write_frame(&mut to_backend, &message).unwrap();
            }
        });
        let (mut send, receive) = mpsc::channel(16);
        let opening = connection.opening.clone();
        thread::spawn(move || {
            while let Ok(Some(message)) = frame::read_frame(&mut from_backend) {
                let answer = match &message {
                    ToUi::Response { id, .. } => Some(*id),
                    ToUi::Event(_) => None,
                };
                if block_on(send.send(message)).is_err() {
                    return;
                }
                if let Some(id) = answer {
                    opening.lock().unwrap().retain(|pending| *pending != id);
                }
            }
        });
        let outbox = connection.outbox.clone();
        *last.lock().unwrap() = Some(connection);
        Ok(Link { outbox, receive })
    }
}

pub struct Story {
    pub screen: Screen,
    pub folder: PathBuf,
    state_dir: PathBuf,
    last: Last,
}

impl Story {
    fn begin() -> Self {
        let folder = empty_folder("project");
        fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
        Self::open(folder, empty_folder("state"), "Do not trust")
    }

    /// Opens a folder, and answers whether to trust it if that is asked.
    pub fn open(folder: PathBuf, state_dir: PathBuf, answer: &str) -> Self {
        let last = Last::default();
        let mut screen = Screen::open(connect(last.clone()), &state_dir, folder.to_str().unwrap());
        // The messages come from other threads, which the test window does not expect.
        screen.cx.executor().allow_parking();
        let button = format!("button:{answer}");
        if screen.sees(&button) {
            screen.click(&button);
        }
        Self { screen, folder, state_dir, last }
    }

    /// Waits until something is so.
    #[track_caller]
    pub fn until(&mut self, what: &str, is_so: impl Fn(&mut Screen) -> bool) -> &mut Self {
        let start = Instant::now();
        while !is_so(&mut self.screen) {
            assert!(start.elapsed() < PATIENCE, "this did not happen: {what}");
            thread::sleep(Duration::from_millis(5));
            self.screen.wait(5);
        }
        self
    }

    #[track_caller]
    pub fn sees(&mut self, name: &str) -> &mut Self {
        self.until(name, |screen| screen.sees(name))
    }

    fn run_from_sign(&mut self, name: &str) {
        let button = format!("button:Run {name}");
        self.sees(&button).is_watched().screen.click(&button);
    }

    /// The file can open before the watcher starts. A run in that gap is marked out of date.
    pub fn is_watched(&mut self) -> &mut Self {
        let opening = self.last.lock().unwrap().as_ref().unwrap().opening.clone();
        self.until("the file watcher to start", |_| opening.lock().unwrap().is_empty());
        self.screen.wait(0); // Let the window handle the queued answers first.
        self
    }

    #[track_caller]
    pub fn shows(&mut self, text: &str) -> &mut Self {
        self.until(text, |screen| screen.texts().contains(&text.into()))
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.folder.join(name)).unwrap()
    }

    pub fn end(self) {
        self.screen.kill();
    }
}

const CODE: &str = "fn main() {}\n";

#[test]
fn a_file_is_opened_edited_and_saved() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE).screen.type_text("// ").press("ctrl-s");
    story.until("saved", |screen| !screen.sees("●:main.rs"));
    assert_eq!(story.read("main.rs"), format!("// {CODE}"));

    // A second one right after it, so the news of the first must not be taken for a change by someone else.
    story.screen.type_text("1").press("ctrl-s").type_text("2");
    story.until("saved", |screen| !screen.sees("●:main.rs") || screen.press("ctrl-s").sees("button:Choose"));
    assert_eq!(story.read("main.rs"), format!("// 12{CODE}"));
    story.end();
}

/// Nobody has said that the folder can be trusted. The second line of the first file is not on the disk.
#[test]
fn a_text_is_found_in_all_files_and_in_what_is_not_saved() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE);
    fs::create_dir(story.folder.join("src")).unwrap();
    fs::write(story.folder.join("src/lib.rs"), "// main is elsewhere\n").unwrap();
    fs::write(story.folder.join("picture"), b"main\0").unwrap();
    story.screen.type_text("// first").press("enter ctrl-shift-f").type_text("main").press("enter");
    let other = format!("found:{}:1:main:// main is elsewhere", std::path::Path::new("src").join("lib.rs").display());
    story.sees("found:main.rs:2:main:fn main() {}").sees(&other).sees("search says:2 lines in 2 files");
    story.sees("left out:1 file was not searched:1 not text in UTF-8");
    story.screen.click("found:main.rs:2:main:fn main() {}");
    assert_eq!(story.screen.caret(), "// first\nfn ".len());
    story.end();
}

#[test]
fn a_new_file_appears_in_the_tree_and_an_edited_one_is_followed() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE);
    fs::create_dir(story.folder.join("src")).unwrap();
    fs::write(story.folder.join("main.rs"), "theirs").unwrap();
    story.sees("tree:src").shows("theirs");
    fs::write(story.folder.join("src/lib.rs"), "").unwrap();
    story.screen.double_click("tree:src");
    story.sees("tree:lib.rs");
    story.end();
}

#[test]
fn a_file_that_grows_very_large_is_shown_in_part_and_stays_whole() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE);
    let line = "x".repeat(1023) + "\n";
    let [shown, whole] = [0, 9].map(|more| line.repeat(text::MAX_BYTES / line.len() + more));
    fs::write(story.folder.join("main.rs"), &whole).unwrap();
    let reason = "it is larger than 8 MiB, and only the first 8 MiB are shown";
    story.sees(&format!("notice:main.rs cannot be changed here: {reason}."));
    // The caret comes back into sight with the reason.
    let (position, delta) = (point(px(600.0), px(300.0)), ScrollDelta::Lines(point(0.0, -500.0)));
    story.screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    story.screen.type_text("1").press("ctrl-s");
    story.sees(&format!("note:This cannot be changed: {reason}."));
    assert!(story.screen.text() == shown && story.read("main.rs") == whole);
    story.end();
}

#[test]
fn a_file_that_was_made_just_now_is_gone_to() {
    let mut story = Story::begin();
    story.sees("tree:main.rs");
    fs::create_dir(story.folder.join("src")).unwrap();
    fs::write(story.folder.join("src/new.rs"), "new").unwrap();
    story.screen.press("ctrl-e").type_text("new");
    story.sees("chosen:new.rs:src").screen.press("enter");
    story.shows("new");
    story.end();
}

#[test]
fn a_new_project_opens_with_its_main_file() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.press("alt-shift-o").type_text("new project").press("enter");
    let name = format!("{}-new", story.folder.file_name().unwrap().display());
    story.folder.set_file_name(&name);
    let _ = fs::remove_dir_all(&story.folder);
    // The tests of the backend also make a repository, with settings for Git that are not those of the user.
    story.screen.click("button:JavaScript").click("tick:Create a Git repository:true");
    story.screen.type_text(&name).press("enter");
    story.sees(&format!("folder:{name}")).sees("button:Do not trust");
    story.screen.workspace = root(&mut story.screen);
    story.screen.click("button:Do not trust");
    story.sees("front:main.js").sees("tree:package.json");
    assert!(story.screen.text().contains("greeting") && !story.folder.join(".git").exists());
    story.end();
}

/// Tools name files by their real place, and must mean the same files as we do.
#[cfg(unix)]
#[test]
fn a_folder_has_its_real_path_however_it_was_opened() {
    let real = empty_folder("real project").canonicalize().unwrap();
    fs::create_dir(real.join("sub")).unwrap();
    let link = empty_folder("links").join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let state_dir = empty_folder("state");
    let mut story = Story::open(link.join("sub/.."), state_dir.clone(), "Do not trust");
    story.screen.press("shift-escape alt-insert").type_text("unsaved");
    crate::state_files::wait_for_file(&state_dir.join("trusted-folders.json"), "false");
    story.end();
    // It is the same folder, so its text comes back, and nobody is asked again whether they trust it.
    let mut screen = Screen::open(connect(Last::default()), &state_dir, &format!("{}/", real.display()));
    assert_eq!((screen.texts(), screen.sees("button:Do not trust")), (vec!["unsaved".into()], false));
    screen.kill();
}

/// The dialog can show the project under another name than the tree. The document is still the same file for both.
#[cfg(unix)]
#[test]
fn a_file_saved_through_a_link_is_the_one_in_the_tree() {
    let mut story = Story::begin();
    let link = empty_folder("links").join("link");
    std::os::unix::fs::symlink(&story.folder, &link).unwrap();
    story.screen.press("shift-escape alt-insert alt-1 escape").type_text("new").press("ctrl-s");
    story.screen.cx.simulate_new_path_selection(|_| Some(link.join("new.txt")));
    story.sees("tree:new.txt").until("saved", |screen| !screen.sees("●:new.txt"));
    fs::write(story.folder.join("new.txt"), "theirs").unwrap();
    story.shows("theirs").screen.double_click("tree:new.txt");
    story.screen.wait(100);
    assert_eq!(story.screen.texts(), ["theirs"]);
    story.end();
}

/// Another program puts a link where the file was, to a file with the same text. The file behind it is one that the user never saw.
#[cfg(unix)]
#[test]
fn a_file_that_became_a_link_is_changed_only_if_the_user_says_so() {
    let mut story = Story::begin();
    let file = story.folder.join("main.rs");
    let lead_to = |target: &str, text: &str| {
        fs::write(file.with_file_name(target), text).unwrap();
        std::os::unix::fs::symlink(target, file.with_file_name("new link")).unwrap();
        fs::rename(file.with_file_name("new link"), &file).unwrap();
    };
    let save = |story: &mut Story| {
        story.screen.press("ctrl-s"); // Maybe before the news is here. Then the backend notices.
        if !story.screen.sees("button:Save mine") {
            story.sees("button:Choose").screen.click("button:Choose");
        }
    };
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE).screen.type_text("mine ");
    lead_to("other.rs", CODE);
    save(&mut story);
    assert_eq!(story.read("other.rs"), CODE);
    story.screen.click("button:Save mine");
    story.until("saved", |screen| !screen.sees("●:main.rs") && !screen.sees("changed on disk:main.rs"));
    assert_eq!(story.read("other.rs"), format!("mine {CODE}"));

    story.screen.type_text("more ");
    lead_to("third.rs", &format!("mine {CODE}"));
    save(&mut story);
    story.screen.click("button:Use theirs");
    // From now on the tab is about the third file, so the next save goes there without a question.
    story.shows(&format!("mine {CODE}")).screen.press("ctrl-home").type_text("again ").press("ctrl-s");
    story.until("saved", |screen| !screen.sees("●:main.rs") && !screen.sees("changed on disk:main.rs"));
    let texts = ["other.rs", "third.rs"].map(|name| story.read(name));
    assert_eq!(texts, [format!("mine {CODE}"), format!("again mine {CODE}")]);
    assert!(file.is_symlink());
    story.end();
}

/// Linux only: Windows does not let anyone rename the open folder, and macOS would not say that it was swapped.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_swapped_for_an_empty_one_is_empty_in_the_tree() {
    let mut story = Story::begin();
    fs::create_dir(story.folder.join("sub")).unwrap();
    fs::write(story.folder.join("sub/inner.txt"), "").unwrap();
    story.sees("tree:sub").screen.double_click("tree:sub");
    story.sees("tree:inner.txt");
    let project = story.folder.clone();
    let swap = |folder: &std::path::Path| {
        let old = empty_folder("old");
        fs::rename(folder, &old).unwrap();
        fs::create_dir(folder).unwrap();
    };
    swap(&project.join("sub"));
    story.until("the inner folder is empty", |screen| !screen.sees("tree:inner.txt") && screen.sees("tree:sub"));
    swap(&project);
    story.until("the project is empty", |screen| !screen.sees("tree:main.rs") && !screen.sees("tree:sub"));
    story.end();
}

/// The other systems do not let anyone create such a folder.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_with_an_impossible_name_is_not_opened() {
    let name = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff");
    let folder = empty_folder("names").canonicalize().unwrap().join(name);
    fs::create_dir(&folder).unwrap();
    let mut screen = Screen::empty(connect(Last::default()), &empty_folder("state"));
    screen.open_folder(&folder);
    assert!(screen.sees(&format!("notice:{}: a name that is not valid Unicode cannot be used", folder.display())));
    assert!(!screen.sees("button:Do not trust"));
}

#[test]
fn a_change_by_another_program_is_not_overwritten() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE).screen.type_text("mine ");
    fs::write(story.folder.join("main.rs"), "theirs").unwrap();
    story.screen.press("ctrl-s"); // Maybe before the news is here. Then the backend notices.
    if !story.screen.sees("button:Save mine") {
        story.sees("button:Choose").screen.click("button:Choose");
    }
    assert_eq!(story.read("main.rs"), "theirs");
    story.screen.click("button:Save mine");
    story.until("saved", |screen| !screen.sees("●:main.rs") && !screen.sees("changed on disk:main.rs"));
    assert_eq!(story.read("main.rs"), format!("mine {CODE}"));
    story.end();
}

/// The text is safe all the while, and in the end it has a file again.
#[test]
fn a_text_whose_folder_is_gone_finds_another_place() {
    let mut story = Story::begin();
    let folder = story.folder.join("sub");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("inner.txt"), "text").unwrap();
    story.sees("tree:sub").screen.double_click("tree:sub");
    story.sees("tree:inner.txt").screen.double_click("tree:inner.txt");
    story.shows("text").screen.type_text("my ");
    fs::remove_dir_all(&folder).unwrap();
    story.sees("not on disk:inner.txt").screen.press("ctrl-s").click("button:Save mine");
    story.sees("notice:inner.txt was not saved: its folder is gone").screen.click("button:Save as");
    let new = story.folder.join("saved.txt");
    story.screen.cx.simulate_new_path_selection(|_| Some(new));
    story.until("saved", |screen| screen.sees("tab:saved.txt") && !screen.sees("●:saved.txt"));
    assert_eq!(story.read("saved.txt"), "my text");
    story.end();
}

#[test]
fn a_change_by_another_program_is_compared_and_taken_in_part() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE).screen.type_text("// mine ");
    fs::write(story.folder.join("main.rs"), "use std::fs;\n\nfn main() {}\n").unwrap();
    story.sees("button:Compare").screen.click("button:Compare");
    story.sees("row:your line 1: // mine fn main() {}").screen.press("space");
    story.sees("instead:The file on disk and your text are the same.").shows("use std::fs;\n\nfn main() {}\n");

    story.screen.click("tab:main.rs").press("ctrl-end").type_text("// mine");
    fs::write(story.folder.join("main.rs"), "use std::io;\n\nfn main() {}\n").unwrap();
    story.sees("button:Compare").screen.click("button:Compare");
    story.sees("keyboard:Change 1 of 2, line 1").screen.press("space");
    story.sees("keyboard:Change 1 of 1, line 4").screen.click("button:Save mine");
    story.until("saved", |screen| !screen.sees("●:main.rs") && !screen.sees("changed on disk:main.rs"));
    assert_eq!(story.read("main.rs"), "use std::io;\n\nfn main() {}\n// mine");
    story.end();
}

#[test]
fn a_swapped_folder_leaves_an_equal_file_alone() {
    let mut story = Story::begin();
    let (old, new) = (story.folder.join("old"), story.folder.join("src"));
    for (name, text) in [("same.txt", "same"), ("other.txt", "before")] {
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join(name), text).unwrap();
    }
    story.sees("tree:src").screen.double_click("tree:src");
    story.sees("tree:same.txt").screen.double_click("tree:same.txt");
    story.shows("same").screen.double_click("tree:other.txt");
    story.shows("before");
    fs::rename(&new, &old).unwrap();
    fs::create_dir(&new).unwrap();
    fs::write(new.join("same.txt"), "same").unwrap();
    fs::write(new.join("other.txt"), "after").unwrap();
    story.shows("after").shows("same");
    story.until("nothing left to choose", |screen| !screen.sees("not on disk:same.txt") && !screen.sees("●:same.txt"));
    story.end();
}

#[test]
fn text_survives_the_end_of_the_backend_and_of_the_window() {
    let mut story = Story::begin();
    story.sees("tree:main.rs").screen.double_click("tree:main.rs");
    story.shows(CODE).screen.type_text("1").press("ctrl-s").type_text("2");
    story.last.lock().unwrap().take().unwrap().outbox.close(); // The backend sees the end of its input and ends.
    let last = story.last.clone();
    story.until("another backend", move |_| last.lock().unwrap().is_some());
    story.until("the save was answered", |screen| !screen.sees("button:Restart") && screen.sees("●:main.rs"));
    let folder = story.folder.clone();
    story.until("saved", move |_| fs::read_to_string(folder.join("main.rs")).unwrap() == format!("1{CODE}"));
    story.screen.type_text("3");
    let (folder, state_dir) = (story.folder.clone(), story.state_dir.clone());
    story.end();

    let mut story = Story::open(folder, state_dir, "Do not trust");
    story.shows(&format!("123{CODE}")).screen.press("ctrl-s");
    story.until("saved", |screen| {
        if screen.sees("button:Save mine") {
            screen.click("button:Save mine"); // The window may have ended before it knew of its own save.
        } else if screen.sees("button:Choose") {
            screen.click("button:Choose");
        }
        !screen.sees("●:main.rs") && !screen.sees("changed on disk:main.rs")
    });
    assert_eq!(story.read("main.rs"), format!("123{CODE}"));
    story.end();
}

#[test]
fn names_in_an_untrusted_empty_folder_and_a_crash_after_a_move() {
    let folder = empty_folder("names").canonicalize().unwrap();
    let state = empty_folder("names state");
    let mut story = Story::open(folder.clone(), state.clone(), "Do not trust");
    story.sees("empty folder");
    story.screen.press("alt-insert").type_text("src/lib/").press("enter");
    story.sees("tree:lib").screen.press("alt-insert").type_text("one.py").press("enter");
    story.sees("front:one.py").screen.type_text("mine").press("ctrl-f8 alt-1 shift-f6").type_text("two").press("enter");
    story.sees("front:two.py").screen.click("tree:src").press("shift-f6").type_text("code").press("enter");
    story.sees("tree:code");
    assert_eq!(story.screen.breakpoints(), [0]);
    assert_eq!(story.read("code/lib/two.py"), "");
    assert!(!folder.join("src").exists());
    story.end();
    let mut story = Story::open(folder, state, "Do not trust");
    story.sees("front:two.py").screen.shows("mine").press("ctrl-s");
    story.until("saved", |screen| !screen.has_unsaved_text());
    assert_eq!(story.read("code/lib/two.py"), "mine");
    story.end();
}

#[test]
fn naming_a_folder_moves_open_folders_recent_files_the_way_back_and_closed_breakpoints() {
    let folder = empty_folder("move folder");
    for name in ["src", "z"] {
        fs::create_dir_all(folder.join(name).join("lib")).unwrap();
        fs::write(folder.join(name).join("lib/one"), "one\ntwo").unwrap();
    }
    fs::write(folder.join("other"), "other").unwrap();
    let mut story = Story::open(folder.clone(), empty_folder("move state"), "Do not trust");
    story.sees("tree:z").screen.double_click("tree:z");
    story.sees("tree:lib").screen.double_click("tree:lib");
    story.sees("tree:one").screen.double_click("tree:one");
    story.shows("one\ntwo").screen.press("ctrl-f8 ctrl-f4").click("arrow:z");
    fs::remove_dir_all(folder.join("z")).unwrap();
    story.until("z went away", |screen| !screen.sees("tree:z")).screen.double_click("tree:src");
    story.sees("tree:lib").screen.double_click("tree:lib");
    story.sees("tree:one").screen.double_click("tree:one");
    story.shows("one\ntwo").screen.press("down ctrl-f8 ctrl-e").type_text("other").press("enter");
    story.shows("other").screen.click("close:one").click("tree:src").press("shift-f6 z enter");
    story.sees("tree:z").sees("tree:one").screen.press("ctrl-e");
    story.sees("chosen:one:z/lib");
    assert!(!story.screen.sees("choice:one:z/lib"), "the old name of the deleted file is gone");
    story.screen.press("escape ctrl-alt-left");
    story.shows("one\ntwo");
    assert_eq!(story.screen.breakpoints(), [1]);
    assert_eq!(story.screen.caret(), 4);
    story.end();
}

#[cfg(unix)]
#[test]
fn moving_a_folder_cannot_redirect_a_save_through_an_open_link() {
    // The second link comes back into src, but only while src still has that name.
    check_link_after_move("config");
    check_link_after_move("src/config");
}

#[cfg(unix)]
fn check_link_after_move(config: &str) {
    let folder = empty_folder("move an open link").canonicalize().unwrap();
    fs::create_dir(folder.join("src")).unwrap();
    fs::create_dir_all(folder.join("other/src")).unwrap();
    let redirected = format!("other/{config}");
    fs::write(folder.join(config), "same").unwrap();
    fs::write(folder.join(&redirected), "same").unwrap();
    std::os::unix::fs::symlink(format!("../{config}"), folder.join("src/link")).unwrap();
    let project = empty_folder("project links").join("project");
    std::os::unix::fs::symlink(&folder, &project).unwrap();
    let mut story = Story::open(project, empty_folder("link state"), "Do not trust");
    story.sees("tree:src").screen.double_click("tree:src");
    story.sees("tree:link").screen.double_click("tree:link");
    story
        .shows("same")
        .screen
        .type_text("my ")
        .click("tree:src")
        .press("shift-f6")
        .type_text("other/moved")
        .press("enter");
    story.until("the move was answered", |screen| screen.sees("tree:moved") || screen.sees("naming:Rename src"));
    story.screen.click("tab:link").press("ctrl-s");
    story.until("saved", |screen| !screen.has_unsaved_text());
    assert_eq!(story.read(&redirected), "same", "{config}");
    assert_eq!(story.read(config), "my same");
    story.screen.press("ctrl-f4").click("tree:src").press("shift-f6").type_text("other/moved").press("enter");
    story.sees("tree:moved");
    assert_eq!(story.read("other/moved/link"), "same");
    story.end();
}

/// One test from its sign, then another one with all its cases, and from the list only the case that has failed.
#[test]
fn a_part_of_the_tests_runs_with_pytest() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    assert!(
        Command::new(python).args(["-c", "import pytest"]).status().is_ok_and(|status| status.success()),
        "This test needs pytest. Run ci/install-debuggers.sh as described in AGENTS.md."
    );
    let folder = empty_folder("python");
    let code = "import pytest\n\n@pytest.mark.parametrize('count', ['a b', 'c'])\ndef test_total(count):\n    \
        assert ' ' in count\n\ndef test_other():\n    pass\n";
    fs::write(folder.join("test_prices.py"), code).unwrap();
    let mut story = Story::open(folder, empty_folder("state"), "Trust");
    story.sees("tree:test_prices.py").screen.double_click("tree:test_prices.py");
    story.run_from_sign("test_other");
    story.sees("button:test_other: passed. Run again").sees("tick before all");
    assert!(story.screen.sees("chosen test:test_other") && story.screen.sees("button:Run test_total"));

    story.screen.press("down down down down ctrl-shift-f10");
    story.sees("button:test_total: 1 failed, 1 passed. Run again");
    story.until("the end", |screen| !screen.sees("why:Running, 2 of 2: 1 failed, 1 passed · test_total"));
    // The failed one comes first in its file.
    story.screen.press("alt-4 down down ctrl-shift-f10");
    story.sees("chosen test:test_total[c]").sees("button:test_total: failed. Run again");
    assert!(story.screen.sees("button:Run test_other"), "only what ran has a result");
    story.end();
}

/// A suite of Node from its sign, a test in it with the key, and one whose name only a run can tell.
#[test]
fn a_part_of_the_tests_runs_with_node() {
    let version = Command::new("node").arg("--version").output().map(|output| output.stdout).unwrap_or_default();
    let version = String::from_utf8(version).unwrap();
    let major = version.trim_start_matches('v').split('.').next().and_then(|major| major.parse::<u32>().ok());
    if major.is_none_or(|major| major < 24) {
        return; // Not everybody has it, and an older one may not tell its results.
    }
    let folder = empty_folder("javascript");
    let code = "const { describe, it, test } = require('node:test');\ntest('total', () => {});\n\
        describe('prices (in $)', () => {\n    it('total', () => {});\n    it('of [1]', () => { throw Error('no'); });\n});\n\
        test('to ' + 1, () => {});\n";
    fs::write(folder.join("[shop].test.js"), code).unwrap();
    let mut story = Story::open(folder, empty_folder("state"), "Trust");
    story.sees("tree:[shop].test.js").screen.double_click("tree:[shop].test.js");
    story.run_from_sign("prices (in $)");
    story.sees("button:prices (in $): 1 failed, 1 passed. Run again").sees("cross before all");
    assert!(story.screen.sees("button:Run total"), "only what ran has a result");
    story.until("the end", |screen| !screen.sees("why:Running: 1 failed, 1 passed · prices (in $)"));

    story.screen.press("down down down ctrl-shift-f10");
    story.sees("button:prices (in $) > total: passed. Run again").sees("tick before all");
    assert!(story.screen.sees("button:Run prices (in $) > of [1]") && story.screen.sees("button:Run total"));
    story.screen.press("down down down ctrl-shift-f10").click("button:Run the whole file");
    story.sees("button:total: passed. Run again").sees("test:[shop].test.js: 1 failed, 3 passed");
    story.end();
}

/// Two packages of Rust, and what Cargo itself says about them.
#[test]
fn the_tests_of_cargo_are_listed() {
    let folder = empty_folder("rust");
    let write = |name: &str, text: &str| {
        let file = folder.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    write("Cargo.toml", "[workspace]\nmembers = [\"second\"]\n[package]\nname = \"first\"\nedition = \"2024\"\n");
    write("second/Cargo.toml", "[package]\nname = \"second\"\nedition = \"2024\"\n");
    write("second/src/lib.rs", "#[test]\nfn same() {}\n");
    let code = "#[test]\nfn right() {}\n#[test]\nfn wrong() {\n    assert_eq!(1 + 1, 3);\n}\n";
    write("src/lib.rs", code);
    let mut story = Story::open(folder.clone(), empty_folder("state"), "Trust");
    story.sees("tree:Cargo.toml").screen.press("alt-shift-f10");
    // The cross is there while the others still run.
    // News of the files above can come so late that it counts as a change during the run.
    let running = ["1 failed", "1 failed, 1 passed", "1 failed, 2 passed"]
        .map(|sum| [format!("why:Running: {sum}"), format!("why:Running: {sum}, out of date")]);
    let is_running = |screen: &mut Screen| running.iter().flatten().any(|how| screen.sees(how));
    story.until("the end", |screen| screen.sees("cross before all") && !is_running(screen));
    for row in [
        "test:first · lib first: 1 failed, 1 passed",
        "test:wrong: failed",
        "test:right: passed",
        "test:second · lib second: 1 passed",
        "test:same: passed",
    ] {
        assert!(story.screen.sees(row), "{row}");
    }
    write("src/lib.rs", &code.replace("3", "2"));
    story.screen.press("alt-shift-f10");
    story.sees("tick before all");
    assert!(story.screen.sees("test:first · lib first: 2 passed"));
    story.end();
}
