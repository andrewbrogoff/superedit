//! One answer about trust for all working copies of a repository, and which folders are none although they say so.

use crate::buttons::hears;
use crate::fake::Fake;
use crate::folders::{FOLDERS, TRUST, copies, name, root, wait_at_once};
use crate::running::claim;
use crate::screen::{Screen, on_this_system};
use crate::state_files::wait_for_file;
use crate::trust_back::{TRUSTED, told};
use gpui::{Keystroke, PromptLevel, px, size};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use ui::{answer_about, is_trusted, set_answer};

const OFF: &str = "button:Trust…";
/// The keys for "Stop trusting this folder".
const STOP: &str = "alt-shift-o s t o p space t r u enter";
const TICK: &str = "tick:Also trust the other worktrees of this repository, and later ones";

fn tick(is_on: bool) -> String {
    format!("{TICK}:{is_on}")
}

/// Writes what Git writes for another working copy.
fn add(git_folder: &Path, folder: &Path) {
    let name = name(folder);
    let git_dir = git_folder.join("worktrees").join(name);
    fs::create_dir_all(&git_dir).unwrap();
    fs::create_dir_all(folder).unwrap();
    fs::write(folder.join(".git"), format!("gitdir: {}\n", git_dir.display())).unwrap();
    fs::write(git_dir.join("gitdir"), format!("{}\n", folder.join(".git").display())).unwrap();
    fs::write(git_dir.join("commondir"), "../..\n").unwrap();
    fs::write(git_dir.join("HEAD"), format!("ref: refs/heads/{name}\n")).unwrap();
}

/// A Git folder of its own.
fn make(git_folder: &Path) {
    fs::create_dir_all(git_folder).unwrap();
    fs::write(git_folder.join("HEAD"), "ref: refs/heads/main\n").unwrap();
}

/// A repository with two more working copies, all in one folder, what stands for all of them, and the folder for the answers.
fn repository() -> ([PathBuf; 3], PathBuf, PathBuf) {
    let [main] = copies(["main"]);
    let [first, second, state] = ["first", "second", "state"].map(|name| main.with_file_name(name));
    let git = main.join(".git");
    add(&git, &first);
    add(&git, &second);
    fs::create_dir(&state).unwrap();
    ([main, first, second], all(&git), state)
}

/// The name of an answer for all working copies of a repository.
fn all(git_folder: &Path) -> PathBuf {
    format!("{}/", git_folder.display()).into()
}

fn say<const N: usize>(state: &Path, answers: [(&Path, bool); N]) {
    let answers: BTreeMap<_, _> = answers.into_iter().collect();
    fs::write(state.join(TRUSTED), json!(answers).to_string()).unwrap();
}

/// What the disk says about a folder or a repository.
fn said(state: &Path, name: &Path) -> Option<bool> {
    let answers: serde_json::Value = serde_json::from_slice(&fs::read(state.join(TRUSTED)).unwrap()).unwrap();
    answers[name.to_str().unwrap()].as_bool()
}

fn open(state: &Path, folder: &Path) -> (Fake, Screen) {
    let fake = Fake::default();
    let screen = Screen::open(fake.connect(), state, folder.to_str().unwrap());
    (fake, screen)
}

#[test]
fn only_what_the_repository_itself_names_is_trusted_with_it() {
    let ([main, first, second], all, state) = repository();
    let git = main.join(".git");
    let trusted = |folder: &Path| is_trusted(&state, folder);
    assert_eq!([&main, &first, &second].map(|folder| trusted(folder)), [Some(false); 3]);
    say(&state, [(&all, true), (&first, false)]);
    assert_eq!([&first, &second].map(|folder| trusted(folder)), [Some(false), Some(true)], "the own answer wins");
    say(&state, [(&all, true)]);
    assert_eq!([&main, &first, &second].map(|folder| trusted(folder)), [Some(true); 3]);
    assert_eq!([git.clone(), git.join("worktrees")].map(|folder| trusted(&folder)), [Some(false); 2]);

    let evil = main.with_file_name("evil");
    fs::create_dir(&evil).unwrap();
    let genuine = fs::read_to_string(first.join(".git")).unwrap();
    let module = git.join("modules").join("evil");
    make(&module);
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
    make(&evil.join(".git"));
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
    make(&first.join(".git"));
    assert_eq!(trusted(&first), Some(false), "and another repository there");

    fs::write(state.join(TRUSTED), "{\"").unwrap();
    assert_eq!(trusted(&second), None, "nobody knows what a damaged file has said");
    assert!(open(&state, &second).1.sees(TRUST));
}

