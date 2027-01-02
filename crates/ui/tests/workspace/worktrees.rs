//! One answer about trust for all working copies of a repository, and which folders are none although they say so.

use crate::fake::Fake;
use crate::folders::{FOLDERS, TRUST, copies, name, root, wait_at_once};
use crate::new_project::REPOSITORIES;
use crate::screen::{Screen, on_this_system};
use crate::state_files::wait_for_file;
use crate::trust_back::{TRUSTED, told};
use gpui::{Keystroke, PromptLevel, px, size};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use ui::is_trusted;

const OFF: &str = "button:Trust…";
const TICK: &str = "tick:Also trust the other worktrees of this repository, and later ones";

fn tick(is_on: bool) -> String {
    format!("{TICK}:{is_on}")
}

/// Writes what Git writes for another working copy, with whole paths or with `--relative-paths`.
fn add(git_folder: &Path, folder: &Path, is_relative: bool) {
    let name = name(folder);
    let git_dir = git_folder.join("worktrees").join(name);
    fs::create_dir_all(&git_dir).unwrap();
    fs::create_dir_all(folder).unwrap();
    let (there, back) = match is_relative {
        true => {
            let main = name_of_parent(git_folder);
            (format!("../{main}/worktrees/{name}"), format!("../../../../{name}/.git"))
        }
        false => (git_dir.display().to_string(), folder.join(".git").display().to_string()),
    };
    fs::write(folder.join(".git"), format!("gitdir: {there}\n")).unwrap();
    fs::write(git_dir.join("gitdir"), format!("{back}\n")).unwrap();
    fs::write(git_dir.join("commondir"), "../..\n").unwrap();
    fs::write(git_dir.join("HEAD"), format!("ref: refs/heads/{name}\n")).unwrap();
}

/// Such as `main/.git`, as its neighbours name it.
fn name_of_parent(git_folder: &Path) -> String {
    format!("{}/{}", name(git_folder.parent().unwrap()), name(git_folder))
}

/// A repository with two more working copies, all in one folder, and the folder for the answers.
fn repository() -> ([PathBuf; 3], PathBuf) {
    let [main] = copies(["main"]);
    let [first, second, state] = ["first", "second", "state"].map(|name| main.with_file_name(name));
    add(&main.join(".git"), &first, false);
    add(&main.join(".git"), &second, true);
    fs::create_dir(&state).unwrap();
    ([main, first, second], state)
}

fn answer(state: &Path, file: &str, path: &Path, trusted: bool) {
    fs::write(state.join(file), json!({ path.to_str().unwrap(): trusted }).to_string()).unwrap();
}

fn answers(state: &Path, file: &str) -> serde_json::Value {
    fs::read(state.join(file)).map_or(json!({}), |text| serde_json::from_slice(&text).unwrap())
}

fn open(state: &Path, folder: &Path) -> (Fake, Screen) {
    let fake = Fake::default();
    let screen = Screen::open(fake.connect(), state, folder.to_str().unwrap());
    (fake, screen)
}

