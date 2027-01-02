//! What a window finds again that the one before it has left: the folder, the tabs, the panels and its own size and place.

use crate::fake::{FOLDER, Fake, LARGE, NOT_TEXT, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::{has_marked, leave, marks, wait_for_file, wait_until_unmarked};
use gpui::{
    Bounds, DEFAULT_WINDOW_SIZE, DisplayId, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent, Size,
    WindowBounds, point, px, size,
};
use proptest::prelude::*;
use protocol::Request::{Move, ReadFile};
use protocol::ToBackend;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{Duration, Instant};
use std::{mem, thread};
use ui::{Monitor, was_moved, window_options};

const FOLDERS: &str = "folders.json";
const WINDOW: &str = "window.json";
const CRASHED: &str = "notice:The last time, superedit ended while it opened this folder. A tab may be the reason, so all of them \
                       are closed. ";

/// Files of a hundred lines, each with its own name in all of them.
fn files() -> Fake {
    let text = |name: &str| (1..=100).map(|line| format!("😀 {name} {line}\n")).collect::<String>();
    let texts = ["a", "b", "c", "sub/a"].map(|name| (name, text(name)));
    Fake::with_files(&texts.each_ref().map(|(name, text)| (*name, text.as_str())))
}

/// Opens files in this order through the tree.
fn open(fake: &Fake, names: &[&str], state_dir: &Path) -> Screen {
    let mut screen = fake.open(state_dir);
    fake.bring_back(&mut screen);
    for name in names {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
    }
    screen
}

/// The names of the files in the tabs.
fn tabs(screen: &Screen) -> Vec<String> {
    screen.texts().iter().map(|text| text.split(' ').nth(1).unwrap_or(text).to_owned()).collect()
}

fn scroll(screen: &mut Screen, lines: f32) {
    let position = screen.cx.debug_bounds("text").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-22.0 * lines)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
}

/// The line on top of the text, starting at zero. This puts the caret there.
fn top_line(screen: &mut Screen) -> usize {
    let place = screen.cx.debug_bounds("text").unwrap().origin + point(px(200.0), px(12.0));
    screen.cx.simulate_click(place, Modifiers::none());
    screen.text()[..screen.caret()].matches('\n').count()
}

pub fn drag(screen: &mut Screen, edge: &str, x: f32, y: f32) {
    let Some(start) = screen.place(edge) else { return };
    screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    for by in [0.5, 1.0] {
        screen.cx.simulate_mouse_move(start + point(px(x * by), px(y * by)), MouseButton::Left, Modifiers::none());
    }
    screen.cx.simulate_mouse_up(start + point(px(x), px(y)), MouseButton::Left, Modifiers::none());
}

/// Everything that has to be the same in the next window, except for how far the texts are scrolled.
fn found(screen: &mut Screen) -> impl PartialEq + std::fmt::Debug + use<> {
    let carets: Vec<_> = screen.cx.read(|cx| {
        let editors = screen.workspace.read(cx).editors().iter();
        editors.map(|editor| editor.read(cx).buffer().selections()[0].head).collect()
    });
    let front = (!carets.is_empty()).then(|| screen.text());
    let panels = ["panel", "button:Commit", "lower panel", "button:Step into"].map(|name| screen.cx.debug_bounds(name));
    (tabs(screen), carets, front, panels)
}

#[derive(Clone, Debug)]
enum Step {
    Keys(&'static str),
    Open(&'static str),
    Side(f32),
    Below(f32),
}

fn step() -> impl Strategy<Value = Step> {
    let keys = ["alt-1", "alt-0", "alt-5", "alt-6", "ctrl-tab", "ctrl-f4", "down down end", "right", "ctrl-end", "up"];
    prop_oneof![
        4 => prop::sample::select(keys.to_vec()).prop_map(Step::Keys),
        3 => prop::sample::select(vec!["a", "b", "c", "sub/a"]).prop_map(Step::Open),
        1 => (-60.0..200.0_f32).prop_map(Step::Side),
        1 => (-200.0..60.0_f32).prop_map(Step::Below),
    ]
}

#[test]
fn whatever_the_user_did_the_next_window_looks_the_same() {
    proptest!(ProptestConfig { cases: 30, failure_persistence: None, ..ProptestConfig::default() }, |(steps in prop::collection::vec(step(), 1..14))| {
        let state_dir = empty_folder("place");
        let fake = files();
        let mut screen = open(&fake, &[], &state_dir);
        for step in &steps {
            match step {
                Step::Keys(keys) => _ = screen.press(keys),
                Step::Open(name) => _ = screen.press("ctrl-e").type_text(name).press("enter"),
                Step::Side(by) => drag(&mut screen, "edge of the panel", *by, 0.0),
                Step::Below(by) => drag(&mut screen, "edge of the lower panel", 0.0, *by),
            }
            fake.work(&mut screen);
        }
        let before = found(&mut screen);
        leave(screen, &state_dir);
        let mut screen = fake.open(&state_dir);
        prop_assert_eq!(found(&mut screen), before);
        screen.check_keyboard();
    });
}

#[test]
fn a_text_is_scrolled_as_before_also_without_its_caret_in_view() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a", "b"], &state_dir);
    for (tab, lines) in [("tab:a", 40.0), ("tab:b", 30.0)] {
        screen.click(tab).press("down right");
        scroll(&mut screen, lines);
    }
    let caret = screen.caret();
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    assert_eq!(screen.caret(), caret);
    assert_eq!(top_line(&mut screen), 30);
    screen.click("tab:a");
    assert_eq!(screen.caret(), caret);
    assert_eq!(top_line(&mut screen), 40);
}

#[test]
fn a_line_is_scrolled_sideways_as_before() {
    let state_dir = empty_folder("place");
    let fake = Fake::with_files(&[("a", &"long ".repeat(1000))]);
    let mut screen = open(&fake, &["a"], &state_dir);
    screen.press("end");
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    top_line(&mut screen);
    assert!(screen.caret() > 4000, "{}", screen.caret());
}

/// A crash, a power cut or the end of the session leaves no time to write.
#[test]
fn what_is_older_than_two_seconds_survives_a_crash() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a", "b"], &state_dir);
    screen.click("tab:a");
    wait_for_writes(&mut screen, &state_dir);
    screen.wait(2000);
    wait_for_file(&state_dir.join(FOLDERS), &format!("\"front\":{}", serde_json::to_string(&path("a")).unwrap()));
    wait_until_unmarked(&state_dir); // This process goes on, so the next window could not tell.
    mem::forget(screen);
    let screen = fake.open(&state_dir);
    assert_eq!((tabs(&screen), screen.text().contains("a 1")), (vec!["a".into(), "b".into()], true));
}

