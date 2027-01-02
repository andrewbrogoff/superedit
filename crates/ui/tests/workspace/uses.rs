//! The uses of a name in the Search panel. The test plays the language server, and `real_servers.rs` of `lsp` asks the real ones.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use crate::search::{file, line, says};
use protocol::{Event, Failure, FileMatches, LanguageAsk, Request, Response, ToBackend};

const TEXT: &str = "def one(): pass\none() + one()\n";
const ASKING: &str = "notice:ty is still looking for the uses of one";

/// Opens a window with `a.py` in front. The caret is behind `def `.
fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", TEXT), ("src/b.py", "from a import one\n"), ("notes.txt", "one")]);
    let mut screen = fake.open(&empty_folder("uses"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("right right right right");
    (fake, screen)
}

fn library() -> String {
    if cfg!(windows) { r"C:\aaa\lib.py" } else { "/aaa/lib.py" }.into()
}

/// What ty finds, sorted by the paths. The library is before the open folder then.
fn found() -> Vec<FileMatches> {
    let a = vec![line(0, "def one(): pass", "one"), line(1, "one() + one()", "one")];
    let b = vec![line(0, "from a import one", "one")];
    vec![file(&library(), vec![line(8, "  one = a.one", "one")]), file(&path("a.py"), a), file(&path("src/b.py"), b)]
}

fn uses(files: Vec<FileMatches>) -> Result<Response, Failure> {
    Ok(Response::Uses { files, left_out: vec![], more: false, warning: None })
}

/// What was searched as text, in order.
fn searched(fake: &Fake) -> Vec<String> {
    fake.take_messages();
    let search = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::Search { query, .. }, .. } => Some(query.text.clone()),
        _ => None,
    };
    fake.state().received.iter().filter_map(search).collect()
}

/// How many questions were cancelled.
fn cancelled(fake: &Fake) -> usize {
    fake.take_messages();
    fake.state().received.iter().filter(|message| matches!(message, ToBackend::Cancel { .. })).count()
}

#[test]
fn the_key_lists_the_uses_and_enter_goes_to_one_and_back() {
    let (fake, mut screen) = open();
    screen.press("alt-f7");
    let [(at, LanguageAsk::Uses)] = &fake.questions()[..] else { panic!("{:?}", fake.questions()) };
    assert_eq!((&at.path, at.point.line, at.point.utf16), (&path("a.py"), 0, 4));
    assert!(screen.sees("title:Uses of one") && !screen.sees("search fields"));
    says(&mut screen, "Asking ty…");
    assert!(!screen.sees("button:Search again"));
    fake.answer(uses(found()), &mut screen);
    says(&mut screen, "4 lines in 3 files");
    // The first line is chosen, and the library is below the files of the folder.
    assert!(screen.sees("keyboard:a.py:1:one:def one(): pass") && screen.sees("found:a.py:2:one:one() + one()"));
    let rows = ["found in:a.py", "found in:src/b.py", &format!("found in:{}", library())];
    let rows = rows.map(|row| screen.place(&row.replace('/', std::path::MAIN_SEPARATOR_STR)).expect(row).y);
    assert!(rows.is_sorted(), "{rows:?}");

    screen.press("down enter");
    assert!(screen.sees("caret:2:1"));
    screen.press("ctrl-alt-left");
    assert!(screen.sees("caret:1:5"));
    screen.press("alt-3 down down enter");
    fake.work(&mut screen);
    assert!(screen.sees("front:b.py") && screen.sees("caret:1:15"));
    screen.click("found:a.py:1:one:def one(): pass");
    assert!(screen.sees("front:a.py") && screen.sees("caret:1:5"));
}