#[test]
fn only_what_the_repository_itself_names_is_trusted_with_it() {
    let ([main, first, second], state) = repository();
    let git = main.join(".git");
    let trusted = |folder: &Path| is_trusted(&state, folder);
    assert_eq!([&main, &first, &second].map(|folder| trusted(folder)), [Some(false); 3]);
    answer(&state, REPOSITORIES, &git, true);
    assert_eq!([&main, &first, &second].map(|folder| trusted(folder)), [Some(true); 3]);
    answer(&state, TRUSTED, &first, false);
    assert_eq!([&first, &second].map(|folder| trusted(folder)), [Some(false), Some(true)], "the own answer wins");
    fs::remove_file(state.join(TRUSTED)).unwrap();

    let evil = main.with_file_name("evil");
    fs::create_dir(&evil).unwrap();
    let genuine = fs::read_to_string(first.join(".git")).unwrap();
    let module = git.join("modules").join("evil");
    fs::create_dir_all(&module).unwrap();
    fs::write(module.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(module.join("gitdir"), evil.join(".git").display().to_string()).unwrap();
    for claim in [
        genuine.clone(),
        format!("gitdir: {}", git.display()),
        format!("gitdir: {}", module.display()),
        "gitdir: ../main/.git/worktrees/second".into(),
        "gitdir:".into(),
        "nothing".into(),
    ] {
        fs::write(evil.join(".git"), &claim).unwrap();
        assert_eq!(trusted(&evil), Some(false), "{claim}");
    }
    // Git would take the settings of the other repository for this one.
    fs::remove_file(evil.join(".git")).unwrap();
    fs::create_dir(evil.join(".git")).unwrap();
    fs::write(evil.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(evil.join(".git/commondir"), git.display().to_string()).unwrap();
    assert_eq!(trusted(&evil), Some(false));

    // Of a file that never ends, only the start is read.
    fs::write(first.join(".git"), format!("gitdir:{}{}", " ".repeat(5000), &genuine["gitdir: ".len()..])).unwrap();
    assert_eq!(trusted(&first), Some(false));
    // Here this leads to the same place, and on Windows it would lead to another computer.
    for slashes in ["/", "\\\\"] {
        fs::write(first.join(".git"), genuine.replacen("gitdir: ", &format!("gitdir: {slashes}"), 1)).unwrap();
        assert_eq!(trusted(&first), Some(false));
    }
    fs::write(first.join(".git"), &genuine).unwrap();
    assert_eq!(trusted(&first), Some(true));

    let moved = main.with_file_name("moved");
    fs::rename(&first, &moved).unwrap();
    assert_eq!(trusted(&moved), Some(false));
    fs::create_dir(&first).unwrap();
    assert_eq!(trusted(&first), Some(false), "another folder in the place of one that was removed");
    fs::create_dir(first.join(".git")).unwrap();
    fs::write(first.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    assert_eq!(trusted(&first), Some(false), "and another repository there");

    fs::write(state.join(REPOSITORIES), "{\"").unwrap();
    assert_eq!(trusted(&second), None, "nobody knows what a damaged file has said");
}

#[cfg(unix)]
#[test]
fn a_link_or_a_pipe_in_the_place_of_the_git_folder_makes_no_working_copy() {
    let ([main, first, _], state) = repository();
    answer(&state, REPOSITORIES, &main.join(".git"), true);
    let evil = main.with_file_name("evil");
    fs::create_dir(&evil).unwrap();
    for target in [main.join(".git"), first.join(".git"), "/dev/zero".into()] {
        std::os::unix::fs::symlink(&target, evil.join(".git")).unwrap();
        assert_eq!(is_trusted(&state, &evil), Some(false), "{}", target.display());
        fs::remove_file(evil.join(".git")).unwrap();
    }
    assert!(std::process::Command::new("mkfifo").arg(evil.join(".git")).status().unwrap().success());
    assert_eq!(is_trusted(&state, &evil), Some(false));
}

#[test]
fn a_repository_without_files_of_its_own_has_working_copies_beside_it() {
    let [project] = copies(["project"]);
    let bare = project.join(".bare");
    fs::rename(project.join(".git"), &bare).unwrap();
    let (tree, state) = (project.join("tree"), project.with_file_name("state"));
    fs::create_dir(&state).unwrap();
    add(&bare, &tree, false);
    answer(&state, REPOSITORIES, &bare, true);
    assert_eq!([&tree, &project].map(|folder| is_trusted(&state, folder)), [Some(true), Some(false)]);

    // The folder around it is none of its copies, so its own answer stays.
    answer(&state, TRUSTED, &project, true);
    let (_fake, mut screen) = open(&state, &tree);
    stop(&mut screen, "button:All worktrees");
    wait_for_file(&state.join(REPOSITORIES), "false");
    wait_for_file(&state.join(TRUSTED), "false");
    assert_eq!(is_trusted(&state, &project), Some(true));
}

#[test]
fn one_yes_with_the_keyboard_alone_is_enough_for_later_worktrees() {
    let ([main, first, second], state) = repository();
    let (_fake, mut screen) = open(&state, &main);
    assert!(screen.sees(TRUST) && screen.sees(&tick(false)), "it is off at first");
    screen.press("shift-tab").press_button();
    assert!(screen.sees(&tick(true)));
    screen.press("shift-tab").press_button();
    assert!(!screen.sees(TRUST) && !screen.sees(OFF));
    wait_for_file(&state.join(REPOSITORIES), "true");
    assert_eq!(answers(&state, REPOSITORIES), json!({ main.join(".git").to_str().unwrap(): true }));

    for folder in [&first, &second] {
        let (fake, mut other) = open(&state, folder);
        assert!(!other.sees(TRUST) && !other.sees(OFF));
        assert_eq!(told(&fake, folder.to_str().unwrap()), [false, true]);
        other.wait(2500);
        assert!(!other.sees(OFF), "the look at the disk agrees");
    }
    assert!(answers(&state, TRUSTED).get(first.to_str().unwrap()).is_none());
}

#[test]
fn the_box_counts_only_with_its_tick_and_a_yes() {
    for (clicks, is_kept) in [(0, false), (1, true), (2, false)] {
        let ([main, ..], state) = repository();
        let (_fake, mut screen) = open(&state, &main);
        for click in 0..clicks {
            screen.click(&tick(click == 1));
        }
        screen.click("button:Trust");
        wait_for_file(&state.join(TRUSTED), "true");
        if is_kept {
            wait_for_file(&state.join(REPOSITORIES), "true");
        }
        screen.kill();
        assert_eq!(answers(&state, REPOSITORIES) != json!({}), is_kept, "{clicks}");
    }
    let ([main, first, _], state) = repository();
    let (_fake, mut screen) = open(&state, &main);
    screen.click(&tick(false)).click("button:Do not trust");
    wait_for_file(&state.join(TRUSTED), "false");
    assert!(open(&state, &first).1.sees(TRUST) && answers(&state, REPOSITORIES) == json!({}));
}

/// Whoever ticked it there would trust whatever the folder says.
#[test]
fn a_folder_that_its_repository_does_not_know_has_no_box() {
    let ([main, first, _], state) = repository();
    let moved = main.with_file_name("moved");
    fs::rename(&first, &moved).unwrap();
    let plain = main.with_file_name("plain");
    fs::create_dir_all(plain.join(".git")).unwrap(); // Some sandboxes leave an empty one.
    for folder in [&moved, &plain] {
        let (_fake, mut screen) = open(&state, folder);
        assert!(screen.sees(TRUST) && !screen.sees(&tick(false)));
        // Around the two answers, with no stop between.
        screen.press("tab tab").press_button();
        wait_for_file(&state.join(TRUSTED), name(folder));
        assert_eq!(answers(&state, TRUSTED)[folder.to_str().unwrap()], false);
    }
}

#[test]
fn a_question_with_the_box_fits_into_the_smallest_window() {
    let ([main, ..], state) = repository();
    let (_fake, mut screen) = open(&state, &main);
    let fits = |screen: &mut Screen, parts: &[&str]| {
        for part in parts {
            let place = screen.cx.debug_bounds(part.to_string().leak()).unwrap_or_else(|| panic!("no {part}"));
            assert!(place.left() >= px(0.0) && place.right() <= px(420.0), "{part} is at {place:?}");
            assert!(place.bottom() <= ui::LEAST_SIZE.height, "{part} is at {place:?}");
        }
    };
    screen.cx.simulate_resize(size(px(420.0), ui::LEAST_SIZE.height));
    fits(&mut screen, &[TRUST, &tick(false), "button:Do not trust", "button:Trust"]);
    screen.click(&tick(false)).click("button:Trust");
    wait_for_file(&state.join(REPOSITORIES), "true");
    screen.press("alt-shift-o").type_text("stop tru").press("enter");
    fits(&mut screen, &["button:Cancel", "button:Only this folder", "button:All worktrees"]);
}

/// Lets the window look at the answers on the disk, which it does on another thread.
fn look_three_times(screen: &mut Screen) {
    for _ in 0..3 {
        screen.wait(2500);
    }
}

fn stop(screen: &mut Screen, how: &str) {
    screen.press("alt-shift-o").type_text("stop tru").press("enter").click(how);
    assert!(screen.sees(OFF));
}

#[test]
fn trust_ends_for_one_copy_or_for_all() {
    let ([main, first, second], state) = repository();
    answer(&state, REPOSITORIES, &main.join(".git"), true);
    // The user has also trusted one by itself, before they trusted all.
    answer(&state, TRUSTED, &second, true);
    let (_fakes, mut screens): (Vec<_>, Vec<_>) =
        [&main, &first, &second].iter().map(|folder| open(&state, folder)).unzip();
    stop(&mut screens[0], "button:Only this folder");
    wait_for_file(&state.join(TRUSTED), "false");
    assert_eq!([&main, &first, &second].map(|folder| is_trusted(&state, folder)), [false, true, true].map(Some));
    for screen in &mut screens[1..] {
        look_three_times(screen);
        assert!(!screen.sees(OFF));
    }

    let later = main.with_file_name("later");
    add(&main.join(".git"), &later, false);
    let own = json!({ main.to_str().unwrap(): true, second.to_str().unwrap(): true });
    fs::write(state.join(TRUSTED), own.to_string()).unwrap();
    stop(&mut screens[1], "button:All worktrees");
    screens[2].wait_until_sees(OFF, true);
    assert_eq!([&main, &first, &second].map(|folder| is_trusted(&state, folder)), [Some(false); 3]);
    assert!(!open(&state, &first).1.sees(TRUST), "the next start does not ask again");
    assert!(open(&state, &later).1.sees(&tick(false)), "a later one does, and offers the box");
}

/// Nothing but the repository was trusted, so this is all that the other window has to go by.
#[test]
fn a_window_follows_the_answer_about_its_repository() {
    let ([main, first, _], state) = repository();
    answer(&state, REPOSITORIES, &main.join(".git"), true);
    let (_fake, mut screen) = open(&state, &first);
    fs::write(state.join(REPOSITORIES), "{\"").unwrap();
    look_three_times(&mut screen);
    assert!(!screen.sees(OFF), "a file that cannot be read ends nothing");
    answer(&state, REPOSITORIES, &main.join(".git"), true);
    // Nor does Git's own file when it is gone.
    fs::remove_file(first.join(".git")).unwrap();
    screen.press("alt-shift-o").type_text("stop tru").press("enter");
    assert!(screen.sees("button:Stop trusting") && !screen.sees("button:All worktrees"));
    screen.press("escape");
    look_three_times(&mut screen);
    assert!(!screen.sees(OFF));
    add(&main.join(".git"), &first, false);
    answer(&state, REPOSITORIES, &main.join(".git"), false);
    screen.wait_until_sees(OFF, true);
    // Back again, it starts nothing here. The user has to say it, and the box would change nothing.
    answer(&state, REPOSITORIES, &main.join(".git"), true);
    assert!(screen.wait(5000).sees(OFF));
    screen.click(OFF);
    assert!(screen.sees(TRUST) && !screen.sees(&tick(false)));
}

/// The disk says the opposite all the time, and the window opens the other copies nevertheless.
#[test]
fn the_answer_about_a_repository_goes_along_while_the_disk_is_stuck() {
    for trusted in [true, false] {
        let ([main, first, second], state) = repository();
        let listed = [&main, &first, &second].map(|path| json!({ "path": path }));
        fs::write(state.join(FOLDERS), json!(listed).to_string()).unwrap();
        answer(&state, REPOSITORIES, &main.join(".git"), !trusted);
        if !trusted {
            answer(&state, TRUSTED, &second, true);
        }
        let (_fake, mut screen) = open(&state, &main);
        let locks = [TRUSTED, REPOSITORIES].map(|file| fs::File::create(state.join(format!("{file}.lock"))).unwrap());
        locks.iter().for_each(|lock| lock.lock().unwrap());
        if trusted {
            screen.click(&tick(false)).click("button:Trust");
        } else {
            stop(&mut screen, "button:All worktrees");
        }
        for folder in [&first, &second] {
            screen.press("alt-shift-o");
            let row = format!("choice:main:{} · {}", folder.display(), name(folder));
            wait_at_once(&mut screen, &row);
            screen.type_text(name(folder)).press("enter");
            screen.workspace = root(&mut screen);
            assert!(screen.wait(6000).sees(&format!("folder:{}", name(folder))));
            look_three_times(&mut screen);
            assert_eq!(!screen.sees(OFF), trusted, "{}", folder.display());
            if screen.sees(TRUST) {
                screen.press("escape");
            }
        }
        if !trusted {
            assert!(!screen.cx.simulate_close(), "the disk has to hear of it");
            locks.iter().for_each(|lock| lock.unlock().unwrap());
            let start = std::time::Instant::now();
            while screen.is_open() {
                assert!(start.elapsed().as_secs() < 60);
                std::thread::sleep(std::time::Duration::from_millis(5));
                screen.cx.run_until_parked();
            }
            assert_eq!([&main, &first, &second].map(|folder| is_trusted(&state, folder)), [Some(false); 3]);
        }
    }
}

/// The question comes a moment after the folder, and the user can be quicker.
#[test]
fn a_question_does_not_come_over_what_is_open_already() {
    let ([main, ..], state) = repository();
    for (keys, name) in
        [("alt-shift-o", "picker"), ("alt-shift-o down enter", "new project"), ("", "question:Another one")]
    {
        let fake = Fake::default();
        let mut screen = Screen::empty(fake.connect(), &state);
        let workspace = screen.workspace.clone();
        screen.cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| workspace.open_folder(&main, window, cx));
        });
        let drawn = ["folder:main", OFF].map(|name| screen.cx.debug_bounds(name).is_some());
        assert_eq!(drawn, [true, false], "the line would only flash, if the folder is trusted after all");
        for key in keys.split(' ').filter(|key| !key.is_empty()) {
            let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
            screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
        }
        if keys.is_empty() {
            screen.cx.update(|window, cx| drop(window.prompt(PromptLevel::Info, "Another one", None, &["Yes"], cx)));
        }
        screen.cx.run_until_parked();
        assert!(screen.sees(name) && !screen.sees(TRUST), "{name}");
        screen.press("escape").click(OFF);
        assert!(screen.sees(TRUST));
    }
}

#[test]
fn a_terminal_that_was_asked_for_starts_with_the_trust_in_the_repository() {
    let ([main, first, _], state) = repository();
    let (fake, mut screen) = open(&state, &first);
    screen.press("escape");
    answer(&state, REPOSITORIES, &main.join(".git"), true);
    screen.press("alt-7");
    assert!(!screen.sees(TRUST) && fake.terminals().len() == 1);
}
