//! The panel that searches in all files, with a backend that sends the lines when the test says so. The tests of `backend` say what is
//! found.

use crate::buttons::hears;
use crate::command_list::run;
use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{px, size};
use protocol::{Event, Failure, FileMatches, MOST_FOUND_BYTES, Request, Response, ToBackend};
use std::path::MAIN_SEPARATOR_STR;
use text::{Match, Pattern, Point, Query};

const CODE: &str = "fn one() {}\nlet two = one();\n";

/// Opens a window with `a.rs` in front. The caret is at its start.
fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.rs", CODE), ("src/b.rs", "one more\n"), ("c", "")]);
    let mut screen = fake.open(&empty_folder("search"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    (fake, screen)
}

/// Every request to search, also for nothing: its number, what to look for, only in what, and the documents with unsaved text.
fn requests(fake: &Fake) -> Vec<(u64, Query, String, Vec<String>)> {
    let search = |message: &ToBackend| match message {
        ToBackend::Request { id, body: Request::Search { path, query, only, unsaved } } => {
            assert!(query.text.is_empty() || *path == crate::fake::FOLDER, "{path}");
            Some((*id, query.clone(), only.clone(), unsaved.clone()))
        }
        _ => None,
    };
    fake.state().received.iter().filter_map(search).collect()
}

/// Every search that the window has asked for.
fn asked(fake: &Fake, screen: &mut Screen) -> Vec<(u64, Query, String, Vec<String>)> {
    fake.work(screen);
    requests(fake).into_iter().filter(|(_, query, ..)| !query.text.is_empty()).collect()
}

/// How often the window has told the backend to end its search, which a search for nothing does.
fn ended(fake: &Fake, screen: &mut Screen) -> usize {
    fake.work(screen);
    requests(fake).iter().filter(|(_, query, ..)| query.text.is_empty()).count()
}

/// The number of the last search, and the text that it looks for.
fn last(fake: &Fake, screen: &mut Screen) -> (u64, String) {
    let (id, query, ..) = asked(fake, screen).pop().expect("nothing was searched");
    (id, query.text)
}

/// A line in which `found` was found. Lines count from 0 here, and from 1 on the screen.
pub fn line(number: u32, text: &str, found: &str) -> Match {
    let start = text.find(found).unwrap() as u32;
    let place = |utf16| Point { line: number, utf16 };
    Match { start: place(start), end: place(start + found.len() as u32), text: text.into(), cut: 0 }
}

pub fn file(path: &str, lines: Vec<Match>) -> FileMatches {
    FileMatches { path: path.into(), lines }
}

/// The lines of the two files with `one`, as the backend finds them.
fn found_one() -> Vec<FileMatches> {
    let in_a = vec![line(0, "fn one() {}", "one"), line(1, "let two = one();", "one")];
    vec![file("a.rs", in_a), file("src/b.rs", vec![line(0, "one more", "one")])]
}

fn all_searched() -> Result<Response, Failure> {
    Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: false })
}

/// Opens the panel, looks for `one`, and lets the backend find it in two files.
fn search_one() -> (Fake, Screen, u64) {
    let (fake, mut screen) = open();
    screen.press("ctrl-shift-f").type_text("one").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one() }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    (fake, screen, id)
}

#[track_caller]
pub fn says(screen: &mut Screen, words: &str) {
    assert!(screen.sees(&format!("search says:{words}")), "the panel does not say {words:?}");
}

/// A path from the open folder on, as this system writes it.
fn inside(name: &str) -> String {
    name.replace('/', MAIN_SEPARATOR_STR)
}

#[test]
fn the_key_opens_the_panel_with_the_word_at_the_caret_or_the_selection() {
    let (fake, mut screen) = open();
    screen.press("right right right ctrl-shift-f");
    assert!(screen.sees("Search:one") && screen.sees("lower panel"));
    let only_one = Query { text: "one".into(), ..Query::default() };
    assert_eq!(asked(&fake, &mut screen), [(1.max(last(&fake, &mut screen).0), only_one, String::new(), Vec::new())]);
    says(&mut screen, "Searching…");

    // The word is selected, so typing takes its place. Nothing is searched until the user stops.
    screen.type_text("t");
    assert_eq!(ended(&fake, &mut screen), 1, "the backend goes on with a search that nobody waits for");
    screen.type_text("w").wait(200).type_text("o").wait(249);
    assert!(screen.sees("Search:two"));
    assert_eq!((asked(&fake, &mut screen).len(), ended(&fake, &mut screen)), (1, 1));
    screen.wait(1);
    assert_eq!(last(&fake, &mut screen).1, "two");

    // Escape leaves the panel open, and the same word again searches nothing new.
    screen.press("escape shift-right shift-right ctrl-shift-f");
    assert!(screen.sees("Search:on"));
    assert_eq!((asked(&fake, &mut screen).len(), last(&fake, &mut screen).1), (3, "on".into()));
    screen.press("escape ctrl-shift-f");
    assert_eq!(asked(&fake, &mut screen).len(), 3);
    screen.press("escape").type_text("x").shows("fn xe() {}\nlet two = one();\n");
}

#[test]
fn the_word_at_the_last_caret_added_is_searched() {
    let (fake, mut screen) = open();
    screen.press_exactly(if cfg!(target_os = "macos") { "alt alt-down" } else { "ctrl ctrl-down" });
    screen.press("ctrl-shift-f");
    assert_eq!(last(&fake, &mut screen).1, "let");
}

#[test]
fn the_lines_come_file_by_file_and_enter_goes_to_what_was_found() {
    let (fake, mut screen) = open();
    screen.press("ctrl-shift-f").type_text("one").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one()[..1].to_vec() }, &mut screen);
    says(&mut screen, "Searching… 2 lines in 1 file");
    assert!(screen.sees("found in:a.rs") && screen.sees("found:a.rs:1:one:fn one() {}"));
    fake.say(Event::Found { id, files: found_one()[1..].to_vec() }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "3 lines in 2 files");
    let (file, row) = (format!("found in:{}", inside("src/b.rs")), format!("{}:1:one:one more", inside("src/b.rs")));
    assert!(screen.sees(&file) && screen.sees(&format!("found:{row}")));

    // Down goes from the field to the first line, not to the row of its file. Up at the top of the list goes back.
    screen.press("down");
    assert!(screen.sees("keyboard:a.rs:1:one:fn one() {}") && screen.sees("found in:a.rs"));
    screen.press("down");
    assert!(screen.sees("keyboard:a.rs:2:one:let two = one();") && screen.sees("found:a.rs:1:one:fn one() {}"));
    screen.press("enter");
    assert_eq!(screen.caret(), CODE.find("one();").unwrap());
    screen.check_keyboard();
    screen.type_text("1").shows("fn one() {}\nlet two = 1one();\n");

    // The panel comes back as it was, and a file without a tab is opened.
    screen.press("alt-3 down down down down down");
    assert!(screen.sees(&format!("keyboard:{row}")), "there is no row below the last");
    screen.press("enter");
    fake.work(&mut screen);
    assert!(screen.sees("front:b.rs"));
    assert_eq!(screen.caret(), 0);
    let count = asked(&fake, &mut screen).len();
    screen.press("alt-3 down up up up up up").type_text("x");
    assert!(screen.sees("Search:x"));
    assert_eq!(asked(&fake, &mut screen).len(), count, "it waits for more letters");
}