#[test]
fn unsaved_texts_come_first_and_then_the_tabs_in_their_order() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a", "b", "c"], &state_dir);
    screen.click("tab:b").press("down").type_text("typed");
    screen.press("alt-insert").type_text("😀 new").click("tab:b");
    let caret = screen.caret();
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    assert_eq!(tabs(&screen), ["new", "a", "b", "c"]);
    assert!(screen.sees("front:b") && screen.sees("●:b") && screen.text().contains("\ntyped"));
    assert_eq!(screen.caret(), caret);
}

#[test]
fn a_file_that_is_gone_or_no_text_is_left_out_without_a_word_and_a_large_one_comes_back() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b", "c"], &state_dir), &state_dir);
    fake.write("a", Some(&LARGE.repeat(2)));
    fake.write("b", Some(NOT_TEXT));
    fake.write("c", None);
    let mut screen = fake.open(&state_dir);
    assert_eq!(screen.texts(), [LARGE]);
    assert!(!screen.sees("button:Dismiss"));
    assert!(!screen.press("ctrl-e").sees("chosen:c:"));
}

#[test]
fn in_a_file_that_got_shorter_the_caret_is_at_the_end() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a"], &state_dir);
    screen.press("ctrl-end");
    leave(screen, &state_dir);
    fake.write("a", Some("one\ntwo"));
    let mut screen = fake.open(&state_dir);
    assert_eq!(screen.caret(), 7);
    assert_eq!(top_line(&mut screen), 0);
}

/// Then nothing is in front that the next window could open. What the user types must still go somewhere.
#[test]
fn if_a_new_empty_tab_was_in_front_the_first_file_gets_the_keyboard() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a", "b"], &state_dir);
    screen.press("alt-insert");
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    screen.type_text("typed");
    assert!(screen.sees("front:a") && screen.text().starts_with("typed"));
    // But an unsaved text keeps it.
    screen.press("ctrl-s").press("alt-insert").type_text("new").press("alt-insert");
    fake.work(&mut screen);
    leave(screen, &state_dir);
    assert_eq!(fake.open(&state_dir).type_text("!").text(), "!new");
}

/// Nobody can read what was opened last in a new window without a tab. The box for files knows it.
#[test]
fn the_tabs_are_the_recent_files() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a", "b", "c"], &state_dir);
    screen.click("tab:b");
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    screen.press("ctrl-e");
    assert!(screen.sees("chosen:a:"));
    screen.press("enter");
    assert!(screen.sees("front:a"));
}

/// Clicks a button whose choice is written after all that waits to be written now, and waits for that.
fn wait_for_writes(screen: &mut Screen, state_dir: &Path) {
    let theme = state_dir.join("theme.json");
    let _ = fs::remove_file(&theme);
    let button = ["button:Theme: Slate", "button:Theme: Paper", "button:Theme: Dusk"]
        .into_iter()
        .find(|name| screen.sees(name))
        .unwrap();
    screen.click(button);
    wait_for_file(&theme, "");
}

/// Opens the folder, and lets the program die before anything has come back. This process goes on, so its lock goes with the file.
fn crash_while_opening(fake: &Fake, state_dir: &Path) {
    let mut screen = Screen::open(fake.connect(), state_dir, FOLDER);
    wait_for_writes(&mut screen, state_dir);
    let [mark] = &marks(state_dir)[..] else { panic!("there is one folder") };
    let content = "opening";
    assert_eq!(fs::metadata(mark).unwrap().len(), content.len() as u64);
    fs::remove_file(mark).unwrap();
    fs::write(mark, content).unwrap();
    mem::forget(screen);
}

#[test]
fn a_folder_that_cannot_be_marked_still_opens_with_a_warning() {
    let state = empty_folder("cannot mark");
    let marks = state.join("opening");
    fs::write(&marks, "").unwrap();
    let error = fs::create_dir_all(&marks).unwrap_err();
    opens_with_warning(&state, error);
}

#[test]
fn a_mark_that_cannot_be_read_is_not_an_absent_mark() {
    let state = empty_folder("cannot read second mark");
    let second = state.join("opening").join(format!("{:016x}.1", protocol::Stamp::of(FOLDER.as_bytes())));
    fs::create_dir_all(&second).unwrap();
    opens_with_warning(&state, fs::File::options().write(true).open(second).unwrap_err());
}

fn opens_with_warning(state: &Path, error: std::io::Error) {
    let fake = files();
    let mut screen = fake.open(state);
    let message =
        format!("notice:The next start will not know what is open now, because it could not be kept: {error}");
    screen.wait_until_sees(&message, true);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    assert!(screen.sees("front:a"));
}

#[test]
fn after_a_start_that_crashed_the_tabs_stay_closed_and_the_window_says_so() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    crash_while_opening(&fake, &state_dir);
    crash_while_opening(&fake, &state_dir);
    let key = if cfg!(target_os = "macos") { "Cmd+Shift+O" } else { "Ctrl+Shift+N" };
    let message = format!("{CRASHED}{key} lists them.");
    let mut screen = fake.open(&state_dir);
    assert!(screen.texts().is_empty() && screen.sees(&message));
    screen.press("ctrl-e").press("enter");
    fake.work(&mut screen);
    assert_eq!(tabs(&screen), ["b"]);
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    assert!(tabs(&screen) == ["b"] && !screen.sees(&message), "that start went well");
}

/// The first one has not said yet that all went well.
#[test]
fn a_second_window_that_opens_the_folder_meanwhile_is_no_crash() {
    let state_dir = empty_folder("place");
    let (fake, other) = (files(), files());
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let first = fake.open(&state_dir);
    let mut second = other.open(&state_dir);
    assert!(tabs(&second) == ["a", "b"] && !second.sees("button:Dismiss"));
    for screen in [first, second] {
        assert_eq!(tabs(&screen), ["a", "b"]);
        screen.kill();
    }
    wait_until_unmarked(&state_dir);
    assert_eq!(tabs(&fake.open(&state_dir)), ["a", "b"]);
}

