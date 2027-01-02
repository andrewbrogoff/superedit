//! Indenting a file as the `.editorconfig` of its project has it. What such a file can say is tested in the `backend` crate.

use crate::fake::{Fake, Repo, hunk, path};
use crate::real::Story;
use crate::screen::{Screen, empty_folder};
use crate::themes::Window;
use gpui::{Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, point, px};
use protocol::{ChangeKind, FileStatus, LanguageAsk, Request, Side, ToBackend};
use std::fs;
use ui::Choice;

const RULES: &str = ".editorconfig";

fn open(rules: &str, name: &str, text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[(RULES, rules), (name, text), ("other.py", "other")]);
    let mut screen = fake.open(&empty_folder("indentation"));
    screen.double_click(format!("tree:{name}").leak());
    fake.work(&mut screen);
    (fake, screen)
}

#[test]
fn tab_shift_tab_backspace_and_enter_do_what_the_project_says() {
    const SPACES: &str = "if a:\n    if b:\n        c\n";
    const TABS: &str = "if a:\n\tif b:\n\t\tc\n";
    // The keys are pressed at the start of the text, and only the start of the new text is compared.
    for (rules, name, text, keys, expected) in [
        ("", "a.py", "", "tab", "    "),
        ("indent_size = 2", "a.py", "", "tab", "  "),
        ("indent_style = tab", "a.py", "", "tab", "\t"),
        // The text says something else. It stays as it is, and only what is new follows the project.
        ("indent_style = tab", "a.py", SPACES, "tab", "\tif a:\n    if b:"),
        ("indent_style = space\nindent_size = 3", "a.py", TABS, "tab", "   if a:\n\tif b:"),
        ("indent_style = tab", "a.py", SPACES, "end enter", "if a:\n\t\n    if b:"),
        // Only half of it is said, and the text knows the rest.
        ("indent_size = 2", "a.py", TABS, "tab", "\tif a:"),
        ("indent_size = 2", "a.py", SPACES, "tab", "  if a:"),
        ("indent_style = space", "a.py", "if a:\n  b\nc", "ctrl-end tab", "if a:\n  b\nc  "),
        ("indent_style = space", "a.py", TABS, "tab", "    if a:"),
        ("indent_style = space", "a.json", "[\n\t1\n]", "tab", "  ["),
        ("indent_style = space\nindent_size = 2", "Makefile", "", "tab", "\t"),
        // One level less, whatever the line has.
        ("indent_size = 3", "a.py", "        a", "shift-tab", "     a"),
        ("indent_size = 3", "a.py", "\t\ta", "shift-tab", "\ta"),
        ("indent_style = tab\ntab_width = 2", "a.py", "        a", "shift-tab", "      a"),
        ("indent_style = tab", "a.py", "        a", "shift-tab", "    a"),
        ("indent_style = space\nindent_size = 3", "a.py", "         a", "home backspace", "      a"),
        ("indent_style = tab\ntab_width = 2", "a.py", "        a", "home backspace", "      a"),
        ("indent_style = tab\ntab_width = 2", "a.py", "\t\ta", "home backspace", "\ta"),
    ] {
        let (_, mut screen) = open(&format!("[*]\n{rules}"), name, text);
        screen.shows(text).press(keys);
        assert!(screen.text().starts_with(expected), "{rules} {name} {keys}: {:?}", screen.text());
    }
}

/// Only TypeScript's server asks for it.
#[test]
fn the_tool_that_reformats_hears_the_same() {
    for (rules, expected) in [
        ("indent_style = space\nindent_size = 3", (3, true)),
        ("indent_style = tab\ntab_width = 8", (8, false)),
        ("indent_style = tab\nindent_size = 2", (2, false)),
    ] {
        let (fake, mut screen) = open(&format!("[*]\n{rules}"), "a.py", "if a:\n    b\n");
        screen.press("ctrl-alt-l");
        let (tab, spaces) = expected;
        assert_eq!(fake.questions().remove(0).1, LanguageAsk::Format { tab, spaces });
    }
}

/// The files that the window has asked about since the last time.
fn asked(fake: &Fake) -> Vec<String> {
    let about = |message: ToBackend| match message {
        ToBackend::Request { body: Request::Indentation { path }, .. } => Some(path),
        _ => None,
    };
    std::mem::take(&mut fake.state().received).into_iter().filter_map(about).collect()
}