#[test]
fn a_click_on_a_row_opens_its_file() {
    let (fake, mut screen, _) = search_one();
    screen.click("found:a.rs:2:one:let two = one();");
    assert_eq!(screen.caret(), CODE.find("one();").unwrap());
    screen.click(&format!("found in:{}", inside("src/b.rs")));
    fake.work(&mut screen);
    assert!(screen.sees("front:b.rs"));
    screen.type_text("1").shows("1one more\n");
}

#[test]
fn a_late_line_of_an_older_search_changes_nothing() {
    let (fake, mut screen, first) = search_one();
    // The third row is chosen, and the keyboard goes back to the field.
    screen.press("down down down alt-3 alt-3");
    // While the next search has nothing yet, the list keeps what it has.
    screen.type_text("two").wait(250);
    let (second, _) = last(&fake, &mut screen);
    says(&mut screen, "Searching…");
    assert!(first != second && screen.sees("found:a.rs:1:one:fn one() {}"));
    fake.say(Event::Found { id: first, files: vec![file("c", vec![line(0, "old one", "one")])] }, &mut screen);
    fake.respond(first, Err(Failure::Stale));
    screen.cx.run_until_parked();
    says(&mut screen, "Searching…");
    assert!(!screen.sees("found in:c") && !screen.sees("mistake:a text was changed in the meantime"));

    fake.say(
        Event::Found { id: second, files: vec![file("a.rs", vec![line(1, "let two = one();", "two")])] },
        &mut screen,
    );
    says(&mut screen, "Searching… 1 line in 1 file");
    assert!(screen.sees("found:a.rs:2:two:let two = one();") && !screen.sees("found:a.rs:1:one:fn one() {}"));
    fake.respond(second, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "1 line in 1 file");
    screen.press("down");
    let first = "keyboard:a.rs:2:two:let two = one();";
    assert!(screen.sees(first), "the row that was chosen in the old list is not chosen in the new one");
    screen.press("up up");

    // A search that finds nothing takes the old lines away when it ends.
    screen.type_text("three").press("enter");
    let (third, _) = last(&fake, &mut screen);
    assert!(screen.sees("found:a.rs:2:two:let two = one();"));
    fake.respond(third, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "No matches in the files searched. Ignored files are not searched.");
    assert!(!screen.sees("found:a.rs:2:two:let two = one();"));
}

/// The backend names such a file without lines, where its lines belong.
#[test]
fn a_document_with_unsaved_text_is_searched_as_it_is() {
    let (fake, mut screen) = open();
    screen.type_text("one zero").press("enter ctrl-shift-f").type_text("one").wait(250);
    let (id, _, _, unsaved) = asked(&fake, &mut screen).pop().unwrap();
    assert_eq!(unsaved, ["a.rs"]);
    // It also names one that the window does not know any more, and sends what it found in the file itself.
    let files = vec![file("gone", Vec::new()), file("a.rs", Vec::new()), found_one().remove(1)];
    // The answer comes right behind the lines, while the window still searches its text.
    fake.send(Event::Found { id, files });
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "4 lines in 2 files");
    assert!(screen.sees("found:a.rs:1:one:one zero") && !screen.sees("found in:gone"));
    screen.click("found:a.rs:3:one:let two = one();");
    assert_eq!(screen.caret(), "one zero\n".len() + CODE.find("one();").unwrap());

    // A file with unsaved text below another folder has its path with `/`, on every system.
    screen.double_click("tree:src");
    fake.work(&mut screen);
    screen.double_click("tree:b.rs");
    fake.work(&mut screen);
    screen.type_text("1").press("alt-3 enter");
    let (_, _, _, mut unsaved) = asked(&fake, &mut screen).pop().unwrap();
    unsaved.sort();
    assert_eq!(unsaved, ["a.rs", "src/b.rs"]);
}

/// The rows of the search before are still in the list when the first lines of the next one come.
#[test]
fn the_rows_of_the_search_before_take_no_room_from_the_next_one() {
    let lines = |count: u32| (0..count).map(|number| line(number, "o", "o")).collect::<Vec<_>>();
    let (fake, mut screen) = open();
    screen.type_text("x ").press("ctrl-shift-f").type_text("o").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: vec![file("c", lines(10_000))] }, &mut screen);
    fake.respond(id, Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: true }));
    screen.cx.run_until_parked();
    says(&mut screen, "More than 10,000 lines. Narrow the search.");

    // The same again: the document with unsaved text comes first, and both of its lines have room.
    screen.press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: vec![file("a.rs", Vec::new()), file("c", lines(9_998))] }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "10,000 lines in 2 files");

    // And with more letters, after a full list.
    screen.type_text("ne").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: vec![file("a.rs", Vec::new()), found_one().remove(1)] }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "3 lines in 2 files");
    assert!(screen.sees("found:a.rs:2:one:let two = one();"));
}

/// The first has to wait until the text of a document is searched, and the second waits behind it.
#[test]
fn messages_that_arrive_together_are_added_in_their_order() {
    let (fake, mut screen) = open();
    screen.type_text("x ").press("ctrl-shift-f").type_text("one").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.send(Event::Found { id, files: vec![file("a.rs", Vec::new())] });
    fake.send(Event::Found { id, files: found_one()[1..].to_vec() });
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "3 lines in 2 files");
    let (first, last) = ("found:a.rs:1:one:x fn one() {}", format!("found:{}:1:one:one more", inside("src/b.rs")));
    assert!(screen.place(first).unwrap().y < screen.place(&last).unwrap().y);
}

