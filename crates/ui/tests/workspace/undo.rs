//! Undoing a single change in the text, and all changes of a file, back to what Git has.

use crate::breakpoints::click_number;
use crate::changed_files::file;
use crate::fake::{FOLDER, Fake, path};
use crate::marks::bars;
use crate::screen::{Screen, empty_folder};
use gpui::{Pixels, Point, point, px};
use protocol::ChangeKind::{Added, Conflicted, Deleted, Modified, Untracked};
use protocol::{
    ChangeKind, Failure, FileStatus, GitRequest, HistoryRequest, LineChange, Request, Response, TextEdit, ToBackend,
};

const COMMITTED: &str = "a\nb\nc\nd\ne\nf\n";
const NOW: &str = "a\nB\nc\nd\nf\ng\n";
const VIEW: &str = "compared:- last commit, + your text: file";
const SAME: &str = "instead:Your text is as in the last commit.";

/// Opens a file in which `b` was changed, `e` is gone and `g` is new.
fn open_text() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("file", NOW), ("other", "x\n")]);
    let change = |start, added, removed| LineChange { start, added, removed };
    let mut state = fake.state();
    let repo = state.repo.get_or_insert_default();
    repo.changed_lines.insert(path("file"), vec![change(1, 1, 1), change(4, 0, 1), change(5, 1, 0)]);
    repo.last_commit.insert(path("file"), COMMITTED.into());
    drop(state);
    let mut screen = fake.open(&empty_folder("undo"));
    screen.double_click("tree:file");
    fake.settle(&mut screen);
    (fake, screen)
}

#[track_caller]
fn sees(screen: &mut Screen, names: &[&str]) {
    for name in names {
        assert!(screen.sees(name), "{name}");
    }
}

/// A place that is so many lines below the top of the text, beside it or in it.
fn beside(screen: &mut Screen, lines: f32, left_of_text: f32) -> Point<Pixels> {
    let right = bars(screen)[0].2.right() + px(4.0);
    let top = screen.cx.debug_bounds("text").unwrap().top();
    point(right - px(left_of_text), top + px(22.0 * lines))
}

fn click(screen: &mut Screen, place: Point<Pixels>) {
    screen.cx.simulate_click(place, gpui::Modifiers::none());
}

#[test]
fn a_click_on_a_mark_shows_that_change_and_undoing_it_is_an_edit() {
    let (fake, mut screen) = open_text();
    let bar = bars(&mut screen)[0].2.center();
    click(&mut screen, bar);
    fake.settle(&mut screen);
    sees(&mut screen, &["front:file (last commit)", VIEW, "keyboard:Change 1 of 3, line 2"]);
    screen.press("space");
    fake.settle(&mut screen);
    assert_eq!(screen.texts(), ["a\nb\nc\nd\nf\ng\n"]);
    // The next change is chosen. A button is about its own one, here the last.
    sees(&mut screen, &["keyboard:Change 1 of 2, line 5"]);
    screen.click("button:Undo this change");
    fake.settle(&mut screen);
    assert_eq!(screen.texts(), ["a\nb\nc\nd\nf\n"]);
    assert!(fake.saves().is_empty() && !screen.sees("words"));
    assert_eq!(fake.read("file").as_deref(), Some(NOW));

    screen.press("ctrl-z");
    fake.settle(&mut screen);
    assert_eq!(screen.texts(), ["a\nb\nc\nd\nf\ng\n"]);
    screen.press("ctrl-shift-z");
    fake.settle(&mut screen);
    screen.press("space");
    fake.settle(&mut screen);
    sees(&mut screen, &[SAME]);
    screen.press("ctrl-s");
    fake.settle(&mut screen);
    assert_eq!(fake.read("file").as_deref(), Some(COMMITTED));
}

