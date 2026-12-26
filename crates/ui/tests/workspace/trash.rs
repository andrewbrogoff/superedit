//! Moving files from the tree to the trash: the question, the tabs, the saves around it, and a backend that ends in between.
//! The backend is a fake, so nothing reaches the trash of whoever runs this.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton};
use protocol::{Failure, Request, ToBackend};

/// As [`Screen::press`] wants it: this is Cmd+Backspace on a Mac.
pub const TRASH: &str = if cfg!(target_os = "macos") { "ctrl-backspace" } else { "delete" };

/// A window where these rows were double-clicked, which opens files and folders.
fn window(files: &[(&str, &str)], rows: &[&str]) -> (Fake, Screen) {
    let fake = Fake::with_files(files);
    let mut screen = fake.open(&empty_folder("trash"));
    for row in rows {
        screen.double_click(&format!("tree:{row}"));
        fake.work(&mut screen);
    }
    (fake, screen)
}

/// What the backend was asked to move to the trash.
fn sent(fake: &Fake) -> Vec<String> {
    fake.take_messages();
    let path = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::Trash { path }, .. } => Some(path.clone()),
        _ => None,
    };
    fake.state().received.iter().filter_map(path).collect()
}

#[test]
fn a_folder_takes_its_tabs_along_but_not_unsaved_text() {
    let files = [("src/a", "a"), ("src/parts/b", "b"), ("src/parts/c", "c"), ("srcs", "other")];
    let (fake, mut screen) = window(&files, &["src", "a", "parts", "b", "srcs", "c"]);
    screen.type_text("mine ").click("tree:src").press(TRASH);
    assert!(screen.sees("question:Move src to the trash?") && screen.sees(&format!("detail:{}", path("src"))));
    assert!(sent(&fake).is_empty());
    screen.press_button();
    fake.work(&mut screen);
    assert_eq!(sent(&fake), [path("src")]);
    assert_eq!(fake.state().disk.keys().cloned().collect::<Vec<_>>(), [path("srcs")]);
    assert_eq!(screen.tab_names(), ["srcs ", "c not on disk"]);
    assert!(screen.sees("keyboard:srcs"));
    screen.shows("mine c");

    // A new folder of this name starts closed, and nothing leads to the files that are gone.
    fake.write("src/new", Some(""));
    fake.write("here", Some(""));
    fake.work(&mut screen);
    assert!(screen.sees("tree:src") && !screen.sees("tree:new"));
    screen.press("ctrl-e");
    assert!(!screen.sees("choice:a:src") && !screen.sees("chosen:a:src"));
}

#[test]
fn only_a_yes_moves_the_chosen_row() {
    let (fake, mut screen) = window(&[("a", "a"), ("b", "b")], &["b"]);
    screen.click("tree:a").press(TRASH).press("escape").press(TRASH).click("button:Cancel");
    fake.work(&mut screen);
    assert!(sent(&fake).is_empty() && screen.sees("keyboard:a"));

    let place = screen.place("tree:b").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
    screen.click("command:Move to trash").click("button:Move to trash");
    fake.work(&mut screen);
    assert_eq!(sent(&fake), [path("b")]);
    assert!(screen.texts().is_empty() && !screen.sees("tree:b"));

    screen.press(TRASH).press_button();
    // The tree does not wait for the news about the folder, which some disks never give.
    while fake.take_messages() || fake.do_file_work() || fake.tell(true) {
        screen.cx.run_until_parked();
    }
    assert!(screen.sees("empty folder"));
    screen.press(TRASH);
    assert!(!screen.sees("button:Move to trash"), "the open folder itself cannot go");
}

#[test]
fn the_row_beside_it_is_chosen_at_once() {
    let files = [("src/parts/a", ""), ("src/b", ""), ("src/c", ""), ("x", ""), ("y", "")];
    let (fake, mut screen) = window(&files, &["src", "parts"]);
    for (gone, next) in [("b", "c"), ("c", "parts"), ("y", "x"), ("x", "src"), ("a", "parts")] {
        screen.click(&format!("tree:{gone}")).press(TRASH).press_button();
        assert!(screen.sees(&format!("keyboard:{next}")), "{gone}");
        fake.work(&mut screen);
        assert!(!screen.sees(&format!("tree:{gone}")));
    }
}