/// The window still searches the text of a document for the search before, and the user asks for the next one. However far that
/// work has come by then, it adds nothing more: the list keeps what it shows until the first lines of the new search arrive.
#[test]
fn a_new_search_takes_no_lines_of_the_one_before() {
    for steps in 0..12 {
        let (fake, mut screen) = open();
        screen.type_text("x ").press("ctrl-shift-f").type_text("one").press("enter");
        let (id, _) = last(&fake, &mut screen);
        fake.send(Event::Found { id, files: vec![file("a.rs", Vec::new()), found_one().remove(1)] });
        for _ in 0..steps {
            screen.cx.executor().tick();
        }
        screen.press("enter");
        let (next, _) = last(&fake, &mut screen);
        assert_ne!(next, id);
        // With a line of the search before, it would count the lines here.
        assert!(screen.sees("search says:Searching…"), "after {steps} steps");
        fake.say(Event::Found { id: next, files: found_one()[..1].to_vec() }, &mut screen);
        fake.respond(next, all_searched());
        screen.cx.run_until_parked();
        assert!(screen.sees("search says:2 lines in 1 file"), "after {steps} steps");
    }
}

#[test]
fn the_list_ends_at_10_000_lines_or_4_mib() {
    let lines = |count: u32, text: &str| (0..count).map(|number| line(number, text, "o")).collect::<Vec<_>>();
    let (fake, mut screen) = open();
    screen.press("ctrl-shift-f").type_text("o").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: vec![file("c", lines(10_000, "o"))] }, &mut screen);
    fake.respond(id, Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: true }));
    screen.cx.run_until_parked();
    says(&mut screen, "More than 10,000 lines. Narrow the search.");

    // The lines of an unsaved text come on top of those that the backend has counted. Then the list takes no more, and the backend
    // goes on to its own end, where it says what it left out.
    screen.press("escape").type_text("o o").press("alt-3 enter");
    let (id, _) = last(&fake, &mut screen);
    let ends = ended(&fake, &mut screen);
    // Only the first of its two lines fits, and the second says that there are more.
    let files = vec![file("0", lines(9_999, "o")), file("a.rs", Vec::new())];
    fake.say(Event::Found { id, files }, &mut screen);
    // A full list says so at once, and not only when the backend is through.
    says(&mut screen, "More than 10,000 lines. Narrow the search.");
    let left_out = vec![("could not be read".into(), 1)];
    fake.respond(id, Ok(Response::Searched { left_out, unread: 0, more: false }));
    screen.cx.run_until_parked();
    says(&mut screen, "More than 10,000 lines. Narrow the search.");
    assert!(screen.sees("left out:1 file was not searched:1 could not be read"));
    assert_eq!(ended(&fake, &mut screen), ends);

    // 250 letters of two bytes each in every line, and the path counts too.
    screen.press("escape ctrl-s");
    fake.work(&mut screen);
    screen.press("alt-3 enter");
    let (id, _) = last(&fake, &mut screen);
    let long = "o".to_string() + &"é".repeat(249);
    fake.say(Event::Found { id, files: vec![file("c", lines(8_500, &long))] }, &mut screen);
    // A short line would still fit, but it is not the next one.
    fake.say(Event::Found { id, files: vec![file("zz", lines(1, "o"))] }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "More than 4 MiB of lines. Narrow the search.");

    // Exactly 4 MiB fit: 8,405 such lines, one that fills the rest, and the path `c` as the backend counts it.
    screen.press("enter");
    let (id, _) = last(&fake, &mut screen);
    let rest = "o".repeat(MOST_FOUND_BYTES - 8_405 * long.len() - 1);
    let mut fitting = lines(8_405, &long);
    fitting.push(line(8_405, &rest, "o"));
    fake.say(Event::Found { id, files: vec![file("c", fitting)] }, &mut screen);
    says(&mut screen, "Searching… 8,406 lines in 1 file");
    fake.say(Event::Found { id, files: vec![file("c", vec![line(8_406, "o", "o")])] }, &mut screen);
    says(&mut screen, "More than 4 MiB of lines. Narrow the search.");
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "More than 4 MiB of lines. Narrow the search.");
    screen.press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: vec![file("c", lines(8_405, &long))] }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "8,405 lines in 1 file");
}

#[test]
fn the_head_says_what_became_of_the_search() {
    let (fake, mut screen) = open();
    let answer = |screen: &mut Screen, result| {
        screen.press("enter");
        let (id, _) = last(&fake, screen);
        fake.respond(id, result);
        screen.cx.run_until_parked();
    };
    screen.press("ctrl-shift-f").type_text("(a");
    answer(&mut screen, all_searched());
    says(&mut screen, "No matches in the files searched. Ignored files are not searched.");
    assert!(!screen.sees("button:Search again") && !screen.sees("unread:0 folders were not read"));
    assert!(!screen.sees("left out:0 files were not searched:"));

    let left_out = vec![("larger than 8 MiB".into(), 2), ("not text in UTF-8".into(), 1)];
    answer(&mut screen, Ok(Response::Searched { left_out, unread: 2, more: false }));
    says(&mut screen, "No matches in the files searched. Ignored files are not searched.");
    assert!(screen.sees("left out:3 files were not searched:2 larger than 8 MiB, 1 not text in UTF-8"));
    assert!(screen.sees("unread:2 folders were not read"));
    let left_out = vec![("could not be read".into(), 1)];
    answer(&mut screen, Ok(Response::Searched { left_out, unread: 1, more: false }));
    assert!(screen.sees("left out:1 file was not searched:1 could not be read"));
    assert!(screen.sees("unread:1 folder was not read") && !screen.sees("unread:2 folders were not read"));

    // What is wrong with an expression is under the field, as in the bar that finds text in one document.
    let wrong = "This is not a valid regular expression: unclosed group";
    screen.press("alt-x");
    let (id, query, ..) = asked(&fake, &mut screen).pop().unwrap();
    assert!(query.regex && query.text == "(a");
    fake.respond(id, Err(Failure::Unsupported(wrong.into())));
    screen.cx.run_until_parked();
    assert!(
        screen.sees(&format!("mistake:{wrong}"))
            && !screen.sees("left out:1 file was not searched:1 could not be read")
            && !screen.sees("unread:1 folder was not read")
    );
    says(&mut screen, "");

    // An empty field searches nothing, and there is nothing to end, because the backend has answered.
    let ends = ended(&fake, &mut screen);
    screen.press("ctrl-a backspace");
    says(&mut screen, "");
    assert!(!screen.sees(&format!("mistake:{wrong}")));
    assert_eq!(ended(&fake, &mut screen), ends);
    // A search ends as soon as another letter is typed. Later nobody would end it: the field can be empty before the next one starts.
    screen.type_text("a").wait(250);
    let count = asked(&fake, &mut screen).len();
    screen.type_text("b");
    assert_eq!(ended(&fake, &mut screen), ends + 1);
    screen.press("ctrl-a backspace");
    says(&mut screen, "");
    screen.wait(250).press("backspace enter");
    assert_eq!((asked(&fake, &mut screen).len(), ended(&fake, &mut screen)), (count, ends + 1));
    fake.say(Event::ChangesMissed, &mut screen);
    assert!(!screen.sees("files have changed"), "there are no files in the list");
}

