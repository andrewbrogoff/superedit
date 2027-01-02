//! Home, which a window without a folder shows, and "Close project", which leads there.

use crate::fake::Fake;
use crate::folders::{FOLDERS, REMOVE, TRUST, copies, name, open, root, row, wait_at_once};
use crate::place::{drag, open_last, two_folders};
use crate::screen::{Screen, empty_folder};
use crate::state_files::{leave, wait_for_file};
use gpui::{
    InputEvent, Keystroke, Modifiers, MouseDownEvent, ScrollDelta, ScrollEvent, TestAppContext, TestDispatcher,
    VisualTestContext, point, px, size,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::{env, fs, thread};
use ui::{LEAST_SIZE, NewWindow, Workspace};

const WINDOW: &str = "window.json";
const OPEN: &str = "button:Open…";
const NOTHING_YET: &str = "hint:The folders that you open will be listed here.";

/// The same line while it is the chosen one.
fn chosen(folder: &Path) -> String {
    row(folder).replace("choice:", "chosen:")
}

/// Closes the project with the keys, and follows the window to Home.
fn close_project(screen: &mut Screen) {
    screen.press("alt-shift-o").type_text("close").press("enter");
    screen.workspace = root(screen);
}

/// Starts without a folder, in a state folder with this list.
fn start(listed: &[&PathBuf]) -> (Fake, Screen, PathBuf) {
    let (fake, state) = (Fake::with_files(&[]), empty_folder("home"));
    let listed: Vec<_> = listed.iter().map(|folder| serde_json::json!({ "path": folder })).collect();
    fs::write(state.join(FOLDERS), serde_json::to_string(&listed).unwrap()).unwrap();
    fs::write(state.join(WINDOW), r#"{"is_closed":true}"#).unwrap();
    let screen = open_last(&fake, &state);
    (fake, screen, state)
}

/// What the field of the list holds, or `None` without one.
fn typed(screen: &mut Screen) -> Option<String> {
    screen.fields().into_iter().find(|[_, name, _]| name == "Open a folder").map(|[_, _, text]| text)
}

#[test]
fn close_project_leads_home_and_so_does_the_next_start_until_a_folder_opens() {
    let [first, second] = copies(["first", "second"]);
    let (fake, mut screen, state) = open(&first, &[&second]);
    let mut other = Screen::open(Fake::with_files(&[]).connect(), &state, second.to_str().unwrap());
    other.click("button:Do not trust");
    wait_for_file(&state.join(FOLDERS), &format!(r#"[{{"path":{}"#, serde_json::json!(second))); // The newest is the first.
    close_project(&mut screen);
    wait_at_once(&mut screen, &row(&first));
    assert!(screen.sees(OPEN) && screen.sees("picker") && !screen.sees("folder:first") && !screen.sees("tree"));
    // The commands of the box would do nothing more here.
    assert!(!screen.sees("choice:Open folder…:") && !screen.sees("choice:Close project:"));
    wait_for_file(&state.join(WINDOW), r#""is_closed":true"#);

    // Each window writes the sizes of all. This one has read them before the other was closed.
    drag(&mut other, "edge of the panel", 77.0, 0.0);
    let width = fs::read_to_string(state.join(WINDOW)).unwrap();
    leave(other, &state);
    let after = fs::read_to_string(state.join(WINDOW)).unwrap();
    assert!(after != width && after.contains(r#""is_closed":true"#), "{after}");

    let starts = fake.state().starts;
    screen.kill();
    let mut screen = open_last(&fake, &state);
    screen.wait_until_sees(&row(&first), true);
    assert!(screen.sees(OPEN) && fake.state().starts == starts && !screen.sees("button:Dismiss"));
    // What is pressed while the folder is on its way takes nothing back: there is nothing else to go on with.
    screen.type_text("first").press("enter down");
    screen.wait_until_sees("folder:first", true);
    assert!(!screen.sees("picker") && !screen.sees(OPEN) && !screen.sees(TRUST));
    wait_for_file(&state.join(WINDOW), r#""is_closed":false"#);
    screen.check_keyboard();
    leave(screen, &state);
    assert!(open_last(&fake, &state).sees("folder:first"));
}

#[test]
fn close_project_asks_about_text_and_cancel_leaves_all_as_it_was() {
    let fake = Fake::with_files(&[("a", "a")]);
    let state = empty_folder("home");
    let mut screen = fake.open(&state);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("alt-shift-o down down down enter");
    assert!(screen.sees("question:Save the changes in a?"));
    screen.click("button:Cancel");
    assert!(screen.sees("folder:project") && screen.text() == "1a" && fake.state().starts == 1);
    assert!(!fs::read_to_string(state.join(WINDOW)).is_ok_and(|kept| kept.contains(r#""is_closed":true"#)));
    close_project(&mut screen);
    screen.click("button:Save");
    fake.work(&mut screen);
    screen.workspace = root(&mut screen);
    assert!(screen.sees(OPEN) && fake.read("a").unwrap() == "1a" && fake.state().starts == 1);
}

/// The list must not have a folder that the user took off it just before, while the disk still has to hear of that.
#[test]
fn home_lists_the_folders_once_the_disk_has_everything_about_the_last_one() {
    let [first, second, third] = copies(["first", "second", "third"]);
    let (_fake, mut screen, state) = open(&first, &[&second, &third]);
    let lock = fs::File::create(state.join(format!("{FOLDERS}.lock"))).unwrap();
    lock.lock().unwrap();
    screen.press("alt-shift-o");
    wait_at_once(&mut screen, &row(&second));
    screen.press("down down down down down").press(REMOVE).press("escape");
    close_project(&mut screen);
    thread::sleep(Duration::from_millis(50));
    screen.type_text("s").press("enter"); // Nothing is there to be chosen, and the window hears the user meanwhile.
    assert!(screen.sees(OPEN) && !screen.sees("news:No folder fits."));
    lock.unlock().unwrap();
    screen.press("backspace");
    [chosen(&first), row(&third)].iter().for_each(|row| wait_at_once(&mut screen, row)); // Each one answers by itself.
    assert!(!screen.sees(&row(&second)));
    screen.press("down enter");
    screen.wait_until_sees("folder:third", true);
    assert!(screen.sees(TRUST), "a folder that is new here asks, also from Home");
}

/// The other systems do not let anyone create such a folder.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_from_the_command_line_whose_name_cannot_be_used_leads_home() {
    let odd = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff");
    let odd = empty_folder("home").join(odd);
    fs::create_dir(&odd).unwrap();
    let mut screen = Screen::empty(Fake::with_files(&[]).connect(), &empty_folder("home"));
    screen.open_folder(&odd);
    screen.wait_until_sees(NOTHING_YET, true);
    assert!(screen.sees(&format!("notice:{}: a name that is not valid Unicode cannot be used", odd.display())));
}

/// Its folders go on answering behind the list of all commands, which gets the keys but not the clicks below it.
#[test]
#[cfg(unix)] // For the folder that answers late.
fn the_list_of_commands_opens_above_home() {
    let [first] = copies(["first"]);
    let slow = crate::folders::slow_link(&first);
    let answered = format!("chosen:first:{} · main", slow.display());
    let (_fake, mut screen, _) = start(&[&slow]);
    screen.wait_until_sees(OPEN, true);
    screen.press("ctrl-shift-p");
    screen.wait_until_sees(&answered, true);
    assert!(screen.press(REMOVE).sees(&answered));
    // In its own field, a folder is taken off only if there is nothing else to delete.
    screen.press("escape").type_text("fir").press("home delete");
    assert!(typed(&mut screen).as_deref() == Some("ir") && screen.sees(&answered));
    for (name, reason) in [
        ("New terminal", "No folder is open."),
        ("Close the tab", "No tab is open."),
        ("Copy path", "No file is in front."),
        ("Choose the tools…", "No file is in front whose tools can be chosen."),
        ("Stop", "Nothing is running."),
    ] {
        assert_eq!(crate::command_list::why_not(&mut screen, name), reason, "{name}");
    }
    screen.press("ctrl-shift-p").type_text("quit").click(&answered); // So few lines cover nothing.
    screen.wait_until_sees(TRUST, true);
}

#[test]
fn home_works_with_the_keyboard_alone_and_a_click_beside_the_list_changes_nothing() {
    let [first, second] = copies(["first", "second"]);
    let gone = first.with_file_name("gone");
    let (_fake, mut screen, state) = start(&[&first, &gone, &second]);
    let missing = format!("choice:gone:{} · not found", gone.display());
    [&chosen(&first), &missing, &row(&second)].iter().for_each(|row| screen.wait_until_sees(row, true));
    // Nothing closes the list, and its key does not open a second one over it.
    screen.press("escape alt-shift-o").type_text("g");
    assert_eq!(typed(&mut screen).unwrap(), "g");
    let beside = screen.cx.debug_bounds("picker").unwrap().bottom_right() + point(px(60.0), px(20.0));
    screen.cx.simulate_click(beside, Modifiers::none());
    screen.type_text("one").press("enter");
    assert_eq!(typed(&mut screen).unwrap(), "gone");
    assert!(screen.sees(&format!("notice:{} cannot be opened: it is not there any more", gone.display())));
    // To the button and back. Alt+Shift+O leads back too, and so does a button that goes away.
    screen.press("shift-tab shift-tab shift-tab").press_button();
    screen.cx.simulate_path_prompt_response(|_| None);
    screen.press("tab tab tab").type_text("!");
    assert_eq!(typed(&mut screen).unwrap(), "gone!");
    assert!(screen.sees("news:No folder fits."));
    screen.press("shift-tab alt-shift-o backspace");
    assert_eq!(typed(&mut screen).unwrap(), "gone");
    screen.press("tab").press_button(); // "Dismiss"
    screen.press("backspace backspace backspace backspace");
    assert!(!screen.sees("button:Dismiss") && typed(&mut screen).unwrap().is_empty());

    for folder in [&first, &gone, &second] {
        assert!(screen.sees("picker"), "{} is still listed", folder.display());
        screen.press("up up").press(REMOVE);
    }
    assert!(screen.sees(NOTHING_YET) && !screen.sees("picker"));
    screen.check_keyboard();
    wait_for_file(&state.join(FOLDERS), "[]");
}

/// A window whose tasks the test runs one at a time. Where two are ready, the scheduler draws lots with this seed.
fn start_slowly(fake: &Fake, state: &Path, seed: u64) -> (TestDispatcher, Screen) {
    let dispatcher = TestDispatcher::new(seed);
    let mut cx = TestAppContext::build(dispatcher.clone(), None);
    cx.update(ui::bind_keys);
    let (connect, state_dir) = (fake.connect(), state.to_path_buf());
    let window = cx.open_window(size(px(2000.0), px(600.0)), |window, cx| {
        let mut workspace = Workspace::new(connect, state_dir, window, cx);
        workspace.open_last_folder(window, cx);
        workspace
    });
    let workspace = window.root(&mut cx).unwrap();
    (dispatcher, Screen { cx: VisualTestContext::from_window(window.into(), &cx), workspace })
}

/// A window that has ended can keep its lock for a moment, in a program that another test starts just then. The next window would
/// take the folder for one that is still open.
fn wait_until_no_window_is_left(state: &Path) {
    let start = Instant::now();
    for window in fs::read_dir(state.join("windows")).unwrap().flatten() {
        let Ok(lock) = fs::File::open(window.path().join("lock")) else { continue };
        while lock.try_lock().is_err() {
            assert!(start.elapsed().as_secs() < 60, "a window is left");
            thread::sleep(Duration::from_millis(5));
        }
        lock.unlock().unwrap(); // Not by closing it, for the same reason.
    }
}

/// In some of these windows the time for the last folder is over before it has answered, as with one in a network that is slow.
fn open_slow(fake: &Fake, state: &Path, last: &Path) -> Screen {
    for seed in 0..1000 {
        wait_until_no_window_is_left(state);
        let (dispatcher, mut screen) = start_slowly(fake, state, seed);
        let hint = format!("hint:Opening {}…", last.display());
        dispatcher.scheduler().clock().advance(Duration::from_millis(300));
        while dispatcher.tick(false) {
            screen.cx.update(|window, cx| window.draw(cx).clear(cx));
            if screen.cx.debug_bounds("picker").is_some() && screen.cx.debug_bounds(hint.clone().leak()).is_some() {
                return screen;
            }
            if screen.cx.debug_bounds("folder:last").is_some() {
                break;
            }
        }
        leave(screen, state);
    }
    panic!("the last folder was never late");
}

/// Until the folder has answered, its line has the name of the link.
#[cfg(unix)]
#[test]
fn enter_on_home_waits_for_a_folder_that_has_not_answered_yet() {
    let [first] = copies(["first"]);
    let slow = crate::folders::slow_link(&first);
    let (fake, screen, state) = start(&[&slow]);
    screen.kill();
    let [waiting, answered] = [("link-29", ""), ("first", " · main")]
        .map(|(name, branch)| &*format!("chosen:{name}:{}{branch}", slow.display()).leak());
    for seed in 0..1000 {
        let (dispatcher, mut screen) = start_slowly(&fake, &state, seed);
        while screen.cx.debug_bounds(answered).is_none() {
            if screen.cx.debug_bounds(waiting).is_some() {
                screen.press("enter");
                return screen.wait_until_sees("folder:first", true);
            }
            if !dispatcher.tick(false) {
                thread::sleep(Duration::from_millis(1)); // Other threads are at work.
            }
            screen.cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        screen.kill();
    }
    panic!("the folder always answered at once");
}

#[test]
fn a_last_folder_that_answers_late_opens_only_if_nobody_has_begun_something_on_home() {
    let state = empty_folder("home");
    let (fake, [_, last]) = two_folders(&state);
    let mut screen = open_slow(&fake, &state, &last);
    screen.wait_until_sees("folder:last", true);
    assert!(!screen.sees("picker"));
    leave(screen, &state);

    for act in ["key", "click", "wheel", "escape", "click beside"] {
        let mut screen = open_slow(&fake, &state, &last);
        let starts = fake.state().starts;
        let inside = screen.cx.debug_bounds("picker").unwrap();
        match act {
            "key" => drop(screen.type_text("f")),
            "click" => screen.cx.simulate_click(inside.origin + point(px(20.0), px(15.0)), Modifiers::none()), // The field.
            // Right after these two, nothing else has happened that would have the window drawn again.
            "escape" => screen.cx.update(|window, cx| {
                window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
            }),
            "click beside" => screen.cx.update(|window, cx| {
                let event = MouseDownEvent { position: point(px(20.0), px(500.0)), ..Default::default() };
                window.dispatch_event(event.to_platform_input(), cx);
            }),
            _ => {
                let delta = ScrollDelta::Lines(point(0.0, -1.0));
                screen.cx.simulate_event(ScrollEvent { position: inside.center(), delta, ..Default::default() });
            }
        }
        assert!(screen.cx.debug_bounds(format!("hint:Opening {}…", last.display()).leak()).is_none(), "{act}");
        screen.wait(1000).type_text("irst");
        assert!(screen.sees(OPEN) && fake.state().starts == starts && !screen.sees("button:Dismiss"), "{act}");
        assert!(typed(&mut screen).unwrap().ends_with("irst"), "{act}");
    }
}

/// Presses a key, and draws the window before any other thread has answered.
fn press_at_once(screen: &mut Screen, key: &'static str) {
    screen.cx.update(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
        window.draw(cx).clear(cx);
    });
}

#[test]
fn home_says_which_folder_opens_until_it_does_or_another_one_is_chosen() {
    let [first] = copies(["first"]);
    let gone = first.with_file_name("gone");
    let (_fake, mut screen, _) = start(&[&first, &gone]);
    let missing = format!("choice:gone:{} · not found", gone.display());
    [&chosen(&first), &missing].iter().for_each(|row| screen.wait_until_sees(row, true));
    let hint = |folder: &Path| &*format!("hint:Opening {}…", folder.display()).leak();
    let is_shown = |screen: &mut Screen, hint: &'static str| screen.cx.debug_bounds(hint).is_some();
    press_at_once(&mut screen, "enter");
    assert!(is_shown(&mut screen, hint(&first)));
    press_at_once(&mut screen, "down"); // That is no other choice yet.
    assert!(is_shown(&mut screen, hint(&first)));
    press_at_once(&mut screen, "enter");
    assert!(is_shown(&mut screen, hint(&gone)) && !is_shown(&mut screen, hint(&first)));
    screen.cx.run_until_parked();
    assert!(screen.sees(&format!("notice:{} cannot be opened: it is not there any more", gone.display())));
    assert!(screen.sees(OPEN) && !screen.sees(hint(&gone)), "the first one is not wanted any more");

    press_at_once(&mut screen, "up");
    press_at_once(&mut screen, "enter");
    press_at_once(&mut screen, "x");
    assert!(is_shown(&mut screen, hint(&first)), "it still opens, so this is still said");
    screen.wait_until_sees("folder:first", true);
}

static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[test]
fn shift_enter_on_home_opens_a_new_window_and_this_one_stays_home() {
    let [first] = copies(["first"]);
    let (fake, mut screen, _) = start(&[&first]);
    screen.cx.update(|_, cx| {
        cx.set_global(NewWindow(|folder| {
            OPENED.lock().unwrap().push(folder.into());
            Ok(())
        }));
    });
    screen.wait_until_sees(&chosen(&first), true);
    screen.press("shift-enter");
    assert_eq!(*OPENED.lock().unwrap(), std::slice::from_ref(&first));
    assert!(screen.wait(6000).sees(OPEN) && fake.state().starts == 0);
    assert!(!screen.sees(&format!("hint:Opening {}…", first.display())));
}

/// Such as a second click on the icon. That window is not asked for anything, or it would come to the front, before this one.
#[test]
fn a_last_folder_that_another_window_has_is_not_opened_twice() {
    let state = empty_folder("home");
    let (fake, [_, last]) = two_folders(&state);
    let other = Screen::open(fake.connect(), &state, last.to_str().unwrap());
    let starts = fake.state().starts;
    let mut screen = open_last(&fake, &state);
    screen.wait_until_sees(&format!("chosen:last:{}", last.display()), true);
    assert!(screen.sees(OPEN) && fake.state().starts == starts && !screen.sees("button:Dismiss"));
    leave(other, &state);
    assert!(open_last(&fake, &state).sees("folder:last"));
}

/// A folder that was replaced by a link since it was opened. The list still has its old name.
#[cfg(unix)]
#[test]
fn a_link_to_a_folder_that_another_window_has_is_not_opened() {
    let [first] = copies(["first"]);
    let (fake, _other, state) = open(&first, &[]);
    let link = first.with_file_name("link");
    std::os::unix::fs::symlink(&first, &link).unwrap();
    fs::write(state.join(FOLDERS), serde_json::json!([{ "path": link }]).to_string()).unwrap();
    let starts = fake.state().starts;
    let mut screen = open_last(&fake, &state);
    screen.wait_until_sees(&format!("chosen:first:{} · main", link.display()), true);
    assert!(screen.sees(OPEN) && fake.state().starts == starts);
}

/// The folder of another window can be on a computer that does not answer, and the last one must open all the same. So only the name
/// counts that the other window has given. Here something else has taken the place of its folder since.
#[cfg(unix)]
#[test]
fn nobody_looks_at_the_folder_of_another_window_at_a_start() {
    let [first, second] = copies(["first", "second"]);
    let (fake, _other, state) = open(&first, &[]);
    fs::remove_dir_all(&first).unwrap();
    std::os::unix::fs::symlink(&second, &first).unwrap();
    fs::write(state.join(FOLDERS), serde_json::json!([{ "path": second }]).to_string()).unwrap();
    let mut screen = open_last(&fake, &state);
    screen.wait_until_sees("folder:second", true);
}

/// The file is locked here as by another window that closes its project and has not written that yet.
#[test]
fn a_folder_that_opens_while_another_window_writes_that_its_own_was_closed_counts() {
    let state = empty_folder("home");
    let (fake, [first, _]) = two_folders(&state);
    let lock = fs::File::create(state.join(format!("{WINDOW}.lock"))).unwrap();
    lock.lock().unwrap();
    let mut screen = Screen::open(fake.connect(), &state, first.to_str().unwrap());
    fake.work(&mut screen);
    wait_for_file(&state.join(FOLDERS), &format!(r#"[{{"path":{}"#, serde_json::json!(first))); // This comes just before.
    thread::sleep(Duration::from_millis(50));
    fs::write(state.join(WINDOW), r#"{"is_closed":true}"#).unwrap();
    lock.unlock().unwrap();
    wait_for_file(&state.join(WINDOW), r#""is_closed":false"#);
}

#[test]
fn in_the_least_window_many_notices_leave_room_for_the_button_the_field_and_a_folder() {
    let long = env::temp_dir().join("a-long-name/".repeat(12));
    let folders: Vec<_> = (0..6).map(|number| long.join(number.to_string())).collect();
    let (_fake, mut screen, _) = start(&folders.iter().collect::<Vec<_>>());
    let line = |folder: &Path| format!("chosen:{}:{} · not found", name(folder), folder.display());
    for (number, size) in [LEAST_SIZE, size(px(420.0), px(400.0))].repeat(3).into_iter().enumerate() {
        let folder = &folders[number];
        screen.cx.simulate_resize(size);
        screen.wait_until_sees(&line(folder), true);
        screen.press("enter");
        assert!(screen.sees(&format!("notice:{} cannot be opened: it is not there any more", folder.display())));
        let [button, list, row] = [OPEN.to_owned(), "picker".to_owned(), line(folder)]
            .map(|name| screen.cx.debug_bounds(name.leak()).unwrap());
        let notices = screen.cx.debug_bounds("notices").unwrap();
        assert!(button.top() >= px(0.0) && button.bottom() <= list.top(), "{button:?} {list:?}");
        assert!(row.top() >= list.top() + px(22.0) && row.bottom() <= list.bottom(), "{row:?} {list:?}");
        assert!(list.bottom() <= notices.top(), "{list:?} {notices:?}");
        assert!(notices.size.height >= px(30.0) && notices.bottom() <= size.height - px(28.0), "{notices:?}");
        screen.press("down");
    }
}

#[test]
fn a_hundred_folders_scroll_and_the_least_window_has_room_for_the_chosen_one() {
    let folders: Vec<_> = (100..200).map(|number| env::temp_dir().join("nowhere").join(number.to_string())).collect();
    let (_fake, mut screen, _) = start(&folders.iter().collect::<Vec<_>>());
    let line = |folder: &Path| format!("chosen:{}:{} · not found", name(folder), folder.display());
    screen.wait_until_sees(&line(&folders[0]), true);
    screen.cx.simulate_resize(size(px(1000.0), px(1000.0)));
    screen.press("backspace");
    let list = screen.cx.debug_bounds("picker").unwrap();
    assert!(list.bottom() > px(900.0), "the list has the room that there is: {list:?}");
    for size in [size(px(1000.0), px(600.0)), LEAST_SIZE] {
        screen.cx.simulate_resize(size);
        screen.press("backspace"); // It has the window drawn again.
        let inside = |screen: &mut Screen, name: &str| {
            let found = screen.cx.debug_bounds(name.to_owned().leak()).unwrap_or_else(|| panic!("{name} is missing"));
            let list = screen.cx.debug_bounds("picker").unwrap();
            assert!(found.right() <= size.width && found.bottom() <= size.height - px(28.0), "{name}: {found:?}");
            assert!(name == OPEN || list.top() <= found.top() && found.bottom() <= list.bottom(), "{found:?} {list:?}");
        };
        inside(&mut screen, OPEN);
        screen.press(&["up"; 99].join(" "));
        inside(&mut screen, &line(&folders[0]));
        screen.press(&["down"; 99].join(" "));
        screen.wait_until_sees(&line(&folders[99]), true);
        inside(&mut screen, &line(&folders[99]));
        screen.wait_until_sees(&line(&folders[98]).replace("chosen:", "choice:"), true);
        inside(&mut screen, &line(&folders[98]).replace("chosen:", "choice:")); // So it can be seen that there are more.
    }
}

#[test]
fn the_chosen_folder_stays_in_sight_when_the_window_gets_lower() {
    let folders: Vec<_> = (0..30).map(|number| PathBuf::from(format!("/nowhere/{number}"))).collect();
    let (_fake, mut screen, _) = start(&folders.iter().collect::<Vec<_>>());
    screen.wait_until_sees("chosen:0:/nowhere/0 · not found", true);
    screen.press(&["down"; 9].join(" "));
    screen.cx.simulate_resize(LEAST_SIZE);
    screen.cx.update(|window, cx| window.draw(cx).clear(cx));
    let [row, list] = ["chosen:9:/nowhere/9 · not found", "picker"].map(|name| screen.cx.debug_bounds(name).unwrap());
    assert!(list.top() <= row.top() && row.bottom() <= list.bottom(), "{row:?} {list:?}");
    // The mouse can still scroll away from it.
    let delta = ScrollDelta::Lines(point(0.0, 100.0));
    screen.cx.simulate_event(ScrollEvent { position: row.center(), delta, ..Default::default() });
    screen.cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(screen.cx.debug_bounds("choice:0:/nowhere/0 · not found").is_some_and(|row| row.top() >= list.top()));
}

#[test]
fn a_notice_comes_into_view_when_its_button_gets_the_keyboard() {
    let mut folders: Vec<_> = (0..4).map(|number| PathBuf::from(format!("/nowhere/{number}"))).collect();
    folders.push(PathBuf::from("/nowhere").join("a-long-name/".repeat(20)));
    let (_fake, mut screen, _) = start(&folders.iter().collect::<Vec<_>>());
    for folder in &folders {
        screen.wait_until_sees(&format!("chosen:{}:{} · not found", name(folder), folder.display()), true);
        screen.press("enter down");
    }
    screen.cx.simulate_resize(LEAST_SIZE);
    let notice = |folder: &Path| format!("notice:{} cannot be opened: it is not there any more", folder.display());
    let bounds = |screen: &mut Screen, name: String| screen.cx.debug_bounds(name.leak()).unwrap();
    for folder in &folders[..4] {
        screen.press("tab");
        let [line, room] = [notice(folder), "notices".into()].map(|name| bounds(&mut screen, name));
        assert!(room.top() <= line.top() && line.bottom() <= room.bottom(), "{line:?} {room:?}");
    }
    // This one is higher than the room. It is seen from its start, and its button too, which is the last of this name.
    screen.press("tab");
    let [line, button, room] =
        [notice(&folders[4]), "button:Dismiss".into(), "notices".into()].map(|name| bounds(&mut screen, name));
    assert!(line.size.height > room.size.height && line.top() == room.top(), "{line:?} {room:?}");
    assert!(room.top() <= button.top() && button.bottom() <= room.bottom(), "{button:?} {room:?}");
    // The mouse can still scroll to another one.
    let delta = ScrollDelta::Lines(point(0.0, 100.0));
    screen.cx.simulate_event(ScrollEvent { position: room.center(), delta, ..Default::default() });
    assert_eq!(bounds(&mut screen, notice(&folders[0])).top(), room.top());
    screen.press_button();
    assert!(!screen.sees(&notice(&folders[4])));
}

#[test]
fn a_notice_with_the_keyboard_stays_in_view_when_the_window_gets_lower() {
    let folders: Vec<_> = (0..4).map(|number| PathBuf::from(format!("/nowhere/{number}"))).collect();
    let (_fake, mut screen, _) = start(&folders.iter().collect::<Vec<_>>());
    for folder in &folders {
        screen.wait_until_sees(&format!("chosen:{}:{} · not found", name(folder), folder.display()), true);
        screen.press("enter down");
    }
    screen.press("tab tab tab tab");
    screen.cx.simulate_resize(LEAST_SIZE);
    screen.cx.update(|window, cx| window.draw(cx).clear(cx));
    let last = "notice:/nowhere/3 cannot be opened: it is not there any more";
    let [line, room] = [last, "notices"].map(|name| screen.cx.debug_bounds(name).unwrap());
    assert!(room.top() <= line.top() && line.bottom() <= room.bottom(), "{line:?} {room:?}");
}

/// A second window takes it from the disk.
#[test]
fn home_keeps_the_size_of_the_letters_before_it_closes() {
    let (_fake, mut screen, state) = start(&[]);
    screen.press("alt->");
    let start = Instant::now();
    while !fs::read_to_string(state.join(WINDOW)).unwrap().contains(r#""text_size":14"#) {
        assert!(start.elapsed().as_secs() < 60, "the size was never kept");
        screen.wait(2000); // While the disk is busy with the last write, the window leaves one out.
        thread::sleep(Duration::from_millis(5));
    }
}