#[test]
fn a_mark_is_clicked_in_all_the_room_between_the_numbers_and_the_text() {
    // Lines below the top, room to the text, and the change that is shown.
    for (lines, left, line) in [
        (1.1, 1.0, Some("line 2")),
        (1.9, 7.0, Some("line 2")),
        // The sign for what is gone is half a line high above and below.
        (3.6, 1.0, Some("line 5")),
        (4.4, 7.0, Some("line 5")),
        (5.1, 4.0, Some("line 6")),
        (0.9, 4.0, None),
        (3.4, 4.0, None),
        (1.5, -1.0, None),
    ] {
        let (fake, mut screen) = open_text();
        let place = beside(&mut screen, lines, left);
        click(&mut screen, place);
        fake.settle(&mut screen);
        let shown = ["1", "2", "3"].iter().zip(["line 2", "line 5", "line 6"]);
        let shown = shown.map(|(number, line)| (format!("keyboard:Change {number} of 3, {line}"), line));
        let shown: Vec<_> = shown.filter(|(name, _)| screen.sees(name)).map(|(_, line)| line).collect();
        assert_eq!(shown, line.into_iter().collect::<Vec<_>>(), "{lines} {left}");
        assert!(line.is_some() || screen.sees("front:file"));
    }
    // The sign for what is gone reaches into the room of the numbers.
    let (fake, mut screen) = open_text();
    let sign = bars(&mut screen)[1].2.center();
    click(&mut screen, sign);
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:Change 2 of 3, line 5"]);
    screen.press("alt-left");
    assert!(screen.breakpoints().is_empty());
    // The numbers are for breakpoints, as before.
    let (_, mut screen) = open_text();
    click_number(&mut screen, 1);
    assert_eq!(screen.breakpoints(), [1]);
    // While the text is not that of the file, there are no marks.
    screen.type_text("1");
    assert!(bars(&mut screen).is_empty() && !screen.sees("differences"));
}

#[test]
fn the_key_goes_to_the_change_that_is_nearest_to_the_caret() {
    let (fake, mut screen) = open_text();
    for (keys, shown) in [
        ("ctrl-home", "Change 1 of 3, line 2"),
        ("ctrl-end", "Change 3 of 3, line 6"),
        ("ctrl-home down down down down", "Change 2 of 3, line 5"),
    ] {
        screen.press(keys).press("ctrl-alt-z");
        fake.settle(&mut screen);
        sees(&mut screen, &["front:file (last commit)", &format!("keyboard:{shown}")]);
        // Back to the text, and the view is still open behind it.
        screen.press("alt-left");
        sees(&mut screen, &["front:file"]);
    }
    // It also counts for a text that is not saved.
    screen.press("ctrl-home").type_text("1");
    screen.press("ctrl-alt-z");
    fake.settle(&mut screen);
    sees(&mut screen, &["keyboard:Change 1 of 3, line 1"]);
}

#[test]
fn the_view_follows_the_last_commit_and_says_why_there_is_nothing() {
    let (fake, mut screen) = open_text();
    fake.state().git_waits = true;
    screen.press("ctrl-alt-z");
    fake.settle(&mut screen);
    sees(&mut screen, &["instead:Asking Git…"]);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    sees(&mut screen, &[VIEW]);
    fake.change_repo(&mut screen, |repo| drop(repo.last_commit.insert(path("file"), NOW.into())));
    sees(&mut screen, &[SAME]);
    fake.change_repo(&mut screen, |repo| repo.last_commit.clear());
    let why = "instead:This file cannot be compared with the last commit: it is not in the last commit";
    sees(&mut screen, &[why]);
    // Another file gets a view of its own.
    screen.press("alt-1").double_click("tree:other");
    fake.settle(&mut screen);
    fake.state().repo.as_mut().unwrap().last_commit.insert(path("other"), "y\n".into());
    screen.press("ctrl-alt-z");
    fake.settle(&mut screen);
    sees(&mut screen, &["compared:- last commit, + your text: other"]);

    screen.press("alt-insert ctrl-alt-z");
    sees(&mut screen, &["notice:This text is not in a file yet, so there is no commit with it."]);
}

/// Undoing a change would put the lines of one file into another.
#[test]
fn a_late_answer_about_one_file_is_not_shown_for_another() {
    let (fake, mut screen) = open_text();
    fake.state().repo.as_mut().unwrap().last_commit.insert(path("other"), "y\n".into());
    fake.state().git_waits = true;
    screen.press("ctrl-alt-z");
    let is_asked = |message: &ToBackend| {
        matches!(message, ToBackend::Request { body: Request::Git(GitRequest::LastCommit { .. }), .. })
    };
    let answer_one = |screen: &mut Screen| {
        fake.state().git_waits = false;
        fake.do_git_work();
        fake.state().git_waits = true;
        fake.work(screen);
    };
    fake.work(&mut screen);
    for _ in 0..20 {
        if !fake.state().received.iter().any(is_asked) {
            answer_one(&mut screen);
        }
    }
    assert!(fake.state().received.iter().any(is_asked));
    screen.press("alt-1").double_click("tree:other");
    fake.work(&mut screen);
    screen.press("ctrl-alt-z");
    answer_one(&mut screen);
    sees(&mut screen, &["front:other (last commit)", "instead:Asking Git…"]);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    sees(&mut screen, &["compared:- last commit, + your text: other"]);
}