#[test]
fn a_search_says_so_when_the_backend_ends() {
    let (fake, mut screen) = open();
    screen.press("ctrl-shift-f").type_text("one").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one() }, &mut screen);
    fake.end(&mut screen);
    let ended = "mistake:The search has ended, because the backend ended. Press Enter in the field to search again.";
    assert!(screen.sees(ended) && screen.sees("found:a.rs:1:one:fn one() {}"));
    let count = asked(&fake, &mut screen).len();
    screen.press("enter");
    assert_eq!(asked(&fake, &mut screen).len(), count + 1);
    says(&mut screen, "Searching…");
    assert!(!screen.sees(ended));
}

#[test]
fn search_again_is_offered_when_a_file_of_the_list_has_changed() {
    let (fake, mut screen, _) = search_one();
    let changed = |screen: &mut Screen| screen.sees("files have changed");
    // A file without lines in the list, by another program and by the user.
    fake.write("c", Some("one"));
    fake.work(&mut screen);
    screen.press("escape ctrl-shift-n").type_text("c").press("enter");
    fake.work(&mut screen);
    screen.type_text("1");
    assert!(screen.sees("front:c") && !changed(&mut screen));

    fake.write("src/b.rs", Some("other"));
    fake.work(&mut screen);
    assert!(changed(&mut screen));
    // The button stays in sight in a narrow window.
    screen.cx.simulate_resize(size(px(520.0), px(600.0)));
    let button = screen.cx.debug_bounds("button:Search again").unwrap();
    assert!(button.right() <= px(520.0) && button.size.width > px(60.0), "{button:?}");
    screen.cx.simulate_resize(size(px(1000.0), px(600.0)));
    screen.click("button:Search again");
    let (id, text) = last(&fake, &mut screen);
    assert!(text == "one" && !changed(&mut screen), "a search is under way");
    fake.say(Event::Found { id, files: found_one() }, &mut screen);
    assert!(!changed(&mut screen));

    // The text of a document is what counts, so saving it changes nothing more.
    screen.press("ctrl-tab").type_text("2");
    assert!(screen.sees("front:a.rs") && changed(&mut screen));
    screen.press("alt-3 enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one() }, &mut screen);
    screen.press("escape ctrl-s");
    fake.work(&mut screen);
    assert!(!screen.sees("●:a.rs") && !changed(&mut screen));
    screen.press("ctrl-f4");
    assert!(!screen.sees("front:a.rs") && !changed(&mut screen), "its file is as the tab was");
}

#[test]
fn saving_unsaved_matches_under_another_name_marks_the_old_results() {
    let (fake, mut screen) = open();
    screen.type_text("needle").press("ctrl-shift-f").type_text("needle").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.send(Event::Found { id, files: vec![file("a.rs", Vec::new())] });
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    says(&mut screen, "1 line in 1 file");
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.press("escape ctrl-s");
    fake.work(&mut screen);
    fake.state().save_failure = None;
    screen.click("button:Save as");
    assert!(!screen.sees("files have changed"));
    screen.cx.simulate_new_path_selection(|_| Some(path("saved.rs").into()));
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").as_deref(), Some(CODE));
    assert!(screen.sees("front:saved.rs") && screen.sees("files have changed"));
}

#[test]
fn search_again_is_offered_when_an_open_file_disappears() {
    let (fake, mut screen, _) = search_one();
    fake.write("a.rs", None);
    fake.work(&mut screen);
    assert!(screen.sees("not on disk:a.rs") && screen.sees("button:Search again"));

    // The watcher can speak before the trash request is answered, or never speak at all.
    for early in [false, true] {
        let (fake, mut screen, _) = search_one();
        screen.click("tree:a.rs").press(crate::trash::TRASH);
        fake.work(&mut screen);
        screen.click("button:Move to trash");
        assert!(fake.take_messages() && fake.do_file_work());
        if early {
            fake.say(Event::FileChanged { path: path("a.rs"), stamp: None }, &mut screen);
            assert!(screen.sees("front:a.rs") && screen.sees("button:Search again"));
        }
        assert!(fake.tell(true));
        screen.cx.run_until_parked();
        assert!(screen.tab_names().is_empty() && screen.sees("button:Search again"));
    }
}

/// Another program gives `src` another name. The watcher names the folder alone, and the row of `src/b.rs` leads nowhere.
#[test]
fn search_again_is_offered_when_a_folder_above_a_file_has_changed() {
    let (fake, mut screen, _) = search_one();
    let changed = |screen: &mut Screen| screen.sees("files have changed");
    // A folder that begins with the same letters is another one, and so is a file beside the one in the list.
    for other in ["sr", "src/b", "src/b.rs/deeper", "a.rs2"] {
        fake.say(Event::FileChanged { path: path(other), stamp: None }, &mut screen);
        assert!(!changed(&mut screen), "{other}");
    }
    fake.say(Event::FileChanged { path: path("src"), stamp: None }, &mut screen);
    assert!(changed(&mut screen));

    // Also when it changes before the lines of its files arrive.
    screen.click("button:Search again");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::FileChanged { path: path("src"), stamp: None }, &mut screen);
    fake.say(Event::Found { id, files: found_one()[..1].to_vec() }, &mut screen);
    assert!(!changed(&mut screen), "only a.rs is in the list");
    let nested = file("src/lib/b.rs", vec![line(0, "one more", "one")]);
    fake.say(Event::Found { id, files: vec![nested] }, &mut screen);
    assert!(changed(&mut screen));
    // The next search forgets it with the rows.
    screen.click("button:Search again");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one() }, &mut screen);
    assert!(!changed(&mut screen));
    // And a folder counts for the files that the list has now.
    screen.press("escape alt-3 enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one()[..1].to_vec() }, &mut screen);
    fake.respond(id, all_searched());
    fake.say(Event::FileChanged { path: path("src"), stamp: None }, &mut screen);
    says(&mut screen, "2 lines in 1 file");
    assert!(!changed(&mut screen));
}