#[cfg(unix)]
#[test]
fn a_link_or_a_pipe_in_the_place_of_the_git_folder_makes_no_working_copy() {
    let ([main, first, _], all, state) = repository();
    say(&state, [(&all, true)]);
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
    add(&bare, &tree);
    say(&state, [(&all(&bare), true)]);
    assert_eq!([&tree, &project].map(|folder| is_trusted(&state, folder)), [Some(true), Some(false)]);

    // The folder around it is none of its copies, and something else is at the place of one that was moved. So their own answers stay.
    let moved = project.with_file_name("moved");
    add(&bare, &moved);
    fs::remove_file(moved.join(".git")).unwrap();
    make(&moved.join(".git"));
    say(&state, [(&all(&bare), true), (&project, true), (&moved, true)]);
    let (_fake, mut screen) = open(&state, &tree);
    stop(&mut screen, "button:All worktrees");
    wait_for_file(&state.join(TRUSTED), "false");
    assert_eq!(
        [&all(&bare), &tree, &project, &moved].map(|name| said(&state, name)),
        [false, false, true, true].map(Some)
    );
}

/// Windows and the Mac do not tell them apart, and a folder can be opened under either name.
#[test]
fn a_no_wins_whatever_the_capitals_are_where_they_mean_the_same_folder() {
    let mut answers = BTreeMap::new();
    set_answer(&mut answers, "FIX", false, false);
    set_answer(&mut answers, "fix", true, false);
    let about = |answers: &_, ignores| ["FIX", "fix", "Fix"].map(|name| answer_about(answers, name, ignores));
    assert_eq!(about(&answers, false), [Some(false), Some(true), None]);
    assert_eq!(about(&answers, true), [Some(false); 3]);
    set_answer(&mut answers, "fix", true, true);
    assert_eq!(about(&answers, true), [None, Some(true), None], "a yes counts only for its own name");
}

#[test]
fn one_yes_with_the_keyboard_alone_is_enough_for_later_worktrees() {
    let ([main, first, second], all, state) = repository();
    let (_fake, mut screen) = open(&state, &main);
    assert!(screen.sees(TRUST) && screen.sees(&tick(false)), "it is off at first");
    let heard = hears(&mut screen, "AlertDialog")[0]["description"].to_string();
    assert!(heard.contains("can run code from it") && heard.contains(name(&main)), "{heard}");
    screen.press("shift-tab").press_button();
    assert!(screen.sees(&tick(true)));
    screen.press("shift-tab").press_button();
    assert!(!screen.sees(TRUST) && !screen.sees(OFF));
    wait_for_file(&state.join(TRUSTED), "true");
    assert_eq!([&all, &main].map(|name| said(&state, name)), [Some(true); 2]);

    for folder in [&first, &second] {
        let (fake, mut other) = open(&state, folder);
        assert!(!other.sees(TRUST) && !other.sees(OFF));
        assert_eq!(told(&fake, folder.to_str().unwrap()), [false, true]);
        other.wait(2500);
        assert!(!other.sees(OFF), "the look at the disk agrees");
    }
    assert_eq!(said(&state, &first), None);
}

#[test]
fn the_box_counts_only_with_its_tick_and_a_yes() {
    for (clicks, yes, is_kept) in [(0, true, false), (1, true, true), (2, true, false), (1, false, false)] {
        let ([main, ..], all, state) = repository();
        let (_fake, mut screen) = open(&state, &main);
        for click in 0..clicks {
            screen.click(&tick(click == 1));
        }
        screen.click(if yes { "button:Trust" } else { "button:Do not trust" });
        wait_for_file(&state.join(TRUSTED), &yes.to_string());
        assert_eq!([&main, &all].map(|name| said(&state, name)), [Some(yes), is_kept.then_some(true)], "{clicks}");
    }
}