#[test]
fn reasons_that_are_known_at_once_open_no_panel() {
    let (fake, mut screen) = open();
    let check = |screen: &mut Screen, reason: &str| {
        screen.press("alt-f7");
        assert!(screen.sees(&format!("note:{reason}")) && !screen.sees("lower panel"), "{reason}");
        assert!(fake.questions().is_empty(), "{reason}");
    };
    screen.press("right right right right");
    check(&mut screen, "There is no name here.");
    screen.press("alt-insert").type_text("one");
    check(&mut screen, "Language servers know only files. Save this text first.");
    screen.double_click("tree:notes.txt");
    fake.work(&mut screen);
    check(&mut screen, "No language server knows this kind of file.");

    let mut screen = Screen::open(fake.connect(), &empty_folder("uses"), crate::fake::FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    check(&mut screen, "Language servers are off until you trust this folder.");
}

#[test]
fn the_panel_says_what_became_of_the_question() {
    let (fake, mut screen) = open();
    let mut answer = |result| {
        screen.press("escape alt-f7");
        fake.answer(result, &mut screen);
        assert!(screen.sees("button:Search again") && screen.sees("button:Back to the search"));
    };
    answer(uses(vec![]));
    answer(Err(Failure::Failed("ty is not running".into())));
    answer(Err(Failure::Stale));
    let warning = "Some may be missing.";
    let left_out = vec![("could not be read".into(), 2)];
    answer(Ok(Response::Uses { files: found(), left_out, more: true, warning: Some(warning.into()) }));
    says(&mut screen, "4 lines in 3 files. There are more");
    assert!(screen.sees(&format!("warning:{warning}")));
    assert!(screen.sees("left out:2 files were not shown:2 could not be read"));
    // What was said about the last answer goes with the next question.
    screen.press("escape alt-f7");
    assert!(!screen.sees(&format!("warning:{warning}")) && !screen.sees("found in:a.py"));
    fake.answer(uses(vec![]), &mut screen);
    says(&mut screen, "No uses were found");
    // There is nothing to choose in the list, so the keyboard stays in the text.
    screen.type_text("x");
    assert!(screen.text().starts_with("def xone"));
    screen.press("alt-f7");
    fake.answer_newest(Err(Failure::Stale), &mut screen); // The letter has asked for suggestions.
    assert!(screen.sees("mistake:The uses are not known: a text was changed in the meantime"));
    says(&mut screen, "");
}

/// The list belongs to whoever still looks at it. Who goes on keeps the keyboard, and finds the list beside the text.
#[test]
fn only_who_waits_is_taken_to_the_list() {
    for (keys, is_waiting) in [("", true), ("right left", false), ("ctrl-shift-e", false)] {
        let (fake, mut screen) = open();
        screen.press("alt-f7");
        if !keys.is_empty() {
            screen.press(keys);
        }
        fake.answer(uses(found()), &mut screen);
        assert_eq!(screen.sees("keyboard:a.py:1:one:def one(): pass"), is_waiting, "{keys}");
        screen.check_keyboard();
    }
    // Another panel took its place in the meantime. The key shows the uses as they are by now, and hides them.
    let (fake, mut screen) = open();
    screen.press("alt-f7 alt-6");
    fake.answer(uses(found()), &mut screen);
    assert!(!screen.sees("title:Uses of one"));
    screen.press("alt-3");
    assert!(screen.sees("keyboard:a.py:1:one:def one(): pass"));
    screen.press("alt-3");
    assert!(!screen.sees("lower panel"));
}

#[test]
fn a_slow_question_can_be_cancelled_and_asked_again() {
    let (fake, mut screen) = open();
    screen.press("alt-f7").wait(2_000);
    assert!(screen.sees(ASKING));
    screen.press("escape");
    assert!(!screen.sees(ASKING) && cancelled(&fake) == 1);
    says(&mut screen, "Cancelled");
    fake.answer(uses(found()), &mut screen);
    says(&mut screen, "Cancelled");
    screen.click("button:Search again");
    fake.answer(uses(found()), &mut screen);
    says(&mut screen, "4 lines in 3 files");
}

/// Lines of the one before would stand below the wrong name.
#[test]
fn the_newest_question_is_the_only_one() {
    let (fake, mut screen) = open();
    screen.press("alt-f7").press("down home alt-f7");
    assert_eq!((fake.questions().len(), cancelled(&fake)), (2, 1));
    fake.answer(uses(vec![]), &mut screen);
    says(&mut screen, "Asking ty…");
    // A search for the text takes its place too, and its lines are not mixed with late uses.
    screen.press("ctrl-shift-f");
    assert!(screen.sees("title:Search") && screen.sees("Search:one") && cancelled(&fake) == 2);
    fake.answer(uses(found()), &mut screen);
    assert!(!screen.sees("found in:a.py"));

    // And the other way around.
    assert_eq!(searched(&fake), ["one"]);
    screen.press("escape alt-f7");
    assert_eq!(searched(&fake), ["one", ""], "the backend goes on with a search that nobody waits for");
    let id = fake.state().received.iter().find_map(|message| match message {
        ToBackend::Request { id, body: Request::Search { .. } } => Some(*id),
        _ => None,
    });
    fake.say(Event::Found { id: id.unwrap(), files: vec![file("c", vec![line(0, "one", "one")])] }, &mut screen);
    assert!(!screen.sees("found in:c"));
    says(&mut screen, "Asking ty…");
}

#[test]
fn the_last_search_comes_back() {
    let (fake, mut screen) = open();
    screen.press("ctrl-shift-f").type_text("pass").press("enter escape alt-f7");
    fake.answer(uses(found()), &mut screen);
    // The list has no field above it.
    screen.press("up up up");
    assert!(screen.sees("keyboard in:a.py"));
    screen.check_keyboard();
    // The panel keeps the uses until the user asks for something else.
    screen.press("escape alt-3");
    assert!(screen.sees("title:Uses of one") && screen.sees("keyboard in:a.py"));
    let before = searched(&fake).len();
    screen.click("button:Back to the search");
    assert!(screen.sees("title:Search") && screen.sees("Search:pass") && !screen.sees("found in:a.py"));
    assert_eq!(searched(&fake)[before..], ["pass"]);
    assert!(!screen.sees("button:Back to the search"));
}

/// The place moves with its text, also in a tab behind the others.
#[test]
fn an_edit_makes_the_list_old_and_it_can_be_asked_for_again() {
    let (fake, mut screen) = open();
    screen.press("alt-f7");
    fake.answer(uses(found()), &mut screen);
    assert!(!screen.sees("files have changed"));
    screen.press("escape home").type_text("\n  ");
    assert!(screen.sees("files have changed"));
    screen.double_click("tree:notes.txt");
    fake.work(&mut screen);
    screen.click("button:Search again");
    let [(at, LanguageAsk::Uses)] = &fake.questions()[..] else { panic!("{:?}", fake.questions()) };
    assert_eq!((&at.path, at.point.line, at.point.utf16), (&path("a.py"), 1, 6));
    fake.answer(uses(found()), &mut screen);
    assert!(!screen.sees("files have changed") && screen.sees("front:notes.txt"));

    // An edit while the server looks counts too.
    screen.click("button:Search again").click("tab:a.py").type_text("x");
    fake.answer(uses(found()), &mut screen);
    fake.answer(Ok(Response::Completions(vec![])), &mut screen); // What the letter has asked for.
    assert!(screen.sees("files have changed"));

    // By keyboard, the list keeps it.
    screen.press("alt-3 shift-tab shift-tab").press_button();
    fake.answer(uses(found()), &mut screen);
    screen.press("down");
    assert!(screen.sees("keyboard:a.py:2:one:one() + one()"));
    screen.click("tab:a.py");

    // The name is gone, or the tab.
    screen.press("ctrl-a delete").click("button:Search again");
    assert!(screen.sees("mistake:There is no name here.") && fake.questions().is_empty());
    screen.press("ctrl-z ctrl-s");
    fake.work(&mut screen);
    screen.press("ctrl-f4");
    assert!(!screen.sees("button:Search again") && screen.sees("found in:a.py"));
}

/// A server gets only the texts of its own language. It reads all others from the disk.
#[test]
fn an_unsaved_text_that_the_server_does_not_get_is_told() {
    let (fake, mut screen) = open();
    screen.double_click("tree:notes.txt");
    fake.work(&mut screen);
    screen.type_text("x").press("ctrl-tab alt-f7");
    let mut files = found();
    files.push(file(&path("notes.txt"), vec![line(0, "one", "one")]));
    fake.answer(uses(files), &mut screen);
    assert!(screen.sees("files have changed"));
    // Nothing is wrong with an unsaved text that it gets.
    let (fake, mut screen) = open();
    screen.press("end").type_text("x").press("home right right right right alt-f7");
    fake.answer(uses(found()), &mut screen);
    assert!(!screen.sees("files have changed"));
}

/// GNOME moves the window with Alt+F7.
#[test]
fn a_button_in_the_panel_does_the_same() {
    let (fake, mut screen) = open();
    screen.press("alt-3").click("button:Find uses");
    fake.answer(uses(found()), &mut screen);
    assert!(screen.sees("keyboard:a.py:1:one:def one(): pass") && !screen.sees("button:Find uses"));
    screen.press("escape ctrl-f4").click("button:Back to the search");
    assert!(!screen.sees("button:Find uses"), "no document is open");
}

#[test]
fn steps_go_through_the_uses_and_each_way_back_leads_to_the_start() {
    let (fake, mut screen) = open();
    screen.press("alt-f7");
    fake.answer(uses(found()), &mut screen);
    screen.press("ctrl-alt-down");
    assert!(screen.sees("found:1 of 4") && screen.sees("caret:1:5"));
    screen.press("ctrl-alt-down ctrl-alt-down");
    fake.work(&mut screen);
    assert!(screen.sees("found:3 of 4") && screen.sees("front:b.py") && screen.sees("caret:1:15"));
    screen.press("ctrl-alt-left");
    assert!(screen.sees("front:a.py") && screen.sees("caret:1:5") && !screen.sees("button:Go back"));
    screen.press("ctrl-alt-up");
    assert!(screen.sees("found:2 of 4") && screen.sees("caret:2:1"));
    screen.press("ctrl-alt-left");
    assert!(screen.sees("caret:1:5"), "the next steps have no way back");

    // Neither another question nor a click belongs to the steps before.
    screen.press("ctrl-alt-up right alt-f7");
    fake.answer(uses(found()), &mut screen);
    screen.press("ctrl-alt-down ctrl-alt-left");
    assert!(screen.sees("caret:1:6"), "the steps through another list have no way back");
    screen.press("ctrl-alt-down").click("found:a.py:1:one:def one(): pass").press("ctrl-alt-left");
    assert!(screen.sees("caret:2:1"), "a click has no way back");
}

#[test]
fn a_step_does_not_take_another_line_with_the_same_words_for_a_use() {
    let text = "def one(i):\n  i += 1\n  i += 1\ndef two(i):\n  i += 1\n";
    let fake = Fake::with_files(&[("a.py", text)]);
    let mut screen = fake.open(&empty_folder("uses"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("down right right alt-f7");
    let lines = vec![line(0, "def one(i):", "i"), line(1, "  i += 1", "i"), line(2, "  i += 1", "i")];
    fake.answer(uses(vec![file(&path("a.py"), lines)]), &mut screen);
    screen.press("ctrl-alt-down ctrl-alt-down");
    assert!(screen.sees("found:2 of 3") && screen.sees("caret:2:3"));
    screen.press("x ctrl-alt-down");
    assert!(screen.sees("found:3 of 3") && screen.sees("caret:3:3"));
}
