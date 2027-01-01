//! The panel "History": the earlier versions of the file in front, comparing one with the text, and putting it back.

use crate::buttons::hears;
use crate::fake::{FOLDER, Fake, LARGE, NOT_TEXT, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton, OperatingSystem};
use protocol::{Event, Failure, HistoryRequest, Request, ToBackend, ToolState};
use std::mem::discriminant;
use std::path::Path;
use std::time::SystemTime;

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

const OLDEST: &str = "one\n";
const EARLIER: &str = "one\nTWO\nthree\nfour\nfive\nsix\n";
const NOW: &str = "one\ntwo\nthree\nfour\nfive\n6\n";
/// What is kept of `a.rs`, the oldest first, each with its age in seconds. The file holds the last.
const KEPT: [(u64, &str); 3] = [(3 * DAY, OLDEST), (2 * HOUR, EARLIER), (5 * MINUTE, NOW)];

const FOOT: &str = "history says:Kept on this computer for 30 days.";
const WAITS: &str = "history says:Asking the local history…";
const NONE_OF_B: &str = "history says:No earlier version of b.rs is kept yet that differs from this text. Each save adds \
    one, and so does a change by another program.";
const SAME: &str = "instead:This earlier version and your text are the same.";

fn now() -> u64 {
    SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs()
}

/// A backend with `a.rs` and `b.rs`, and with these versions of `a.rs`. Each is twenty seconds older than it says, so that a slow
/// test reads the same age.
fn fake_with(kept: &[(u64, &str)]) -> Fake {
    let fake = Fake::with_files(&[("a.rs", kept.last().unwrap().1), ("b.rs", "b")]);
    let versions = kept.iter().map(|(age, text)| (now() - age - 20, text.to_string())).collect();
    fake.state().history.insert(path("a.rs"), versions);
    fake
}