/// The first window finishes while the second one is still waiting for its tabs.
#[test]
fn a_crash_of_the_second_window_leaves_the_tabs_closed_once() {
    let state_dir = empty_folder("place");
    let (fake, other) = (files(), files());
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let mut first = fake.open(&state_dir);
    wait_for_writes(&mut first, &state_dir);
    let [first_mark] = &marks(&state_dir)[..] else { panic!("one window is opening the folder") };
    let mut second = Screen::open(other.connect(), &state_dir, FOLDER);
    wait_for_writes(&mut second, &state_dir);
    let second_mark = marks(&state_dir).into_iter().find(|mark| mark != first_mark).expect("a mark of its own");
    first.wait(2000);
    wait_for_writes(&mut first, &state_dir);
    assert_eq!(fs::metadata(first_mark).unwrap().len(), 0);
    assert!(fs::metadata(&second_mark).unwrap().len() > 0);
    let mark = fs::File::options().write(true).open(&second_mark).unwrap();
    assert!(matches!(mark.try_lock(), Err(fs::TryLockError::WouldBlock)));

    // A crash releases the lock but leaves the word behind.
    leave(second, &state_dir);
    fs::write(second_mark, "opening").unwrap();
    let mut next = other.open(&state_dir);
    assert!(next.texts().is_empty() && next.sees("button:Dismiss"));
    next.press("ctrl-e").press("enter");
    other.work(&mut next);
    leave(next, &state_dir);
    assert_eq!(tabs(&other.open(&state_dir)), ["b"]);
}

/// Nothing is open that could take the keyboard.
#[test]
fn a_window_without_tabs_and_panels_still_hears_the_keys() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &[], &state_dir);
    screen.press("alt-1");
    assert!(!screen.sees("panel"));
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    screen.check_keyboard();
    assert!(!screen.sees("panel") && screen.press("alt-1").sees("panel"));
}

#[test]
fn the_keys_work_when_only_the_list_of_changes_comes_back() {
    let fake = Fake::with_files(&[("a", "")]);
    let state_dir = empty_folder("place");
    let mut screen = fake.open(&state_dir);
    screen.press("alt-0");
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    screen.check_keyboard();
    assert!(screen.sees("panel") && screen.press("ctrl-e").sees("picker"));
}

#[test]
fn the_tests_panel_comes_back_without_running_anything() {
    let state_dir = empty_folder("place");
    let fake = Fake::with_files(&[("Cargo.toml", "")]);
    let mut screen = open(&fake, &[], &state_dir);
    screen.press("alt-4");
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    assert!(screen.sees("lower title:Tests") && screen.sees("button:Run all tests"));
    assert!(fake.debugging().is_empty() && fake.terminals().is_empty());

    screen.press("alt-7");
    assert_eq!(fake.terminals().len(), 1);
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    assert!(!screen.sees("lower panel"));
    assert_eq!(fake.terminals().len(), 1, "reopening the folder must not start another shell");
}

#[test]
fn a_panel_of_a_newer_version_costs_nothing_else() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let file = state_dir.join(FOLDERS);
    let text = fs::read_to_string(&file).unwrap();
    let newer = text.replace("\"Files\"", "\"Tests\"").replace("\"Hidden\"", "\"Coverage\"");
    assert!(newer.contains("Tests") && newer.contains("Coverage"));
    fs::write(&file, newer).unwrap();
    let mut screen = fake.open(&state_dir);
    assert!(tabs(&screen) == ["a", "b"] && screen.sees("panel") && !screen.sees("lower panel"));
}

/// There was no tab that could be the reason.
#[test]
fn after_a_crash_without_tabs_there_is_nothing_to_say() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &[], &state_dir), &state_dir);
    crash_while_opening(&fake, &state_dir);
    assert!(!fake.open(&state_dir).sees("button:Dismiss"));
}

/// Opens the folder while something else that has to be written waits for another window, so that no tab comes back before that ends.
fn open_behind_another_write(fake: &Fake, state_dir: &Path) -> (Screen, fs::File) {
    let mut screen = Screen::empty(fake.connect(), state_dir);
    let other_window = fs::File::create(state_dir.join("theme.json.lock")).unwrap();
    other_window.lock().unwrap();
    screen.click("button:Theme: Slate");
    let workspace = screen.workspace.clone();
    screen
        .cx
        .update(|window, cx| workspace.update(cx, |workspace, cx| workspace.open_folder(FOLDER.as_ref(), window, cx)));
    fake.work(&mut screen);
    (screen, other_window)
}

#[test]
fn a_new_empty_mark_is_not_yet_a_finished_write() {
    let state_dir = empty_folder("place");
    let fake = files();
    let (screen, other_window) = open_behind_another_write(&fake, &state_dir);
    assert!(!has_marked(&screen, &state_dir));
    let opening = state_dir.join("opening");
    fs::create_dir(&opening).unwrap();
    assert!(!has_marked(&screen, &state_dir));
    fs::File::create(opening.join(format!("{:016x}", protocol::Stamp::of(FOLDER.as_bytes())))).unwrap();
    assert!(!has_marked(&screen, &state_dir));
    other_window.unlock().unwrap();
    leave(screen, &state_dir);
    assert!(state_dir.join(FOLDERS).is_file());
}

/// Otherwise a tab could crash the program before anybody knows of it.
#[test]
fn no_tab_comes_back_before_the_disk_knows_of_it() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let (mut screen, other_window) = open_behind_another_write(&fake, &state_dir);
    assert!(screen.sees("tree:a") && screen.texts().is_empty());
    // Not from a second backend either.
    fake.end(&mut screen);
    fake.work(&mut screen);
    assert!(fake.state().starts > 1 && screen.texts().is_empty());
    other_window.unlock().unwrap();
    fake.bring_back(&mut screen);
    assert!(screen.sees("front:b"));
    assert_eq!(tabs(&screen), ["a", "b"]);
}

#[test]
fn a_window_that_closes_before_the_tabs_are_back_does_not_forget_them() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    wait_for_writes(&mut screen, &state_dir);
    screen.wait(4000);
    wait_for_writes(&mut screen, &state_dir);
    assert!(marks(&state_dir).iter().all(|mark| fs::metadata(mark).unwrap().len() > 0), "this start can still fail");
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    assert!(tabs(&screen) == ["a", "b"] && !screen.sees("button:Dismiss"));
}

/// Opened by mistake, and closed again at once.
#[test]
fn the_tab_that_was_in_front_still_is_after_a_window_that_closed_before_it_was_back() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    wait_for_writes(&mut screen, &state_dir);
    leave(screen, &state_dir);
    assert!(fake.open(&state_dir).type_text("typed").sees("●:b"));
}

/// The unsaved text is there at once, but nobody has chosen it.
#[test]
fn the_tab_that_was_in_front_still_is_after_a_short_look_at_an_unsaved_text() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a", "b"], &state_dir);
    screen.click("tab:a").type_text("typed").click("tab:b");
    leave(screen, &state_dir);
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    assert!(screen.sees("front:a") && !screen.sees("tab:b"));
    leave(screen, &state_dir);
    assert!(fake.open(&state_dir).sees("front:b"));
}

