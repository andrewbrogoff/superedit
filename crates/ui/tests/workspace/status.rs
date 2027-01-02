//! The status bar, and that everything fits into a small window.

use crate::fake::{Fake, path};
use crate::screen::{BAR, Screen, empty_folder};
use gpui::{Modifiers, Pixels, ScrollDelta, ScrollEvent, point, px, size};
use protocol::{ChangeKind, Event, FileStatus, Response, ToolState};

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
    screen.press("home").type_text("😀");
    assert!(screen.sees("caret:2:2"), "not half a character either");
    for (line, place) in [(1, "caret:1:4"), (2, "caret:2:6")] {
        // The other caret is below the newest one, and then above it.
        screen.press("escape ctrl-home").press(if line == 1 { "down" } else { "home" });
        let behind_the_line = screen.place("tab:a").unwrap() + point(px(120.0), px(18.0 + 22.0 * line as f32));
        screen.cx.simulate_click(behind_the_line, Modifiers::alt());
        assert!(screen.sees(place), "the newest is in line {line}");
    }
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

/// The last three have no colours, but their name still says what their comments look like.
#[test]
fn the_name_of_a_file_says_what_its_comments_look_like() {
    let names = ["a.toml", "a.yaml", "a.yml", "a.sh", "a.bash", "a.zsh", "Makefile", "Dockerfile", ".gitignore"];
    for name in names {
        let (_, mut screen) = open(name, "a\n");
        screen.press("ctrl-/");
        assert_eq!(screen.text(), "# a\n", "{name}");
        let level = match name {
            "Makefile" => "\t", // Only a tab begins a command there.
            "a.yaml" | "a.yml" => "  ",
            _ => "    ",
        };
        screen.press("ctrl-end tab");
        assert_eq!(screen.text(), format!("# a\n{level}"), "{name}");
    }
    for (name, comment) in [("a.md", "<!-- a -->\n"), ("a.json", "// a\n")] {
        let (_, mut screen) = open(name, "a\n");
        screen.press("ctrl-/");
        assert_eq!(screen.text(), comment, "{name}");
    }
    for name in ["a.txt", "a", "toml.log"] {
        let (_, mut screen) = open(name, "a\n");
        screen.press("ctrl-/");
        assert_eq!(screen.text(), "a\n", "{name}");
    }
}

#[test]
fn without_a_document_it_has_only_the_buttons() {
    let mut screen = Fake::with_files(&[("a", "a")]).open(&empty_folder("status"));
    assert!(!screen.sees("caret:1:1") && !screen.sees("ending:LF"));
    assert!(screen.sees("button:Theme: Slate"));
    let window = screen.cx.update(|window, _| window.viewport_size().width);
    let right = screen.cx.debug_bounds("button:Mode: System").unwrap().right();
    assert!(right <= window && right > window - px(40.0), "the buttons stay at the right, not at {right} of {window}");
}