/// Opens `a.rs` and then the panel, which has the keyboard.
fn open(kept: &[(u64, &str)]) -> (Fake, Screen) {
    let fake = fake_with(kept);
    let mut screen = fake.open(&empty_folder("history"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.press("alt-9");
    fake.work(&mut screen);
    (fake, screen)
}

/// Lets the window ask and the history answer, also after the pause that follows typing or a recording.
fn settle(fake: &Fake, screen: &mut Screen) {
    fake.work(screen);
    screen.wait(400);
    fake.work(screen);
}

/// Something was recorded, or so the backend says.
fn record(fake: &Fake, screen: &mut Screen) {
    fake.say(Event::Tool { name: "local history".into(), state: ToolState::Ready }, screen);
    settle(fake, screen);
}

/// How often the local history was asked a question of this kind.
fn asked(fake: &Fake, kind: &HistoryRequest) -> usize {
    fake.take_messages();
    let is_one = |message: &&ToBackend| matches!(message, ToBackend::Request { body: Request::History(asked), .. } if discriminant(asked) == discriminant(kind));
    fake.state().received.iter().filter(is_one).count()
}

/// How often the list of versions was asked for.
fn questions(fake: &Fake) -> usize {
    asked(fake, &HistoryRequest::Versions { path: String::new(), text: None })
}

#[track_caller]
fn sees(screen: &mut Screen, names: &[&str]) {
    for name in names {
        assert!(screen.sees(name), "{name}");
    }
}

/// What the window says once a file is back. On Unix it is then for the user alone, and nothing else would say so.
fn is_back(name: &str) -> String {
    let rights = if cfg!(unix) { " Only you can read it, because it may have been private." } else { "" };
    format!("notice:{name} is back in its place.{rights}")
}

#[track_caller]
fn sees_none(screen: &mut Screen, names: &[&str]) {
    for name in names {
        assert!(!screen.sees(name), "{name}");
    }
}

#[test]
fn it_lists_the_versions_that_differ_from_the_text_with_the_newest_first() {
    let (fake, mut screen) = open(&KEPT);
    sees(&mut screen, &["history", "version:2 h ago", "version:3 days ago", &format!("{FOOT} 0 MB used.")]);
    sees_none(&mut screen, &["version:5 min ago", "tree", WAITS]);
    assert!(screen.place("version:2 h ago").unwrap().y < screen.place("version:3 days ago").unwrap().y);
    let rows = hears(&mut screen, "ListBoxOption");
    let labels: Vec<_> = rows.iter().map(|row| row["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["Version of 2 h ago", "Version of 3 days ago"]);

    let foot = screen.place(&format!("{FOOT} 0 MB used.")).unwrap();
    screen.cx.simulate_mouse_move(foot, None, Modifiers::none());
    screen.wait(600);
    let more = "tooltip:The copies take at most 1 GB.\nWhat Git ignores and files over 8 MiB are left out.\n\
        A secret in any other file is copied too.";
    sees(&mut screen, &[more]);

    fake.state().history_bytes = 2_000_001;
    fake.state()
        .history
        .get_mut(&path("a.rs"))
        .unwrap()
        .extend([(now(), "newest".into()), (now() - 26 * HOUR, "x".into())]);
    record(&fake, &mut screen);
    sees(&mut screen, &["version:just now", "version:1 day ago", &format!("{FOOT} 3 MB used.")]);
}

#[test]
fn the_keyboard_walks_the_list_and_leaves_it() {
    let (fake, mut screen) = open(&KEPT);
    for (key, chosen) in
        [("down", "2 h ago"), ("down", "3 days ago"), ("down", "3 days ago"), ("up", "2 h ago"), ("up", "2 h ago")]
    {
        screen.press(key);
        assert!(screen.sees(&format!("keyboard:{chosen}")), "{chosen} after {key}");
    }
    screen.press("escape").type_text("!").shows(&format!("!{NOW}"));
    sees(&mut screen, &["version:2 h ago"]);
    screen.press("alt-9");
    sees(&mut screen, &["keyboard:2 h ago"]);
    screen.press("alt-9").type_text("?").shows(&format!("!?{NOW}"));
    sees_none(&mut screen, &["history", "panel"]);
    screen.click("button:History").press("shift-escape").type_text("!").shows(&format!("!?!{NOW}"));
    sees_none(&mut screen, &["history"]);
    // The other panels take its place and leave nothing of it, and it does the same to them.
    for (key, other) in [("alt-1", "tree"), ("alt-0", "changes")] {
        screen.press("alt-9").press(key);
        sees(&mut screen, &[other]);
        sees_none(&mut screen, &["history"]);
        screen.press(key);
        sees_none(&mut screen, &["panel"]);
        screen.press(key).press("alt-9");
        sees(&mut screen, &["history"]);
        sees_none(&mut screen, &[other]);
        screen.press("alt-9");
        sees_none(&mut screen, &["panel"]);
    }
    fake.work(&mut screen);
    screen.check_keyboard();
}

#[test]
fn the_icon_says_its_key_on_each_system() {
    for (os, key, keys) in [(OperatingSystem::Linux, "Alt+9", "alt-9"), (OperatingSystem::Mac, "Cmd+9", "cmd-9")] {
        let fake = fake_with(&KEPT);
        let mut screen = Screen::on(os, fake.connect(), &empty_folder("history"));
        screen.press_exactly(keys);
        sees_none(&mut screen, &["panel"]);
        screen.open_folder(FOLDER);
        screen.click("button:Do not trust");
        let place = screen.place("button:History").unwrap();
        screen.cx.simulate_mouse_move(place, None, Modifiers::none());
        screen.wait(600);
        sees(&mut screen, &[&format!("tooltip:History ({key})")]);
        screen.press_exactly(keys);
        sees(&mut screen, &["history"]);
    }
}

#[test]
fn enter_or_two_clicks_compare_a_version_with_the_text_and_single_changes_are_put_back() {
    let (fake, mut screen) = open(&KEPT);
    screen.click("version:3 days ago");
    sees(&mut screen, &["keyboard:3 days ago"]);
    sees_none(&mut screen, &["front:a.rs (earlier)"]);
    screen.double_click("keyboard:3 days ago");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (earlier)", "row:line 1: one", "row:your line 2: two"]);
    sees_none(&mut screen, &["row:earlier line 2: TWO"]);

    screen.click("version:2 h ago").press("enter");
    fake.work(&mut screen);
    sees(
        &mut screen,
        &[
            "front:a.rs (earlier)",
            "compared:- earlier, + your text: a.rs",
            "keyboard:Change 1 of 2, line 2",
            "row:earlier line 2: TWO",
            "row:your line 2: two",
            "row:earlier line 6: six",
            "button:Put back all",
            "version:2 h ago",
        ],
    );
    let read = HistoryRequest::Read { at: String::new(), path: String::new() };
    assert_eq!(asked(&fake, &read), 2);
    screen.press("alt-9 enter");
    fake.work(&mut screen);
    sees(&mut screen, &["keyboard:Change 1 of 2, line 2"]);
    assert_eq!(asked(&fake, &read), 2, "the view has this version already");
    screen.press("space");
    settle(&fake, &mut screen);
    assert_eq!(screen.texts(), [NOW.replace("two", "TWO")]);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 6", "●:a.rs", "version:5 min ago"]);
    screen.press("ctrl-z");
    settle(&fake, &mut screen);
    assert_eq!(screen.texts(), [NOW]);
    sees(&mut screen, &["row:your line 2: two"]);
    sees_none(&mut screen, &["version:5 min ago"]);
    assert!(fake.saves().is_empty(), "nothing is written before the user saves");

    // Each change has this button. The click is on that of the last one.
    screen.click("button:Put back").press("ctrl-s");
    settle(&fake, &mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), NOW.replace("6", "six"));
    sees(&mut screen, &["front:a.rs (earlier)", "row:earlier line 2: TWO"]);
}

#[test]
fn all_of_a_version_is_put_back_in_one_step_that_undo_takes_back() {
    let (fake, mut screen) = open(&KEPT);
    screen.press("escape").type_text("typed ");
    settle(&fake, &mut screen);
    screen.click("version:2 h ago").press("enter");
    fake.work(&mut screen);
    screen.click("button:Put back all");
    settle(&fake, &mut screen);
    assert_eq!(screen.texts(), [EARLIER]);
    // The version is what the window shows now, and the text from before is another one.
    sees(&mut screen, &[SAME, "version:5 min ago", "●:a.rs"]);
    sees_none(&mut screen, &["version:2 h ago", "button:Put back all", "button:Put back"]);
    screen.check_keyboard();
    screen.press("ctrl-z");
    settle(&fake, &mut screen);
    assert_eq!(screen.texts(), [format!("typed {NOW}")], "what was typed before is another step");
    sees(&mut screen, &["button:Put back all", "version:2 h ago"]);
    assert!(fake.saves().is_empty());
}

/// The second press is about a text that the view does not show yet. What it would put back is no longer where it was.
#[test]
fn a_press_right_after_a_change_was_put_back_does_nothing() {
    let (fake, mut screen) = open(&KEPT);
    screen.press("down enter");
    fake.work(&mut screen);
    screen.press("f7");
    sees(&mut screen, &["keyboard:Change 2 of 2, line 6"]);
    screen.click_and_press("button:Put back", "space");
    settle(&fake, &mut screen);
    assert_eq!(screen.texts(), [NOW.replace("6", "six")]);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 2"]);
}

/// Nothing can be put back into such a text, and the view would show only its beginning.
#[test]
fn the_comparison_goes_when_the_file_grows_beyond_what_can_be_changed() {
    for is_in_front in [true, false] {
        let (fake, mut screen) = open(&KEPT);
        screen.press("down enter");
        fake.work(&mut screen);
        sees(&mut screen, &["front:a.rs (earlier)"]);
        let large = format!("{LARGE}the rest");
        if !is_in_front {
            // Such a text in another file is nothing to the view.
            fake.write("large", Some(&large));
            fake.work(&mut screen);
            screen.press("alt-1").double_click("tree:large");
            fake.work(&mut screen);
            sees(&mut screen, &["front:large", "behind:a.rs (earlier)"]);
            screen.press("alt-9");
        }
        fake.write("a.rs", Some(&large));
        fake.work(&mut screen);
        let why = "history says:Earlier versions cannot be compared with this text: it is larger than 8 MiB, and only \
            the first 8 MiB are shown.";
        sees(&mut screen, &[if is_in_front { "front:a.rs" } else { "front:large" }, why]);
        sees_none(&mut screen, &["differences", "front:a.rs (earlier)", "behind:a.rs (earlier)"]);
        screen.check_keyboard();
    }
}

#[test]
fn it_says_why_there_is_no_list_and_what_to_do() {
    let fake = fake_with(&KEPT);
    fake.write("large", Some(&format!("{LARGE}the rest")));
    let mut screen = fake.open(&empty_folder("history"));
    screen.press("alt-9");
    sees(&mut screen, &["history says:Open a file to see its earlier versions.", FOOT]);
    sees_none(&mut screen, &["button:Trust…"]);
    // Without a document there is nowhere else to go, so the panel keeps the keyboard.
    screen.press("escape alt-9");
    sees_none(&mut screen, &["panel"]);
    screen.press("alt-9");
    screen.press("alt-insert");
    sees(&mut screen, &["history says:This text is not in a file yet, so it has no earlier versions."]);
    for (file, says) in [
        (
            "large",
            "Earlier versions cannot be compared with this text: it is larger than 8 MiB, and only the first 8 MiB are shown.",
        ),
        ("b.rs", NONE_OF_B.strip_prefix("history says:").unwrap()),
    ] {
        screen.press("alt-1").double_click(&format!("tree:{file}"));
        fake.work(&mut screen);
        screen.press("alt-9");
        fake.work(&mut screen);
        sees(&mut screen, &[&format!("history says:{says}")]);
    }
    let reason = "Git ignores this file, so nothing of it is recorded (rule `*.rs` in .gitignore, line 1).";
    fake.state().history_says.push_back(Err(Failure::Unsupported(reason.into())));
    record(&fake, &mut screen);
    sees(&mut screen, &[&format!("history says:{reason}")]);
    sees_none(&mut screen, &[NONE_OF_B]);
}

#[test]
fn without_trust_nothing_is_asked_and_a_button_asks_for_it() {
    let fake = fake_with(&KEPT);
    let mut screen = Screen::open(fake.connect(), &empty_folder("history"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.click("tree:a.rs").press("ctrl-shift-h");
    sees(&mut screen, &["notice:The local history is off until you trust this folder."]);
    sees_none(&mut screen, &["button:Leave out"]);
    screen.press("alt-9");
    settle(&fake, &mut screen);
    sees(&mut screen, &["history says:The local history is off until you trust this folder."]);
    sees_none(&mut screen, &[FOOT, "button:Leave out…", "button:Clear history…"]);
    assert_eq!(questions(&fake), 0);
    screen.press("tab").press_button().click("button:Trust");
    settle(&fake, &mut screen);
    sees(&mut screen, &["version:2 h ago", &format!("{FOOT} 0 MB used.")]);
}

/// The other systems do not let anyone create such a folder.
#[cfg(target_os = "linux")]
#[test]
fn it_says_that_nothing_is_kept_below_a_folder_with_an_impossible_name() {
    let name = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff");
    let state = empty_folder("history").join(name);
    let fake = fake_with(&KEPT);
    let mut screen = fake.open(&state);
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.press("alt-9");
    settle(&fake, &mut screen);
    let says = "history says:No local history is kept, because the name of superedit's own folder is not valid Unicode";
    sees(&mut screen, &[&format!("{says}: {}", state.display())]);
    assert_eq!(questions(&fake), 0);
}

#[test]
fn it_says_that_it_waits_only_after_a_moment() {
    let fake = fake_with(&KEPT);
    fake.state().history_waits = true;
    let mut screen = fake.open(&empty_folder("history"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.press("alt-9");
    fake.work(&mut screen);
    screen.wait(250);
    sees_none(&mut screen, &[WAITS]);
    screen.wait(100);
    sees(&mut screen, &[WAITS]);
    // Another file comes to the front. Its list waits for the same answer.
    screen.press("alt-1").double_click("tree:b.rs");
    fake.work(&mut screen);
    screen.press("alt-9");
    sees(&mut screen, &[WAITS]);
    screen.press("alt-left");
    fake.state().history_waits = false;
    settle(&fake, &mut screen);
    sees(&mut screen, &["version:2 h ago"]);
    sees_none(&mut screen, &[WAITS]);
}

#[test]
fn a_question_that_fails_is_asked_once_more_before_anything_is_said() {
    let failed = || Err(Failure::Failed("a pack is missing".into()));
    let fake = fake_with(&KEPT);
    fake.state().history_says.push_back(failed());
    let mut screen = fake.open(&empty_folder("history"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.press("alt-9");
    fake.work(&mut screen);
    sees(&mut screen, &["version:2 h ago"]);
    assert_eq!(questions(&fake), 2);

    fake.state().history_says.extend([failed(), failed()]);
    record(&fake, &mut screen);
    sees(&mut screen, &["history says:a pack is missing"]);
    sees_none(&mut screen, &["version:2 h ago"]);
    assert_eq!(questions(&fake), 4, "it does not ask for ever");
    // Showing the panel again asks again.
    screen.press("alt-9 alt-9");
    settle(&fake, &mut screen);
    sees(&mut screen, &["version:2 h ago"]);
}

#[test]
fn a_version_that_went_meanwhile_is_said_to_be_gone_and_leaves_the_list() {
    let (fake, mut screen) = open(&KEPT);
    fake.state().history.get_mut(&path("a.rs")).unwrap().remove(0);
    screen.press("down down enter");
    settle(&fake, &mut screen);
    sees(&mut screen, &["instead:This version cannot be compared: it is no longer kept", "version:2 h ago"]);
    sees_none(&mut screen, &["version:3 days ago", "button:Put back all"]);
    screen.check_keyboard();
    // Another failure may be over by now, so opening the version again reads it again.
    let failed = || Err(Failure::Failed("the disk is slow".into()));
    fake.state().history_says.extend([failed(), failed()]);
    screen.press("alt-9 down enter");
    settle(&fake, &mut screen);
    sees(&mut screen, &["instead:This version cannot be compared: the disk is slow"]);
    screen.press("alt-9 enter");
    settle(&fake, &mut screen);
    sees(&mut screen, &["row:earlier line 2: TWO"]);
    // The view goes with its document.
    screen.press("alt-left ctrl-f4");
    sees_none(&mut screen, &["front:a.rs (earlier)", "behind:a.rs (earlier)", "behind:a.rs", "version:2 h ago"]);
    sees(&mut screen, &["history says:Open a file to see its earlier versions."]);
}

#[test]
fn the_list_follows_the_file_in_front_and_shows_nothing_of_another() {
    let (fake, mut screen) = open(&KEPT);
    screen.press("alt-1").double_click("tree:b.rs");
    fake.work(&mut screen);
    fake.state().history_waits = true;
    screen.press("alt-9");
    fake.work(&mut screen);
    sees_none(&mut screen, &[NONE_OF_B, "version:2 h ago"]);
    fake.state().history_waits = false;
    fake.work(&mut screen);
    sees(&mut screen, &[NONE_OF_B]);
    fake.state().history_waits = true;
    screen.press("alt-left");
    fake.work(&mut screen);
    sees_none(&mut screen, &[NONE_OF_B, "version:2 h ago"]);
    fake.state().history_waits = false;
    fake.work(&mut screen);
    sees(&mut screen, &["version:2 h ago"]);
    sees_none(&mut screen, &[NONE_OF_B]);
}

/// With "Put back all" and a save, the earlier text would go into the file behind the link. The backend says that it is one when it
/// reads the file, so nobody waits for the local history, which may be busy for long.
#[test]
fn the_comparison_goes_at_once_when_its_file_is_read_through_a_link() {
    let (fake, mut screen) = open(&KEPT);
    screen.press("down enter");
    fake.work(&mut screen);
    // Another program writes the file, and it stays one of its own.
    fake.write("a.rs", Some("by another program"));
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (earlier)"]);
    // The panel need not be there.
    screen.press("alt-9 alt-9");
    sees_none(&mut screen, &["history"]);
    let before = asked(&fake, &HistoryRequest::Versions { path: String::new(), text: None });
    fake.state().history_waits = true;
    fake.state().links.insert(path("a.rs"));
    fake.write("a.rs", Some("the text of actual.rs"));
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs"]);
    sees_none(&mut screen, &["behind:a.rs (earlier)", "differences"]);
    assert_eq!(questions(&fake), before, "the local history is asked nothing about it");
    screen.check_keyboard();
}

/// The versions in the list are of the file that was there before the link. A click on one of them 100 ms later must find
/// nothing, also while the local history is busy and cannot say yet that the file is a link.
#[test]
fn the_list_goes_at_once_when_its_file_is_read_through_a_link() {
    let (fake, mut screen) = open(&KEPT);
    sees(&mut screen, &["version:2 h ago", "version:3 days ago"]);
    fake.state().history_waits = true;
    fake.write("a.rs", Some("still a regular file"));
    fake.work(&mut screen);
    sees(&mut screen, &["version:2 h ago", "version:3 days ago"]);
    fake.state().links.insert(path("a.rs"));
    fake.write("a.rs", Some("the text of actual.rs"));
    fake.work(&mut screen);
    sees_none(&mut screen, &["version:2 h ago", "version:3 days ago"]);
}

/// The question for its text is not given up for another one.
#[test]
fn a_version_is_read_even_if_its_file_changes_before_the_answer() {
    let (fake, mut screen) = open(&KEPT);
    fake.state().history_waits = true;
    screen.press("down enter");
    fake.work(&mut screen);
    sees(&mut screen, &["instead:Reading the earlier version…", "button:Open file"]);
    fake.write("a.rs", Some("by another program"));
    fake.work(&mut screen);
    fake.state().history_waits = false;
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (earlier)", "keyboard:Change 1 of 1, line 1"]);
    sees_none(&mut screen, &["instead:Reading the earlier version…"]);
}

/// Nobody asks while the panel is hidden.
#[test]
fn what_was_recorded_while_the_panel_was_hidden_is_listed_when_it_is_shown() {
    let (fake, mut screen) = open(&KEPT);
    screen.press("alt-9");
    sees_none(&mut screen, &["history"]);
    fake.state().history.get_mut(&path("a.rs")).unwrap().push((now(), "newest".into()));
    record(&fake, &mut screen);
    screen.press("alt-9");
    settle(&fake, &mut screen);
    sees(&mut screen, &["version:just now"]);
}

/// Each question holds the whole text, and the backend answers every one that it got, also those that nobody waits for.
#[test]
fn only_one_question_about_the_list_is_under_way() {
    let (fake, mut screen) = open(&KEPT);
    screen.press("alt-1").double_click("tree:b.rs");
    fake.work(&mut screen);
    screen.press("alt-9");
    fake.work(&mut screen);
    let before = questions(&fake);
    fake.state().history_waits = true;
    for _ in 0..8 {
        screen.press("alt-left");
        fake.work(&mut screen);
    }
    sees(&mut screen, &["front:b.rs"]);
    sees_none(&mut screen, &[WAITS]);
    assert_eq!(questions(&fake), before + 1, "the one about a.rs");
    fake.state().history_waits = false;
    fake.work(&mut screen);
    sees_none(&mut screen, &["version:2 h ago"]);
    settle(&fake, &mut screen);
    sees(&mut screen, &[NONE_OF_B]);
    sees_none(&mut screen, &["version:2 h ago"]);
    assert_eq!(questions(&fake), before + 2, "then the newest wish, and none of those between");
}

#[test]
fn the_list_follows_the_text_once_the_user_stops_typing() {
    let (fake, mut screen) = open(&KEPT);
    let before = questions(&fake);
    screen.press("down escape").type_text("x");
    fake.work(&mut screen);
    screen.wait(200).type_text("y");
    fake.work(&mut screen);
    screen.wait(200);
    fake.work(&mut screen);
    assert_eq!(questions(&fake), before, "not while keys still come");
    sees(&mut screen, &["version:2 h ago"]);
    sees_none(&mut screen, &["version:5 min ago"]);
    settle(&fake, &mut screen);
    // The version that held the text until now is one to go back to.
    sees(&mut screen, &["version:5 min ago", "version:2 h ago"]);
    assert_eq!(questions(&fake), before + 1);
    screen.press("alt-9");
    sees(&mut screen, &["keyboard:2 h ago"]);
}

/// Nothing else happens in the window, and still "just now" must not stay there for ever.
#[test]
fn the_ages_go_on_while_the_panel_is_shown() {
    let (fake, mut screen) = open(&KEPT);
    // It is recorded only now, and a slow machine has ten seconds to show it.
    fake.state().history.get_mut(&path("a.rs")).unwrap().insert(0, (now() - 50, OLDEST.into()));
    record(&fake, &mut screen);
    sees(&mut screen, &["version:just now"]);
    screen.wait_until_sees("version:1 min ago", true);
}

/// A backend that also keeps three files which are gone. Two of them went in the same recording.
fn with_deleted() -> (Fake, Screen) {
    let fake = fake_with(&KEPT);
    let gone = [("also.rs", 5 * MINUTE, "also\n"), ("deep/gone.rs", 5 * MINUTE, "last\n"), ("picture", DAY, NOT_TEXT)];
    let time = now() - 20;
    for (name, age, text) in gone {
        fake.state().history.insert(path(name), vec![(time - age - HOUR, "first\n".into()), (time - age, text.into())]);
    }
    let mut screen = fake.open(&empty_folder("history"));
    screen.press("alt-9").click("button:Deleted files");
    fake.work(&mut screen);
    (fake, screen)
}

#[test]
fn files_that_are_gone_are_listed_shown_and_put_back() {
    let (fake, mut screen) = with_deleted();
    let deep = path("deep/gone.rs").replace(&format!("{FOLDER}{}", std::path::MAIN_SEPARATOR), "");
    sees(
        &mut screen,
        &["deleted:also.rs", &format!("deleted:{deep}"), "deleted:picture", &format!("{FOOT} 0 MB used.")],
    );
    sees_none(&mut screen, &["deleted:a.rs", "deleted:b.rs"]);
    assert!(screen.place("deleted:also.rs").unwrap().y < screen.place("deleted:picture").unwrap().y, "the last first");
    let rows = hears(&mut screen, "ListBoxOption");
    assert_eq!(rows[2]["label"], "picture, deleted 1 day ago");
    let is_on = |name: &str| {
        hears(&mut screen, "Button").iter().any(|button| button["label"] == name && button["toggled"] == "True")
    };
    assert_eq!(["This file", "Deleted files"].map(is_on), [false, true]);
    let highlighted = ["button:This file", "button:Deleted files"].map(|name| {
        let bounds = screen.cx.debug_bounds(name).unwrap();
        screen.cx.update(|window, _| {
            let button = bounds.scale(window.scale_factor());
            window.painted_quads().iter().any(|quad| quad.bounds == button && quad.border_color.a > 0.0)
        })
    });
    assert_eq!(highlighted, [false, true]);
    // The whole path is there for whoever asks, because a narrow panel shows the name and cuts off the folder.
    let place = screen.place(&format!("deleted:{deep}")).unwrap();
    screen.cx.simulate_mouse_move(place, None, Modifiers::none());
    screen.wait(600);
    sees(&mut screen, &[&format!("tooltip:{}", rows[1]["label"].as_str().unwrap())]);
    // Two of them went in the same recording, and still each is a line of its own.
    screen.press("down down");
    sees(&mut screen, &[&format!("keyboard:{deep}"), "deleted:also.rs"]);
    fake.state().history_waits = true;
    screen.press("enter");
    fake.work(&mut screen);
    sees(&mut screen, &["instead:Reading the deleted file…"]);
    sees_none(&mut screen, &["button:Open file"]);
    fake.state().history_waits = false;
    fake.work(&mut screen);
    let title = "compared:deleted: gone.rs in deep";
    sees(&mut screen, &["front:gone.rs (deleted)", title, "row:deleted line 1: last", "button:Put back file"]);
    // There is no file to open, and no text to put a change into.
    sees_none(&mut screen, &["button:Put back", "button:Put back all", "button:Open file"]);

    // Until the backend has answered, a second press has nothing to hit.
    fake.state().history_waits = true;
    screen.click("button:Put back file");
    fake.work(&mut screen);
    sees(&mut screen, &["instead:Putting the file back…"]);
    sees_none(&mut screen, &["button:Put back file", "button:Open file"]);
    fake.state().history_waits = false;
    fake.work(&mut screen);
    sees(&mut screen, &["front:gone.rs", &is_back("gone.rs")]);
    sees_none(&mut screen, &["behind:gone.rs (deleted)"]);
    assert_eq!((screen.texts(), fake.read("deep/gone.rs")), (vec!["last\n".to_owned()], Some("last\n".into())));
    // It leaves the list by itself, and not only with the next recording.
    settle(&fake, &mut screen);
    sees(&mut screen, &["deleted:also.rs"]);
    sees_none(&mut screen, &[&format!("deleted:{deep}")]);

    // What is no text is put back all the same, and not opened.
    screen.double_click("deleted:picture");
    fake.work(&mut screen);
    sees(&mut screen, &["front:picture (deleted)", "instead:This file cannot be shown: only text can be opened"]);
    screen.click("button:Put back file");
    fake.work(&mut screen);
    sees(&mut screen, &["front:gone.rs", &is_back("picture")]);
    sees_none(&mut screen, &[&is_back("gone.rs")]);
    assert_eq!(fake.read("picture").unwrap(), NOT_TEXT);
    screen.check_keyboard();
}

#[test]
fn an_empty_deleted_file_can_be_put_back() {
    let (fake, mut screen) = open(&[(MINUTE, "")]);
    fake.write("a.rs", None);
    screen.click("button:Deleted files");
    fake.work(&mut screen);
    screen.double_click("deleted:a.rs");
    fake.work(&mut screen);
    sees(&mut screen, &["instead:This file was empty.", "button:Put back file"]);
    screen.click("button:Put back file");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").as_deref(), Some(""));
}

/// Its tab can still be there, such as after another branch was checked out.
#[test]
fn a_file_whose_tab_is_still_open_is_put_back_under_it() {
    let (fake, mut screen) = open(&KEPT);
    // The tab compares its text with the last version first. That is the same recording, and still another view.
    fake.write("a.rs", Some("other"));
    settle(&fake, &mut screen);
    screen.double_click("version:5 min ago");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (earlier)"]);
    fake.write("a.rs", None);
    fake.work(&mut screen);
    screen.click("button:Deleted files");
    fake.work(&mut screen);
    screen.double_click("deleted:a.rs");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (deleted)", "row:deleted line 6: 6"]);
    screen.click("button:Put back file");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs"]);
    sees_none(&mut screen, &["behind:a.rs (deleted)"]);
    assert_eq!((screen.texts(), fake.read("a.rs")), (vec![NOW.to_owned()], Some(NOW.into())));
    screen.check_keyboard();
}

/// The button gives the keyboard to the list. Otherwise Enter would press the button again and open nothing.
#[test]
fn the_keyboard_alone_lists_the_deleted_files_and_shows_one() {
    let (fake, mut screen) = with_deleted();
    screen.press("tab").press_button();
    fake.work(&mut screen);
    sees(&mut screen, &["history says:Open a file to see its earlier versions."]);
    screen.press("tab tab").press_button();
    fake.work(&mut screen);
    screen.press("down enter");
    fake.work(&mut screen);
    sees(&mut screen, &["front:also.rs (deleted)", "row:deleted line 1: also"]);
    screen.check_keyboard();
}

/// The answer can take long. What the user types meanwhile belongs to the file that it was typed in.
#[test]
fn a_file_that_comes_back_late_does_not_take_the_keyboard() {
    let (fake, mut screen) = with_deleted();
    screen.press("alt-1").double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.press("alt-9").double_click("deleted:also.rs");
    fake.work(&mut screen);
    fake.state().history_waits = true;
    screen.click("button:Put back file");
    fake.work(&mut screen);
    screen.click("tab:a.rs").type_text("mine ");
    fake.state().history_waits = false;
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs", &is_back("also.rs")]);
    sees_none(&mut screen, &["behind:also.rs (deleted)", "behind:also.rs"]);
    assert_eq!((screen.texts(), fake.read("also.rs")), (vec![format!("mine {NOW}")], Some("also\n".into())));
}

/// A dot or two of a folder say nothing. So the folder stands behind the name only where a useful part of it fits.
#[test]
fn a_folder_stands_behind_the_name_of_its_file_if_there_is_room() {
    let (fake, mut screen) = with_deleted();
    let names: Vec<String> = (1..=10).map(|length| format!("a_folder_far_below/{}", "n".repeat(2 * length))).collect();
    for name in &names {
        fake.state().history.insert(path(name), vec![(now() - 30, "text\n".into())]);
    }
    screen.click("button:This file").click("button:Deleted files");
    fake.work(&mut screen);
    // Whether the folder is in the line, and whether the age is.
    let mut in_line = |name: &String| {
        let inside = path(name).replace(&format!("{FOLDER}{}", std::path::MAIN_SEPARATOR), "");
        let mut part = |part: &str| screen.cx.debug_bounds(format!("{part} of:{inside}").leak());
        let (name, folder, age) = (part("name").unwrap(), part("folder"), part("age"));
        let [folder, age] = [folder, age].map(|part| part.filter(|part| part.top() < name.bottom()));
        if let Some(folder) = folder {
            assert!(name.right() <= folder.left() && folder.size.width >= gpui::px(40.0), "{name:?} before {folder:?}");
        }
        (folder.is_some(), age.is_some())
    };
    let in_line: Vec<(bool, bool)> = names.iter().map(&mut in_line).collect();
    assert!(in_line[0] == (true, true) && in_line[9] == (false, false), "{in_line:?}");
    // Files with the same name differ in their folders, so the age gives way first.
    assert!(in_line.contains(&(true, false)) && !in_line.contains(&(false, true)), "{in_line:?}");
}

/// The file is written whatever the user looks at meanwhile, so the answer is told beside the other view, which stays.
#[test]
fn a_file_that_comes_back_behind_another_view_is_told() {
    let (fake, mut screen) = with_deleted();
    screen.double_click("deleted:also.rs");
    fake.work(&mut screen);
    fake.state().history_waits = true;
    screen.click("button:Put back file");
    fake.work(&mut screen);
    screen.double_click("deleted:picture");
    fake.state().history_waits = false;
    fake.work(&mut screen);
    sees(&mut screen, &[&is_back("also.rs"), "front:picture (deleted)", "button:Put back file"]);
    settle(&fake, &mut screen);
    sees_none(&mut screen, &["deleted:also.rs"]);
    assert_eq!(fake.read("also.rs"), Some("also\n".into()));
}

/// The choice stays when another folder is opened, and nothing of that one is asked for or shown without trust.
#[test]
fn deleted_files_are_not_listed_without_trust() {
    let (fake, mut screen) = with_deleted();
    screen.open_folder(std::path::Path::new(FOLDER).join("deep"));
    screen.click("button:Do not trust").press("alt-9");
    fake.work(&mut screen);
    sees(&mut screen, &["history says:The local history is off until you trust this folder.", "button:Trust…"]);
    sees_none(&mut screen, &["deleted:also.rs", "button:Deleted files", "button:This file"]);
}

#[test]
fn a_file_is_not_put_back_over_what_has_its_name_by_now() {
    let (fake, mut screen) = with_deleted();
    screen.double_click("deleted:also.rs");
    fake.work(&mut screen);
    fake.write("also.rs", Some("newer"));
    fake.work(&mut screen);
    screen.click("button:Put back file");
    fake.work(&mut screen);
    // Its text can still be read, and there can be another try.
    let refusal = "notice:also.rs cannot be put back: something has its name by now";
    sees(&mut screen, &[refusal, "front:also.rs (deleted)", "row:deleted line 1: also", "button:Put back file"]);
    assert_eq!(fake.read("also.rs").unwrap(), "newer");

    // The other list is one click away, and each says so if it is empty.
    screen.click("button:This file");
    fake.work(&mut screen);
    sees(&mut screen, &["history says:Open a file to see its earlier versions."]);
    for name in ["deep/gone.rs", "picture"] {
        fake.state().history.remove(&path(name));
    }
    screen.click("button:Deleted files");
    fake.work(&mut screen);
    sees(&mut screen, &["history says:No file that was deleted in this folder is kept."]);

    // What the first try said goes with the next one.
    fake.write("also.rs", None);
    fake.work(&mut screen);
    screen.click("button:Put back file");
    fake.work(&mut screen);
    sees(&mut screen, &["front:also.rs"]);
    sees_none(&mut screen, &[refusal]);
}

#[test]
fn a_long_list_draws_only_the_lines_in_view() {
    let texts: Vec<String> = (0..5000).map(|number| format!("{number}\n")).collect();
    let kept: Vec<(u64, &str)> =
        texts.iter().enumerate().map(|(number, text)| ((5000 - number as u64) * MINUTE, &**text)).collect();
    let (_, mut screen) = open(&kept);
    sees(&mut screen, &["version:2 min ago"]);
    sees_none(&mut screen, &["version:2 h ago", "version:3 days ago"]);
    for _ in 0..121 {
        screen.press("down");
    }
    sees(&mut screen, &["keyboard:2 h ago"]);
    sees_none(&mut screen, &["version:2 min ago"]);
}

/// What the local history was told to leave out, take in or clear, in order.
fn changes(fake: &Fake) -> Vec<HistoryRequest> {
    fake.take_messages();
    let change = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::History(change), .. } => {
            matches!(change, HistoryRequest::LeaveOut { .. } | HistoryRequest::Clear { .. }).then(|| change.clone())
        }
        _ => None,
    };
    fake.state().received.iter().filter_map(change).collect()
}

fn leave(name: &str, leave: bool) -> HistoryRequest {
    HistoryRequest::LeaveOut { path: path(name), leave }
}

const LEAVING_OUT: &str = "detail:What was recorded before stays, also a secret in it. Only clearing the history removes \
    that: it deletes all earlier versions and deleted files of the open folder, and cannot be taken back.\nNothing new of \
    it is recorded from now on, as long as it and its folders keep their names.";
const CLEARING: &str = "detail:All earlier versions and deleted files that superedit keeps of this folder are deleted, in \
    every window. This cannot be taken back. What is left out stays left out.";

#[test]
fn a_file_is_left_out_after_a_question_that_offers_to_clear_and_taken_in_again() {
    let (fake, mut screen) = open(&KEPT);
    sees(&mut screen, &["button:Leave out…", "button:Clear history…"]);
    sees_none(&mut screen, &["button:Take in again"]);
    screen.click("button:Leave out…");
    let (only, both) = ("button:Leave out", "button:Leave out and clear history");
    sees(&mut screen, &["question:Leave a.rs out of the local history?", LEAVING_OUT, only, both]);
    screen.click("button:Cancel");
    settle(&fake, &mut screen);
    assert_eq!(changes(&fake), []);

    // The backend can be busy with a large folder for a minute.
    fake.state().history_waits = true;
    screen.click("button:Leave out…").click(only);
    sees(&mut screen, &["history says:Leaving out a.rs…"]);
    sees_none(&mut screen, &["work:Leaving out a.rs…", "button:Take in again"]);
    fake.state().history_waits = false;
    settle(&fake, &mut screen);
    assert_eq!(changes(&fake), [leave("a.rs", true)]);
    // The past is still there, and the foot says what is left out.
    let foot = format!("{FOOT} 0 MB used.");
    sees(&mut screen, &["version:2 h ago", &foot, "history says:Left out:", "history says:a.rs"]);
    assert!(hears(&mut screen, "Button").iter().any(|button| button["label"] == "Take in a.rs again"));

    screen.press("tab tab tab").press_button();
    sees(&mut screen, &["history says:Taking in a.rs again…"]);
    settle(&fake, &mut screen);
    assert_eq!(changes(&fake)[1..], [leave("a.rs", false)]);
    sees_none(&mut screen, &["history says:Left out:", "history says:a.rs", "button:Take in again"]);
    // The button is gone, and a key must not go to the text instead.
    screen.press("down").press("x").shows(NOW);
    sees(&mut screen, &["keyboard:2 h ago"]);

    screen.click("button:Leave out…").click(both);
    sees(&mut screen, &["history says:Clearing the local history…"]);
    settle(&fake, &mut screen);
    assert_eq!(changes(&fake)[2..], [HistoryRequest::Clear { leaving_out: Some(path("a.rs")) }]);
    sees(&mut screen, &["history says:a.rs", "button:Take in again"]);
    // The panel shows it all, so no other line does.
    let left_out = "notice:a.rs is left out of the local history. The panel History can take it in again.";
    sees_none(&mut screen, &["version:2 h ago", left_out, "notice:The local history was cleared. a.rs is left out."]);
}

#[test]
fn a_row_of_the_tree_is_left_out_with_the_mouse_or_a_key_and_lines_say_how_it_went() {
    let fake = Fake::with_files(&[("deep/er/a.rs", "a"), ("b.rs", "b")]);
    let mut screen = fake.open(&empty_folder("history"));
    screen.double_click("tree:deep");
    fake.work(&mut screen);
    let er = Path::new("deep").join("er").display().to_string();
    fake.state().history_waits = true;
    let place = screen.place("tree:er").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
    screen.click("command:Leave out of the history…");
    sees(&mut screen, &[&format!("question:Leave {er} out of the local history?"), LEAVING_OUT]);
    screen.press_button();
    // The panel is not there to say it.
    let work = format!("work:Leaving out {er}…");
    sees(&mut screen, &[&work]);

    // The first answer must not end what is said of the second.
    screen.click("tree:b.rs").press("ctrl-shift-h");
    sees(&mut screen, &["question:Leave b.rs out of the local history?"]);
    screen.click("button:Leave out and clear history");
    sees(&mut screen, &["work:Clearing the local history…"]);
    fake.state().history_waits = false;
    fake.state().history_says.push_back(Err(Failure::Failed("the disk is full".into())));
    fake.take_messages();
    assert!(fake.do_history_work());
    screen.cx.run_until_parked();
    let failure = format!("notice:{er} was not left out: the disk is full");
    sees(&mut screen, &["work:Clearing the local history…", &failure]);
    settle(&fake, &mut screen);
    assert_eq!(changes(&fake), [leave("deep/er", true), HistoryRequest::Clear { leaving_out: Some(path("b.rs")) }]);
    sees_none(&mut screen, &["work:Clearing the local history…"]);
    sees(&mut screen, &["notice:The local history was cleared. b.rs is left out.", &failure]);

    // A new try takes the old failure away.
    screen.click("tree:er").press("ctrl-shift-h").press_button();
    sees_none(&mut screen, &[&failure]);
    settle(&fake, &mut screen);
    let done = format!("notice:{er} is left out of the local history. The panel History can take it in again.");
    sees(&mut screen, &[&done, "tree"]);
    sees_none(&mut screen, &["notice:The local history was cleared. b.rs is left out."]);

    // Without a file in front, the panel names them too.
    screen.press("alt-9");
    settle(&fake, &mut screen);
    sees(&mut screen, &["history says:b.rs", &format!("history says:{er}"), &format!("{FOOT} 0 MB used.")]);
    sees_none(&mut screen, &["button:Leave out…"]);
    // A narrow panel cuts a long name.
    let name = screen.place(&format!("history says:{er}")).unwrap();
    screen.cx.simulate_mouse_move(name, None, Modifiers::none());
    screen.wait(600);
    sees(&mut screen, &[&format!("tooltip:{er}")]);
    screen.click("button:Take in again");
    settle(&fake, &mut screen);
    sees_none(&mut screen, &[&done]);

    // The line also goes if another window has taken it in again, but not before, and without the panel too.
    screen.press("alt-1").click("tree:er").press("ctrl-shift-h").press_button();
    settle(&fake, &mut screen);
    record(&fake, &mut screen);
    sees(&mut screen, &[&done, "tree"]);
    fake.state().left_out.clear();
    record(&fake, &mut screen);
    sees(&mut screen, &["tree"]);
    sees_none(&mut screen, &[&done]);
    screen.click("tree:er").press("ctrl-shift-h").press_button();
    settle(&fake, &mut screen);
    screen.press("alt-9");
    settle(&fake, &mut screen);
    sees(&mut screen, &[&done, "button:Take in again"]);
    fake.state().left_out.clear();
    record(&fake, &mut screen);
    sees_none(&mut screen, &[&done, "button:Take in again"]);
}

#[test]
fn the_line_about_no_room_leads_to_the_panel_where_room_is_made() {
    let fake = fake_with(&KEPT);
    let mut screen = fake.open(&empty_folder("history"));
    let hint = "No room for the local history of /project, because it has more than 100,000 files.".to_owned();
    fake.say(
        Event::Tool { name: "local history".into(), state: ToolState::Missing { hint: hint.clone() } },
        &mut screen,
    );
    sees(&mut screen, &[&format!("notice:local history: {hint}")]);
    sees_none(&mut screen, &["button:Clear history…"]);
    // A second click must not hide it.
    for _ in 0..2 {
        screen.click("button:Show history");
        settle(&fake, &mut screen);
        sees(&mut screen, &["button:Clear history…"]);
    }
    // Any other trouble of the history has nothing that the panel could mend, and another tool has no place there.
    let state = ToolState::Stopped { last_error: "Git has stopped".into() };
    fake.say(Event::Tool { name: "local history".into(), state }, &mut screen);
    fake.say(Event::Tool { name: "ty".into(), state: ToolState::Missing { hint } }, &mut screen);
    sees_none(&mut screen, &["button:Show history"]);
}

/// Its second button goes with it, so the keyboard must go past that one.
#[test]
fn the_keyboard_goes_from_the_line_about_no_room_to_the_one_before() {
    let fake = fake_with(&KEPT);
    let mut screen = fake.open(&empty_folder("history"));
    for tool in ["a tool", "local history"] {
        let state = ToolState::Missing { hint: "No room".into() };
        fake.say(Event::Tool { name: tool.into(), state }, &mut screen);
    }
    screen.press("tab tab tab").press_button();
    assert!(!screen.sees("button:Show history") && screen.sees("notice:a tool: No room"));
    screen.press_button();
    assert!(!screen.sees("button:Dismiss"));
}

#[test]
fn a_file_is_left_out_once_by_itself_or_with_its_folder() {
    let fake = Fake::with_files(&[("deep/a.rs", "a")]);
    let mut screen = fake.open(&empty_folder("history"));
    screen.double_click("tree:deep");
    fake.work(&mut screen);
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    screen.press("alt-9");
    let clear = |name| HistoryRequest::Clear { leaving_out: Some(path(name)) };
    let (only, both) = ("Leave out", "Leave out and clear history");
    let answers = [
        ("deep/a.rs", only, leave("deep/a.rs", true)),
        ("deep/a.rs", both, clear("deep/a.rs")),
        ("deep", only, leave("deep", true)),
        ("deep", both, clear("deep")),
    ];
    for (name, answer, request) in answers {
        if name == "deep" {
            screen.press("alt-1").click("tree:deep").press("ctrl-shift-h").click(&format!("button:{answer}"));
            screen.press("alt-9");
        } else {
            screen.click("button:Leave out…").click(&format!("button:{answer}"));
        }
        settle(&fake, &mut screen);
        assert_eq!(changes(&fake).last(), Some(&request));
        // Once is enough.
        sees_none(&mut screen, &["button:Leave out…"]);
        screen.click("button:Take in again");
        settle(&fake, &mut screen);
    }
    // Under "Deleted files", no file is chosen.
    screen.click("button:Deleted files");
    sees_none(&mut screen, &["button:Leave out…"]);
}

#[test]
fn clearing_asks_first_and_says_if_it_failed() {
    let (fake, mut screen) = open(&KEPT);
    let folder = Path::new(FOLDER).file_name().unwrap().display();
    screen.press("escape").type_text("typed ");
    settle(&fake, &mut screen);
    screen.click("version:2 h ago").press("enter");
    settle(&fake, &mut screen);
    screen.click("button:Clear history…");
    sees(&mut screen, &[&format!("question:Clear the local history of {folder}?"), CLEARING]);
    // Nothing brings it back, so Enter alone does not do it.
    screen.press_button();
    settle(&fake, &mut screen);
    assert_eq!(changes(&fake), []);
    // A secret must not be taken for gone while it is still there.
    fake.state().history_says.push_back(Err(Failure::Failed("the disk is full".into())));
    let failure = "notice:The local history was not cleared: the disk is full";
    screen.click("button:Clear history…").click("button:Clear history");
    settle(&fake, &mut screen);
    sees(&mut screen, &[failure, "version:2 h ago", "front:a.rs (earlier)"]);
    screen.click("button:Clear history…").click("button:Clear history");
    settle(&fake, &mut screen);
    // The comparison would still show a secret, and could put it back. What the user typed stays.
    sees_none(&mut screen, &[failure, "version:2 h ago", "front:a.rs (earlier)", "button:Put back all"]);
    assert_eq!(screen.texts(), [format!("typed {NOW}")]);
    sees(&mut screen, &["●:a.rs"]);
    assert_eq!(changes(&fake), [const { HistoryRequest::Clear { leaving_out: None } }; 2]);
}