#[test]
fn clearing_the_history_leaves_the_last_commit_in_view() {
    let (fake, mut screen) = open_text();
    screen.press("ctrl-alt-z alt-9");
    fake.settle(&mut screen);
    screen.click("button:Clear history…").click("button:Clear history");
    fake.settle(&mut screen);
    fake.take_messages();
    let clears = |message: &ToBackend| {
        matches!(message, ToBackend::Request { body: Request::History(HistoryRequest::Clear { .. }), .. })
    };
    assert!(fake.state().received.iter().any(clears));
    sees(&mut screen, &["front:file (last commit)", VIEW]);
}

#[test]
fn nothing_is_compared_without_trust() {
    let fake = Fake::with_files(&[("file", NOW)]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("undo"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:file");
    fake.work(&mut screen);
    screen.press("ctrl-alt-z");
    sees(&mut screen, &["notice:Git is off until you trust this folder.", "front:file"]);
}

const QUESTION: &str = "question:Undo all changes in file?";
const BUTTON: &str = "button:Undo the changes in file…";
const KEPT: &str = "detail:The file goes back to what was in the last commit. What is in it now stays in the panel History \
    (Alt+9) for up to 30 days.";

/// Opens the list with the file, which has changed in this way. The keyboard is on it.
fn open_list(staged: Option<ChangeKind>, unstaged: ChangeKind) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("file", NOW)]);
    fake.state().repo.get_or_insert_default().files = vec![file("file", staged, Some(unstaged))];
    fake.state().repo.as_mut().unwrap().index.insert(path("file"), COMMITTED.into());
    let mut screen = fake.open(&empty_folder("undo"));
    fake.settle(&mut screen);
    (fake, screen)
}

/// Only the chosen line has the button.
fn ask(fake: &Fake, screen: &mut Screen) {
    if !screen.sees(BUTTON) {
        let is_gone = screen.sees("change:Changes:file:D");
        screen.click(if is_gone { "change:Changes:file:D" } else { "change:Changes:file:M" });
    }
    screen.click(BUTTON);
    fake.settle(screen);
}

#[test]
fn a_file_is_undone_after_one_question_and_its_tab_follows() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.double_click("tree:file");
    fake.settle(&mut screen);
    screen.press("alt-0 down down");
    assert!(!screen.sees(BUTTON));
    screen.press("down");
    sees(&mut screen, &["keyboard:change:Changes:file:M", BUTTON]);
    screen.press("ctrl-alt-z");
    fake.settle(&mut screen);
    let detail = if cfg!(target_os = "macos") { KEPT.replace("Alt+9", "Cmd+9") } else { KEPT.into() };
    sees(&mut screen, &[QUESTION, &detail]);
    // It was recorded before the question, and nothing has happened yet.
    assert_eq!(fake.state().history[&path("file")].last().unwrap().1, NOW);
    assert_eq!(fake.read("file").as_deref(), Some(NOW));
    // The harmless answer comes first.
    screen.press_button();
    fake.settle(&mut screen);
    assert!(!screen.sees(QUESTION));
    assert_eq!(fake.read("file").as_deref(), Some(NOW));

    ask(&fake, &mut screen);
    screen.click("button:Undo changes");
    fake.settle(&mut screen);
    assert_eq!(fake.read("file").as_deref(), Some(COMMITTED));
    assert_eq!(screen.texts(), [COMMITTED]);
    assert!(!screen.has_unsaved_text() && !screen.sees(BUTTON) && !screen.sees("button:Dismiss"));
    screen.press("escape ctrl-z");
    assert_eq!(screen.texts(), [NOW]);
}

#[test]
fn text_that_is_not_saved_is_named_and_comes_back_with_undo() {
    let (fake, mut screen) = open_list(Some(Modified), Modified);
    screen.double_click("tree:file");
    fake.settle(&mut screen);
    screen.type_text("typed ");
    screen.press("alt-0");
    ask(&fake, &mut screen);
    let detail = KEPT.replace("was in the last commit", "is staged").replace(
        "30 days.",
        "30 days. The text in its tab is not saved and goes too. Undo in the tab brings that back, until you close it.",
    );
    let detail = if cfg!(target_os = "macos") { detail.replace("Alt+9", "Cmd+9") } else { detail };
    sees(&mut screen, &[QUESTION, &detail]);
    screen.click("button:Undo changes");
    fake.settle(&mut screen);
    assert_eq!(screen.texts(), [COMMITTED]);
    assert!(!screen.has_unsaved_text());
    screen.press("escape ctrl-z");
    assert_eq!(screen.texts(), [format!("typed {NOW}")]);
    assert_eq!(fake.read("file").as_deref(), Some(COMMITTED));
}