/// A name as long as a file system allows, and a long file, push nothing out of the smallest window.
#[test]
fn long_names_leave_room_for_everything_else() {
    let name = "long".repeat(60);
    let (_, mut screen) = open(&format!("{name}/{name}"), &"\r\n".repeat(1000));
    screen.press("ctrl-end").type_text(&"1".repeat(101));
    let window = ui::LEAST_SIZE;
    screen.cx.simulate_resize(window);
    for part in [
        &format!("path:project / {name} / {name}"),
        "caret:1001:102",
        "ending:CRLF",
        "button:Theme: Slate",
        "button:Mode: System",
        "button:Files",
        "button:New file",
    ] {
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

#[test]
fn what_it_says_about_a_breakpoint_leaves_room_for_the_buttons() {
    let (fake, mut screen) = open("a.py", "one\n");
    screen.press("ctrl-f8 shift-f9");
    let path = crate::fake::path("a.py");
    fake.say(protocol::Event::Breakpoints { path, lines: vec![None] }, &mut screen);
    let words = "breakpoint:The debugger has no place for this breakpoint yet";
    let mut bounds = |name: &'static str| screen.cx.debug_bounds(name).unwrap();
    let whole = bounds(words).size.width;
    screen.cx.simulate_resize(size(px(420.0), px(400.0)));
    let mut bounds = |name: &'static str| screen.cx.debug_bounds(name).unwrap();
    for part in ["caret:1:1", "ending:LF", "button:Theme: Slate", "button:Mode: System"] {
        assert!(bounds(part).right() <= px(420.0), "{part} is at {:?}", bounds(part));
    }
    assert!(bounds(words).size.width > px(60.0) && bounds(words).size.width < whole);
}

/// Opens several files in a small window. The last one is in front.
fn open_all(names: &[&str], width: f32) -> (Fake, Screen) {
    let fake = Fake::with_files(&names.iter().map(|name| (*name, "")).collect::<Vec<_>>());
    let mut screen = fake.open(&empty_folder("status"));
    screen.cx.simulate_resize(size(px(width), px(400.0)));
    for name in names {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
    }
    (fake, screen)
}

/// Fails if the user cannot see the sign that closes this tab.
#[track_caller]
fn can_be_closed(screen: &mut Screen, name: &str) {
    let (left, right) = (screen.cx.debug_bounds("panel"), screen.cx.update(|window, _| window.viewport_size().width));
    let left = left.map_or(px(44.0), |panel| panel.right());
    let close = screen.cx.debug_bounds(format!("close:{name}").leak()).unwrap();
    assert!(close.left() >= left && close.right() <= right, "{name} is closed at {close:?}, not in {left} to {right}");
}

/// A tab grows after it came to the front, or loses its room.
#[test]
fn the_tab_in_front_stays_in_view() {
    let long = "long".repeat(60);
    for name in ["count.rs", &long] {
        let (fake, mut screen) = open_all(&["main.rs", name], 420.0);
        screen.type_text("1");
        assert!(screen.sees(&format!("●:{name}")));
        can_be_closed(&mut screen, name);
        fake.write(name, Some("theirs"));
        fake.work(&mut screen);
        assert!(screen.sees(&format!("changed on disk:{name}")));
        can_be_closed(&mut screen, name);
    }
    let (_, mut screen) = open_all(&["first.rs", "second.rs", "third.rs"], 1000.0);
    screen.cx.simulate_resize(size(px(450.0), px(400.0)));
    can_be_closed(&mut screen, "third.rs");
    let (_, mut screen) = open_all(&["main.rs", "count.rs"], 420.0);
    screen.press("alt-1 alt-1");
    screen.cx.simulate_resize(size(px(260.0), px(400.0)));
    can_be_closed(&mut screen, "count.rs");
    screen.press("alt-1"); // The panel takes some of the room.
    can_be_closed(&mut screen, "count.rs");
}

/// The themes have different room between the tabs.
#[test]
fn the_tab_in_front_stays_in_view_in_another_theme() {
    let (_, mut screen) = open_all(&["first.rs", "second.rs", "third.rs"], 420.0);
    for theme in [ui::ThemeName::Dusk, ui::ThemeName::Slate, ui::ThemeName::Paper, ui::ThemeName::Slate] {
        screen.cx.update(|_, cx| ui::choose(ui::Choice { theme, ..Default::default() }, cx));
        screen.cx.run_until_parked();
        can_be_closed(&mut screen, "third.rs");
    }
}

#[test]
fn a_tab_that_gets_a_longer_name_stays_in_view() {
    let (fake, mut screen) = open_all(&["a", "b"], 420.0);
    screen.press("alt-insert").type_text("1").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(crate::fake::path("a_much_longer_name.txt").into()));
    fake.work(&mut screen);
    can_be_closed(&mut screen, "a_much_longer_name.txt");
}

/// Otherwise Enter would close a tab that the user does not see.
#[test]
fn a_tab_comes_into_view_when_the_keyboard_gets_to_the_sign_that_closes_it() {
    let (_, mut screen) = open_all(&["first.rs", "second.rs", "third.rs"], 420.0);
    can_be_closed(&mut screen, "third.rs");
    screen.press("alt-1 tab");
    for name in ["first.rs", "second.rs", "third.rs"] {
        can_be_closed(&mut screen, name);
        screen.press("tab");
    }
    screen.press("shift-tab shift-tab shift-tab");
    can_be_closed(&mut screen, "first.rs");
    screen.press_button().press("escape");
    assert!(!screen.sees("tab:first.rs") && screen.sees("tab:second.rs"));
    can_be_closed(&mut screen, "third.rs");

    // Also if it is the tab in front, which the user has scrolled away.
    let (_, mut screen) = open_all(&["first.rs", "second.rs", "third.rs"], 420.0);
    screen.press("ctrl-tab").press("alt-1");
    scroll_tabs(&mut screen, -500.0);
    assert!(screen.cx.debug_bounds("close:first.rs").unwrap().right() < px(220.0));
    screen.press("tab");
    can_be_closed(&mut screen, "first.rs");
}

/// Moves the tabs to the right, or to the left if the number is negative.
fn scroll_tabs(screen: &mut Screen, by: f32) {
    let (position, delta) = (point(px(300.0), px(BAR + 18.0)), ScrollDelta::Pixels(point(px(by), px(0.0))));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
}

#[test]
fn the_user_can_look_at_other_tabs_and_come_back() {
    let (_, mut screen) = open_all(&["first.rs", "second.rs", "third.rs"], 420.0);
    let left = |screen: &mut Screen, name| screen.cx.debug_bounds(name).unwrap().left();
    let before = left(&mut screen, "tab:first.rs");
    scroll_tabs(&mut screen, 500.0);
    let after = left(&mut screen, "tab:first.rs");
    assert!(before < px(220.0) && after > px(220.0), "from {before} to {after}");
    screen.double_click("tree:third.rs");
    can_be_closed(&mut screen, "third.rs");
}

/// What has happened is also said in a line at the bottom. The name is only here.
#[test]
fn words_about_a_conflict_are_cut_before_the_name() {
    let (fake, mut screen) = open_all(&["count.rs"], 1000.0);
    let width = |screen: &mut Screen| screen.cx.debug_bounds("front:count.rs").unwrap().size.width;
    let wide: Pixels = width(&mut screen);
    screen.type_text("1");
    fake.write("count.rs", Some("theirs"));
    fake.work(&mut screen);
    screen.cx.simulate_resize(size(px(320.0), px(400.0)));
    assert!(screen.sees("changed on disk:count.rs"));
    assert_eq!(width(&mut screen), wide);
    can_be_closed(&mut screen, "count.rs");
}

/// Two letters and three dots are enough to see that there is something.
#[test]
fn a_long_name_leaves_a_little_of_the_words_about_a_conflict() {
    let name = "long".repeat(30);
    let (fake, mut screen) = open_all(&[&name], 420.0);
    screen.type_text("1");
    fake.write(&name, Some("theirs"));
    fake.work(&mut screen);
    let words = screen.cx.debug_bounds(format!("changed on disk:{name}").leak()).unwrap();
    assert!(words.size.width >= px(24.0), "{words:?}");
    can_be_closed(&mut screen, &name);
}

/// However long a path or a name is, the answers are in the smallest window, and so is what trust allows.
#[test]
fn a_question_fits_into_the_smallest_window() {
    let parts = |screen: &mut Screen, parts: &[&str]| {
        parts.iter().for_each(|part| {
            let place = screen.cx.debug_bounds(part.to_string().leak()).unwrap_or_else(|| panic!("no {part}"));
            assert!(place.left() >= px(0.0) && place.right() <= ui::LEAST_SIZE.width, "{part} is at {place:?}");
            assert!(place.top() >= px(0.0) && place.bottom() <= ui::LEAST_SIZE.height, "{part} is at {place:?}");
        });
    };
    let nested = format!("{}/short", ["folder"; 500].join("/"));
    for folder in [path("short"), path(&nested), path(&"repo".repeat(63))] {
        let fake = Fake::default();
        let mut screen = Screen::open(fake.connect(), &empty_folder("status"), &folder);
        screen.cx.simulate_resize(ui::LEAST_SIZE);
        parts(&mut screen, &["words", "question:Do you trust this folder?", "button:Do not trust", "button:Trust"]);
        let detail = format!(
            "detail:If you do, terminals, language servers, Git, debuggers, tests and programs can run code from it. \
            superedit then also keeps private copies of its files for 30 days, except of those that Git ignores. \
            Otherwise all this is off, and you can still read, edit and save files.\n\n{folder}"
        );
        let detail = screen.cx.debug_bounds(detail.leak()).expect("the full path is there");
        let words = screen.cx.debug_bounds("words").unwrap();
        assert!(words.bottom() - detail.top() >= px(60.0), "three lines say what trust allows: {words:?} {detail:?}");
        screen.click("button:Trust");
        assert!(!screen.sees("button:Trust"));
    }

    let name = "long".repeat(60);
    let (fake, mut screen) = open_all(&[&name], 420.0);
    screen.type_text("1");
    fake.write(&name, Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-s");
    screen.cx.simulate_resize(ui::LEAST_SIZE);
    parts(&mut screen, &["words", "button:Cancel", "button:Use theirs", "button:Save mine"]);
}

/// The Git panel, the debugger and the tools have something to say in both bars at the same time. What they say is cut before anything
/// that the user can press.
#[test]
fn everything_at_once_has_room_in_both_bars() {
    let name = format!("{}.py", "long".repeat(20));
    let (fake, mut screen) = open(&name, "one\n");
    let branch = "feature/".repeat(10);
    fake.change_repo(&mut screen, |repo| {
        repo.branch = branch.clone();
        repo.files = vec![FileStatus { path: path(&name), staged: Some(ChangeKind::Modified), unstaged: None }];
    });
    screen.press("ctrl-f8 shift-f9");
    fake.say(Event::DebugStarted { pid: None }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    fake.say(Event::Breakpoints { path: path(&name), lines: vec![None] }, &mut screen);
    for tool in ["clangd", "typescript-language-server"] {
        fake.say(Event::Tool { name: tool.into(), state: ToolState::Starting }, &mut screen);
    }
    // The panel has a button to stop too.
    screen.press("alt-5 alt-5 ctrl-k").type_text(&"a".repeat(60)).press("ctrl-enter");
    fake.settle(&mut screen);
    let top = [
        "folder:project",
        &format!("branch:{branch}"),
        "program is:Running",
        &format!("button:Program: {name}"),
        "button:Debug",
        "button:Stop",
    ];
    let bottom = [
        &format!("path:project / {name}"),
        "work:Loading clangd, typescript-language-server…",
        &format!("work:Committed: {}…", "a".repeat(50)),
        "breakpoint:The debugger has no place for this breakpoint yet",
        "caret:1:1",
        "ending:LF",
        "button:Theme: Slate",
        "button:Mode: System",
    ];
    for width in [px(1200.0), px(640.0), ui::LEAST_SIZE.width] {
        screen.cx.simulate_resize(size(width, px(400.0)));
        for bar in [&top[..], &bottom[..]] {
            let mut free_from = px(0.0);
            for part in bar {
                let place = screen.cx.debug_bounds(part.to_string().leak()).unwrap_or_else(|| panic!("no {part}"));
                assert!(place.left() >= free_from && place.right() <= width, "{part} is at {place:?} of {width}");
                free_from = place.right();
            }
        }
    }
}
