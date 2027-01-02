//! The small window that says what is known about a name: what is wrong there, and what the language server says about it.

use crate::command_list::run;
use crate::fake::{FOLDER, Fake, LARGE, path};
use crate::screen::{Screen, empty_folder};
use crate::terminals::started;
use gpui::{
    Bounds, ClipboardItem, Modifiers, MouseButton, OperatingSystem, Pixels, ScrollDelta, ScrollEvent, point, px,
};
use proptest::prelude::*;
use protocol::{Completion, Diagnostic, Event, Failure, LanguageAsk, Response, Severity, TextEdit, ToolState};
use text::Point;

const TEXT: &str = "one two(three)\n\nfour";
const FIRST: &str = "message at its place:first";
const ASKING: &str = "note:Asking ty…";

/// A window with `a.py` in front. There is also `b.py`.
struct Page {
    fake: Fake,
    screen: Screen,
    /// Where the text is.
    area: Bounds<Pixels>,
}

impl Page {
    fn open(text: &str) -> Self {
        let fake = Fake::with_files(&[("a.py", text), ("b.py", "elsewhere")]);
        let mut screen = fake.open(&empty_folder("documentation"));
        screen.double_click("tree:a.py");
        fake.work(&mut screen);
        let area = screen.cx.debug_bounds("text").unwrap();
        Self { fake, screen, area }
    }

    fn report(&mut self, line: u32, columns: (u32, u32), message: &str) {
        let [start, end] = [columns.0, columns.1].map(|utf16| Point { line, utf16 });
        let (severity, source) = (Severity::Error, "ty".into());
        let items = vec![Diagnostic { start, end, severity, message: message.into(), source, code: None }];
        let (tool, path) = ("ty".into(), path("a.py"));
        let event = Event::Diagnostics { tool, path, version: None, items, unchecked_types: None };
        self.fake.say(event, &mut self.screen);
    }

    /// The places that the server is asked about, and nothing but documentation may be asked for.
    fn questions(&self) -> Vec<(u32, u32)> {
        let questions = self.fake.questions().into_iter();
        let place = |(at, ask): (protocol::Place, LanguageAsk)| {
            assert_eq!((at.path, ask), (path("a.py"), LanguageAsk::Hover));
            (at.point.line, at.point.utf16)
        };
        questions.map(place).collect()
    }

    fn answer(&mut self, text: &str) {
        self.fake.answer(Ok(Response::Documentation(text.into())), &mut self.screen);
    }

    fn documentation(&mut self) -> Option<String> {
        self.screen.documentation()
    }

    /// The line numbers have one digit.
    fn place(&self, line: u32, column: u32) -> gpui::Point<Pixels> {
        self.area.origin + point(px(7.8) * (column as f32 + 4.5), px(22.0) * (line as f32 + 0.5))
    }

    fn move_to(&mut self, place: gpui::Point<Pixels>) {
        self.screen.cx.simulate_mouse_move(place, None, Modifiers::none());
    }

    fn rest_on(&mut self, line: u32, column: u32) {
        self.move_to(self.place(line, column));
        self.screen.wait(600);
    }

    fn scroll(&mut self, position: gpui::Point<Pixels>, rows: f32) {
        let delta = ScrollDelta::Pixels(point(px(0.0), px(-22.0) * rows));
        self.screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    }

    fn bounds(&mut self, name: &'static str) -> Bounds<Pixels> {
        self.screen.cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is not on the screen"))
    }
}

#[test]
fn a_key_shows_what_is_wrong_and_then_the_documentation() {
    let mut page = Page::open(TEXT);
    page.report(0, (4, 7), "first");
    page.screen.press("right right right right right right").press("ctrl-q");
    assert_eq!(page.questions(), [(0, 4)], "the start of the name");
    assert!(
        page.screen.sees(FIRST) && page.documentation().is_none(),
        "nobody waits for the server to see the problem"
    );
    page.answer("# two\n\nIt is **2**.");
    assert_eq!(page.documentation().as_deref(), Some("# two\n\nIt is **2**."));
    let problem = page.bounds(FIRST);
    assert!(problem.bottom() <= page.bounds("documentation").top());
    // It is just as good behind the name.
    page.screen.press("right ctrl-q");
    assert_eq!(page.questions(), [(0, 4)]);
}

