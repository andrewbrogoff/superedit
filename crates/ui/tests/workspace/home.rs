//! Home, which a window without a folder shows, and "Close project", which leads there.

use crate::fake::Fake;
use crate::folders::{FOLDERS, REMOVE, TRUST, copies, name, open, root, row, wait_at_once};
use crate::place::{drag, open_last, two_folders};
use crate::screen::{Screen, empty_folder};
use crate::state_files::{leave, wait_for_file};
use gpui::{Modifiers, TestAppContext, TestDispatcher, VisualTestContext, point, px, size};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, thread};
use ui::{LEAST_SIZE, Workspace};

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
    screen.type_text("1").press("alt-shift-o down enter");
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
    screen.press("down down down").press(REMOVE).press("escape");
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
    screen.press("shift-tab").press_button();
    screen.cx.simulate_path_prompt_response(|_| None);
    screen.press("tab").type_text("!");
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

/// Where two things are ready, the scheduler of the tests draws lots. So in some of these windows the time for the last folder is over
/// before it has answered, as with one in a network that is slow.
fn open_slow(fake: &Fake, state: &Path, last: &Path) -> Screen {
    for seed in 0..1000 {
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
        let mut screen = Screen { cx: VisualTestContext::from_window(window.into(), &cx), workspace };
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

#[test]
fn a_last_folder_that_answers_late_opens_only_if_nobody_has_begun_something_on_home() {
    let state = empty_folder("home");
    let (fake, [_, last]) = two_folders(&state);
    let mut screen = open_slow(&fake, &state, &last);
    screen.wait_until_sees("folder:last", true);
    assert!(!screen.sees("picker"));
    leave(screen, &state);

    let mut screen = open_slow(&fake, &state, &last);
    let starts = fake.state().starts;
    screen.type_text("f");
    screen.wait_until_sees(&format!("hint:Opening {}…", last.display()), false);
    screen.wait(1000).type_text("irst");
    assert!(screen.sees(OPEN) && fake.state().starts == starts && !screen.sees("button:Dismiss"));
    assert_eq!(typed(&mut screen).unwrap(), "first");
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