#[test]
fn files_follow_the_rules_when_those_change_and_when_they_come_to_the_front() {
    let (fake, mut screen) = open("[a.py]\nindent_size = 2\n[b.py]\nindent_size = 3", "a.py", "");
    let tab = |screen: &mut Screen| {
        let text = screen.press("tab").text();
        screen.press("ctrl-z");
        text.len()
    };
    assert_eq!((asked(&fake), tab(&mut screen)), (vec![path("a.py")], 2));
    // Nothing is asked again without a reason.
    screen.type_text("x").press("ctrl-z");
    fake.write("other.py", Some("changed"));
    fake.settle(&mut screen);
    assert_eq!(asked(&fake), [""; 0]);

    fake.write(RULES, Some("[a.py]\nindent_size = 5\n[other.py]\nindent_size = 6"));
    fake.settle(&mut screen);
    assert_eq!((asked(&fake), tab(&mut screen)), (vec![path("a.py")], 5));
    // This one is not in front when the rules change once more.
    screen.double_click("tree:other.py");
    fake.settle(&mut screen);
    fake.write(RULES, Some("[a.py]\nindent_size = 7"));
    fake.settle(&mut screen);
    screen.click("tab:a.py");
    fake.settle(&mut screen);
    assert_eq!(tab(&mut screen), 7);
    fake.write(RULES, None);
    fake.settle(&mut screen);
    assert_eq!(tab(&mut screen), 4);

    // Rules above the open folder are not watched. They are read again with everything else when the user comes back.
    asked(&fake);
    screen.cx.deactivate_window();
    screen.cx.update(|window, _| window.activate_window());
    fake.settle(&mut screen);
    assert_eq!(asked(&fake), [path("a.py")]);
}

/// Where the first painted letter of this kind is.
fn place_of(window: &mut Window, letter: char) -> Option<Point<Pixels>> {
    let glyphs = window.picture().glyphs;
    glyphs.into_iter().find(|glyph| glyph.is_code && glyph.character == letter).map(|glyph| glyph.place)
}

/// From the left edge of the window.
fn left_of(window: &mut Window, letter: char) -> Option<Pixels> {
    place_of(window, letter).map(|place| place.x)
}

#[test]
fn a_tab_is_drawn_as_wide_as_the_project_says_and_the_caret_stays_in_view() {
    let mut window = Window::open(Choice::default());
    window.fake.state().repo = None;
    // Long enough that a wider tab pushes its end out of the window.
    window.fake.write("a.rs", Some(&format!("\t§{}¶", "\t".repeat(20))));
    window.trust();
    window.settle();
    window.press("ctrl-shift-n a . r s enter");
    window.settle();
    let set = |window: &mut Window, columns: u8| {
        window.fake.write(RULES, Some(&format!("[*]\ntab_width = {columns}")));
        window.settle();
    };
    set(&mut window, 1);
    let first = left_of(&mut window, '§').unwrap();
    set(&mut window, 9);
    let column = (left_of(&mut window, '§').unwrap() - first) / 8.0;
    assert!(column > px(5.0), "{column:?}");
    set(&mut window, 4);
    let off = left_of(&mut window, '§').unwrap() - first - column * 3.0;
    assert!(off.abs() < px(1.0), "{off:?}"); // Letters are painted at whole pixels.
    window.press("end");
    assert!(left_of(&mut window, '¶').is_some());
    set(&mut window, 16);
    assert!(left_of(&mut window, '¶').is_some(), "the caret behind it is out of view");
}

/// Markdown is wrapped. With wider tabs, its lines need more rows, also those that were measured before.
#[test]
fn lines_are_wrapped_at_the_width_of_the_project() {
    let mut window = Window::open(Choice::default());
    window.fake.write("a.md", Some(&format!("{}§", "\t".repeat(40))));
    window.trust();
    window.settle();
    window.press("ctrl-shift-n a . m d enter");
    let tops = [1, 16, 1].map(|columns| {
        window.fake.write(RULES, Some(&format!("[*]\ntab_width = {columns}")));
        window.settle();
        place_of(&mut window, '§').expect("it is in view").y
    });
    assert!(tops[1] > tops[0] + px(22.0 * 3.0) && tops[2] == tops[0], "{tops:?}");
}

/// A file with one change, and what the project says about tabs.
fn with_a_change(rules: &str) -> Window {
    let mut window = Window::open(Choice::default());
    window.fake.write(RULES, Some(rules));
    window.fake.write("a.rs", Some("\t§"));
    let mut repo = Repo::default();
    *repo.hunks(&path("a.rs"), Side::Unstaged) = vec![hunk(0, 0, "+\t§")];
    repo.files = vec![FileStatus { path: path("a.rs"), staged: None, unstaged: Some(ChangeKind::Modified) }];
    window.fake.state().repo = Some(repo);
    window.trust();
    window.settle();
    window
}

#[test]
fn a_tab_is_as_wide_among_the_changes_as_in_the_file() {
    let mut window = with_a_change("[*]\ntab_width = 1");
    window.press("alt-0 down down down enter");
    window.settle();
    let first = left_of(&mut window, '§').expect("the change is shown");
    window.fake.write(RULES, Some("[*]\ntab_width = 9"));
    window.settle();
    assert!(left_of(&mut window, '§').unwrap() > first + px(8.0 * 5.0));
    // From the changes to the file, which was not open, and back to the changes.
    for keys in ["enter", "alt-0 enter"] {
        window.press(keys);
        window.settle();
        let place = left_of(&mut window, '§').unwrap();
        window.fake.write(RULES, Some(&format!("# {keys}\n[*]\ntab_width = 9")));
        window.settle();
        assert_eq!(left_of(&mut window, '§').unwrap(), place, "{keys}");
    }
}

