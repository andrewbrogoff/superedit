//! What a user does with a language server: see a problem, go to a definition and back, complete a name, and rename it. It is the
//! same script for all languages, with the real servers, the real backend and real files. Only the window is that of the tests.
//!
//! `ci/install-language-servers.sh` installs them. A missing one fails the tests.

use crate::project::{self, Project};
use crate::real::{PATIENCE, Story};
use crate::screen::{Screen, empty_folder};
use gpui::ClipboardItem;
use protocol::language_servers;
use std::time::{Duration, Instant};
use std::{fs, thread};

#[test]
fn python() {
    script(&project::PYTHON);
}

#[test]
fn javascript() {
    script(&project::JAVASCRIPT);
}

#[test]
fn rust() {
    script(&project::RUST);
}

#[test]
fn cpp() {
    script(&project::CPP);
}

#[test]
fn zig() {
    script(&project::ZIG);
}

fn script(project: &Project) {
    let mut story = Story::open(project.make("window"), empty_folder("state"), "Trust");
    let (user, definition) = (project.text(project.user), project.text(project.definition));
    let name_of = |path: &'static str| path.rsplit('/').next().unwrap();
    let front = |path| format!("front:{}", name_of(path));
    for name in project.user.split('/') {
        story.sees(&format!("tree:{name}")).screen.double_click(&format!("tree:{name}"));
    }
    story.shows(user).screen.press("alt-6 escape");

    // Something wrong is typed, or here pasted. The problem says what, and it goes away with Undo.
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string(project.wrong.into()));
    story.screen.press("ctrl-a ctrl-v").shows(project.wrong);
    story.until("a problem", |screen| screen.sees("problems:1") && screen.press("f2 ctrl-f1").sees("popup"));
    assert!(!story.screen.sees("note:There is no problem here."));
    story.screen.press("escape ctrl-z").shows(user);
    story.sees("problems:0");
    // Every server says in its own way that it has looked and found nothing.
    let looked = match language_servers(project.user) {
        [one] => format!("{one} has looked"),
        several => format!("{} have looked", several.join(" and ")),
    };
    story.sees(&format!("no problems:No problems. {looked}."));

    // To the definition and back.
    let last_use = user.rfind("foo").unwrap();
    let before = &user[..last_use];
    let (line, column) = (before.matches('\n').count(), last_use - before.rfind('\n').map_or(0, |end| end + 1));
    let caret = format!("caret:{}:{}", line + 1, column + 1);
    story.screen.press("ctrl-home").press(&"down ".repeat(line)).press(&"right ".repeat(column));
    assert!(story.screen.sees(&caret));
    again_and_again(&mut story, "the definition", |story| {
        story.screen.press("ctrl-b");
        story.until("an answer", |screen| screen.sees("popup") || screen.sees("button:Go back"));
        // Before clangd has read the whole project, it knows only the declaration in the same file.
        let is_there = story.screen.sees("button:Go back") && {
            story.screen.wait(100);
            story.screen.sees(&front(project.definition))
        };
        if !is_there {
            story.screen.press("escape ctrl-alt-left");
        }
        is_there
    });
    story.shows(definition).screen.press("ctrl-alt-left");
    assert!(story.screen.sees(&front(project.user)) && story.screen.sees(&caret));

    // The name is half there. It is not always the first of the list, because `for` starts in the same way.
    let half = format!("{before}fo{}", &user[last_use + 3..]);
    story.screen.press("right right delete").shows(&half);
    let mut row = 0;
    again_and_again(&mut story, "the whole name", |story| {
        story.screen.press("ctrl-space");
        story.until("an answer", |screen| screen.sees("popup"));
        let still_loading = format!("note:Nothing fits here yet. Still loading: {}.", project.server);
        if story.screen.sees("note:Nothing fits here.") || story.screen.sees(&still_loading) {
            story.screen.press("escape");
            return false;
        }
        story.screen.press(&"down ".repeat(row)).press("enter");
        let is_whole = story.screen.text() == user;
        if !is_whole {
            story.screen.press("ctrl-z").shows(&half);
            row = (row + 1) % 5;
        }
        is_whole
    });

    // The user has no tab when the definition gets its new name.
    story.screen.press("ctrl-s");
    story.until("saved", |screen| !screen.sees(&format!("●:{}", name_of(project.user))));
    story.screen.press("ctrl-f4");
    assert_eq!(story.screen.texts(), [definition]);
    let start = definition.find("foo").unwrap();
    story.screen.press("ctrl-home").press(&"right ".repeat(start));
    let renamed = [definition, user].map(|text| text.replace("foo", "bar"));
    again_and_again(&mut story, "both files renamed", |story| {
        story.screen.press("shift-f6").type_text("bar").press("enter");
        story.until("an answer", |screen| screen.sees("button:Save all") || is_refused(screen));
        if story.screen.sees("button:Cancel") {
            story.screen.click("button:Cancel");
        }
        while story.screen.sees("button:Dismiss") {
            story.screen.click("button:Dismiss");
        }
        story.screen.texts() == renamed
    });
    story.screen.click("button:Save all");
    story.until("saved", |screen| !screen.sees("button:Save all"));
    assert_eq!([story.read(project.definition), story.read(project.user)], renamed);

    end(story);
}