/// Whoever ticked it there would trust whatever the folder says.
#[test]
fn a_folder_that_its_repository_does_not_know_has_no_box() {
    let ([main, first, _], _, state) = repository();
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
        assert_eq!(said(&state, folder), Some(false));
    }
}

#[test]
fn a_question_with_the_box_fits_into_the_smallest_window() {
    let ([main, ..], _, state) = repository();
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
    screen.press(STOP);
    fits(&mut screen, &["button:Cancel", "button:Only this folder", "button:All worktrees"]);
}

/// Lets the window look at the answers on the disk, which it does on another thread.
fn look_three_times(screen: &mut Screen) {
    for _ in 0..3 {
        screen.wait(2500);
    }
}

fn stop(screen: &mut Screen, how: &str) {
    screen.press(STOP).click(how);
    assert!(screen.sees(OFF));
}

#[test]
fn trust_ends_for_one_copy_or_for_all() {
    let ([main, first, second], all, state) = repository();
    let trusted = || [&main, &first, &second].map(|folder| is_trusted(&state, folder).unwrap());
    say(&state, [(&all, true)]);
    let (_fakes, mut screens): (Vec<_>, Vec<_>) =
        [&main, &first, &second].iter().map(|folder| open(&state, folder)).unzip();
    screens[0].press(STOP);
    let heard = hears(&mut screens[0], "AlertDialog")[0]["description"].to_string();
    assert!(heard.contains("leaves them trusted") && heard.contains(name(&main)), "{heard}");
    screens[0].click("button:Only this folder");
    wait_for_file(&state.join(TRUSTED), "false");
    assert_eq!(trusted(), [false, true, true]);
    for screen in &mut screens[1..] {
        look_three_times(screen);
        assert!(!screen.sees(OFF));
    }

    let later = main.with_file_name("later");
    add(&main.join(".git"), &later);
    screens[1].press(STOP);
    // In another window, the user trusts two of them by themselves while the question is open.
    say(&state, [(&all, true), (&main, true), (&second, true)]);
    screens[1].click("button:All worktrees");
    screens[2].wait_until_sees(OFF, true);
    assert_eq!(trusted(), [false; 3]);
    assert!(!open(&state, &first).1.sees(TRUST), "the next start does not ask again");
    assert!(open(&state, &later).1.sees(&tick(false)), "a later one does, and offers the box");
}

/// Nothing but the repository was trusted, so this is all that the other window has to go by.
#[test]
fn a_window_follows_the_answer_about_its_repository() {
    let ([main, first, _], all, state) = repository();
    say(&state, [(&all, true)]);
    let (_fake, mut screen) = open(&state, &first);
    fs::write(state.join(TRUSTED), "{\"").unwrap();
    look_three_times(&mut screen);
    assert!(!screen.sees(OFF), "a file that cannot be read ends nothing");
    say(&state, [(&all, true)]);
    // Nor does Git's own file when it is gone.
    fs::remove_file(first.join(".git")).unwrap();
    screen.press(STOP);
    assert!(screen.sees("button:Stop trusting") && !screen.sees("button:All worktrees"));
    screen.press("escape");
    look_three_times(&mut screen);
    assert!(!screen.sees(OFF));
    add(&main.join(".git"), &first);
    say(&state, [(&all, false)]);
    screen.wait_until_sees(OFF, true);
    // Back again, it starts nothing here. The user has to say it, and the box would change nothing.
    say(&state, [(&all, true)]);
    assert!(screen.wait(5000).sees(OFF));
    screen.click(OFF);
    assert!(screen.sees(TRUST) && !screen.sees(&tick(false)));
}

/// Opens another copy in the same window, and waits until that has looked at the answers.
fn change_folder(screen: &mut Screen, folder: &Path) {
    screen.press("alt-shift-o");
    let row = format!("choice:main:{} · {}", folder.display(), name(folder));
    wait_at_once(screen, &row);
    screen.click(&row);
    screen.workspace = root(screen);
    assert!(screen.wait(6000).sees(&format!("folder:{}", name(folder))));
    look_three_times(screen);
}

fn wait_until_closed(screen: &mut Screen) {
    let start = std::time::Instant::now();
    while screen.is_open() {
        assert!(start.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(5));
        screen.cx.run_until_parked();
    }
}

