//! What the tools can do about a problem: the list, and what the chosen fix does to the texts.

use crate::command_list::run;
use crate::fake::{FOLDER, Fake, path, stamp};
use crate::problems::{error, report, rest_on};
use crate::screen::{Screen, empty_folder};
use gpui::{px, size};
use protocol::{Base, Event, Failure, FileEdits, Fix, FixKind, LanguageAsk, Response, TextEdit, ToBackend, ToolState};
use text::Point;

const A: &str = "print(Path)\nlast\n";
const B: &str = "one\n";

/// Opens a window with `a.py` in front, where `Path` is a problem and the caret is in it. `b.py` has no tab.
fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", A), ("b.py", B), ("notes.txt", "x")]);
    let mut screen = fake.open(&empty_folder("fixes"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    report(&fake, &mut screen, "ty", "a.py", vec![error(0, (6, 10), "missing")]);
    screen.press("right right right right right right right");
    (fake, screen)
}

/// A fix that puts a text at the start of each file.
fn fix(title: &str, kind: FixKind, files: &[(&str, Base)], insert: &str) -> Fix {
    let start = Point { line: 0, utf16: 0 };
    let edit = TextEdit { start, end: start, insert: insert.into() };
    let files = files.iter().map(|(name, base)| FileEdits { path: path(name), base: *base, edits: vec![edit.clone()] });
    Fix { title: title.into(), kind, files: files.collect() }
}

fn here(title: &str, kind: FixKind) -> Fix {
    fix(title, kind, &[("a.py", Base::Version(0))], &format!("{title}\n"))
}

fn fixes(fixes: Vec<Fix>) -> Result<Response, Failure> {
    Ok(Response::Fixes(fixes))
}

/// How many questions the window has given up.
fn given_up(fake: &Fake) -> usize {
    fake.take_messages();
    fake.state().received.iter().filter(|message| matches!(message, ToBackend::Cancel { .. })).count()
}

/// The top of each of these rows, which must be there.
#[track_caller]
fn tops(screen: &mut Screen, rows: &[&'static str]) -> Vec<f32> {
    rows.iter().map(|row| screen.cx.debug_bounds(row).unwrap_or_else(|| panic!("no {row}")).top().into()).collect()
}

#[test]
fn the_best_fix_of_all_tools_comes_first_and_enter_makes_it() {
    let (fake, mut screen) = open();
    screen.press("alt-enter");
    let asked = fake.questions();
    let server = |server: &str| LanguageAsk::Fixes { server: server.into() };
    assert_eq!(asked.iter().map(|(_, ask)| ask.clone()).collect::<Vec<_>>(), [server("ty"), server("ruff")]);
    assert!(asked.iter().all(|(at, _)| at.path == path("a.py") && at.point == Point { line: 0, utf16: 7 }));
    // While they are asked, nothing flickers.
    assert!(!screen.sees("popup"));
    // Who answers first makes no difference.
    fake.answer_newest(fixes(vec![here("best", FixKind::Preferred), here("noqa", FixKind::Quick)]), &mut screen);
    fake.answer(fixes(vec![here("quick", FixKind::Quick), here("other", FixKind::Other)]), &mut screen);
    let rows = tops(&mut screen, &["chosen:best:ruff", "choice:quick:ty", "choice:noqa:ruff", "choice:other:ty"]);
    assert!(rows.is_sorted_by(|above, below| above < below));

    screen.press("down up enter").shows(&format!("best\n{A}"));
    assert!(!screen.sees("popup") && fake.saves().is_empty());
    // The user sees this text, so no line has to say that it is not saved.
    assert!(!screen.sees("button:Save all"));
    screen.type_text("!").shows("best\nprint(P!ath)\nlast\n").press("ctrl-z ctrl-z").shows(A);
}

#[test]
fn a_slow_tool_does_not_hold_up_the_others_and_adds_its_fixes_below() {
    let (fake, mut screen) = open();
    screen.press("alt-enter");
    fake.answer(fixes(vec![here("one", FixKind::Quick), here("two", FixKind::Other)]), &mut screen);
    assert!(!screen.sees("popup"));
    screen.wait(600);
    screen.press("down");
    let before = tops(&mut screen, &["choice:one:ty", "chosen:two:ty"]);
    fake.answer(fixes(vec![here("best", FixKind::Preferred)]), &mut screen);
    let after = tops(&mut screen, &["choice:one:ty", "chosen:two:ty", "choice:best:ruff"]);
    assert!(after[..2] == before && after[2] > after[1]);
    screen.click("choice:best:ruff").shows(&format!("best\n{A}"));
}

/// Above the caret, the list ends at its line. More rows would push the others up.
#[test]
fn rows_stay_in_place_also_above_the_caret() {
    let text = "line\n".repeat(12);
    let fake = Fake::with_files(&[("a.py", &text)]);
    let mut screen = fake.open(&empty_folder("fixes"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("ctrl-end alt-enter");
    screen.cx.simulate_resize(size(px(800.0), px(400.0)));
    fake.answer(fixes(vec![here("one", FixKind::Quick), here("two", FixKind::Quick)]), &mut screen);
    screen.wait(600);
    let rows = ["chosen:one:ty", "choice:two:ty"];
    let (before, list) = (tops(&mut screen, &rows), screen.cx.debug_bounds("popup").unwrap());
    fake.answer(fixes((0..9).map(|number| here(&number.to_string(), FixKind::Quick)).collect()), &mut screen);
    assert_eq!((tops(&mut screen, &rows), screen.cx.debug_bounds("popup")), (before, Some(list)));
    assert!(list.size.height < px(70.0) && list.bottom() > px(200.0), "{list:?}");
    screen.press("down down down enter").shows(&format!("1\n{text}"));
}

/// Near the right edge, a longer row would need more room, and the list would have to move to the left.
#[test]
fn rows_do_not_move_sideways_either() {
    let (fake, mut screen) = open();
    screen.cx.simulate_resize(size(px(420.0), px(400.0)));
    screen.press("alt-enter");
    fake.answer(fixes(vec![here("one", FixKind::Quick)]), &mut screen);
    screen.wait(600);
    let before = screen.cx.debug_bounds("chosen:one:ty").unwrap();
    fake.answer(fixes(vec![here(&"wide ".repeat(40), FixKind::Quick)]), &mut screen);
    assert_eq!(screen.cx.debug_bounds("chosen:one:ty"), Some(before));
}

/// Whoever knows the list by heart presses both keys at once.
#[test]
fn enter_before_the_list_is_there_does_not_go_into_the_text() {
    let (fake, mut screen) = open();
    screen.press("alt-enter enter tab").shows(A);
    fake.answer(fixes(vec![]), &mut screen);
    screen.wait(600);
    assert!(screen.sees("note:Asking ruff…"));
    screen.press("enter").shows(A);
    fake.answer(fixes(vec![here("one", FixKind::Quick)]), &mut screen);
    assert!(screen.sees("chosen:one:ruff"));
    screen.press("enter").shows(&format!("one\n{A}"));
}

#[test]
fn a_tool_that_takes_long_is_named_until_it_answers() {
    let (fake, mut screen) = open();
    screen.press("alt-enter");
    fake.answer(fixes(vec![]), &mut screen);
    screen.wait(600);
    assert!(screen.sees("note:Asking ruff…"));
    fake.answer(fixes(vec![]), &mut screen);
    assert!(screen.sees("note:ty and ruff offer no fix here."));
}

#[test]
fn the_user_hears_why_there_is_no_fix() {
    let reason = || Err(Failure::Failed("ruff has a cold.".into()));
    for (first, second, note) in [
        (fixes(vec![]), reason(), "note:ty offers no fix here.\nruff has a cold."),
        (reason(), fixes(vec![]), "note:ruff offers no fix here.\nruff has a cold."),
    ] {
        let (fake, mut screen) = open();
        screen.press("alt-enter");
        fake.answer(first, &mut screen);
        fake.answer(second, &mut screen);
        assert!(screen.sees(note), "{note}");
    }

    // A line at the bottom says it already.
    let (fake, mut screen) = open();
    let last_error = "ruff has a cold.".to_owned();
    fake.say(Event::Tool { name: "ruff".into(), state: ToolState::Stopped { last_error } }, &mut screen);
    screen.press("alt-enter");
    fake.answer(fixes(vec![]), &mut screen);
    fake.answer(reason(), &mut screen);
    assert!(screen.sees("note:ty offers no fix here."));

    let (fake, mut screen) = open();
    screen.double_click("tree:notes.txt");
    fake.work(&mut screen);
    screen.press("alt-enter");
    assert!(screen.sees("note:No language server knows this kind of file.") && fake.questions().is_empty());
    screen.press("alt-insert alt-enter");
    assert!(screen.sees("note:Language servers know only files. Save this text first."));

    let fake = Fake::with_files(&[("a.py", A)]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("fixes"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("alt-enter");
    assert!(screen.sees("note:Language servers are off until you trust this folder."));
}

#[test]
fn whoever_goes_on_gets_no_list() {
    for key in ["escape", "x", "left"] {
        let (fake, mut screen) = open();
        screen.press("alt-enter").press(key);
        assert_eq!(given_up(&fake), 2, "{key}");
        fake.answer(fixes(vec![here("late", FixKind::Quick)]), &mut screen);
        screen.wait(600);
        assert!(!screen.sees("popup"), "{key}");
    }
    // Also if the list is there already and one tool is still asked.
    let (fake, mut screen) = open();
    screen.press("alt-enter");
    fake.answer(fixes(vec![here("one", FixKind::Quick)]), &mut screen);
    screen.wait(600);
    assert_eq!((screen.sees("chosen:one:ty"), given_up(&fake)), (true, 0));
    screen.press("down");
    assert_eq!(given_up(&fake), 0);
    screen.press("escape").shows(A);
    assert_eq!((screen.sees("popup"), given_up(&fake)), (false, 1));
}

#[test]
fn a_fix_in_several_files_is_saved_and_undone_like_a_rename() {
    let (fake, mut screen) = open();
    let both = |on_disk| [("a.py", Base::Version(0)), ("b.py", Base::Disk(stamp(on_disk)))];
    let ask = |on_disk, screen: &mut Screen| {
        screen.press("alt-enter");
        fake.answer(fixes(vec![fix("both", FixKind::Quick, &both(on_disk), "new\n")]), screen);
        fake.answer(fixes(vec![]), screen);
        screen.press("enter");
    };
    // The server has read another text than the one that is on the disk now.
    ask("older", &mut screen);
    assert!(screen.sees("work:Changing 2 files…"));
    fake.work(&mut screen);
    let refused = "notice:Nothing was changed by “both”: a text was changed in the meantime";
    assert!(screen.sees(refused) && !screen.sees("work:Changing 2 files…"));
    assert_eq!(screen.texts(), [A]);

    ask(B, &mut screen);
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [format!("new\n{A}"), format!("new\n{B}")]);
    assert!(screen.sees("front:a.py") && screen.sees("notice:The fix is not saved yet in 2 files."));
    assert_eq!(fake.read("b.py").unwrap(), B);
    screen.click("button:Undo in 2 files");
    assert_eq!(screen.texts(), [A, B]);
}

/// Only the text in front is fixed, and the line about the others still tells of what changed them.
#[test]
fn a_small_fix_does_not_forget_the_last_change_of_several_files() {
    let (fake, mut screen) = open();
    let files = [("a.py", Base::Version(0)), ("b.py", Base::Disk(stamp(B)))];
    screen.press("alt-enter");
    fake.answer(fixes(vec![fix("both", FixKind::Quick, &files, "new\n")]), &mut screen);
    fake.answer(fixes(vec![]), &mut screen);
    screen.press("enter");
    fake.work(&mut screen);
    screen.press("alt-enter");
    let version = fake.questions()[0].0.version;
    fake.answer(fixes(vec![fix("x", FixKind::Quick, &[("a.py", Base::Version(version))], "x\n")]), &mut screen);
    fake.answer(fixes(vec![]), &mut screen);
    screen.press("enter");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [format!("x\nnew\n{A}"), format!("new\n{B}")]);
    assert!(screen.sees("notice:The fix is not saved yet in 2 files."));
    screen.click("button:Undo in 2 files");
    assert!(screen.sees("notice:Nothing was undone in 1 file: changed or closed since the fix"));
    assert_eq!(screen.texts(), [format!("x\nnew\n{A}"), B.into()]);
}

/// The user does not see that text, so a line must tell of it.
#[test]
fn a_fix_in_another_tab_alone_is_not_silent() {
    let (fake, mut screen) = open();
    screen.double_click("tree:b.py");
    fake.work(&mut screen);
    screen.double_click("tree:a.py").press("alt-enter");
    fake.answer(fixes(vec![fix("there", FixKind::Quick, &[("b.py", Base::Version(0))], "new\n")]), &mut screen);
    fake.answer(fixes(vec![]), &mut screen);
    screen.press("enter");
    assert!(screen.sees("front:a.py") && screen.sees("notice:The fix is not saved yet in 1 file."));
    assert!(screen.texts().contains(&format!("new\n{B}")));
}

#[test]
fn nothing_is_offered_while_a_rename_is_going_on() {
    let (fake, mut screen) = open();
    screen.press("shift-f6").type_text("new").press("enter alt-enter");
    assert!(screen.sees("note:The last change is still going on.") && fake.questions().len() == 1);
}

/// The list can stay open while another program writes a file that is open too.
#[test]
fn a_fix_for_texts_that_have_changed_changes_nothing() {
    let (fake, mut screen) = open();
    screen.double_click("tree:b.py");
    fake.work(&mut screen);
    screen.double_click("tree:a.py").press("alt-enter");
    fake.answer(fixes(vec![here("one", FixKind::Quick)]), &mut screen);
    fake.answer(fixes(vec![]), &mut screen);
    fake.write("b.py", Some("other\n"));
    fake.work(&mut screen);
    assert!(screen.sees("chosen:one:ty"));
    screen.press("enter").shows(A);
    assert!(screen.sees("notice:Nothing was changed by “one”: a text was changed in the meantime"));
}

#[test]
fn what_is_put_in_gets_the_line_endings_of_the_file() {
    let fake = Fake::with_files(&[("a.py", "one\r\ntwo\r\n")]);
    let mut screen = fake.open(&empty_folder("fixes"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("alt-enter");
    fake.answer(fixes(vec![here("import x", FixKind::Quick)]), &mut screen);
    fake.answer(fixes(vec![]), &mut screen);
    screen.press("enter").shows("import x\r\none\r\ntwo\r\n");
}

#[test]
fn fixes_with_the_same_title_say_where_they_begin() {
    let (fake, mut screen) = open();
    screen.press("alt-enter");
    let mut second = here("import", FixKind::Quick);
    second.files[0].edits[0] =
        TextEdit { start: Point { line: 1, utf16: 0 }, end: Point { line: 1, utf16: 4 }, insert: "second".into() };
    fake.answer(fixes(vec![here("import", FixKind::Quick), second, here("x", FixKind::Quick)]), &mut screen);
    fake.answer(fixes(vec![here("import", FixKind::Other)]), &mut screen);
    for row in ["chosen:import:ty a.py:1", "choice:import:ruff a.py:1", "choice:x:ty"] {
        assert!(screen.sees(row), "{row}");
    }
    screen.click("choice:import:ty a.py:2").shows("print(Path)\nsecond\n");
}

#[test]
fn many_fixes_and_long_titles_stay_in_a_small_window() {
    let (fake, mut screen) = open();
    screen.cx.simulate_resize(size(px(420.0), px(400.0)));
    screen.press("alt-enter");
    let title = "wide ".repeat(40);
    let many = (0..100).map(|number| here(&format!("{title}{number}"), FixKind::Quick)).collect();
    fake.answer(fixes(many), &mut screen);
    fake.answer(fixes(vec![]), &mut screen);
    let list = screen.cx.debug_bounds("popup").unwrap();
    assert!(list.left() >= px(0.0) && list.right() <= px(420.0) && list.bottom() <= px(400.0), "{list:?}");
    for _ in 0..120 {
        screen.press("down");
    }
    assert!(screen.sees(&format!("chosen:{title}99:ty")));
}

#[test]
fn the_list_of_problems_leads_to_their_fixes() {
    let (fake, mut screen) = open();
    report(&fake, &mut screen, "ty", "b.py", vec![error(0, (1, 3), "in b")]);
    // The file of the second problem has no tab yet.
    screen.press("alt-6 down alt-enter");
    fake.work(&mut screen);
    let asked = fake.questions();
    assert_eq!((asked.len(), &asked[0].0.path, asked[0].0.point), (2, &path("b.py"), Point { line: 0, utf16: 1 }));
    fake.answer(fixes(vec![]), &mut screen);
    fake.answer(fixes(vec![]), &mut screen);
    assert!(screen.sees("front:b.py") && screen.sees("note:ty and ruff offer no fix here."));

    // The button does the same. Here the file is open, and its caret elsewhere.
    screen.press("escape alt-6 up").click("button:Fix…");
    let asked = fake.questions();
    assert_eq!((asked.len(), &asked[0].0.path, asked[0].0.point), (2, &path("a.py"), Point { line: 0, utf16: 6 }));
    // So it does with the keyboard.
    let count = fake.questions().len();
    screen.press("alt-6 shift-tab shift-tab shift-tab").press_button();
    assert_eq!(fake.questions().len(), count + 2);
    screen.press("alt-6");
    run(&mut screen, "Fix the problem…");
    assert_eq!(fake.questions().len(), count + 4);

    // Another problem takes the place of the chosen one while the button is held down. Nobody has chosen that.
    let count = fake.questions().len();
    for (new, more) in [("another", 0), ("missing", 2)] {
        report(&fake, &mut screen, "ty", "a.py", vec![error(0, (6, 10), "missing")]);
        screen.click_during("button:Fix…", |screen| {
            report(&fake, screen, "ty", "a.py", vec![error(0, (6, 10), new)]);
        });
        assert_eq!(fake.questions().len(), count + more, "{new}");
    }
    report(&fake, &mut screen, "ty", "a.py", vec![]);
    report(&fake, &mut screen, "ty", "b.py", vec![]);
    assert!(!screen.sees("button:Fix…"));
}

#[test]
fn the_box_with_what_is_wrong_offers_the_fixes() {
    // By the key that opens it, where the caret stays.
    let (fake, mut screen) = open();
    screen.press("ctrl-f1").click("button:Fix… (Alt+Enter)");
    assert_eq!(fake.questions().iter().map(|(at, _)| at.point.utf16).collect::<Vec<_>>(), [7, 7]);

    // By the mouse, and the caret is elsewhere. Meanwhile the tool reports again: the same and more, or that it is solved.
    for (place, message) in [(Some(6), "missing"), (None, "another")] {
        let (fake, mut screen) = open();
        screen.press("ctrl-end");
        rest_on(&mut screen, 0, 8);
        assert!(screen.sees("message at its place:missing"));
        screen.click_during("button:Fix… (Alt+Enter)", |screen| {
            report(&fake, screen, "ty", "a.py", vec![error(1, (0, 4), "more"), error(0, (6, 10), message)]);
            assert!(screen.sees("popup"));
        });
        let asked = fake.questions().into_iter().filter(|(_, ask)| matches!(ask, LanguageAsk::Fixes { .. }));
        let asked: Vec<_> = asked.map(|(at, _)| (at.point.line, at.point.utf16)).collect();
        assert_eq!(asked, place.map_or(vec![], |column| vec![(0, column); 2]), "{message}");
        assert!(place.is_some() || !screen.sees("popup"));
    }

    // Where nothing is wrong there is no button.
    let (_, mut screen) = open();
    screen.press("ctrl-end ctrl-q");
    assert!(!screen.sees("button:Fix… (Alt+Enter)"));
}