#[test]
fn a_tab_that_comes_late_does_not_take_the_keyboard() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    screen.press("shift-escape alt-insert").type_text("mine");
    fake.bring_back(&mut screen);
    screen.type_text("!").shows("mine!");
    assert_eq!(tabs(&screen), ["mine!", "a", "b"]);
}

/// The answer to the click comes after the caret was moved. The tab that comes back must not move it again.
#[test]
fn a_file_that_the_user_opens_first_stays_as_it_is() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a"], &state_dir);
    screen.press("ctrl-end");
    leave(screen, &state_dir);
    let (mut screen, other_window) = open_behind_another_write(&fake, &state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.press("down");
    let caret = screen.caret();
    other_window.unlock().unwrap();
    fake.bring_back(&mut screen);
    assert_eq!((tabs(&screen), screen.caret()), (vec!["a".into()], caret));
}

#[test]
fn a_tab_that_the_user_has_closed_meanwhile_does_not_come_back() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let (mut screen, other_window) = open_behind_another_write(&fake, &state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    assert!(tabs(&screen) == ["a"]);
    screen.press("ctrl-f4");
    other_window.unlock().unwrap();
    fake.bring_back(&mut screen);
    assert_eq!(tabs(&screen), ["b"]);
}

#[test]
fn a_tab_that_comes_late_leaves_a_new_document_alone_that_was_saved_there() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let (mut screen, other_window) = open_behind_another_write(&fake, &state_dir);
    screen.press("shift-escape alt-insert").type_text("abcd").press("ctrl-s");
    let place = path("a");
    screen.cx.simulate_new_path_selection(move |_| Some(place.into()));
    fake.work(&mut screen);
    other_window.unlock().unwrap();
    fake.bring_back(&mut screen);
    screen.type_text("e").shows("abcde");
}

#[test]
fn a_tab_comes_back_under_the_name_that_its_file_got_meanwhile() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b", "c"], &state_dir), &state_dir);
    let (mut screen, other_window) = open_behind_another_write(&fake, &state_dir);
    screen.click("tree:b").press("shift-f6").type_text("new").press("enter");
    fake.work(&mut screen);
    other_window.unlock().unwrap();
    fake.bring_back(&mut screen);
    assert!(["tab:a", "tab:new", "tab:c"].iter().all(|tab| screen.sees(tab)) && !screen.sees("tab:b"));
    assert_eq!(tabs(&screen), ["a", "b", "c"], "the texts are the same, in the same order");
}

/// Starts a window and stops while it waits for the text of its only tab. Returns how often that text was asked for.
fn open_until_asked(fake: &Fake, name: &str, state_dir: &Path) -> (Screen, impl Fn(&Fake) -> usize + use<>) {
    let (screen, other_window) = open_behind_another_write(fake, state_dir);
    other_window.unlock().unwrap();
    let read = ReadFile { path: path(name) };
    let asked = move |fake: &Fake| {
        fake.take_messages();
        let state = fake.state();
        state
            .received
            .iter()
            .filter(|message| matches!(message, ToBackend::Request { body, .. } if *body == read))
            .count()
    };
    let (before, start) = (asked(fake), Instant::now());
    while asked(fake) == before {
        assert!(start.elapsed().as_secs() < 60, "nobody asked for the tab");
        thread::sleep(Duration::from_millis(1));
        screen.cx.run_until_parked();
    }
    (screen, asked)
}

#[test]
fn naming_a_folder_checks_even_a_tab_that_is_coming_back() {
    let state_dir = empty_folder("place");
    let fake = Fake::with_files(&[("sub/a", "text")]);
    leave(open(&fake, &["sub", "a"], &state_dir), &state_dir);
    let (mut screen, _) = open_until_asked(&fake, "sub/a", &state_dir);
    screen.click("tree:sub").press("shift-f6").type_text("c").press("enter");
    fake.take_messages();
    let state = fake.state();
    let is_checked = |message: &ToBackend| matches!(message, ToBackend::Request { body: Move { open, .. }, .. } if *open == [path("sub/a")]);
    assert!(state.received.iter().any(is_checked));
}

/// Of a tab that cannot come back nobody hears. But now the user has asked for it.
#[test]
fn a_file_that_is_read_already_is_not_asked_for_again_when_the_user_opens_it() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a"], &state_dir), &state_dir);
    let (mut screen, asked) = open_until_asked(&fake, "a", &state_dir);
    let before = asked(&fake);
    screen.double_click("tree:a");
    assert_eq!(asked(&fake), before);
    fake.write("a", None);
    fake.work(&mut screen);
    assert!(screen.sees(&format!("notice:{0} cannot be opened: {0}: no such file", path("a"))));
}

/// Without a click, because that would give the keyboard to the text.
#[test]
fn if_the_file_in_front_is_gone_the_next_tab_gets_the_keyboard() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b", "c"], &state_dir), &state_dir);
    fake.write("c", None);
    let mut screen = fake.open(&state_dir);
    screen.type_text("typed");
    assert!(screen.sees("front:a") && screen.text().starts_with("typed"));
    // But the text that nobody has saved is there already, and then it keeps the keyboard.
    screen.press("ctrl-s").click("tab:b").press("alt-insert").type_text("new").click("tab:b");
    fake.work(&mut screen);
    leave(screen, &state_dir);
    fake.write("b", None);
    let mut screen = fake.open(&state_dir);
    assert_eq!(screen.type_text("!").text(), "!new");
}

/// The question takes the keyboard, and the window waits for no file any more.
#[test]
fn a_question_about_the_folder_leaves_the_front_tab_as_it_was() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b", "c"], &state_dir), &state_dir);
    fs::remove_file(state_dir.join("trusted-folders.json")).unwrap();
    let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    assert!(screen.sees("button:Trust"));
    fake.bring_back(&mut screen);
    assert!(screen.sees("front:c") && tabs(&screen) == ["a", "b", "c"]);
    leave(screen, &state_dir);
    assert!(fake.open(&state_dir).sees("front:c"));
}

/// The colours come from another thread, and a text that ends the program there would do that at each start.
#[test]
fn a_tab_is_not_back_before_it_has_its_colours() {
    let state_dir = empty_folder("place");
    let fake = Fake::with_files(&[("a.rs", "fn main() {}")]);
    leave(open(&fake, &["a.rs"], &state_dir), &state_dir);
    let screen = Screen::open(fake.connect(), &state_dir, FOLDER);
    let start = Instant::now();
    while screen.texts().is_empty() {
        assert!(start.elapsed().as_secs() < 60, "the tab never came");
        // One step at a time, so that nothing else happens after the tab is there.
        if !screen.cx.executor().tick() {
            let _ = fake.take_messages() | fake.do_file_work() | fake.tell(true);
            thread::sleep(Duration::from_millis(1));
        }
    }
    let is_back = |screen: &Screen| screen.cx.read(|cx| screen.workspace.read(cx).is_back(cx));
    assert!(!is_back(&screen));
    screen.cx.run_until_parked();
    assert!(is_back(&screen));
}