/// Closes a window, which waits for the disk if it has to.
fn close(screen: &mut Screen) {
    if !screen.cx.simulate_close() {
        wait_until_closed(screen);
    }
}

#[test]
fn of_several_answers_that_wait_for_the_disk_the_last_one_counts() {
    let ([main, _, second], all, state) = repository();
    fs::write(state.join(FOLDERS), json!([{ "path": main }, { "path": second }]).to_string()).unwrap();
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    let (_fake, mut screen) = open(&state, &second);
    screen.click(&tick(false)).click("button:Trust");
    change_folder(&mut screen, &main);
    assert!(!screen.sees(OFF));
    stop(&mut screen, "button:All worktrees");
    change_folder(&mut screen, &second);
    assert!(screen.sees(OFF) && screen.sees(TRUST));
    screen.click("button:Trust");
    assert!(!screen.sees(OFF) && !screen.cx.simulate_close());
    lock.unlock().unwrap();
    wait_until_closed(&mut screen);
    assert_eq!([&all, &main, &second].map(|name| said(&state, name)), [Some(false), Some(false), Some(true)]);
}

/// "All worktrees" is one answer about two names. The write of the first answer takes the older one about this folder along.
#[test]
fn an_answer_about_two_names_is_written_for_both() {
    let ([main, _, second], all, state) = repository();
    say(&state, [(&all, true), (&main, false)]);
    let (_fake, mut screen) = open(&state, &main);
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    screen.click(OFF).click("button:Trust");
    stop(&mut screen, "button:Only this folder");
    screen.click(OFF).click("button:Trust");
    stop(&mut screen, "button:All worktrees");
    lock.unlock().unwrap();
    close(&mut screen);
    assert_eq!([&all, &main].map(|name| said(&state, name)), [Some(false); 2]);
    assert_eq!(is_trusted(&state, &second), Some(false));
}

#[test]
fn a_tick_counts_after_answers_without_it() {
    let ([main, ..], all, state) = repository();
    let (_fake, mut screen) = open(&state, &main);
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    screen.click("button:Do not trust").click(OFF).click("button:Do not trust");
    screen.click(OFF).click(&tick(false)).click("button:Trust");
    lock.unlock().unwrap();
    wait_for_file(&state.join(TRUSTED), "/\""); // The name of the repository ends so.
    assert_eq!([&all, &main].map(|name| said(&state, name)), [Some(true); 2]);
}

/// The disk is full for a moment, just when the user stops trusting all worktrees.
#[test]
fn a_no_that_could_not_be_written_does_not_end_a_newer_yes() {
    let ([main, _, second], all, state) = repository();
    say(&state, [(&all, true)]);
    fs::write(state.join(FOLDERS), json!([{ "path": main }, { "path": second }]).to_string()).unwrap();
    let (_fake, mut screen) = open(&state, &main);
    let full = state.join(format!("{TRUSTED}.new"));
    fs::create_dir(&full).unwrap();
    stop(&mut screen, "button:All worktrees");
    look_three_times(&mut screen);
    assert_eq!(said(&state, &all), Some(true), "nothing could be written");
    fs::remove_dir(&full).unwrap();
    screen.click(OFF).click("button:Trust");
    look_three_times(&mut screen);
    assert!(!screen.sees(OFF));
    change_folder(&mut screen, &second);
    assert!(screen.sees(OFF) && screen.sees(TRUST));
    close(&mut screen);
    assert_eq!([&all, &main].map(|name| said(&state, name)), [Some(false), Some(true)]);
}

/// The yes of this window could not be written. Later another window says no.
#[test]
fn a_no_of_another_window_still_counts_after_a_change_of_folder() {
    let ([main, _, second], _, state) = repository();
    fs::write(state.join(FOLDERS), json!([{ "path": main }, { "path": second }]).to_string()).unwrap();
    let (_fake, mut screen) = open(&state, &main);
    let full = state.join(format!("{TRUSTED}.new"));
    fs::create_dir(&full).unwrap();
    screen.click("button:Trust");
    look_three_times(&mut screen);
    fs::remove_dir(&full).unwrap();
    say(&state, [(&main, false)]);
    screen.wait_until_sees(OFF, true);
    for folder in [&second, &main] {
        change_folder(&mut screen, folder);
        assert!(screen.sees(OFF), "{}", folder.display());
        if screen.sees(TRUST) {
            screen.press("escape");
        }
    }
    assert_eq!(said(&state, &main), Some(false));
}