/// The user has agreed to lose the text that was there then, and not what they typed while Git was at work.
#[test]
fn what_is_typed_after_the_answer_stays() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.double_click("tree:file");
    fake.settle(&mut screen);
    screen.type_text("1");
    screen.press("alt-0");
    ask(&fake, &mut screen);
    fake.state().git_waits = true;
    screen.click("button:Undo changes");
    screen.press("escape").type_text("2");
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    assert_eq!(fake.read("file").as_deref(), Some(COMMITTED));
    assert_eq!(screen.texts(), [format!("12{NOW}")]);
    sees(&mut screen, &["button:Compare"]);
}

#[test]
fn the_question_says_if_nothing_keeps_the_text() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.press("alt-0");
    fake.state().history_says.push_back(Err(Failure::Unsupported("This file is left out.".into())));
    ask(&fake, &mut screen);
    let detail = "detail:The file goes back to what was in the last commit. What is in it now cannot be found again: \
        This file is left out.";
    sees(&mut screen, &[QUESTION, detail]);
    // Who agrees to that is not asked for more.
    fake.state().history_says.push_back(Err(Failure::Unsupported("This file is left out.".into())));
    screen.click("button:Undo changes");
    fake.settle(&mut screen);
    assert_eq!(fake.read("file").as_deref(), Some(COMMITTED));
}

/// The history keeps the text all the same, but only shows it once there is a text in the file again.
#[test]
fn the_question_says_if_the_file_cannot_be_opened_after_that() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.press("alt-0");
    fake.state().repo.as_mut().unwrap().index.insert(path("file"), "\0".into());
    ask(&fake, &mut screen);
    let detail = if cfg!(target_os = "macos") { KEPT.replace("Alt+9", "Cmd+9") } else { KEPT.into() };
    let more =
        "superedit cannot open what comes back, and the panel History shows a file only while there is a text in it.";
    sees(&mut screen, &[QUESTION, &format!("{detail} {more}")]);
}

/// The list shows what Git said last, and that can be out of date.
#[test]
fn the_question_names_what_really_comes_back() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.press("alt-0").click("change:Changes:file:M");
    fake.state().repo.as_mut().unwrap().files = vec![file("file", Some(Modified), Some(Modified))];
    ask(&fake, &mut screen);
    sees(&mut screen, &["change:Changes:file:M", "group:Staged:0", QUESTION]);
    let detail = if cfg!(target_os = "macos") { KEPT.replace("Alt+9", "Cmd+9") } else { KEPT.into() };
    sees(&mut screen, &[&detail.replace("was in the last commit", "is staged")]);
}

/// Another window can clear the history while this one asks.
#[test]
fn nothing_is_written_if_the_promised_text_is_no_longer_kept() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.press("alt-0");
    ask(&fake, &mut screen);
    fake.state().history_says.push_back(Err(Failure::Unsupported("This file is left out.".into())));
    screen.click("button:Undo changes");
    fake.settle(&mut screen);
    sees(&mut screen, &["notice:Nothing of file was undone: This file is left out."]);
    assert_eq!(fake.read("file").as_deref(), Some(NOW));
}

/// The question did not name the text that the formatter has made since.
#[test]
fn a_text_that_changes_during_the_question_stays() {
    let fake = Fake::with_files(&[("a.py", "a=1\n")]);
    fake.state().repo.get_or_insert_default().files = vec![file("a.py", None, Some(Modified))];
    fake.state().repo.as_mut().unwrap().index.insert(path("a.py"), "b\n".into());
    let mut screen = fake.open(&empty_folder("undo"));
    screen.double_click("tree:a.py");
    fake.settle(&mut screen);
    screen.press("ctrl-alt-l alt-0 down down down ctrl-alt-z");
    fake.settle(&mut screen);
    sees(&mut screen, &["question:Undo all changes in a.py?"]);
    let (start, end) = (text::Point { line: 0, utf16: 1 }, text::Point { line: 0, utf16: 2 });
    fake.answer(Ok(Response::Edits(vec![TextEdit { start, end, insert: " = ".into() }])), &mut screen);
    screen.click("button:Undo changes");
    fake.settle(&mut screen);
    assert_eq!((screen.texts(), fake.read("a.py").as_deref()), (vec!["a = 1\n".into()], Some("a=1\n")));
    sees(&mut screen, &["notice:Nothing of a.py was undone: it has changed in the meantime. Look at it again first"]);
}

