//! The status bar, and that everything fits into a small window.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, point, px, size};

fn open(name: &str, text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[(name, text)]);
    let mut screen = fake.open(&empty_folder("status"));
    for part in name.split('/') {
        screen.double_click(&format!("tree:{part}"));
        fake.work(&mut screen);
    }
    (fake, screen)
}

#[test]
fn it_shows_the_path_from_the_open_folder() {
    let (_, mut screen) = open("src/deep/main.rs", "");
    assert!(screen.sees("path:project / src / deep / main.rs"));
    screen.press("alt-insert");
    assert!(screen.sees("path:Untitled"));
}

#[test]
fn it_shows_where_the_newest_caret_is() {
    let (_, mut screen) = open("a", "one\ntwo\n");
    assert!(screen.sees("caret:1:1"));
    screen.press("down right right");
    assert!(screen.sees("caret:2:3"));
    screen.type_text("é");
    assert!(screen.sees("caret:2:4"), "a column is a character, not a byte");
    let first_line = screen.place("tab:a").unwrap() + point(px(60.0), px(40.0));
    screen.cx.simulate_click(first_line, Modifiers::alt());
    assert!(screen.sees("caret:1:4"), "the newest is above the older one");
}

#[test]
fn it_shows_the_line_ending_that_enter_would_write() {
    for (text, ending) in [("", "LF"), ("a\nb\r\n", "LF"), ("a\r\nb\n", "CRLF"), ("a\rb", "CR")] {
        let (_, mut screen) = open("a", text);
        assert!(screen.sees(&format!("ending:{ending}")), "{text:?}");
        screen.press("enter").press("home");
        let written = match ending {
            "LF" => "\n",
            "CRLF" => "\r\n",
            _ => "\r",
        };
        assert!(screen.text().starts_with(written), "{text:?}");
    }
}

#[test]
fn without_a_document_it_is_empty() {
    let mut screen = Fake::with_files(&[("a", "a")]).open(&empty_folder("status"));
    assert!(!screen.sees("caret:1:1") && !screen.sees("ending:LF"));
}

/// A name as long as a file system allows pushes nothing out of a small window.
#[test]
fn long_names_leave_room_for_everything_else() {
    let name = "long".repeat(60);
    let (_, mut screen) = open(&format!("{name}/{name}"), "1");
    screen.type_text("2");
    let window = size(px(420.0), px(260.0));
    screen.cx.simulate_resize(window);
    for part in
        [&format!("path:project / {name} / {name}"), "caret:1:2", "ending:LF", "button:Files", "button:New file"]
    {
        let bounds = screen.cx.debug_bounds(part.to_string().leak()).unwrap();
        assert!(bounds.left() >= px(0.0) && bounds.right() <= window.width, "{part} is at {bounds:?}");
        assert!(bounds.bottom() <= window.height, "{part} is at {bounds:?}");
    }
    let bounds = |screen: &mut Screen, name: String| screen.cx.debug_bounds(name.leak()).unwrap();
    let (tab, title) = (bounds(&mut screen, format!("tab:{name}")), bounds(&mut screen, format!("front:{name}")));
    let close = bounds(&mut screen, format!("close:{name}"));
    let mark = bounds(&mut screen, format!("●:{name}"));
    assert!(title.size.width <= px(240.0) && close.left() >= title.right() && close.right() <= tab.right());
    assert!(mark.size.height < title.size.height, "a dot is enough");
}

/// The mark for unsaved text makes a tab wider after it came to the front.
#[test]
fn the_tab_in_front_can_be_closed_in_a_small_window() {
    for name in ["count.rs", &"long".repeat(60)] {
        let fake = Fake::with_files(&[("main.rs", ""), (name, "")]);
        let mut screen = fake.open(&empty_folder("status"));
        screen.cx.simulate_resize(size(px(420.0), px(260.0)));
        for file in ["main.rs", name] {
            screen.double_click(&format!("tree:{file}"));
            fake.work(&mut screen);
        }
        screen.type_text("1");
        let close = screen.cx.debug_bounds(format!("close:{name}").leak()).unwrap();
        assert!(screen.sees(&format!("●:{name}")) && close.right() <= px(420.0), "{name} is closed at {close:?}");
    }
}

#[test]
fn a_question_fits_into_a_small_window() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("status"), crate::fake::FOLDER);
    screen.cx.simulate_resize(size(px(300.0), px(260.0)));
    let question = screen.cx.debug_bounds("question:Do you trust the files in this folder?").unwrap();
    assert!(question.left() >= px(0.0) && question.right() <= px(300.0), "{question:?}");
}