/// The backend has read a file, or the window has taken a text, and the lines come later. What changes in between is not in them.
#[test]
fn a_change_before_the_lines_arrive_counts_too() {
    let (fake, mut screen) = open();
    let changed = |screen: &mut Screen| screen.sees("files have changed");
    // From the text, because the key hides a panel that has the keyboard.
    let search = |screen: &mut Screen| {
        screen.press("escape alt-3 enter");
        last(&fake, screen).0
    };
    let find = |id, screen: &mut Screen| {
        fake.say(Event::Found { id, files: found_one() }, screen);
        fake.respond(id, all_searched());
        screen.cx.run_until_parked();
    };
    screen.press("ctrl-shift-f").type_text("one").press("escape");

    // The user types in a document that is searched.
    let id = search(&mut screen);
    screen.press("escape").type_text("x ");
    assert!(!changed(&mut screen), "nothing is in the list yet");
    find(id, &mut screen);
    assert!(changed(&mut screen) && screen.sees("found:a.rs:1:one:fn one() {}"));
    screen.click("found:a.rs:1:one:fn one() {}");
    assert_eq!(screen.caret(), 3, "the line is as the backend has read it");

    // Text that is not saved is edited again. The window searches it as it was when the search began.
    let id = search(&mut screen);
    screen.press("escape ctrl-home").type_text("one ");
    fake.say(Event::Found { id, files: vec![file("a.rs", Vec::new())] }, &mut screen);
    assert!(changed(&mut screen) && screen.sees("found:a.rs:1:one:x fn one() {}"));

    // Another program writes a file that has no tab.
    let id = search(&mut screen);
    fake.write("src/b.rs", Some("other"));
    fake.work(&mut screen);
    assert!(!changed(&mut screen));
    fake.say(Event::Found { id, files: found_one()[1..].to_vec() }, &mut screen);
    assert!(changed(&mut screen));
    // A file that gets no rows changes nothing.
    let id = search(&mut screen);
    fake.write("c", Some("other"));
    fake.work(&mut screen);
    find(id, &mut screen);
    assert!(!changed(&mut screen));

    // The backend could not follow all changes, so any file may have changed.
    fake.say(Event::ChangesMissed, &mut screen);
    assert!(changed(&mut screen));
    let id = search(&mut screen);
    find(id, &mut screen);
    assert!(!changed(&mut screen));

    // A tab is closed without saving its text, which the list has lines of.
    let id = search(&mut screen);
    fake.say(Event::Found { id, files: vec![file("a.rs", Vec::new())] }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    assert!(screen.sees("found:a.rs:1:one:one x fn one() {}") && !changed(&mut screen));
    screen.press("escape ctrl-f4").click("button:Discard");
    assert!(!screen.sees("front:a.rs") && changed(&mut screen));
}

/// It has the text that counts, also when nothing is typed in it any more.
#[test]
fn a_document_in_conflict_with_its_file_is_searched_as_it_is() {
    let (fake, mut screen) = open();
    screen.type_text("x");
    fake.write("a.rs", Some("on disk\n"));
    fake.work(&mut screen);
    screen.press("ctrl-z").shows(CODE).press("ctrl-shift-f");
    let (id, query, _, unsaved) = asked(&fake, &mut screen).pop().unwrap();
    assert_eq!((query.text.as_str(), unsaved), ("fn", vec!["a.rs".to_string()]));
    fake.say(Event::Found { id, files: vec![file("a.rs", Vec::new())] }, &mut screen);
    assert!(screen.sees("found:a.rs:1:fn:fn one() {}"));
}

/// A long list follows the chosen row, and a new one starts at its top.
#[test]
fn the_chosen_row_is_in_sight_and_new_lines_start_at_the_top() {
    let (fake, mut screen) = open();
    let many = || vec![file("c", (0..200).map(|number| line(number, "o", "o")).collect())];
    screen.press("ctrl-shift-f").type_text("o").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: many() }, &mut screen);
    assert!(screen.sees("found:c:1:o:o") && !screen.sees("found:c:200:o:o"));
    screen.press(&"down ".repeat(200));
    assert!(screen.sees("keyboard:c:200:o:o") && !screen.sees("found:c:1:o:o"));

    screen.press("alt-3 alt-3 enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: many() }, &mut screen);
    assert!(screen.sees("found:c:1:o:o") && !screen.sees("found:c:200:o:o"));
}

/// Some input methods keep Ctrl+Shift+F for themselves.
#[test]
fn the_bar_that_finds_text_searches_the_same_in_all_files() {
    let (fake, mut screen) = open();
    screen.press("ctrl-f").type_text("On").press("alt-c").click("button:In all files");
    let case = Query { text: "On".into(), case: true, ..Query::default() };
    assert!(screen.sees("Search:On") && screen.sees("find"));
    assert_eq!(asked(&fake, &mut screen).pop().unwrap().1, case);

    // The switches have the keys that they have in the bar, and search at once. So does Shift+Enter, after a capital letter.
    screen.press("alt-w");
    assert_eq!(asked(&fake, &mut screen).pop().unwrap().1, Query { words: true, ..case.clone() });
    screen.click("button:Whole words").click("button:Match case");
    assert_eq!(asked(&fake, &mut screen).pop().unwrap().1, Query { case: false, ..case.clone() });
    screen.type_text("O").press("shift-enter");
    assert_eq!(asked(&fake, &mut screen).pop().unwrap().1.text, "O");
    screen.press("alt-c");
    assert_eq!(asked(&fake, &mut screen).pop().unwrap().1, Query { text: "O".into(), ..case.clone() });

    // Tab goes on to "Only in".
    let count = asked(&fake, &mut screen).len();
    screen.press("tab").type_text("*.rs, !src").wait(249);
    assert_eq!(asked(&fake, &mut screen).len(), count);
    screen.wait(1);
    assert!(screen.sees("Only in:*.rs, !src"));
    assert_eq!(asked(&fake, &mut screen).pop().unwrap().2, "*.rs, !src");
    assert_eq!(asked(&fake, &mut screen).len(), count + 1);

    // What is typed into the bar is looked for in the document alone, until the key takes it along as the button does.
    screen.press("escape ctrl-f").type_text("n").wait(250);
    assert_eq!(asked(&fake, &mut screen).len(), count + 1);
    screen.press("ctrl-shift-f");
    assert!(screen.sees("Search:n"));
    let (id, query, ..) = asked(&fake, &mut screen).pop().unwrap();
    assert_eq!(query, Query { text: "n".into(), ..case });

    // An empty bar brings nothing along: the field and the list stay as they were.
    fake.say(Event::Found { id, files: found_one() }, &mut screen);
    fake.respond(id, all_searched());
    let (count, ends) = (asked(&fake, &mut screen).len(), ended(&fake, &mut screen));
    screen.press("escape ctrl-f ctrl-a backspace").wait(250).press("ctrl-shift-f");
    assert!(screen.sees("Find:") && screen.sees("Search:n") && screen.sees("found:a.rs:1:one:fn one() {}"));
    assert_eq!((asked(&fake, &mut screen).len(), ended(&fake, &mut screen)), (count, ends));
    // Its button does the same as the key.
    screen.press("escape ctrl-f").click("button:In all files");
    assert!(screen.sees("Find:") && screen.sees("Search:n") && screen.sees("found:a.rs:1:one:fn one() {}"));
    assert_eq!((asked(&fake, &mut screen).len(), ended(&fake, &mut screen)), (count, ends));
}