#[test]
fn the_window_goes_when_the_user_goes_on() {
    for (keys, text) in [("escape", TEXT), ("x", "xone two(three)\n\nfour"), ("right", TEXT), ("ctrl-tab", "elsewhere")]
    {
        let mut page = Page::open(TEXT);
        page.screen.double_click("tree:b.py");
        page.fake.work(&mut page.screen);
        page.screen.press("ctrl-tab ctrl-q");
        page.answer("one");
        assert_eq!(page.documentation().as_deref(), Some("one"));
        page.screen.press(keys).shows(text);
        assert!(!page.screen.sees("popup"), "{keys}");
        page.screen.check_keyboard();
    }
}

#[test]
fn ctrl_f1_shows_only_the_problems() {
    let mut page = Page::open(TEXT);
    page.report(0, (0, 3), "first");
    page.screen.press("ctrl-f1");
    assert!(page.screen.sees(FIRST) && page.questions().is_empty());
}

#[test]
fn each_system_has_its_key() {
    for (os, key) in
        [(OperatingSystem::Linux, "ctrl-q"), (OperatingSystem::Windows, "ctrl-q"), (OperatingSystem::Mac, "f1")]
    {
        let fake = Fake::with_files(&[("a.py", TEXT)]);
        let mut screen = Screen::on(os, fake.connect(), &empty_folder("documentation"));
        screen.open_folder(FOLDER);
        screen.click("button:Trust");
        fake.work(&mut screen);
        screen.double_click("tree:a.py");
        fake.work(&mut screen);
        screen.press_exactly(key);
        assert_eq!(fake.questions()[0].1, LanguageAsk::Hover, "{key} on {os:?}");
    }
}

/// The key gets a line for each reason, below what is wrong there. The mouse often rests somewhere by chance, so it says nothing.
#[test]
fn without_documentation_only_the_key_says_why() {
    let answers = [
        (Ok(Response::Documentation(String::new())), "note:Nothing is known about this."),
        (Err(Failure::Failed("ty is still loading".into())), "note:ty is still loading"),
        (Err(Failure::Unsupported("superedit has no server for this".into())), "note:superedit has no server for this"),
    ];
    for (answer, note) in answers {
        let mut page = Page::open(TEXT);
        page.screen.press("ctrl-q");
        page.fake.answer(answer.clone(), &mut page.screen);
        assert!(page.screen.sees(note) && page.documentation().is_none());
        page.report(0, (0, 3), "first");
        page.screen.press("ctrl-q");
        page.fake.answer(answer.clone(), &mut page.screen);
        assert!(page.bounds(FIRST).bottom() <= page.bounds(note.to_owned().leak()).top());
        page.screen.press("escape");
        for (column, is_wrong) in [(1, true), (5, false)] {
            page.rest_on(0, column);
            page.fake.answer(answer.clone(), &mut page.screen);
            assert!(page.screen.sees(FIRST) == is_wrong && !page.screen.sees(note));
        }
    }
}

