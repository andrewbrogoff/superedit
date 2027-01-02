//! The list of the folders that were opened lately, and another folder in the same window.

use crate::fake::{Fake, path};
use crate::place::{drag, open_last};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use gpui::{Entity, Modifiers, OperatingSystem, WeakEntity};
use protocol::{Base, FileEdits, Response, TextEdit};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use std::{fs, io, mem, thread};
use text::Point;
use ui::{NewWindow, Workspace, real_folder};

pub const FOLDERS: &str = "folders.json";
const TRUSTED: &str = "trusted-folders.json";
pub const TRUST: &str = "question:Do you trust this folder?";
/// The key that takes a folder off the list. The key that a Mac calls "delete" deletes backwards.
pub const REMOVE: &str = if cfg!(target_os = "macos") { "cmd-backspace" } else { "delete" };

/// Makes real folders that Git's files call working copies on `main`. So the line of each shows when the folder has answered.
pub fn copies<const N: usize>(names: [&str; N]) -> [PathBuf; N] {
    let home = real_folder(&empty_folder("folders"));
    names.map(|name| {
        let folder = home.join(name);
        fs::create_dir_all(folder.join(".git")).unwrap();
        fs::write(folder.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        folder
    })
}

pub fn name(folder: &Path) -> &str {
    folder.file_name().unwrap().to_str().unwrap()
}

/// The line of a folder of [`copies`] that has answered.
pub fn row(folder: &Path) -> String {
    format!("choice:{}:{} · main", name(folder), folder.display())
}

/// The last of a chain of links to the folder `first`, which the system takes long to follow.
#[cfg(unix)]
pub fn slow_link(first: &Path) -> PathBuf {
    let mut slow = first.to_path_buf();
    for number in 0..30 {
        let link = first.with_file_name(format!("link-{number}"));
        std::os::unix::fs::symlink(format!("{}{}", "first/../".repeat(100), name(&slow)), &link).unwrap();
        slow = link;
    }
    slow
}

/// Opens the list, waits until the folder has answered, and presses keys on its line, which its name has chosen.
fn on_row(screen: &mut Screen, folder: &Path, keys: &str) {
    screen.press("alt-shift-o");
    screen.wait_until_sees(&row(folder), true);
    screen.type_text(name(folder)).press(keys);
}

/// Waits for something on the screen without a step of the clock, at which a window that says "Opening…" would stop waiting.
pub fn wait_at_once(screen: &mut Screen, name: &str) {
    let start = Instant::now();
    while !screen.wait(0).sees(name) {
        assert!(start.elapsed().as_secs() < 60, "{name} is still missing");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Chooses a folder in the dialog of the system, after these keys on "Open folder…".
pub fn choose(screen: &mut Screen, key: &str, folder: &Path) {
    screen.press("alt-shift-o").press(key);
    screen.cx.simulate_path_prompt_response(|_| Some(vec![folder.into()]));
    screen.cx.run_until_parked();
}

pub fn root(screen: &mut Screen) -> Entity<Workspace> {
    screen.cx.update(|window, _| window.root::<Workspace>().unwrap().unwrap())
}

/// Follows the window to the view of its next folder, waits until that is open, and returns the view of the old one. In the program,
/// only the window holds it.
fn follow(screen: &mut Screen, folder: &Path) -> WeakEntity<Workspace> {
    let next = root(screen);
    let old = mem::replace(&mut screen.workspace, next).downgrade();
    screen.wait_until_sees(&format!("folder:{}", name(folder)), true);
    // Its answer of the last time is not on the disk yet if that has much to do.
    if screen.sees("button:Do not trust") {
        screen.click("button:Do not trust");
    }
    old
}

/// Opens a window on a real folder, with a list that has these folders already.
pub fn open(folder: &Path, listed: &[&PathBuf]) -> (Fake, Screen, PathBuf) {
    let state = folder.parent().unwrap().join("state");
    fs::create_dir(&state).unwrap();
    let listed: Vec<_> = listed.iter().map(|folder| serde_json::json!({ "path": folder })).collect();
    fs::write(state.join(FOLDERS), serde_json::to_string(&listed).unwrap()).unwrap();
    let fake = Fake::with_files(&[]);
    let mut screen = Screen::open(fake.connect(), &state, folder.to_str().unwrap());
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    wait_for_file(&state.join(FOLDERS), name(folder));
    (fake, screen, state)
}

#[test]
fn the_list_has_the_working_copies_of_a_repository_together_and_says_what_is_gone() {
    let [main, kept] = copies(["main", "kept"]);
    let home = main.parent().unwrap();
    let [copy, plain, gone, tree, shop, till] =
        ["copy", "plain", "gone", "kept/tree", "shop", "till"].map(|name| home.join(name));
    let of_copy = main.join(".git").join("worktrees").join("copy");
    [&of_copy, &copy, &plain, &tree, &shop, &till].iter().for_each(|folder| fs::create_dir_all(folder).unwrap());
    fs::write(of_copy.join("HEAD"), "0123456789abcdef\n").unwrap();
    fs::write(of_copy.join("commondir"), "../..\n").unwrap();
    fs::write(copy.join(".git"), format!("gitdir: {}\n", of_copy.display())).unwrap();
    // A repository without files of its own beside it, which keeps its branches in a table.
    fs::rename(kept.join(".git"), kept.join(".bare")).unwrap();
    fs::write(kept.join(".bare").join("HEAD"), "ref: refs/heads/.invalid\n").unwrap();
    fs::write(tree.join(".git"), "gitdir: ../.bare\n").unwrap();
    // One that has its name from its own folder.
    fs::write(shop.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(till.join(".git"), "gitdir: ../shop\n").unwrap();
    let (_fake, mut screen, _) = open(&plain, &[&copy, &gone, &main, &tree, &till]);

    screen.click("folder:plain");
    let row = |name: &str, folder: &Path, more: &str| format!("choice:{name}:{}{more}", folder.display());
    let rows = [
        row("plain", &plain, ""),
        row("main", &copy, " · 0123456"),
        row("main", &main, " · main"),
        row("gone", &gone, " · not found"),
        row("kept", &tree, ""),
        row("shop", &till, " · main"),
    ];
    rows.iter().for_each(|row| screen.wait_until_sees(row, true));
    let heights: Vec<_> = rows.iter().map(|row| screen.place(row).unwrap().y).collect();
    assert!(heights.is_sorted() && screen.place("chosen:Open folder…:").unwrap().y < heights[0], "{heights:?}");

    screen.type_text("0123");
    assert!(screen.sees(&rows[1].replace("choice", "chosen")));
    assert!(!screen.sees("choice:Open folder…:") && !screen.sees(&rows[2]));
    // Each path and "Open folder…" have an "e" too, but whoever types it means a folder with that name.
    screen.press("backspace backspace backspace backspace").type_text("e");
    let first = rows[3].replace("choice", "chosen");
    let order = [&*first, &rows[4], &rows[0], &rows[1], &rows[2], &rows[5], "choice:Open folder…:"];
    let heights: Vec<_> = order.iter().map(|row| screen.place(row).unwrap().y).collect();
    assert!(heights.is_sorted(), "{heights:?}");
    screen.press("backspace").type_text("GONE!");
    assert!(screen.sees("news:No folder fits."));
    screen.press("backspace enter");
    assert!(screen.sees(&format!("notice:{} cannot be opened: it is not there any more", gone.display())));
    assert!(screen.sees("folder:plain") && !screen.sees("picker"));
}

#[test]
fn a_folder_that_is_a_file_by_now_says_that_it_cannot_be_opened() {
    let [first, other] = copies(["first", "other"]);
    fs::remove_dir_all(&other).unwrap();
    fs::write(&other, "").unwrap();
    let (_fake, mut screen, _) = open(&first, &[&other]);
    screen.click("folder:first");
    screen.wait_until_sees(&format!("choice:other:{} · cannot be opened", other.display()), true);
}

#[test]
fn the_key_opens_the_list_on_each_system_also_without_a_folder() {
    for (os, key, remove, name) in [
        (OperatingSystem::Linux, "alt-shift-o", "delete", "Delete"),
        (OperatingSystem::Windows, "alt-shift-o", "delete", "Delete"),
        (OperatingSystem::Mac, "ctrl-shift-o", "cmd-backspace", "Cmd+Backspace"),
    ] {
        let state = empty_folder("folders");
        fs::write(state.join(FOLDERS), r#"[{"path":"gone"}]"#).unwrap();
        let fake = Fake::with_files(&[]);
        let mut screen = Screen::on(os, fake.connect(), &state);
        screen.press_exactly(key);
        screen.wait_until_sees("choice:gone:gone · not found", true);
        screen.press_exactly("down down down");
        let hint = format!(
            "with Shift in a new one. {name} in the empty field takes it off this list, and deletes nothing on the disk."
        );
        let hint = format!("news:gone · not found\nEnter or a click opens it in this window, {hint}");
        assert!(screen.sees(&hint), "{key} on {os:?}");
        screen.press_exactly(remove);
        assert!(!screen.sees("chosen:gone:gone · not found") && screen.sees("chosen:Clone…:"), "{remove}");
        screen.press_exactly("up up enter");
        let [chosen] = copies(["chosen"]);
        screen.cx.simulate_path_prompt_response(|_| Some(vec![chosen.clone()]));
        screen.wait_until_sees("folder:chosen", true);
    }
}

/// Otherwise two folders with one long branch would look the same.
#[test]
fn a_long_branch_leaves_room_for_the_path_and_is_found_by_its_end() {
    let [here, long] = copies(["here", "long"]);
    fs::write(long.join(".git").join("HEAD"), format!("ref: refs/heads/{}-end\n", "é".repeat(90))).unwrap();
    let (_fake, mut screen, _) = open(&here, &[&long]);
    screen.press("alt-shift-o");
    let delete = if cfg!(target_os = "macos") { "Cmd+Backspace" } else { "Delete" };
    let about = format!(
        "news:{} · {}-end\nEnter or a click opens it in this window, with Shift in a new one. {delete} in the empty field takes it \
         off this list, and deletes nothing on the disk.",
        long.display(),
        "é".repeat(90)
    );
    let row = format!("choice:long:{} · {}…", long.display(), "é".repeat(30));
    screen.wait_until_sees(&row, true);
    screen.type_text("É-END");
    let row = row.replace("choice", "chosen");
    assert!(screen.sees(&row) && !screen.sees("choice:Open folder…:"));
    // The smallest window also has room for the line itself, whatever is said about it.
    screen.cx.simulate_resize(ui::LEAST_SIZE);
    let [row, about] = [row, about].map(|name| screen.cx.debug_bounds(name.leak()).unwrap());
    assert!(row.bottom() <= about.top() && about.bottom() <= ui::LEAST_SIZE.height, "{row:?} {about:?}");
}

/// Now and then the folder has answered before the test presses Enter, so it tries a few times.
#[cfg(unix)]
#[test]
fn a_folder_that_has_not_answered_yet_is_not_opened_from_the_list() {
    for _ in 0..50 {
        let [here, first] = copies(["here", "first"]);
        let slow = slow_link(&first);
        let (_fake, mut screen, _) = open(&here, &[&slow]);
        screen.press("alt-shift-o");
        wait_at_once(&mut screen, &row(&here));
        screen.type_text("link").press("enter");
        if screen.sees(&format!("notice:{} cannot be opened: it has not answered yet", slow.display())) {
            return assert!(screen.sees("folder:here"));
        }
        screen.kill();
    }
    panic!("the folder always answered at once");
}

/// A pipe that nobody writes to would never answer, so one in the place of a file of Git is not read.
#[cfg(unix)]
#[test]
fn a_pipe_in_the_place_of_a_file_of_git_holds_up_nothing() {
    let [open_one, piped] = copies(["here", "piped"]);
    let pipe = piped.join(".git").join("commondir");
    assert!(std::process::Command::new("mkfifo").arg(pipe).status().unwrap().success());
    let (_fake, mut screen, _) = open(&open_one, &[&piped]);
    screen.press("alt-shift-o");
    screen.wait_until_sees(&row(&piped), true);
}

static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[test]
fn shift_enter_opens_a_new_window_and_delete_takes_a_folder_off_the_list() {
    let [open_one, other, third] = copies(["here", "other", "third"]);
    let (fake, mut screen, state) = open(&open_one, &[&other, &third]);
    let new_window = |screen: &mut Screen, start: fn(&Path) -> io::Result<()>| {
        screen.cx.update(|_, cx| cx.set_global(NewWindow(start)));
    };
    new_window(&mut screen, |folder| {
        OPENED.lock().unwrap().push(folder.into());
        Ok(())
    });
    // The open folder stays as it is, whatever the key and however it is spelt.
    for key in ["enter", "shift-enter", REMOVE] {
        on_row(&mut screen, &open_one, key);
    }
    assert!(screen.sees(&format!("news:{} · main\nThis folder is open in this window.", open_one.display())));
    screen.press("escape");

    choose(&mut screen, "enter", &open_one.join(""));
    #[cfg(unix)]
    {
        let link = open_one.with_file_name("link");
        std::os::unix::fs::symlink(&open_one, &link).unwrap();
        choose(&mut screen, "shift-enter", &link);
    }
    assert!(fake.state().starts == 1 && OPENED.lock().unwrap().is_empty() && screen.sees("folder:here"));
    let file = open_one.join(".git").join("HEAD");
    choose(&mut screen, "enter", &file);
    assert!(screen.sees(&format!("notice:{} cannot be opened: it is not a folder", file.display())));
    // The other systems do not let anyone create such a folder.
    #[cfg(target_os = "linux")]
    {
        let odd = open_one.with_file_name(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"));
        fs::create_dir(&odd).unwrap();
        choose(&mut screen, "enter", &odd);
        assert!(screen.sees(&format!("notice:{}: a name that is not valid Unicode cannot be used", odd.display())));
        assert!(fake.state().starts == 1 && screen.sees("folder:here"));
    }

    // Shift+Enter, on a folder of the list and on one from the dialog.
    on_row(&mut screen, &other, "shift-enter");
    choose(&mut screen, "shift-enter", &third);
    // The mouse does the same.
    screen.press("alt-shift-o");
    screen.wait_until_sees(&row(&third), true);
    let line = screen.place(&row(&third)).unwrap();
    screen.cx.simulate_click(line, Modifiers::shift());
    assert_eq!(*OPENED.lock().unwrap(), [other.clone(), third.clone(), third.clone()]);
    assert!(screen.sees("folder:here") && !screen.sees("picker") && fake.state().starts == 1);
    new_window(&mut screen, |_| Err(io::ErrorKind::PermissionDenied.into()));
    on_row(&mut screen, &other, "shift-enter");
    assert!(screen.sees("notice:superedit cannot be started once more: you may not read it"));

    // A folder that has gone since its line came is not opened, and the open one stays.
    screen.press("alt-shift-o");
    screen.wait_until_sees(&row(&third), true);
    fs::remove_dir_all(&third).unwrap();
    screen.type_text("third").press("enter");
    assert!(screen.sees(&format!("notice:{} cannot be opened: it is not there any more", third.display())));
    assert!(screen.sees("folder:here") && fake.state().starts == 1);

    // A folder that answers only after the user has gone on is not opened under their hands.
    on_row(&mut screen, &other, "enter alt-1");
    assert!(screen.sees("folder:here") && fake.state().starts == 1);

    // With text in the field, the key is for the text: people press it to empty a field.
    on_row(&mut screen, &other, "home");
    assert!(screen.type_text("z").sees("news:No folder fits."));
    screen.press(if cfg!(target_os = "macos") { REMOVE } else { "home delete" });
    let chosen = row(&other).replace("choice", "chosen");
    assert!(screen.sees(&chosen), "the key takes the z away, and not the folder");
    screen.press("escape alt-shift-o");
    let gone = format!("choice:third:{} · not found", third.display());
    [&row(&open_one), &row(&other), &gone].iter().for_each(|row| screen.wait_until_sees(row, true));
    // Nor does it take off a command or the open folder.
    screen.press("down down down").press(REMOVE);
    assert!(screen.sees("chosen:Close project:"));
    screen.press("down");
    let open = format!("news:{} · main\nThis folder is open in this window.", open_one.display());
    assert!(screen.press(REMOVE).sees(&open));
    screen.press("down").press(REMOVE);
    let gone = gone.replace("choice", "chosen");
    assert!(!screen.sees(&row(&other)) && screen.sees(&gone), "the line that came into its place is chosen now");
    let start = Instant::now();
    while fs::read_to_string(state.join(FOLDERS)).unwrap().contains("other") {
        assert!(start.elapsed().as_secs() < 60, "the folder is still in the list");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(fs::read_to_string(state.join(FOLDERS)).unwrap().contains("here") && other.is_dir());
}

#[test]
fn another_folder_asks_what_closing_asks_and_cancel_leaves_all_as_it_was() {
    let [other] = copies(["other"]);
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("folders"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1");
    choose(&mut screen, "enter", &other);
    assert!(screen.sees("question:Save the changes in a?"));
    screen.click("button:Cancel");
    assert!(screen.sees("folder:project") && screen.text() == "1a" && fake.state().starts == 1);

    // The wish for another folder is over, so the window closes for good.
    assert!(!screen.cx.simulate_close());
    screen.click("button:Discard");
    assert!(!screen.is_open());
}

#[test]
fn the_old_folder_ends_as_it_does_with_its_window() {
    let [second, third] = copies(["second", "third"]);
    let fake = Fake::with_files(&[("a", "a")]);
    let state = empty_folder("folders");
    let mut screen = fake.open(&state);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-s ctrl-shift-n");
    let outbox = fake.outbox();
    choose(&mut screen, "enter", &second);
    assert!(screen.sees("folder:project"), "it waits for the save");
    // The answer and the end of the backend come in one turn here. The task that hears them goes on after the answer.
    while fake.take_messages() | fake.do_file_work() | fake.tell(true) | fake.tell(false) {}
    fake.end(&mut screen);
    assert!(fake.read("a").unwrap() == "1a" && outbox.is_closed());
    assert!(follow(&mut screen, &second).upgrade().is_none());
    assert_eq!(fake.state().starts, 2, "a view that is still held for a moment starts no backend");

    // The backend of the next folder has just died, and cannot start again.
    fake.state().cannot_start = true;
    fake.end(&mut screen);
    fake.state().cannot_start = false;
    let starts = fake.state().starts;
    choose(&mut screen, "enter", &third);
    assert!(follow(&mut screen, &third).upgrade().is_none());
    // Enter on a line of the list does what the dialog does. A thread of each view writes the list.
    [&second, &third].iter().for_each(|folder| wait_for_file(&state.join(FOLDERS), name(folder)));
    for round in 0..10 {
        let folder = [&second, &third][round % 2];
        on_row(&mut screen, folder, "enter");
        assert!(follow(&mut screen, folder).upgrade().is_none(), "round {round}");
    }
    assert_eq!(fake.state().starts, starts + 11, "each folder has started one backend");
}

#[test]
fn a_question_about_the_old_folder_goes_with_it() {
    let [second, third] = copies(["second", "third"]);
    let fake = Fake::with_files(&[]);
    let state = empty_folder("folders");
    let mut screen = fake.open(&state);
    choose(&mut screen, "enter", &third);
    screen.workspace = root(&mut screen);
    screen.wait_until_sees(TRUST, true);
    screen.click("button:Trust");
    wait_for_file(&state.join(TRUSTED), "third");
    choose(&mut screen, "enter", &second);
    follow(&mut screen, &second);
    screen.press("alt-shift-o enter");
    screen.click("button:Trust…");
    assert!(screen.sees(TRUST));
    // The answer of the dialog comes while the question is open.
    screen.cx.simulate_path_prompt_response(|_| Some(vec![third.clone()]));
    screen.cx.run_until_parked();
    screen.workspace = root(&mut screen);
    assert!(!screen.sees(TRUST));
    follow(&mut screen, &third);
}

#[test]
fn a_line_about_a_slow_question_goes_with_the_old_folder() {
    let [other] = copies(["other"]);
    let fake = Fake::with_files(&[("a.py", "one")]);
    let mut screen = fake.open(&empty_folder("folders"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("shift-f6").type_text("new").press("enter");
    let line = "notice:ty is still looking for the uses of one";
    assert!(screen.wait(2_000).sees(line));
    choose(&mut screen, "enter", &other);
    assert!(follow(&mut screen, &other).upgrade().is_none(), "the question holds the old view");
    assert!(!screen.sees(line) && !screen.sees("work:Renaming one…"));
}

/// The answer of a language server and that of the last save can come together.
#[test]
fn a_late_answer_changes_and_asks_nothing_when_the_folder_was_left() {
    let warning = Some("Some files may be missing.".to_owned());
    let answers = [(true, None), (true, warning), (false, None)];
    for case in 0..6 {
        let (closes, (is_rename, warning)) = (case % 2 == 0, answers[case % 3].clone());
        let [other] = copies(["other"]);
        let fake = Fake::with_files(&[("a.py", "area\n")]);
        let state = empty_folder("folders");
        // Otherwise the question about trust could take the place of the one that must not come.
        fs::write(state.join(TRUSTED), serde_json::json!({ other.to_str().unwrap(): true }).to_string()).unwrap();
        let mut screen = fake.open(&state);
        fake.bring_back(&mut screen);
        screen.double_click("tree:a.py");
        fake.work(&mut screen);
        screen.type_text("1");
        if is_rename {
            screen.press("shift-f6").type_text("size").press("enter");
        } else {
            screen.press("ctrl-alt-l");
        }
        let base = Base::Version(fake.questions().remove(0).0.version);
        if closes {
            screen.press("alt-shift-o down down down enter");
        } else {
            choose(&mut screen, "enter", &other);
        }
        screen.click("button:Save");
        fake.take_messages();
        assert!(fake.do_file_work());
        let [start, end] = [0, 5].map(|utf16| Point { line: 0, utf16 });
        let edits = vec![TextEdit { start, end, insert: "size".into() }];
        fake.send_answer(Ok(if is_rename {
            Response::Rename { files: vec![FileEdits { path: path("a.py"), base, edits }], warning }
        } else {
            Response::Edits(edits)
        }));
        assert!(fake.tell(true));
        screen.cx.run_until_parked();
        screen.workspace = root(&mut screen);
        assert!(!screen.sees("question:Rename 1area to size anyway?"));
        if closes {
            assert!(screen.sees("button:Open…"));
        } else {
            follow(&mut screen, &other);
        }
        screen.kill();
        assert_eq!(fake.read("a.py").unwrap(), "1area\n");
        let mut screen = fake.open(&state);
        fake.bring_back(&mut screen);
        assert!(!screen.shows("1area\n").sees("●:a.py"), "nothing comes back that the user has not seen");
    }
}

/// A window that waited there would take the keys pressed meanwhile for an answer to the first question of the next folder.
#[test]
fn the_window_does_not_wait_for_the_disk_between_two_folders() {
    let [first, second, third] = copies(["first", "second", "third"]);
    let gone = first.with_file_name("gone");
    let (_fake, mut screen, state) = open(&first, &[&second, &third, &gone]);
    let lock = fs::File::create(state.join("folders.json.lock")).unwrap();
    lock.lock().unwrap();
    let of_theme = fs::File::create(state.join("theme.json.lock")).unwrap();
    of_theme.lock().unwrap();
    drag(&mut screen, "edge of the panel", 50.0, 0.0);
    let edge = screen.place("edge of the panel");
    assert!(edge.is_some());
    screen.press("alt-6");
    drag(&mut screen, "edge of the lower panel", 0.0, -50.0);
    let lower_edge = screen.place("edge of the lower panel");
    assert!(lower_edge.is_some());
    screen.press("alt-6").click("button:Theme: Slate");
    // With another panel, the place of the folder is not the one that the file has, and must be written.
    screen.press("alt-1 alt-shift-o");
    wait_at_once(&mut screen, &row(&second));
    let start = Instant::now();
    screen.type_text("second").press("enter");
    screen.workspace = root(&mut screen);
    let opening = format!("hint:Opening {}…", second.display());
    assert!(screen.sees(&opening) && !screen.sees(TRUST));
    assert!(screen.sees("button:Theme: Paper"), "the file still has the theme before");
    // With the file locked, a wait for it would have taken five seconds, and five more when the view of the old folder went.
    assert!(start.elapsed() < Duration::from_secs(5), "the window waited for the disk");
    // A folder of the list that is gone is not opened meanwhile in the place of the one that was meant.
    screen.press("alt-shift-o");
    wait_at_once(&mut screen, &format!("choice:gone:{} · not found", gone.display()));
    screen.type_text("gone").press("enter");
    assert!(screen.sees(&format!("notice:{} cannot be opened: it is not there any more", gone.display())));
    assert!(screen.sees(&opening) && !screen.sees(TRUST));
    of_theme.unlock().unwrap();
    lock.unlock().unwrap();
    screen.wait_until_sees(TRUST, true);
    assert_eq!(screen.place("edge of the panel"), edge, "the panel is as wide as the user made it a moment ago");
    screen.click("button:Do not trust").press("alt-6");
    assert_eq!(screen.place("edge of the lower panel"), lower_edge);
    screen.press("alt-6");
    wait_for_file(&state.join(FOLDERS), "second");

    // A disk that does not get on holds up the next folder for five seconds, as it holds up a window that closes.
    lock.lock().unwrap();
    screen.press("alt-1");
    on_row(&mut screen, &first, "enter");
    screen.workspace = root(&mut screen);
    assert!(screen.wait(4000).sees(&format!("hint:Opening {}…", first.display())));
    assert!(screen.wait(2000).sees("folder:first"));
    follow(&mut screen, &first);
    // A user who chooses another folder meanwhile gets that one, and it stays.
    screen.press("alt-1");
    on_row(&mut screen, &second, "enter");
    screen.workspace = root(&mut screen);
    screen.press("alt-shift-o");
    wait_at_once(&mut screen, &row(&third));
    screen.type_text("third").press("enter");
    assert!(screen.wait(4000).sees(&format!("hint:Opening {}…", third.display())));
    assert!(screen.wait(6000).sees("folder:third") && !screen.sees("folder:second"));
}

/// A window that closes while it says "Opening…" waits for what the old folder had to write, as any window does at its end.
#[test]
fn a_window_that_closes_before_the_next_folder_is_open_waits_for_the_answers_about_the_old_one() {
    let [first, second] = copies(["first", "second"]);
    let (_fake, mut screen, state) = open(&first, &[&second]);
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    screen.click("button:Trust…");
    screen.click("button:Trust");
    on_row(&mut screen, &second, "enter");
    screen.workspace = root(&mut screen);
    assert!(screen.sees(&format!("hint:Opening {}…", second.display())));
    // The disk gets on a moment after the window has begun to close. A window that did not wait would be gone by then.
    let disk = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        lock.unlock().unwrap();
    });
    screen.kill();
    // Before, the file has the answer "no".
    let trusted: serde_json::Value = serde_json::from_slice(&fs::read(state.join(TRUSTED)).unwrap()).unwrap();
    assert_eq!(trusted[first.to_str().unwrap()], true, "the answer about trust was still waiting for the disk");
    disk.join().unwrap();
}

/// "Do not trust" is an answer too. Whoever leaves the folder and comes back before the disk has it is not asked again.
#[test]
fn an_answer_about_trust_that_is_on_its_way_to_the_disk_counts_when_the_folder_comes_back() {
    let [first, second] = copies(["first", "second"]);
    let (_fake, mut screen, state) = open(&first, &[&second]);
    on_row(&mut screen, &second, "enter");
    screen.workspace = root(&mut screen);
    screen.wait_until_sees(TRUST, true);
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    screen.click("button:Do not trust");
    // Away, and back while the window still says "Opening…".
    for folder in [&first, &second] {
        screen.press("alt-shift-o");
        wait_at_once(&mut screen, &row(folder));
        screen.type_text(name(folder)).press("enter");
        screen.workspace = root(&mut screen);
        assert!(screen.sees(&format!("hint:Opening {}…", folder.display())));
    }
    lock.unlock().unwrap();
    wait_at_once(&mut screen, "folder:second");
    assert!(!screen.sees(TRUST) && screen.sees("button:Trust…"));
}

/// Only the next start reads the size that another window has left.
#[test]
fn the_letters_keep_their_size_in_the_next_folder() {
    let [here, there] = copies(["here", "there"]);
    let (_fake, mut screen, state) = open(&here, &[&there]);
    screen.press("alt->");
    assert!(screen.sees("size:Text size 14"));
    let now = serde_json::to_string(&SystemTime::now()).unwrap();
    fs::write(state.join("window.json"), format!("{{\"text_size\": 20, \"text_size_changed\": {now}}}")).unwrap();
    on_row(&mut screen, &there, "enter");
    follow(&mut screen, &there);
    screen.press("alt->");
    assert!(screen.sees("size:Text size 15"));
}

/// The list can be opened while the window still says "Opening…". Its text must not go into a tab that comes back meanwhile, and its
/// Enter must not answer the question about trust.
#[test]
fn the_list_keeps_the_keyboard_while_the_folder_behind_it_opens() {
    keeps_the_keyboard("alt-shift-o", "picker");
}

#[test]
fn so_does_the_box_for_a_new_project() {
    keeps_the_keyboard("alt-shift-o down enter", "new project");
}

fn keeps_the_keyboard(keys: &str, name: &str) {
    let [first, second] = copies(["first", "second"]);
    let file = second.join("file").to_str().unwrap().to_owned();
    let (fake, mut screen, state) = open(&first, &[]);
    fake.state().disk.insert(file.clone(), "text".into());
    let tab = serde_json::json!({ "path": file, "caret": { "line": 0, "utf16": 0 }, "top": 0.0, "left": 0.0 });
    let lock = fs::File::create(state.join("folders.json.lock")).unwrap();
    lock.lock().unwrap();
    let listed = serde_json::json!([{ "path": second, "tabs": [tab], "front": file }]);
    fs::write(state.join(FOLDERS), listed.to_string()).unwrap();
    screen.press("alt-1");
    on_row(&mut screen, &second, "enter");
    screen.workspace = root(&mut screen);
    screen.press(keys).type_text("fi");
    lock.unlock().unwrap();
    wait_at_once(&mut screen, "folder:second");
    fake.bring_back(&mut screen);
    screen.type_text("rst").shows("text");
    assert!(screen.sees(name) && screen.fields().iter().any(|[_, _, value]| value == "first"), "{:?}", screen.fields());
    assert!(!screen.sees(TRUST) && screen.sees("button:Trust…"));
}

/// A folder in the network can answer after one that was chosen later. Here it is left to chance which of two answers first.
#[test]
fn the_folder_that_was_chosen_last_opens_whichever_answers_first() {
    let [first, second] = copies(["first", "second"]);
    for _ in 0..30 {
        let fake = Fake::with_files(&[]);
        let mut screen = open_last(&fake, &empty_folder("folders"));
        screen.click("button:Open…").click("button:Open…");
        for folder in [&first, &second] {
            screen.cx.simulate_path_prompt_response(|_| Some(vec![folder.clone()]));
        }
        screen.wait_until_sees("folder:second", true);
        assert!(screen.wait(6000).sees("folder:second") && fake.state().starts == 1);
    }
}

/// Two windows with one folder would not see each other's unsaved text.
#[test]
fn a_folder_that_another_window_has_comes_to_the_front_there() {
    let [first, second] = copies(["first", "second"]);
    let (fake, mut screen, state) = open(&first, &[&second]);
    let _other = Screen::open(Fake::with_files(&[]).connect(), &state, second.to_str().unwrap());
    screen.cx.update(|_, cx| cx.set_global(NewWindow(|_| panic!("there is a window already"))));
    for key in ["enter", "shift-enter"] {
        // This window blocks the only thread of the other one until it has an answer, so a thread gives that.
        let windows = state.join("windows");
        let other = thread::spawn(move || {
            let start = Instant::now();
            while !fs::read_dir(&windows).unwrap().flatten().any(|window| take_request(&window.path())) {
                assert!(start.elapsed().as_secs() < 60, "no request came");
                thread::sleep(Duration::from_millis(5));
            }
        });
        on_row(&mut screen, &second, key);
        other.join().unwrap();
        assert!(screen.sees(&format!("notice:{} is open in another window already.", second.display())));
        assert!(screen.sees("folder:first") && fake.state().starts == 1);
        screen.click("button:Dismiss");
    }
}

fn take_request(window: &Path) -> bool {
    let files = fs::read_dir(window).into_iter().flatten().flatten().map(|file| file.path());
    let mut requests = files.filter(|file| file.extension().is_some_and(|extension| extension == "request"));
    requests.any(|request| fs::remove_file(request).is_ok())
}