#[test]
fn a_backend_that_ends_leaves_it_open_what_was_undone() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.press("alt-0");
    ask(&fake, &mut screen);
    fake.state().git_waits = true;
    screen.click("button:Undo changes");
    fake.work(&mut screen);
    fake.end(&mut screen);
    let doubt = "notice:file may not have been undone completely: the backend ended";
    sees(&mut screen, &[doubt]);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    ask(&fake, &mut screen);
    assert!(screen.sees(QUESTION) && !screen.sees(doubt));
}

#[test]
fn a_deleted_file_comes_back_and_nothing_is_recorded_for_that() {
    let (fake, mut screen) = open_list(None, Deleted);
    fake.write("file", None);
    fake.settle(&mut screen);
    screen.press("alt-0");
    ask(&fake, &mut screen);
    sees(&mut screen, &["question:Bring file back?", "detail:It comes back as it was in the last commit."]);
    assert!(fake.state().history.is_empty());
    screen.click("button:Bring back");
    fake.settle(&mut screen);
    assert_eq!(fake.read("file").as_deref(), Some(COMMITTED));
}

#[test]
fn nothing_is_undone_that_has_changed_since_the_question() {
    let (fake, mut screen) = open_list(None, Modified);
    screen.press("alt-0");
    ask(&fake, &mut screen);
    fake.write("file", Some("by an agent"));
    fake.settle(&mut screen);
    screen.click("button:Undo changes");
    fake.settle(&mut screen);
    let why = "notice:Nothing of file was undone: it has changed in the meantime. Look at it again first";
    sees(&mut screen, &[why]);
    assert_eq!(fake.read("file").as_deref(), Some("by an agent"));
    // The next try takes the notice away.
    ask(&fake, &mut screen);
    assert!(screen.sees(QUESTION) && !screen.sees(why));
    // It can also change before the question, while the history records it.
    screen.press("escape");
    fake.state().history_says.push_back(Err(Failure::Stale));
    ask(&fake, &mut screen);
    assert!(screen.sees(why) && !screen.sees(QUESTION));
}

/// The first recording of a large folder can take half a minute. A question after that would take a key that is for the text.
#[test]
fn a_question_that_comes_late_is_not_asked_any_more() {
    for goes_on in [false, true] {
        let (fake, mut screen) = open_list(None, Modified);
        screen.press("alt-0");
        fake.state().history_waits = true;
        ask(&fake, &mut screen);
        sees(&mut screen, &["work:Recording file…"]);
        if goes_on {
            screen.press("down");
        }
        fake.state().history_waits = false;
        fake.settle(&mut screen);
        assert_eq!((screen.sees(QUESTION), screen.sees("work:Recording file…")), (!goes_on, false));
    }
}

#[test]
fn what_cannot_be_undone_has_no_button_and_the_key_says_why() {
    let asked = |fake: &Fake| {
        fake.take_messages();
        let is_one =
            |message: &&ToBackend| matches!(message, ToBackend::Request { body: Request::UndoFile { .. }, .. });
        fake.state().received.iter().filter(is_one).count()
    };
    let cases: [(FileStatus, &str, &str); 4] = [
        (file("file", Some(Modified), None), "down down", "these changes are staged. Unstage them first."),
        (file("file", None, Some(Untracked)), "down down down", "Git does not follow it yet"),
        (file("file", None, Some(Conflicted)), "down down down", "Git does not follow it yet"),
        (file("file", None, Some(Added)), "down down down", "Git does not follow it yet"),
    ];
    for (status, keys, why) in cases {
        let (fake, mut screen) = open_list(None, Modified);
        fake.change_repo(&mut screen, |repo| (repo.files, repo.index) = (vec![status.clone()], Default::default()));
        screen.press("alt-0").press(keys).press("ctrl-alt-z");
        fake.settle(&mut screen);
        assert!(!screen.sees(BUTTON), "{status:?}");
        sees(&mut screen, &[&format!("notice:Nothing of file was undone: {why}")]);
    }
    // On the title of a group, the key does nothing.
    let (fake, mut screen) = open_list(None, Modified);
    screen.press("alt-0 down ctrl-alt-z");
    fake.settle(&mut screen);
    assert!(asked(&fake) == 0 && !screen.sees("button:Dismiss"));
    // The commit can change what is staged.
    fake.change_repo(&mut screen, |repo| repo.files.push(file("staged", Some(Modified), None)));
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    screen.click("change:Changes:file:M").click(BUTTON);
    fake.work(&mut screen);
    sees(&mut screen, &["notice:Nothing of file was undone: Git is still busy with the commit."]);
    assert_eq!(asked(&fake), 0);
}