#[test]
fn a_text_that_no_server_knows_is_not_asked_about() {
    let fake = Fake::with_files(&[("a.py", TEXT)]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("documentation"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("ctrl-q");
    assert!(screen.sees("note:Language servers are off until you trust this folder."));

    let mut page = Page::open(TEXT);
    page.screen.press("alt-insert ctrl-q");
    assert!(page.screen.sees("note:Language servers know only files. Save this text first."));
    page.screen.press("ctrl-f4");
    page.fake.write("b.py", Some(&format!("{LARGE}the rest")));
    page.screen.double_click("tree:b.py");
    page.fake.work(&mut page.screen);
    page.screen.press("ctrl-q");
    let reason = "it is larger than 8 MiB, and only the first 8 MiB are shown";
    assert!(page.screen.sees(&format!("note:Language servers do not know this text: {reason}.")));
    assert!(fake.questions().is_empty() && page.questions().is_empty());
}

#[test]
fn the_mouse_asks_only_when_it_rests_on_a_name() {
    let mut page = Page::open(TEXT);
    for column in [0, 1, 4, 5, 9] {
        page.move_to(page.place(0, column));
        page.screen.wait(400);
    }
    assert!(page.questions().is_empty(), "it only passed by");
    // The space, the bracket, behind a name at the end, an empty line and below the text. Then the line numbers.
    for (line, column) in [(0, 3), (0, 7), (2, 5), (1, 0), (3, 1)] {
        page.rest_on(line, column);
        assert!(page.questions().is_empty(), "{line}:{column}");
    }
    page.move_to(page.area.origin + point(px(10.0), px(10.0)));
    page.screen.wait(600);
    assert!(page.questions().is_empty());

    page.rest_on(0, 10);
    assert_eq!(page.questions(), [(0, 8)]);
    page.answer("three");
    assert_eq!(page.documentation().as_deref(), Some("three"));
    assert_eq!(page.screen.caret(), 0);
    // The same name again asks nothing, and another one gets its own window.
    page.rest_on(0, 11);
    assert!(page.questions().is_empty() && page.documentation().is_some());
    page.rest_on(2, 1);
    assert!(page.questions() == [(2, 0)] && page.documentation().is_none());
    page.answer("four");
    assert_eq!(page.documentation().as_deref(), Some("four"));
    page.rest_on(1, 5);
    assert!(!page.screen.sees("popup"));
}

/// With the button down, the user selects something.
#[test]
fn the_mouse_asks_nothing_while_it_drags() {
    let mut page = Page::open(TEXT);
    let place = page.place(0, 5);
    page.screen.cx.simulate_mouse_move(place, MouseButton::Left, Modifiers::none());
    page.screen.wait(600);
    assert!(page.questions().is_empty());
}

#[test]
fn nothing_opens_while_the_user_types() {
    let mut page = Page::open(TEXT);
    page.move_to(page.place(0, 5));
    page.screen.wait(400).type_text(" ").wait(600); // A letter would also ask for suggestions.
    assert!(page.questions().is_empty(), "it was typed before the mouse had rested");
    page.rest_on(0, 6);
    page.screen.type_text(" ");
    page.answer("two");
    assert!(!page.screen.sees("popup"), "it was typed before the answer came");
    // With the window open, the next letter goes into the text.
    page.rest_on(0, 7);
    page.answer("two");
    assert!(page.screen.sees("popup"));
    page.screen.type_text("x").shows("  xone two(three)\n\nfour");
    assert!(!page.screen.sees("popup"));
}

/// The window belongs to the mouse, so it does not matter that the keys go elsewhere. But every key closes it.
#[test]
fn the_mouse_asks_wherever_the_keyboard_is() {
    let mut page = Page::open(TEXT);
    page.screen.press("alt-1");
    page.rest_on(0, 1);
    page.answer("one");
    assert_eq!(page.documentation().as_deref(), Some("one"));
    page.screen.press("down");
    assert!(!page.screen.sees("popup"));
    page.screen.type_text("x").shows(TEXT);
}

#[test]
fn the_mouse_can_go_into_the_window() {
    let mut page = Page::open(TEXT);
    page.report(0, (4, 7), "first");
    page.rest_on(0, 5);
    // The documentation is still to come, and the mouse is over the problem by then.
    let place = page.bounds("popup").center();
    page.move_to(place);
    page.screen.wait(600);
    page.answer("two");
    assert!(page.screen.sees(FIRST) && page.documentation().as_deref() == Some("two"));
    // On its way, it stops for a moment beside the name.
    page.move_to(page.place(0, 13));
    page.screen.wait(300);
    let place = page.bounds("documentation").center();
    page.move_to(place);
    page.screen.wait(1000);
    assert!(page.documentation().is_some() && page.questions().is_empty());
}

/// But something that is selected there is still to be copied.
#[test]
fn the_window_goes_when_the_mouse_leaves_the_program() {
    for (by_mouse, selects, stays) in [(true, false, false), (true, true, true), (false, false, true)] {
        let mut page = Page::open(TEXT);
        if by_mouse {
            page.rest_on(0, 1);
        } else {
            page.screen.press("ctrl-q");
        }
        page.answer("one");
        if selects {
            let start = page.bounds("documentation").origin + point(px(1.0), px(11.0));
            page.screen.click_again(start, 1).click_again(start, 2);
        }
        page.screen.workspace.update(&mut page.screen.cx, |workspace, cx| {
            workspace.mouse_is_here = |_| false;
            cx.notify();
        });
        assert_eq!(page.screen.sees("popup"), stays, "by mouse: {by_mouse}, selects: {selects}");
    }
}

#[test]
fn a_resting_mouse_opens_nothing_beside_a_menu() {
    let mut page = Page::open(TEXT);
    page.screen.press("ctrl-g");
    assert!(page.screen.sees("picker"));
    page.rest_on(0, 1);
    assert!(page.questions().is_empty());
    page.screen.press("escape");
    page.rest_on(0, 5);
    assert_eq!(page.questions(), [(0, 4)]);

    let file = page.bounds("tree:b.py").center();
    page.screen.cx.simulate_mouse_down(file, MouseButton::Right, Modifiers::none());
    page.screen.cx.simulate_mouse_up(file, MouseButton::Right, Modifiers::none());
    assert!(page.screen.sees("command:New file"));
    page.rest_on(2, 1);
    assert_eq!(page.questions(), [(0, 4)]);
}

/// The places on the screen are those of the text before, which is longer.
#[test]
fn the_mouse_asks_nothing_about_a_text_that_is_not_drawn_yet() {
    let mut page = Page::open(TEXT);
    page.move_to(page.place(2, 1));
    page.screen.cx.cx.skip_drawing();
    page.fake.write("a.py", Some("new"));
    page.fake.work(&mut page.screen);
    page.screen.wait(600);
    assert!(page.questions().is_empty());
}

/// The mouse moves a little while the answer is on its way.
#[test]
fn the_mouse_asks_once_about_the_same_name() {
    let mut page = Page::open(TEXT);
    page.rest_on(0, 1);
    page.rest_on(0, 2);
    assert_eq!(page.questions(), [(0, 0)]);
    page.answer("one");
    assert_eq!(page.documentation().as_deref(), Some("one"));
    // After a key the answer would be dropped, so it asks again.
    page.rest_on(0, 5);
    page.screen.press("right");
    page.rest_on(0, 6);
    assert_eq!(page.questions(), [(0, 4), (0, 4)]);
}

/// The list is still to come when the mouse asks, and no key says that the user has gone on.
#[test]
fn an_answer_for_the_mouse_never_replaces_what_a_key_has_opened() {
    let mut page = Page::open(TEXT);
    page.screen.press("ctrl-space");
    page.rest_on(0, 5);
    assert_eq!(page.fake.questions().len(), 2);
    let start = Point { line: 0, utf16: 0 };
    let edits = vec![TextEdit { start, end: Point { utf16: 3, ..start }, insert: "ones".into() }];
    let list = Response::Completions(vec![Completion { label: "ones".into(), detail: None, edits }]);
    page.fake.answer(Ok(list), &mut page.screen);
    page.answer("two");
    assert!(page.screen.sees("chosen:ones:") && page.documentation().is_none());
}

/// The window of the mouse would go as soon as that moves, and nobody who has pressed a key expects that.
#[test]
fn a_key_takes_over_from_the_mouse() {
    let mut page = Page::open(TEXT);
    page.report(0, (0, 3), "first");
    page.rest_on(0, 1);
    page.screen.press("ctrl-q");
    page.answer("for the mouse");
    assert!(page.screen.sees(FIRST) && page.documentation().is_none());
    page.answer("for the key");
    page.move_to(page.place(1, 5));
    assert_eq!(page.documentation().as_deref(), Some("for the key"));
    // The caret is in the first name, and the mouse there or on another one.
    for column in [1, 5] {
        page.screen.press("escape");
        page.rest_on(0, column);
        page.answer("for the mouse");
        assert_eq!(page.documentation().as_deref(), Some("for the mouse"));
        page.screen.press("ctrl-q");
        assert!(page.documentation().is_none());
        assert!(page.screen.wait(500).sees(ASKING));
        page.answer("for the key");
        page.move_to(page.place(1, 5));
        assert_eq!(page.documentation().as_deref(), Some("for the key"));
    }
}

/// The mouse often rests somewhere by chance, so it says nothing.
#[test]
fn a_key_says_soon_that_the_answer_is_on_its_way() {
    let mut page = Page::open(TEXT);
    page.report(0, (0, 3), "first");
    page.screen.press("ctrl-q").wait(499);
    assert!(page.screen.sees(FIRST) && !page.screen.sees(ASKING));
    assert!(page.screen.wait(1).sees(ASKING) && page.screen.sees(FIRST));
    page.answer("one");
    assert!(!page.screen.sees(ASKING) && page.documentation().as_deref() == Some("one"));

    // A reason that stands at the bottom of the window already is not said again.
    let state = ToolState::Missing { hint: "install it".into() };
    page.fake.say(Event::Tool { name: "ty".into(), state }, &mut page.screen);
    page.screen.press("right right right right right ctrl-q").wait(500);
    assert!(page.screen.sees(ASKING));
    page.fake.answer(Err(Failure::Unsupported("install it".into())), &mut page.screen);
    assert!(!page.screen.sees("popup"));

    // The key again leaves the window as it is until something new comes.
    page.screen.press("ctrl-q");
    page.answer("two");
    page.screen.press("ctrl-q");
    assert_eq!(page.documentation().as_deref(), Some("two"));
    page.screen.wait(600);
    assert_eq!(page.documentation().as_deref(), Some("two"));
    page.answer("three");
    assert_eq!(page.documentation().as_deref(), Some("three"));

    page.screen.press("escape ctrl-q escape").wait(500);
    assert!(!page.screen.sees("popup"), "the user has gone on");
    page.rest_on(0, 5);
    assert_eq!(page.questions().len(), 2);
    assert!(!page.screen.wait(600).sees("popup"));
}

/// What was wrong can be solved while the answer is on its way.
#[test]
fn the_documentation_comes_with_the_newest_problems() {
    for by_mouse in [false, true] {
        let mut page = Page::open(TEXT);
        page.report(0, (0, 3), "first");
        if by_mouse {
            page.rest_on(0, 1);
        } else {
            page.screen.press("ctrl-q");
        }
        page.report(0, (0, 3), "second");
        page.answer("one");
        assert!(page.screen.sees("message at its place:second") && !page.screen.sees(FIRST));
        assert!(page.documentation().is_some());
    }
}

/// The window opens on the side where there is room for the documentation too, so nothing jumps while the user reads.
#[test]
fn the_window_stays_on_its_side_when_the_documentation_comes() {
    let long = "line\n".repeat(200);
    let mut page = Page::open(&"name\n".repeat(30));
    let mut sides = vec![];
    for line in 0..(page.area.size.height / px(22.0)) as u32 {
        page.report(line, (0, 4), "first");
        for text in ["short", &long] {
            page.rest_on(line, 1);
            let name = page.place(line, 1).y;
            let before = page.bounds("popup");
            sides.push(before.top() > name);
            page.answer(text);
            let window = page.bounds("popup");
            let is_still =
                if before.top() > name { before.top() == window.top() } else { before.bottom() == window.bottom() };
            assert!(is_still, "{line}: {before:?} {window:?}");
            assert_eq!(window.top() > name, sides[sides.len() - 1], "{line}");
            assert!(window.top() >= px(0.0) && window.bottom() <= px(600.0), "{line}");
            page.screen.press("escape");
        }
    }
    assert!(sides.is_sorted_by(|before, after| before >= after) && sides[0] && !sides[sides.len() - 1], "{sides:?}");
}

/// Whoever asked with a key does not lose the answer because the mouse lies somewhere.
#[test]
fn the_mouse_leaves_the_window_of_a_key_alone() {
    let mut page = Page::open(TEXT);
    page.screen.press("ctrl-q");
    page.answer("one");
    page.rest_on(0, 5);
    page.rest_on(1, 5);
    assert!(page.documentation().as_deref() == Some("one") && page.questions().is_empty());
}

#[test]
fn a_late_answer_is_dropped() {
    type GoOn = fn(&mut Page);
    let after: [(&str, GoOn); 6] = [
        ("a step", |page| _ = page.screen.press("right")),
        ("a step and back", |page| _ = page.screen.press("right left")),
        ("escape", |page| _ = page.screen.press("escape")),
        ("scrolling", |page| page.scroll(page.place(0, 1), 1.0)),
        ("another tab", |page| {
            page.screen.double_click("tree:b.py");
            page.fake.work(&mut page.screen);
        }),
        ("another text", |page| {
            page.fake.write("a.py", Some("new new new"));
            page.fake.work(&mut page.screen);
        }),
    ];
    for by_mouse in [false, true] {
        for (what, go_on) in after {
            let mut page = Page::open(TEXT);
            if by_mouse {
                page.rest_on(0, 1);
            } else {
                page.screen.press("ctrl-q");
            }
            go_on(&mut page);
            page.answer("one");
            assert!(!page.screen.sees("popup"), "{what}, by mouse: {by_mouse}");
        }
    }
    // The mouse has gone on to another name, whose answer comes first.
    let mut page = Page::open(TEXT);
    page.rest_on(0, 1);
    page.rest_on(0, 5);
    page.fake.answer_newest(Ok(Response::Documentation("two".into())), &mut page.screen);
    page.answer("one");
    assert_eq!(page.documentation().as_deref(), Some("two"));
    page.rest_on(0, 1);
    page.move_to(page.place(0, 3));
    page.answer("one");
    assert!(!page.screen.sees("popup"), "nothing is there now");
    // Now the window about the other name is open, and still waits for its documentation.
    page.report(0, (4, 7), "first");
    page.rest_on(0, 1);
    page.rest_on(0, 5);
    page.answer("one");
    assert!(page.screen.sees(FIRST) && page.documentation().is_none());
    page.answer("two");
    assert_eq!(page.documentation().as_deref(), Some("two"));
}

/// What the command in the list of all commands copies.
fn copied_from_the_list(screen: &mut Screen) -> Option<String> {
    screen.cx.write_to_clipboard(ClipboardItem::new_string("".into()));
    run(screen, "Copy");
    screen.cx.read_from_clipboard().and_then(|item| item.text())
}

#[test]
fn a_part_of_the_documentation_can_be_copied() {
    for by_mouse in [false, true] {
        let mut page = Page::open(TEXT);
        if by_mouse {
            page.rest_on(0, 1);
        } else {
            page.screen.press("ctrl-q");
        }
        page.answer("copy **this**\n\nand not this");
        let copied = |page: &mut Page| {
            page.screen.press("ctrl-c");
            page.screen.cx.read_from_clipboard().and_then(|item| item.text())
        };
        // Without a selection there, the line of the caret is copied as always.
        if !by_mouse {
            assert_eq!(copied(&mut page).as_deref(), Some("one two(three)\n"));
        }
        let start = page.bounds("documentation").origin + point(px(1.0), px(11.0));
        let end = start + point(px(7.8 * 13.0), px(0.0));
        page.screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        page.screen.cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        // The hand goes on, out of the window.
        let outside = page.place(0, 20);
        page.screen.cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        page.move_to(outside);
        page.screen.wait(600);
        assert_eq!(copied(&mut page).as_deref(), Some("copy **this**"));
        assert_eq!(copied_from_the_list(&mut page.screen).as_deref(), Some("copy **this**"));
        assert!(page.documentation().is_some(), "it is still open");
        // The keyboard has always been in the text.
        page.screen.type_text("x").shows("xone two(three)\n\nfour");
        assert!(!page.screen.sees("popup"));
    }
}

/// The mouse can open the window and select in it while the keyboard is in a panel.
#[test]
fn a_part_can_be_copied_wherever_the_keyboard_is() {
    for keys in ["alt-1", "alt-6", "ctrl-f", "alt-7"] {
        let mut page = Page::open(TEXT);
        page.screen.press(keys);
        if let [id] = page.fake.terminals()[..] {
            page.fake.respond(id, started());
            page.screen.cx.run_until_parked();
        }
        page.area = page.bounds("text"); // The bar that finds text is above it.
        page.rest_on(0, 1);
        page.answer("copy this");
        let start = page.bounds("documentation").origin + point(px(1.0), px(11.0));
        page.screen.click_again(start, 1).click_again(start, 2).press("ctrl-c");
        let copied = page.screen.cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("copy"), "{keys}");
        assert_eq!(copied_from_the_list(&mut page.screen).as_deref(), Some("copy"), "{keys}");
        page.screen.cx.write_to_clipboard(ClipboardItem::new_string("".into()));
        page.screen.click("button:All commands").type_text("copy").press("enter");
        let copied = page.screen.cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("copy"), "{keys}, with the button");
        assert!(page.documentation().is_some(), "{keys}");
        // In the field of the list, the key copies what is marked there.
        page.screen.press("ctrl-shift-p").type_text("find").press("ctrl-a ctrl-c escape");
        let copied = page.screen.cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("find"), "{keys}");
    }
}