/// The backend takes a path with `/` at its start letter for letter, if it is there. Its tests say what is found.
#[test]
fn from_the_tree_it_searches_only_in_the_chosen_folder() {
    let (fake, mut screen) = open();
    screen.click("tree:src").press("ctrl-shift-f");
    assert!(screen.sees("Only in:/src/") && screen.sees("Search:"));
    assert_eq!(asked(&fake, &mut screen), [], "there is nothing to look for yet");
    screen.type_text("one").press("enter");
    assert_eq!(asked(&fake, &mut screen).pop().unwrap().2, "/src/");
    // A file is no folder, and the word of a document without the keyboard is not meant.
    screen.click("tree:a.rs").press("ctrl-shift-f");
    assert!(screen.sees("Only in:/src/") && screen.sees("Search:one"));
    assert_eq!(asked(&fake, &mut screen).len(), 1);
    // A folder is searched when it is chosen, also for the same text.
    screen.click("tree:src").press("ctrl-shift-f");
    assert_eq!(asked(&fake, &mut screen).len(), 2);
}

#[test]
fn the_icon_and_its_key_show_the_panel_as_it_was_and_hide_it() {
    let (fake, mut screen, _) = search_one();
    let count = asked(&fake, &mut screen).len();
    screen.click("found:a.rs:2:one:let two = one();").press("right").click("button:Search");
    assert!(screen.sees("Search:one") && screen.sees("found:a.rs:1:one:fn one() {}"));
    assert_eq!(asked(&fake, &mut screen).len(), count, "the caret is in what was found, which is not looked for again");
    // With the keyboard in it, the same hides it.
    screen.click("button:Search");
    assert!(!screen.sees("lower panel"));
    screen.type_text("1").shows("fn one() {}\nlet two = o1ne();\n").press("alt-3");
    assert!(screen.sees("found:a.rs:1:one:fn one() {}") && screen.sees("Search:one"));
    assert_eq!(asked(&fake, &mut screen).len(), count, "a field with text does not take the word at the caret");
    screen.press("alt-3");
    assert!(!screen.sees("lower panel"));
    screen.press("alt-3 down shift-escape");
    assert!(!screen.sees("lower panel"));
    screen.check_keyboard();

    // Another panel takes its place, and it comes back with all it had.
    screen.press("alt-6");
    assert!(screen.sees("lower panel") && !screen.sees("Search:one"));
    screen.press("alt-3");
    assert!(screen.sees("found:a.rs:1:one:fn one() {}") && !screen.sees("problems:0"));
}

#[test]
fn an_empty_field_takes_the_word_at_the_caret_when_the_icon_is_clicked() {
    let (fake, mut screen) = open();
    screen.press("right right right right").click("button:Search");
    assert!(screen.sees("Search:one"));
    assert_eq!(last(&fake, &mut screen).1, "one");
    // More than one line is nothing to look for.
    screen.press("ctrl-a backspace escape ctrl-a alt-3");
    assert!(screen.sees("Search:"));
    assert_eq!((asked(&fake, &mut screen).len(), ended(&fake, &mut screen)), (1, 1));
    // What is selected is looked for as it is, also as a regular expression.
    screen.press("alt-x escape ctrl-home shift-end alt-3");
    assert!(screen.sees(r"Search:fn one\(\) \{\}"));
    let (_, query, ..) = asked(&fake, &mut screen).pop().unwrap();
    assert!(query.regex && query.text == r"fn one\(\) \{\}");
}

/// Such a word is a file without spaces, and nobody looks for that.
#[test]
fn a_word_of_more_than_1000_bytes_is_not_looked_for() {
    let fake = Fake::with_files(&[("long", &"a".repeat(1001))]);
    let mut screen = fake.open(&empty_folder("search"));
    screen.double_click("tree:long");
    fake.work(&mut screen);
    screen.press("ctrl-shift-f");
    assert!(screen.sees("Search:"));
    assert_eq!(asked(&fake, &mut screen), []);
    screen.press("escape delete ctrl-shift-f");
    assert_eq!(last(&fake, &mut screen).1, "a".repeat(1000));
}

#[test]
fn without_a_folder_there_is_nothing_to_search() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("search"));
    screen.press("ctrl-shift-f alt-3");
    assert!(!screen.sees("lower panel") && !screen.sees("button:Search"));
}

#[test]
fn only_the_first_match_in_a_row_is_marked() {
    let mut window = crate::themes::Window::open(ui::Choice::default());
    window.trust();
    window.press("ctrl-shift-f o n e enter");
    window.settle();
    let (id, ..) = requests(&window.fake).pop().unwrap();
    let text = "one+one";
    window.fake.send(Event::Found { id, files: vec![file("a.rs", vec![line(0, text, "one")])] });
    window.fake.respond(id, all_searched());
    window.settle();
    let glyphs = window.picture().glyphs;
    let row = glyphs.windows(text.len()).find(|row| row.iter().map(|glyph| glyph.character).eq(text.chars())).unwrap();
    let marked: Vec<_> = row.iter().map(|glyph| glyph.behind != row[3].behind).collect();
    assert_eq!(marked, [true, true, true, false, false, false, false]);
}