/// The first backend ends before it has read them, and there is no other one for a while.
#[test]
fn if_the_backend_ends_the_tabs_come_from_the_next_one_and_are_not_forgotten() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b", "c"], &state_dir), &state_dir);
    let end_while_opening = || {
        let mut screen = Screen::open(fake.connect(), &state_dir, FOLDER);
        wait_for_writes(&mut screen, &state_dir);
        fake.state().cannot_start = true;
        fake.end(&mut screen);
        fake.state().cannot_start = false;
        assert!(screen.wait(4000).texts().is_empty());
        screen
    };
    leave(end_while_opening(), &state_dir);
    let mut screen = end_while_opening();
    screen.click("button:Restart");
    fake.bring_back(&mut screen);
    assert_eq!(tabs(&screen), ["a", "b", "c"]);
}

/// Another program can leave anything there, and so can a full disk.
#[test]
fn damaged_files_count_as_never_written() {
    let state_dir = empty_folder("place");
    let fake = files();
    for content in ["", "{", "[{\"path\": 1}]", "[{\"tabs\": [{}]}]", "null", "\u{0}"] {
        leave(open(&fake, &["a"], &state_dir), &state_dir);
        for name in [FOLDERS, WINDOW] {
            fs::write(state_dir.join(name), content).unwrap();
        }
        let mut screen = fake.open(&state_dir);
        assert!(screen.texts().is_empty() && screen.sees("tree:a") && !screen.sees("button:Dismiss"), "{content:?}");
        assert_eq!(screen.cx.debug_bounds("panel").unwrap().size.width, px(176.0));
        leave(screen, &state_dir);
    }
}

/// As on a full disk. The next try comes two seconds later, and must not tell the same again.
#[test]
fn without_room_on_the_disk_one_line_says_so_and_the_rest_works() {
    let state_dir = empty_folder("place");
    let fake = files();
    fs::create_dir_all(state_dir.join(format!("{FOLDERS}.new"))).unwrap();
    let mut screen = open(&fake, &["a"], &state_dir);
    screen.wait_until_sees("button:Dismiss", true);
    screen.click("button:Dismiss").click("tab:a").type_text("1").press("ctrl-s");
    fake.work(&mut screen);
    assert!(fake.read("a").unwrap().starts_with('1'));
    screen.wait(2000);
    wait_for_writes(&mut screen, &state_dir);
    assert!(!screen.wait(100).sees("button:Dismiss"));
}

/// The user may have made room, and the window can be closed before the next try.
#[test]
fn what_could_not_be_written_is_written_when_there_is_room_again() {
    let state_dir = empty_folder("place");
    let fake = files();
    leave(open(&fake, &["a", "b"], &state_dir), &state_dir);
    let mut names = vec!["a", "b"];
    for (file, waits) in [("c", 0), ("sub/a", 2000)] {
        let mut screen = fake.open(&state_dir);
        wait_for_writes(&mut screen, &state_dir);
        let obstacle = state_dir.join(format!("{FOLDERS}.new"));
        fs::create_dir(&obstacle).unwrap();
        screen.press("ctrl-e").type_text(file).press("enter");
        fake.work(&mut screen);
        screen.wait(2000).wait_until_sees("button:Dismiss", true);
        fs::remove_dir(&obstacle).unwrap();
        screen.wait(waits);
        leave(screen, &state_dir);
        // The window waits only five seconds for a slow disk. Its mark has been gone since the write that failed, and says nothing.
        wait_for_file(&state_dir.join(FOLDERS), &serde_json::to_string(&path(file)).unwrap());
        let mut screen = fake.open(&state_dir);
        names.push(file);
        assert!(tabs(&screen) == names && !screen.sees("button:Dismiss"));
        leave(screen, &state_dir);
    }
}

/// Closes the window. The next one must not have the tab of `b`.
fn leave_without_b(screen: Screen, fake: &Fake, state_dir: &Path) {
    leave(screen, state_dir);
    let is_in_file = || fs::read_to_string(state_dir.join(FOLDERS)).unwrap().contains(&*path("b"));
    let start = Instant::now();
    while is_in_file() && start.elapsed().as_secs() < 60 {
        thread::sleep(Duration::from_millis(5)); // The window waits only five seconds for a slow disk.
    }
    assert_eq!(tabs(&fake.open(state_dir)), ["a"]);
}

#[test]
fn a_tab_that_is_closed_during_a_write_stays_closed_and_a_new_size_counts() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a"], &state_dir);
    screen.wait(2000);
    wait_for_writes(&mut screen, &state_dir);
    let other_window = fs::File::create(state_dir.join(format!("{FOLDERS}.lock"))).unwrap();
    other_window.lock().unwrap();
    screen.double_click("tree:b");
    fake.work(&mut screen);
    screen.wait(2000).press("ctrl-f4");
    assert_eq!(tabs(&screen), ["a"]);
    let last = size(px(1000.0), px(500.0));
    screen.cx.simulate_resize(last);
    screen.wait(2000);
    other_window.unlock().unwrap();
    leave_without_b(screen, &fake, &state_dir);
    assert_eq!(next_place(&[], &state_dir).size, last);
}

/// The two files can fail without each other.
#[test]
fn a_tab_stays_closed_also_if_the_size_of_the_window_could_not_be_written() {
    let state_dir = empty_folder("place");
    let fake = files();
    let mut screen = open(&fake, &["a"], &state_dir);
    screen.wait(2000);
    wait_for_writes(&mut screen, &state_dir);
    fs::create_dir(state_dir.join(format!("{WINDOW}.new"))).unwrap();
    drag(&mut screen, "edge of the panel", 50.0, 0.0);
    screen.double_click("tree:b");
    fake.work(&mut screen);
    screen.wait_until_sees("button:Dismiss", true);
    screen.click("tab:b").press("ctrl-f4");
    leave_without_b(screen, &fake, &state_dir);
}