#[test]
fn it_can_be_scrolled_and_goes_when_the_text_is() {
    let text = (0..100).map(|line| format!("line {line}\n")).collect::<String>();
    let mut page = Page::open(&format!("{TEXT}{}", "\n".repeat(50))); // So the line numbers have one more digit.
    for by_mouse in [false, true] {
        page.screen.press("ctrl-home down down");
        if by_mouse {
            page.rest_on(2, 2);
        } else {
            page.screen.press("ctrl-q");
        }
        page.answer(&text);
        let inside = page.bounds("documentation").center();
        page.scroll(inside, 50.0);
        assert!(page.documentation().is_some());
        // Its first line in view is another one now.
        let start = page.bounds("documentation").origin + point(px(1.0), px(11.0));
        page.screen.click_again(start, 1).click_again(start, 2).click_again(start, 3).press("ctrl-c");
        let copied = page.screen.cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref().map(str::trim), Some("line 50"));
        let outside = page.place(0, 1);
        page.scroll(outside, 1.0);
        assert!(!page.screen.sees("popup"));
        page.scroll(outside, -1.0);
    }
    // The mouse lies still while the text moves below it. That is no question.
    page.move_to(page.place(0, 2));
    page.screen.wait(400);
    page.scroll(page.place(0, 2), 0.1);
    page.screen.wait(600);
    assert!(page.questions().is_empty());
}