/// A row shows what was found, also if that is far to the right in its line and the window is narrow.
#[test]
fn a_row_shows_the_part_of_its_line_with_what_was_found() {
    let (fake, mut screen) = open();
    screen.press("ctrl-shift-f").type_text("one").press("enter");
    let (id, _) = last(&fake, &mut screen);
    let far = format!("\t  if {} == one {{", "x".repeat(100));
    let mut cut = line(2, "😀 é one", "one");
    (cut.start.utf16, cut.end.utf16, cut.cut) = (1005, 1008, 1000);
    let lines = vec![line(0, &far, "one"), line(1, "  \tone\ttwo", "one"), cut, line(3, " one", " ")];
    fake.say(Event::Found { id, files: vec![file("c", lines)] }, &mut screen);
    let whole = format!("found:c:1:one:if {} == one {{", "x".repeat(100));
    assert!(screen.sees(&whole) && screen.sees("found:c:2:one:one two"));
    // Something is left out before it, and its place counts as the backend counts: this face is two units of UTF-16.
    assert!(screen.sees("found:c:3:one:…😀 é one"));
    assert!(screen.sees("found:c:4: : one"), "what was found is never left out");

    screen.cx.simulate_resize(size(px(500.0), px(600.0)));
    let near = format!("found:c:1:one:…{} == one {{", "x".repeat(12));
    assert!(screen.sees(&near), "47 letters fit, and 16 of them come before what was found");
    assert!(screen.sees("found:c:2:one:one two"));
    assert_eq!(path("c"), format!("{}{MAIN_SEPARATOR_STR}c", crate::fake::FOLDER));
}

/// Presses keys and lets files be read. The words that a screen reader must hear once name the file in front and the line of its caret.
#[track_caller]
fn step(fake: &Fake, screen: &mut Screen, keys: &str, words: &str) {
    screen.press(keys);
    fake.work(screen);
    let said: Vec<_> = hears(screen, "Status").into_iter().map(|aria| aria["label"].clone()).collect();
    assert_eq!(said.iter().filter(|label| **label == inside(words)).count(), 1, "{keys}: {words} in {said:?}");
    screen.check_keyboard();
}

#[test]
fn steps_go_through_the_found_lines_of_all_files_and_around_the_end() {
    let (fake, mut screen) = open();
    step(&fake, &mut screen, "down ctrl-alt-down", "There is no found line to go to");
    assert!(!screen.sees("lower panel") && screen.caret() == CODE.find("let").unwrap());
    screen.press("alt-3");
    assert!(screen.sees("lower panel") && !screen.sees("button:Next found line"));

    // The keys begin in the field. A chosen line to which the user has not gone is next in either direction.
    for (keys, words) in [
        ("ctrl-alt-down", "1 of 3, a.rs, line 1"),
        ("ctrl-alt-up", "3 of 3, src/b.rs, line 1"),
        ("down ctrl-alt-down", "1 of 3, a.rs, line 1"),
        ("down down ctrl-alt-up", "2 of 3, a.rs, line 2"),
        ("down down enter ctrl-alt-down", "3 of 3, src/b.rs, line 1"),
        ("ctrl-alt-down alt-3 down down ctrl-alt-down", "2 of 3, a.rs, line 2"),
        // The last row stays chosen, and the user has been there.
        ("ctrl-alt-up alt-3 down down ctrl-alt-down", "1 of 3, a.rs, line 1"),
        // The panel need not be there.
        ("ctrl-alt-up alt-3 alt-3 ctrl-alt-up", "2 of 3, a.rs, line 2"),
    ] {
        let (fake, mut screen, _) = search_one();
        step(&fake, &mut screen, keys, words);
    }

    let (fake, mut screen, _) = search_one();
    run(&mut screen, "Next found line");
    assert!(screen.sees("found:1 of 3") && screen.caret() == CODE.find("one").unwrap());
    screen.click("found:a.rs:2:one:let two = one();").click("button:Next found line");
    assert!(screen.sees("found:3 of 3"));
    assert!(!hears(&mut screen, "Status").iter().any(|aria| aria["label"] == "3 of 3"), "the line is not there yet");
    fake.work(&mut screen);
    screen.click("button:Previous found line");
    assert!(
        screen.sees("found:2 of 3") && !screen.sees("button:Go back") && screen.caret() == CODE.find("one();").unwrap()
    );
    screen.press("right");
    assert!(!screen.sees("found:2 of 3"), "the status bar still tells of the last step");
}

#[test]
fn the_keys_for_steps_work_on_each_system() {
    use gpui::OperatingSystem::{Linux, Mac, Windows};
    let (arrows, pages) = (["ctrl-alt-down", "ctrl-alt-up"], ["ctrl-alt-pagedown", "ctrl-alt-pageup"]);
    let mac = ["cmd-alt-down", "cmd-alt-up"];
    for (os, [next, previous]) in [(Linux, arrows), (Linux, pages), (Windows, arrows), (Windows, pages), (Mac, mac)] {
        let fake = Fake::with_files(&[("a.rs", CODE)]);
        let mut screen = Screen::on(os, fake.connect(), &empty_folder("search"));
        screen.open_folder(crate::fake::FOLDER);
        screen.click("button:Trust").click("button:Search").type_text("one").wait(250);
        let (id, _) = last(&fake, &mut screen);
        fake.say(Event::Found { id, files: found_one()[..1].to_vec() }, &mut screen);
        for (key, news) in [(next, "1 of 2"), (next, "2 of 2"), (previous, "1 of 2")] {
            screen.press_exactly(key);
            assert!(screen.sees(&format!("found:{news}")), "{key} on {os:?}");
            fake.work(&mut screen);
        }
    }
}

#[test]
fn a_step_waits_for_a_search_that_runs() {
    let (fake, mut screen, _) = search_one();
    // The file of the last line is still being opened, but the user has gone on, and these rows are those of `one`.
    screen.press("ctrl-alt-up ctrl-a").type_text("on").press("ctrl-alt-down");
    fake.work(&mut screen);
    assert!(screen.sees("found:Still searching") && screen.sees("Search:on") && screen.sees("front:a.rs"));
    screen.press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one()[..1].to_vec() }, &mut screen);
    step(&fake, &mut screen, "escape ctrl-alt-up", "Still searching");
    step(&fake, &mut screen, "ctrl-alt-down", "1 of 2, a.rs, line 1");
    fake.say(Event::Found { id, files: found_one()[1..].to_vec() }, &mut screen);
    assert!(screen.sees("found:1 of 3"));
    assert!(
        hears(&mut screen, "Status").iter().any(|aria| aria["label"] == "1 of 2, a.rs, line 1"),
        "it is said again"
    );

    // The last key comes while the file is being opened.
    screen.press("alt-right ctrl-f4");
    step(&fake, &mut screen, "ctrl-alt-down ctrl-alt-down ctrl-alt-down", &inside("3 of 3, src/b.rs, line 1"));
    // Nobody opens it again after the user has closed it.
    step(&fake, &mut screen, "ctrl-f4 ctrl-alt-down", "Still searching");
    assert!(screen.sees("front:a.rs") && !screen.sees("tab:b.rs"));
    fake.respond(id, Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: true }));
    screen.cx.run_until_parked();
    assert!(!screen.sees("found:Still searching") && !screen.sees("found:There is no found line to go to"));
    step(&fake, &mut screen, "ctrl-alt-down", "1 of more than 3, a.rs, line 1");

    // The first line of another list is new.
    screen.press("alt-3").type_text("o").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: found_one() }, &mut screen);
    step(&fake, &mut screen, "down ctrl-alt-down", "1 of 3, a.rs, line 1");
}