#[test]
fn two_windows_that_close_at_the_same_moment_both_keep_their_tabs() {
    let state_dir = empty_folder("place");
    let fake = || Fake::with_files(&[("one/a", "text of one"), ("two/a", "text of two")]);
    let open = |fake: &Fake, name: &str| {
        let mut screen = Screen::open(fake.connect(), &state_dir, &path(name));
        if screen.sees("button:Trust") {
            screen.click("button:Trust");
        }
        fake.bring_back(&mut screen);
        screen
    };
    let both = Barrier::new(2);
    thread::scope(|scope| {
        for name in ["one", "two"] {
            let (open, both, state_dir) = (&open, &both, &state_dir);
            scope.spawn(move || {
                let fake = fake();
                let mut screen = open(&fake, name);
                screen.double_click("tree:a");
                fake.work(&mut screen);
                both.wait();
                leave(screen, state_dir);
            });
        }
    });
    for name in ["one", "two"] {
        assert_eq!(open(&fake(), name).text(), format!("text of {name}"));
    }
}

/// Opens a window as `superedit` does it without a folder.
pub fn open_last(fake: &Fake, state_dir: &Path) -> Screen {
    let mut screen = Screen::empty(fake.connect(), state_dir);
    let workspace = screen.workspace.clone();
    screen.cx.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.open_last_folder(window, cx)));
    screen.cx.run_until_parked();
    screen
}

/// Real folders, because the window looks whether they are there. The first one is opened first.
pub fn two_folders(state_dir: &Path) -> (Fake, [PathBuf; 2]) {
    let folders = ["first", "last"].map(|name| {
        let folder = empty_folder("place-last").join(name);
        fs::create_dir(&folder).unwrap();
        folder.canonicalize().unwrap()
    });
    let fake = Fake::default();
    for folder in &folders {
        fake.state().disk.insert(folder.join("a").to_str().unwrap().into(), format!("{}", folder.display()));
        let mut screen = Screen::open(fake.connect(), state_dir, folder.to_str().unwrap());
        screen.click("button:Trust");
        fake.bring_back(&mut screen);
        screen.double_click("tree:a");
        fake.work(&mut screen);
        leave(screen, state_dir);
    }
    (fake, folders)
}

#[test]
fn without_a_folder_the_last_one_opens() {
    let state_dir = empty_folder("place");
    let (fake, [first, last]) = two_folders(&state_dir);
    // Older versions did not note when a folder was opened, but had them in the same order.
    let file = state_dir.join(FOLDERS);
    let mut folders: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for folder in folders.as_array_mut().unwrap() {
        assert!(folder.as_object_mut().unwrap().remove("opened").is_some_and(|opened| opened.is_object()));
    }
    fs::write(&file, folders.to_string()).unwrap();
    let mut screen = open_last(&fake, &state_dir);
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), last.to_str().unwrap());
    assert!(!screen.cx.did_prompt_for_paths());
    leave(screen, &state_dir);
    let mut screen = Screen::open(fake.connect(), &state_dir, first.to_str().unwrap());
    fake.bring_back(&mut screen);
    leave(screen, &state_dir);
    let mut screen = open_last(&fake, &state_dir);
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), first.to_str().unwrap());
}

#[test]
fn with_two_windows_the_last_folder_is_the_one_that_was_opened_last() {
    let state_dir = empty_folder("place");
    let (fake, folders) = two_folders(&state_dir);
    let [mut first, mut last] = folders.each_ref().map(|folder| {
        let mut screen = Screen::open(fake.connect(), &state_dir, folder.to_str().unwrap());
        fake.bring_back(&mut screen);
        wait_for_writes(&mut screen, &state_dir); // But not for the regular ones, which come later.
        screen
    });
    // So that both have something new to write.
    first.press("alt-0");
    last.press("alt-0");
    last.kill();
    leave(first, &state_dir);
    let mut screen = open_last(&fake, &state_dir);
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), folders[1].to_str().unwrap());
}

/// The disk was full when the first one opened, and there is room again only after the second one.
#[test]
fn a_folder_that_could_only_be_written_later_is_not_the_last_one() {
    let state_dir = empty_folder("place");
    let (fake, folders) = two_folders(&state_dir);
    let open = |folder: &Path| {
        let mut screen = Screen::open(fake.connect(), &state_dir, folder.to_str().unwrap());
        fake.bring_back(&mut screen);
        screen
    };
    let obstacle = state_dir.join(format!("{FOLDERS}.new"));
    fs::create_dir(&obstacle).unwrap();
    let mut first = open(&folders[0]);
    first.wait_until_sees("button:Dismiss", true);
    fs::remove_dir(&obstacle).unwrap();
    let mut last = open(&folders[1]);
    wait_for_writes(&mut last, &state_dir);
    last.kill();
    leave(first, &state_dir);
    let mut screen = open_last(&fake, &state_dir);
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), folders[1].to_str().unwrap());
}

/// The older window of a folder must not take back that a newer one has opened it since.
#[test]
fn a_folder_that_was_opened_again_is_the_last_one() {
    let state_dir = empty_folder("place");
    let (fake, [first, last]) = two_folders(&state_dir);
    let [mut older, other, newer] = [&first, &last, &first].map(|folder| {
        let mut screen = Screen::open(fake.connect(), &state_dir, folder.to_str().unwrap());
        fake.bring_back(&mut screen);
        wait_for_writes(&mut screen, &state_dir);
        screen
    });
    newer.kill();
    other.kill();
    older.press("alt-0");
    leave(older, &state_dir);
    let mut screen = open_last(&fake, &state_dir);
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), first.to_str().unwrap());
}

/// The clock of a computer can be years ahead for a while.
#[test]
fn a_folder_that_was_opened_in_the_future_does_not_stay_the_last_one() {
    let state_dir = empty_folder("place");
    let (fake, [first, last]) = two_folders(&state_dir);
    let file = state_dir.join(FOLDERS);
    let mut folders: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let wrong = folders.as_array_mut().unwrap().iter_mut().find(|folder| folder["path"] == first.to_str().unwrap());
    wrong.unwrap()["opened"]["secs_since_epoch"] = 9_000_000_000_u64.into();
    fs::write(&file, folders.to_string()).unwrap();
    let mut screen = Screen::open(fake.connect(), &state_dir, last.to_str().unwrap());
    fake.bring_back(&mut screen);
    leave(screen, &state_dir);
    let mut screen = open_last(&fake, &state_dir);
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), last.to_str().unwrap());
}

#[test]
fn if_the_last_folder_is_gone_the_window_says_so_and_shows_the_others() {
    let state_dir = empty_folder("place");
    let (fake, [first, last]) = two_folders(&state_dir);
    fs::remove_dir(&last).unwrap();
    let mut screen = open_last(&fake, &state_dir);
    let reason = format!("notice:The last folder, {}, cannot be opened: it is not there any more", last.display());
    assert!(screen.sees(&reason) && screen.sees("button:Open…") && !screen.cx.did_prompt_for_paths());
    screen.wait_until_sees(&format!("choice:first:{}", first.display()), true);
    screen.type_text("first").press("enter");
    screen.wait_until_sees("folder:first", true);
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), first.to_str().unwrap());
}