/// Python has two servers. What one of them finds has nothing to do with the other.
#[test]
fn ty_and_ruff_look_at_the_same_file() {
    let mut story = Story::open(project::PYTHON.make("two"), empty_folder("state"), "Trust");
    story.sees("tree:a.py").screen.double_click("tree:a.py");
    story.shows(project::PYTHON.text("a.py")).screen.press("alt-6 escape");
    let paste = |story: &mut Story, text: &str| {
        story.screen.cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        story.screen.press("ctrl-a ctrl-v").shows(text);
    };
    let (unused, wrong) = ("found by:Ruff F401", "found by:ty invalid-assignment");
    let in_first_line = |screen: &mut Screen, what: &str| screen.press("escape ctrl-home end ctrl-f1").sees(what);
    let in_last_line = |screen: &mut Screen, what: &str| screen.press("escape ctrl-end left ctrl-f1").sees(what);

    paste(&mut story, "import os\n\nx: str = 1\n");
    story.until("both have found something", |screen| {
        screen.sees("problems:2") && in_first_line(screen, unused) && in_last_line(screen, wrong)
    });
    paste(&mut story, "import os\n\nx: str = \"1\"\n");
    story.until("the type is right", |screen| screen.sees("problems:1") && in_first_line(screen, unused));
    paste(&mut story, "x: str = 1\n");
    story.until("nothing is unused", |screen| screen.sees("problems:1") && in_last_line(screen, wrong));
    paste(&mut story, "x: str = \"1\"\n");
    story.sees("no problems:No problems. ty and ruff have looked.");
    end(story);
}

/// Closes the window and deletes its project.
fn end(story: Story) {
    let folder = story.folder.clone();
    story.end();
    // The server works in the folder until the backend has ended it, and Windows deletes no folder that is in use.
    let start = Instant::now();
    while let Err(error) = fs::remove_dir_all(folder.parent().unwrap()) {
        assert!(start.elapsed() < PATIENCE, "{error}");
        thread::sleep(Duration::from_millis(50));
    }
}

/// Does something until it works, as a user would while the server is still reading the project.
#[track_caller]
fn again_and_again(story: &mut Story, what: &str, mut works: impl FnMut(&mut Story) -> bool) {
    let start = Instant::now();
    while !works(story) {
        assert!(start.elapsed() < PATIENCE, "this never works: {what}");
        story.screen.wait(100);
        thread::sleep(Duration::from_millis(100));
    }
}

/// Whether a rename needs an answer from the user, or did not work.
fn is_refused(screen: &mut Screen) -> bool {
    screen.sees("button:Cancel") || screen.sees("button:Dismiss") || screen.sees("popup")
}