/// The disk says the opposite all the time, and the window opens the other copies nevertheless.
#[test]
fn the_answer_about_a_repository_goes_along_while_the_disk_is_stuck() {
    for trusted in [true, false] {
        let ([main, first, second], all, state) = repository();
        let listed = [&main, &first, &second].map(|path| json!({ "path": path }));
        fs::write(state.join(FOLDERS), json!(listed).to_string()).unwrap();
        match trusted {
            true => say(&state, [(&all, false)]),
            false => say(&state, [(&all, true), (&second, true)]),
        }
        let (_fake, mut screen) = open(&state, &main);
        let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
        lock.lock().unwrap();
        if trusted {
            screen.click(&tick(false)).click("button:Trust");
        } else {
            screen.press(STOP);
            // Another window ends it for this folder alone while the question is open.
            say(&state, [(&all, true), (&main, false), (&second, true)]);
            look_three_times(&mut screen);
            assert!(screen.sees(OFF));
            screen.click("button:All worktrees");
        }
        for folder in [&first, &second] {
            change_folder(&mut screen, folder);
            assert_eq!(!screen.sees(OFF), trusted, "{}", folder.display());
            if screen.sees(TRUST) {
                screen.press("escape");
            }
        }
        if !trusted {
            assert!(!screen.cx.simulate_close(), "the disk has to hear of it");
            lock.unlock().unwrap();
            wait_until_closed(&mut screen);
            assert_eq!([&main, &first, &second].map(|folder| is_trusted(&state, folder)), [Some(false); 3]);
        }
    }
}

/// Presses keys before another thread has answered.
fn press_at_once(screen: &mut Screen, keys: &str) {
    for key in keys.split(' ').filter(|key| !key.is_empty()) {
        let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
        screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
    }
}

/// A question comes a moment after the folder or the key, and the user can be quicker.
#[test]
fn a_question_does_not_come_over_what_is_open_already() {
    let ([main, ..], all, state) = repository();
    let ask = |screen: &mut Screen| {
        screen.cx.update(|window, cx| drop(window.prompt(PromptLevel::Info, "Another one", None, &["Yes"], cx)));
    };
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
        press_at_once(&mut screen, keys);
        if keys.is_empty() {
            ask(&mut screen);
        }
        screen.cx.run_until_parked();
        assert!(screen.sees(name) && !screen.sees(TRUST), "{name}");
        screen.press("escape").click(OFF);
        assert!(screen.sees(TRUST));
    }
    say(&state, [(&all, true)]);
    let (_fake, mut screen) = open(&state, &main);
    press_at_once(&mut screen, STOP);
    ask(&mut screen);
    screen.cx.run_until_parked();
    assert!(screen.sees("question:Another one") && !screen.sees("button:All worktrees"));
}

/// Otherwise its tab would take the keyboard, and the question would take it away again.
#[test]
fn a_file_from_another_program_waits_for_a_question_that_is_about_to_come() {
    let ([main, ..], _, state) = repository();
    let (_fake, mut screen) = open(&state, &main);
    screen.press("escape");
    for count in 0..10 {
        let request = json!({ "path": main.join(count.to_string()) }).to_string();
        claim(&state, request.as_bytes(), &mut screen);
        press_at_once(&mut screen, "alt-7");
        while screen.cx.debug_bounds(TRUST).is_none() {
            assert_eq!(screen.texts().len(), count);
            if !screen.cx.executor().tick() {
                std::thread::sleep(std::time::Duration::from_millis(1)); // Other threads are at work.
            }
            screen.cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        screen.press("escape").wait(500);
        assert_eq!(screen.texts().len(), count + 1);
    }
}

#[test]
fn a_terminal_that_was_asked_for_starts_with_the_trust_in_the_repository() {
    let ([_, first, _], all, state) = repository();
    let (fake, mut screen) = open(&state, &first);
    screen.press("escape");
    say(&state, [(&all, true)]);
    screen.press("alt-7");
    assert!(!screen.sees(TRUST) && fake.terminals().len() == 1);
}