/// The folder can be on a computer that does not answer. Then the user need not wait for it.
#[test]
fn a_folder_that_the_user_chooses_meanwhile_wins_over_the_last_one() {
    let state_dir = empty_folder("place");
    let (fake, [first, last]) = two_folders(&state_dir);
    let mut screen = Screen::empty(fake.connect(), &state_dir);
    let workspace = screen.workspace.clone();
    screen.cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_last_folder(window, cx));
        window.draw(cx).clear(cx);
    });
    assert!(screen.cx.debug_bounds(format!("hint:Opening {}…", last.display()).leak()).is_some());
    screen.cx.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.open_folder(&first, window, cx)));
    fake.bring_back(&mut screen);
    assert_eq!(screen.text(), first.to_str().unwrap());
}

#[test]
fn thirty_folders_are_kept_with_a_hundred_tabs_each() {
    let state_dir = empty_folder("place");
    let names: Vec<_> = (100..202).map(|number| format!("{number}")).collect();
    let files: Vec<_> = names.iter().map(|name| (name.as_str(), name.as_str())).collect();
    let fake = Fake::with_files(&files);
    let mut screen = open(&fake, &[], &state_dir);
    for name in &names {
        screen.press("ctrl-e").type_text(name).press("enter");
        fake.work(&mut screen);
    }
    leave(screen, &state_dir);
    for (others, kept) in [(0, &names[..100]), (29, &names[..100]), (30, &[])] {
        for number in 0..others {
            let mut screen = Screen::open(fake.connect(), &state_dir, &path(&format!("other {number}")));
            fake.bring_back(&mut screen);
            leave(screen, &state_dir);
        }
        let screen = fake.open(&state_dir);
        assert_eq!(screen.texts(), kept);
        leave(screen, &state_dir);
    }
}

fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) }
}

fn monitor(id: u64, name: &str, visible: Bounds<Pixels>) -> Monitor {
    Monitor { id: DisplayId::new(id), name: Some(name.into()), visible, has_places: true }
}

/// Where the next window opens, if it is not maximized.
fn next_place(monitors: &[Monitor], state_dir: &Path) -> Bounds<Pixels> {
    let options = window_options(monitors, state_dir);
    assert_eq!(options.window_min_size, Some(ui::LEAST_SIZE));
    let Some(WindowBounds::Windowed(place)) = options.window_bounds else { panic!("{:?}", options.window_bounds) };
    place
}

/// Resizes a window and closes it. Returns the place it had and the name of its screen.
fn leave_window(state_dir: &Path, to: Size<Pixels>) -> (Bounds<Pixels>, String) {
    let mut screen = open(&files(), &[], state_dir);
    screen.cx.simulate_resize(to);
    let of_window =
        screen.cx.update(|window, cx| (window.bounds(), window.display(cx).unwrap().uuid().unwrap().to_string()));
    screen.wait(2000);
    leave(screen, state_dir);
    of_window
}

/// GPUI does not count the title bar and the borders, which are 39 pixels high together on Windows.
#[test]
fn a_first_window_and_one_whose_screen_is_gone_or_smaller_are_inside_the_part_that_no_taskbar_covers() {
    let (never, before) = (empty_folder("place"), empty_folder("place"));
    let (last, own) = leave_window(&before, size(px(900.0), px(700.0)));
    // 2560x1440 at 150%, 1366x768 with the taskbar at the left, screens at both sides of the last one, and its own with fewer pixels.
    for (name, visible) in [
        ("other", bounds(0.0, 0.0, 1706.7, 920.0)),
        ("other", bounds(62.0, 0.0, 1304.0, 768.0)),
        ("other", bounds(-3840.0, 25.0, 3840.0, 2135.0)),
        ("other", bounds(5000.0, 3000.0, 1920.0, 1080.0)),
        (&own, bounds(0.0, 0.0, 800.0, 600.0)),
    ] {
        let monitors = [monitor(1, name, visible), monitor(2, "third", bounds(9000.0, 0.0, 1920.0, 1080.0))];
        let room = visible.size - size(px(64.0), px(64.0));
        let first = next_place(&monitors, &never);
        assert_eq!((first.center(), first.size), (visible.center(), DEFAULT_WINDOW_SIZE.min(&room)));
        let next = next_place(&monitors, &before);
        assert!(next.is_contained_within(&visible.dilate(px(1.0))), "{next:?} is not in {visible:?}");
        assert_eq!(next.size, last.size.min(&room));
        assert_eq!(window_options(&monitors, &before).display_id, Some(DisplayId::new(1)));
    }
}

#[test]
fn the_window_opens_where_the_last_one_was_and_on_its_screen() {
    let state_dir = empty_folder("place");
    let (place, own) = leave_window(&state_dir, size(px(900.0), px(700.0)));
    let main = || monitor(1, "main", bounds(0.0, 0.0, 1920.0, 1080.0));
    // It can end exactly where the screen does, as when it fills one half.
    for visible in [bounds(-100.0, -100.0, 3000.0, 2000.0), place] {
        let monitors = [main(), monitor(2, &own, visible)];
        assert_eq!(next_place(&monitors, &state_dir), place);
        assert_eq!(window_options(&monitors, &state_dir).display_id, Some(DisplayId::new(2)));
    }
    assert_eq!(next_place(&[], &state_dir), place, "nobody knows a screen");
}

/// Wayland finds a place by itself, but not a size. With a scale of 125%, GPUI says that a screen is smaller than it is.
#[test]
fn on_wayland_a_window_gets_smaller_only_on_another_screen() {
    let state_dir = empty_folder("place");
    let wayland = |name: &str, width, height| {
        let screen = Monitor { has_places: false, ..monitor(1, name, bounds(0.0, 0.0, width, height)) };
        next_place(&[screen], &state_dir).size
    };
    assert_eq!(wayland("one", 800.0, 600.0), DEFAULT_WINDOW_SIZE);
    let (place, own) = leave_window(&state_dir, size(px(3000.0), px(1900.0)));
    let (width, height) = (1920.0, 1080.0); // The screen of all windows in the tests.
    assert_eq!(wayland(&own, width, height), place.size);
    assert_eq!(wayland(&own, 1280.0, 720.0), size(px(1280.0), px(720.0)));
    assert_eq!(wayland("other", width, height), size(px(width), px(height)));
    assert_eq!(wayland("other", 4000.0, 3000.0), place.size);
}