/// The two have the same path, but the changes have to hear the width too.
#[test]
fn the_changes_of_an_open_file_have_its_tabs_at_once() {
    let mut window = with_a_change("[*]\ntab_width = 9");
    window.press("ctrl-shift-n a . r s enter");
    window.settle();
    window.press("alt-0 down down down enter");
    window.settle();
    let place = left_of(&mut window, '§').unwrap();
    window.fake.write(RULES, Some("# The same again.\n[*]\ntab_width = 9"));
    window.settle();
    assert_eq!(left_of(&mut window, '§').unwrap(), place);
}

/// How far the text goes depends on the width of its tabs.
#[test]
fn the_end_of_a_long_change_with_wide_tabs_can_be_reached() {
    let mut window = Window::open(Choice::default());
    window.fake.write(RULES, Some("[*]\ntab_width = 16"));
    let mut repo = Repo::default();
    *repo.hunks(&path("a.rs"), Side::Unstaged) = vec![hunk(0, 0, &format!("+§{}¶", "\t".repeat(40)))];
    repo.files = vec![FileStatus { path: path("a.rs"), staged: None, unstaged: Some(ChangeKind::Modified) }];
    window.fake.state().repo = Some(repo);
    window.trust();
    window.settle();
    window.press("alt-0 down down down enter");
    window.settle();
    let position = point(left_of(&mut window, '§').unwrap(), px(200.0));
    let delta = ScrollDelta::Lines(point(-9000.0, 0.0));
    window.send(ScrollEvent { position, delta, ..Default::default() });
    assert!(left_of(&mut window, '¶').is_some_and(|place| place > position.x), "its end is out of view");
    // With narrower tabs, the line ends further to the left.
    window.fake.write(RULES, Some("[*]\ntab_width = 1"));
    window.settle();
    assert!(left_of(&mut window, '¶').is_some(), "nothing of it is in view");
}

/// Of a very long line, only the part in view is drawn. The tabs in it must end where they would in the whole line.
#[test]
fn tabs_far_along_a_long_line_have_their_width() {
    let mut window = Window::open(Choice::default());
    window.fake.state().repo = None;
    window.fake.write("a.rs", Some(&format!("{}¤§\t¶", "x".repeat(20_000))));
    window.trust();
    window.settle();
    window.press("ctrl-shift-n a . r s enter");
    window.settle();
    window.press("end");
    // The part that is drawn begins where the tabs of the first three would begin too.
    for tab in [3, 5, 7, 11] {
        window.fake.write(RULES, Some(&format!("[*]\ntab_width = {tab}")));
        window.settle();
        let [first, second, last] = ['¤', '§', '¶'].map(|letter| left_of(&mut window, letter).unwrap());
        // The tab begins at column 20,002, and ends at the next that `tab` divides.
        let wanted = (20_002 / tab + 1) * tab - 20_001;
        // The screen paints each letter at a whole pixel.
        let columns = (last - second) / (second - first);
        assert!((columns - wanted as f32).abs() < 0.5, "{tab}: {columns} and not {wanted}");
    }
}

#[test]
fn whoever_reads_far_from_the_caret_stays_there() {
    let text: String = ('a'..='z').cycle().take(500).map(|letter| format!("\t{letter}\n")).collect();
    let (fake, mut screen) = open("[*]\ntab_width = 2", "a.py", &text);
    let position = screen.cx.debug_bounds("text").unwrap().center();
    let delta = ScrollDelta::Lines(point(0.0, -300.0));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    fake.write(RULES, Some("[*]\ntab_width = 8"));
    fake.settle(&mut screen);
    screen.cx.simulate_click(position, Modifiers::none());
    let line = screen.text()[..screen.caret()].matches('\n').count();
    assert!(line > 200, "the text went back to line {line}");
}

/// The real backend finds the file, and its watcher sees that another program changes it.
#[test]
fn a_change_of_the_rules_on_the_disk_is_followed() {
    let folder = empty_folder("indentation-project");
    fs::write(folder.join("main.py"), "").unwrap();
    fs::write(folder.join(RULES), "root = true\n[*.py]\nindent_size = 2").unwrap();
    let mut story = Story::open(folder, empty_folder("state"), "Do not trust");
    story.sees("tree:main.py").screen.double_click("tree:main.py");
    story.sees("tab:main.py");
    let tab = |columns: usize| {
        move |screen: &mut Screen| {
            let typed = screen.press("tab").text().len();
            screen.press("ctrl-z");
            typed == columns
        }
    };
    story.until("Tab goes 2 columns", tab(2));
    fs::write(story.folder.join(RULES), "root = true\n[*.py]\nindent_size = 3").unwrap();
    story.until("Tab goes 3 columns", tab(3));
    story.end();
}