/// It is as large as its text, and there is always room for some of it and for some of the problem.
#[test]
fn a_long_text_leaves_half_of_the_window_free() {
    let mut page = Page::open(TEXT);
    page.screen.press("ctrl-q");
    page.answer("one\ntwo");
    let small = page.bounds("documentation").size;
    assert!(small.height == px(44.0) && small.width < px(60.0), "{small:?}");
    page.screen.press("ctrl-q");
    page.answer(&"word ".repeat(150));
    let wrapped = page.bounds("documentation").size;
    page.screen.press("ctrl-q");
    page.answer(&"é".repeat(32));
    assert!(page.bounds("documentation").size.width < px(7.8 * 34.0), "it is no wider than other letters");
    page.screen.press("ctrl-q");
    page.answer(&"日".repeat(32));
    assert_eq!(page.bounds("documentation").size.height, px(22.0), "these are wider");
    page.screen.press("ctrl-q");
    page.answer("\t\t\t\tword");
    let tabs = page.bounds("documentation").size;
    assert_eq!(tabs.height, px(22.0), "a tab is wider than a letter");
    assert!(tabs.width > small.width && tabs.width < px(7.8 * 26.0), "{tabs:?}");
    assert!(wrapped.height == px(22.0 * 12.0) && wrapped.width == px(542.0), "{wrapped:?}");
    page.screen.press("ctrl-q");
    page.answer(&"line\n".repeat(14));
    assert_eq!(page.bounds("documentation").size.height, px(290.0), "part of the fourteenth row fits");
    page.report(0, (0, 3), &"line\n".repeat(200));
    page.screen.press("ctrl-q");
    page.answer(&"line\n".repeat(200));
    let (window, text) = (page.bounds("popup"), page.bounds("documentation"));
    assert_eq!(window.size.height, px(300.0));
    // Half of what the button for fixes leaves.
    assert!(text.size.height == px(128.0) && text.bottom() < window.bottom() && text.top() > window.top());
}