#[test]
fn the_way_back_leads_past_what_is_gone() {
    let (fake, mut screen) = window(&[("a", "a"), ("b", "b"), ("c", "c")], &["a"]);
    for name in ["b", "c"] {
        screen.press("ctrl-e").type_text(name).press("enter");
        fake.work(&mut screen);
    }
    screen.click("tree:b").press(TRASH).press_button();
    fake.work(&mut screen);
    screen.press("ctrl-alt-left");
    fake.work(&mut screen);
    screen.shows("a");
}

#[test]
fn a_refusal_gives_the_reason_and_leaves_everything_as_it_was() {
    for goes_on in [false, true] {
        let (fake, mut screen) = window(&[("a", "a"), ("b", "b"), ("c", "c")], &["a"]);
        fake.state().trash_failure = Some(Failure::Failed("this disk has none".into()));
        screen.click("tree:a").press(TRASH).press_button();
        if goes_on {
            screen.press("down");
        }
        fake.work(&mut screen);
        assert!(screen.sees("notice:a was not moved to the trash: this disk has none"));
        assert!(screen.sees(if goes_on { "keyboard:c" } else { "keyboard:a" }));
        assert_eq!((screen.tab_names(), fake.read("a").as_deref()), (vec!["a ".into()], Some("a")));
    }
}

#[test]
fn it_waits_for_earlier_saves_and_later_ones_wait_for_it() {
    for works in [true, false] {
        let (fake, mut screen) = window(&[("a", "a")], &["a"]);
        fake.state().trash_failure = (!works).then(|| Failure::Failed("no".into()));
        screen.press("1 ctrl-s 2 alt-1").press(TRASH).press_button();
        assert!(sent(&fake).is_empty());
        assert!(fake.do_file_work() && fake.tell(true));
        screen.cx.run_until_parked();
        assert_eq!(sent(&fake), [path("a")]);

        screen.press("escape ctrl-s");
        assert_eq!(fake.saves().len(), 1, "a copy that is under way would miss the second");
        fake.work(&mut screen);
        assert_eq!(fake.read("a").as_deref(), (!works).then_some("12a"));
        assert_eq!(screen.sees("not on disk:a"), works);
        screen.shows("12a");
    }
}

#[test]
fn what_takes_long_is_in_the_status_bar_and_nothing_else_moves_meanwhile() {
    let (fake, mut screen) = window(&[("a", ""), ("b", "")], &[]);
    screen.click("tree:a").press(TRASH).press_button().wait(900);
    assert!(!screen.sees("work:Moving a to the trash…"));
    screen.wait(100);
    assert!(screen.sees("work:Moving a to the trash…"));
    for keys in [TRASH, "shift-f6 c enter"] {
        screen.click("tree:b").press(keys);
        assert!(screen.sees(&format!("notice:Wait until {} is in the trash.", path("a"))), "{keys}");
        screen.press("escape");
    }
    fake.work(&mut screen);
    assert!(!screen.sees("work:Moving a to the trash…") && !screen.sees("tree:a") && screen.sees("tree:b"));
    assert_eq!(sent(&fake), [path("a")]);

    screen.click("tree:b").press("shift-f6 c enter").wait(1000);
    assert!(!screen.sees("work:Moving b to the trash…"), "this is a rename");
}

#[test]
fn after_the_backend_ended_it_looks_and_never_asks_again() {
    for is_gone in [true, false] {
        let (fake, mut screen) = window(&[("a", "a"), ("b", "b")], &["a"]);
        screen.click("tree:a").press(TRASH).press_button();
        assert_eq!(sent(&fake), [path("a")]);
        if is_gone {
            fake.write("a", None);
        }
        fake.end(&mut screen);
        fake.work(&mut screen);
        assert_eq!(sent(&fake), [path("a")]);
        assert_eq!(screen.texts().is_empty(), is_gone);
        let notice = format!("notice:Moving {} to the trash did not finish. Look there and in the trash.", path("a"));
        assert_eq!(screen.sees(&notice), !is_gone);
        assert!(screen.sees(if is_gone { "keyboard:b" } else { "keyboard:a" }));
    }
}