/// The system moves a new window by its title bar and borders. Anything else is the user.
#[test]
fn a_new_window_that_the_system_moves_by_its_title_bar_was_not_moved_by_the_user() {
    let before = bounds(300.0, 200.0, 900.0, 700.0);
    let by = |x: f32, y: f32| bounds(300.0 + x, 200.0 + y, 900.0, 700.0);
    for (now, if_new, if_seen_before) in [
        (before, false, false),
        (by(2.0, 37.0), false, true),
        (by(64.0, 64.0), false, true),
        (by(65.0, 0.0), true, true),
        (by(0.0, -1.0), true, true),
        (bounds(302.0, 237.0, 901.0, 700.0), true, true),
    ] {
        assert_eq!((was_moved(before, now, true), was_moved(before, now, false)), (if_new, if_seen_before), "{now:?}");
    }
}

#[test]
fn the_smallest_window_can_open_to_the_left_and_above_the_main_screen() {
    let state_dir = empty_folder("place");
    let place = Bounds::new(point(px(-1920.0), px(-1080.0)), ui::LEAST_SIZE);
    fs::write(state_dir.join(WINDOW), serde_json::json!({ "bounds": place }).to_string()).unwrap();
    assert_eq!(next_place(&[], &state_dir), place);
}

/// Written by hand, because no window has such a size.
#[test]
fn numbers_that_no_window_can_have_count_as_never_written() {
    let screens = [monitor(1, "one", bounds(0.0, 0.0, 1920.0, 1080.0))];
    let state_dir = empty_folder("place");
    let first = next_place(&screens, &state_dir);
    let good = [300.0, 200.0, 900.0, 700.0];
    for (index, number) in
        [(2, -65536.0), (3, -1.0), (2, 0.0), (3, 1.0), (2, 65536.0), (3, 1e300), (0, 1e300), (1, -1e300)]
    {
        let mut numbers = good;
        numbers[index] = number;
        let [x, y, width, height] = numbers;
        let place = format!(
            "{{\"origin\": {{\"x\": {x:?}, \"y\": {y:?}}}, \"size\": {{\"width\": {width:?}, \"height\": {height:?}}}}}"
        );
        fs::write(state_dir.join(WINDOW), format!("{{\"bounds\": {place}}}")).unwrap();
        assert_eq!(next_place(&screens, &state_dir), first, "{place}");
        assert_eq!(next_place(&[], &state_dir).size, DEFAULT_WINDOW_SIZE, "{place}");
    }
}

#[test]
fn a_window_with_strange_numbers_for_its_panels_and_tabs_works() {
    let fake = files();
    for number in ["-65536", "0", "4294967295", "1e300", "-1e300"] {
        let state_dir = empty_folder("place");
        let sizes = format!("{{\"panel_width\": {number}, \"lower_height\": {number}}}");
        fs::write(state_dir.join(WINDOW), sizes).unwrap();
        let caret =
            if number.starts_with(|sign: char| sign.is_ascii_digit()) && !number.contains('e') { number } else { "7" };
        let tab = serde_json::json!([{ "path": FOLDER, "lower_panel": "Problems", "front": path("a"), "tabs": [
            { "path": path("a"), "caret": { "line": 0, "utf16": 0 }, "top": 0.5, "left": 0.5 }] }]);
        let tab = tab.to_string().replace("0.5", number).replace(":0", &format!(":{caret}"));
        fs::write(state_dir.join(FOLDERS), tab).unwrap();
        let mut screen = fake.open(&state_dir);
        assert_eq!(tabs(&screen), ["a"], "{number}");
        let least = size(px(80.0), px(80.0));
        for name in ["panel", "lower panel", "text"] {
            let place = screen.cx.debug_bounds(name).unwrap();
            assert_eq!(place.size.max(&least), place.size, "{name} {number}");
        }
        screen.type_text("x").check_keyboard();
    }
}

/// The test windows cannot be maximized, so this file is written by hand.
#[test]
fn linux_finds_the_file_that_describes_the_window() {
    let id = window_options(&[], &empty_folder("desktop")).app_id.unwrap();
    let file = format!("{}/../../packaging/{id}.desktop", env!("CARGO_MANIFEST_DIR"));
    assert!(fs::read_to_string(file).unwrap().lines().any(|line| line == format!("Icon={id}")));
}

#[test]
fn a_maximized_window_is_maximized_again() {
    let state_dir = empty_folder("place");
    fs::write(state_dir.join(WINDOW), "{\"is_maximized\": true}").unwrap();
    let options = window_options(&[], &state_dir);
    let place = Bounds { origin: point(px(0.0), px(0.0)), size: DEFAULT_WINDOW_SIZE };
    assert_eq!(options.window_bounds, Some(WindowBounds::Maximized(place)));
}

#[test]
fn full_screen_is_no_place_and_a_window_that_nobody_moved_has_none() {
    let state_dir = empty_folder("place");
    let screens = [monitor(1, "one", bounds(0.0, 0.0, 5000.0, 4000.0))];
    let first = next_place(&screens, &state_dir);
    let mut screen = open(&files(), &[], &state_dir);
    drag(&mut screen, "edge of the panel", 50.0, 0.0);
    screen.wait(4000);
    screen.cx.update(|window, _| window.toggle_fullscreen());
    screen.cx.simulate_resize(size(px(3000.0), px(2000.0)));
    screen.wait(4000);
    leave(screen, &state_dir);
    assert!(fs::read_to_string(state_dir.join(WINDOW)).unwrap().contains("\"panel_width\":224"), "it was 176");
    assert_eq!(next_place(&screens, &state_dir), first);
}

#[test]
fn a_window_that_nobody_changes_leaves_the_size_of_another_one_alone() {
    let state_dir = empty_folder("place");
    let [mut first, second] = [2200.0, 2400.0].map(|width| {
        let mut screen = open(&files(), &[], &state_dir);
        wait_for_writes(&mut screen, &state_dir);
        screen.cx.simulate_resize(size(px(width), px(600.0)));
        screen.wait(2000);
        wait_for_file(&state_dir.join(WINDOW), &format!("\"width\":{width:?}"));
        screen
    });
    leave(second, &state_dir);
    first.wait(2000);
    leave(first, &state_dir);
    assert_eq!(next_place(&[], &state_dir).size.width, px(2400.0));
}

/// The user drags an edge, and closes the window at once.
#[test]
fn the_last_size_counts_also_right_before_the_end() {
    let state_dir = empty_folder("place");
    let mut screen = open(&files(), &[], &state_dir);
    screen.cx.simulate_resize(size(px(1000.0), px(500.0)));
    assert!(screen.cx.simulate_close());
    leave(screen, &state_dir);
    assert_eq!(next_place(&[], &state_dir).size, size(px(1000.0), px(500.0)));
}