#[test]
fn a_step_goes_to_the_line_wherever_it_is_by_now() {
    let (fake, mut screen, _) = search_one();
    step(&fake, &mut screen, "ctrl-alt-down ctrl-alt-down", "2 of 3, a.rs, line 2");
    for (keys, line) in [
        ("home enter enter", 4),
        ("home backspace ctrl-z", 4),
        ("up home shift-down delete shift-down delete ctrl-z ctrl-z", 4),
        ("up alt-shift-down", 3),
        // It is no more, so this is its old place.
        ("end x", 2),
    ] {
        step(&fake, &mut screen, &format!("{keys} ctrl-alt-up ctrl-alt-down"), &format!("2 of 3, a.rs, line {line}"));
    }
    screen.press("ctrl-f4").click("button:Discard");
    step(&fake, &mut screen, "ctrl-alt-up", "1 of 3, a.rs, line 1");
    step(&fake, &mut screen, "ctrl-alt-down", "2 of 3, a.rs, line 2");

    // Another program has changed one file that is open, and one that is not.
    fake.write("a.rs", Some(&format!("head\n{CODE}foot\n")));
    fake.write("src/b.rs", Some("head\none more\n"));
    fake.work(&mut screen);
    step(&fake, &mut screen, "ctrl-alt-up ctrl-alt-down", "2 of 3, a.rs, line 3");
    step(&fake, &mut screen, "ctrl-alt-down", "3 of 3, src/b.rs, line 2");

    let (fake, mut screen, _) = search_one();
    fake.write("src/b.rs", None);
    screen.press("ctrl-alt-up");
    fake.work(&mut screen);
    let gone = path("src/b.rs");
    assert!(screen.sees(&format!("notice:{gone} cannot be opened: {gone}: no such file")) && screen.sees("front:a.rs"));
    step(&fake, &mut screen, "ctrl-alt-down", "1 of 3, a.rs, line 1");
}

/// Searches for `one` in one file, which the backend finds in these lines.
fn search_one_in(text: &str, lines: Vec<Match>) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.rs", text)]);
    let mut screen = fake.open(&empty_folder("search"));
    screen.press("ctrl-shift-f").type_text("one").press("enter");
    let (id, _) = last(&fake, &mut screen);
    fake.say(Event::Found { id, files: vec![file("a.rs", lines)] }, &mut screen);
    fake.respond(id, all_searched());
    screen.cx.run_until_parked();
    (fake, screen)
}

#[test]
fn each_of_several_same_lines_is_reached_while_the_user_edits_them() {
    let search =
        || search_one_in(&"one();\na\nb\n".repeat(6), (0..6).map(|at| line(at * 3, "one();", "one")).collect());
    // What the user does at each line, and where the steps lead: to each line once.
    for (key, edit, places) in [
        ("ctrl-alt-down", "ctrl-y", [1, 3, 5, 7, 9, 11]),
        ("ctrl-alt-down", "home x enter x enter", [1, 6, 11, 16, 21, 26]),
        ("ctrl-alt-down", "ctrl-d", [1, 5, 9, 13, 17, 21]),
        ("ctrl-alt-up", "ctrl-y", [16, 13, 10, 7, 4, 1]),
        ("ctrl-alt-up", "home x enter x enter", [16, 13, 10, 7, 4, 1]),
    ] {
        let (fake, mut screen) = search();
        for (index, place) in places.into_iter().enumerate() {
            let number = if key.ends_with("up") { 6 - index } else { index + 1 };
            step(&fake, &mut screen, key, &format!("{number} of 6, a.rs, line {place}"));
            screen.press(edit);
        }
    }

    // The user turns round behind a line that they have deleted.
    let (fake, mut screen) = search();
    step(&fake, &mut screen, "ctrl-alt-down", "1 of 6, a.rs, line 1");
    step(&fake, &mut screen, "ctrl-y ctrl-alt-down ctrl-alt-down", "3 of 6, a.rs, line 6");
    step(&fake, &mut screen, "ctrl-alt-up", "2 of 6, a.rs, line 3");

    // They click a line above one that they have changed.
    let (fake, mut screen) = search();
    screen.click("found:a.rs:10:one:one();");
    fake.work(&mut screen);
    screen.press("x").click("found:a.rs:4:one:one();");
    assert!(screen.sees("caret:4:1"));
}

/// A row shows a part of a long line, and that can be in another line too.
#[test]
fn a_long_line_is_not_taken_for_another_one() {
    let many = "a".repeat(250);
    let logs = ["aaa", "bbb", "one"].map(|id| format!("id={id} {many} one failed\n")).concat();
    for text in [format!("{many}one\none{}one\n", &many[3..]), logs] {
        let pattern = Pattern::new(&Query { text: "one".into(), ..Query::default() }).unwrap();
        let (fake, mut screen) = search_one_in(&text, pattern.lines(&text, &|| true).collect());
        let count = text.lines().count();
        for number in 1..=count {
            step(&fake, &mut screen, "ctrl-alt-down", &format!("{number} of {count}, a.rs, line {number}"));
        }
    }
}

#[test]
fn a_step_to_a_changed_line_stays_in_it() {
    let (fake, mut screen, _) = search_one();
    step(&fake, &mut screen, "ctrl-alt-down", "1 of 3, a.rs, line 1");
    screen.press("home shift-end").type_text("ab😀one() {}");
    step(&fake, &mut screen, "ctrl-alt-down ctrl-alt-up", "1 of 3, a.rs, line 1");
    assert_eq!(screen.caret(), 0);
}