/// Nothing that a server writes is more than text, and it changes nothing else.
#[test]
fn everything_is_shown_as_text() {
    let texts = [
        "x".repeat(64 * 1024),
        format!("```python\n{}```", "print('a')\n".repeat(6_000)),
        "a\u{0}b\u{1b}[31mc\u{7}\u{8}d\te".into(),
        "\u{202e}abc\u{202c} \u{5d0}\u{5d1}\u{5d2} \u{2067}x\u{2069} \u{200b}|".into(),
        "<img src=\"https://example.com/a.png\"><script>alert(1)</script>".into(),
        "[a link](https://example.com) ![a picture](file:///a.png)".into(),
        "> ".repeat(30_000),
        "* ".repeat(30_000),
        "#".repeat(60_000),
        "日本語 😀 ".repeat(1_000),
    ];
    let mut page = Page::open(TEXT);
    for text in texts {
        page.screen.press("ctrl-q");
        page.answer(&text);
        assert!(page.documentation().as_ref() == Some(&text), "{:.20}", text);
        let inside = page.bounds("documentation").center();
        page.scroll(inside, 1000.0);
        page.screen.command_click(inside);
        assert!(page.documentation().is_some() && page.questions().is_empty(), "{:.20}", text);
        page.screen.shows(TEXT);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn no_documentation_stops_the_editor(
        text in r"([a-z ]{0,9}|```|\*|_|#|>|<|\[|\]|\(|\)|\t|\r|\n|\x1b|\u{202e}|\u{301}|é|日|😀|-|1\.|\||~~~|=){1,60}",
    ) {
        let mut page = Page::open(TEXT);
        page.screen.press("ctrl-q");
        page.answer(&text);
        prop_assert_eq!(page.documentation(), (!text.is_empty()).then_some(text));
        page.screen.type_text("x").shows("xone two(three)\n\nfour");
    }
}
