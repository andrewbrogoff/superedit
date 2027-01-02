//! Committing: the message, which never gets lost, and what the window says while Git works, after a commit and after a failure.

use crate::buttons::hears;
use crate::fake::{Fake, Repo, hunk, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::{leave, wait_for_file};
use gpui::{px, size};
use protocol::ChangeKind::{Added, Modified};
use protocol::{Event, Failure, FileStatus, Side};
use std::fs;

/// A repository with one staged file and another one that is not.
fn repo() -> Repo {
    let staged = FileStatus { path: path("a"), staged: Some(Modified), unstaged: None };
    let other = FileStatus { path: path("b"), staged: None, unstaged: Some(Modified) };
    Repo { branch: "main".into(), files: vec![staged, other], ..Repo::default() }
}

fn open(repo: Repo) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    fake.state().repo = Some(repo);
    let mut screen = fake.open(&empty_folder("commit"));
    fake.settle(&mut screen);
    (fake, screen)
}

fn commits(fake: &Fake) -> Vec<String> {
    fake.state().repo.as_ref().unwrap().commits.clone()
}

/// What is in the field.
#[track_caller]
fn message(screen: &mut Screen, expected: &str) {
    assert!(screen.sees(&format!("commit message:{expected}")), "not {expected:?}");
}

#[test]
fn a_message_is_written_and_what_is_staged_is_committed() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("Fix").press("enter").type_text("More").press("ctrl-enter");
    assert!(screen.sees("work:Committing… 0 s"));
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["Fix\nMore"]);
    message(&mut screen, "");
    assert!(screen.sees("group:Staged:0") && screen.sees("change:Changes:b:M"));
    assert!(screen.sees("work:Committed: Fix"));
    screen.wait(7000);
    assert!(screen.sees("work:Committed: Fix"));
    screen.wait(1000);
    assert!(!screen.sees("work:Committed: Fix"));
    // It is still there to be used again.
    screen.press("ctrl-z");
    message(&mut screen, "Fix\nMore");
}

#[test]
fn the_button_and_the_key_in_the_list_commit_too() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("one").press("tab").press_button();
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["one"]);
    screen.press("ctrl-k").type_text("two").click("button:Stage all");
    fake.settle(&mut screen);
    screen.click("button:Commit");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["one", "two"]);
    fake.change_repo(&mut screen, |own| own.files = repo().files);
    screen.press("ctrl-k").type_text("three").press("shift-tab down");
    assert!(screen.sees("keyboard:group:Staged:1"));
    screen.press("ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["one", "two", "three"]);
}

#[test]
fn escape_leaves_the_message_for_the_document() {
    let (_, mut screen) = open(repo());
    screen.press("shift-escape alt-insert ctrl-k").type_text("one").press("escape").type_text("1").shows("1");
    message(&mut screen, "one");
}

/// Or it would leave no room for the files.
#[test]
fn the_message_is_lower_in_a_low_window() {
    let (_, mut screen) = open(repo());
    screen.press("alt-0");
    for (window, height) in [(1000.0, 120.0), (400.0, 80.0)] {
        screen.cx.simulate_resize(size(px(1000.0), px(window)));
        assert_eq!(height_of_message(&mut screen, ""), height);
    }
}

fn height_of_message(screen: &mut Screen, message: &str) -> f32 {
    let name = format!("commit message:{message}").leak();
    screen.cx.debug_bounds(name).unwrap().size.height.into()
}

/// The panel is narrow, and a message is mostly longer than five rows of it.
#[test]
fn all_of_a_long_message_can_be_read() {
    let (_, mut screen) = open(repo());
    screen.cx.simulate_resize(size(px(1000.0), px(1000.0)));
    screen.press("ctrl-k").type_text("One line.");
    assert_eq!(height_of_message(&mut screen, "One line."), 120.0);
    let more = " Words that go on in the next row.".repeat(5);
    screen.type_text(&more);
    let grown = height_of_message(&mut screen, &format!("One line.{more}"));
    assert!((142.0..400.0).contains(&grown) && (grown - 10.0) % 22.0 == 0.0, "{grown}");
    screen.press("ctrl-a").type_text(&more.repeat(9));
    assert_eq!(height_of_message(&mut screen, &more.repeat(9)), 400.0);
    // Two fifths, also if that is not a whole number of rows.
    screen.cx.simulate_resize(size(px(1000.0), px(600.0)));
    assert_eq!(height_of_message(&mut screen, &more.repeat(9)), 240.0);
    screen.cx.simulate_resize(size(px(1000.0), px(1000.0)));
    screen.press("ctrl-a backspace");
    assert_eq!(height_of_message(&mut screen, ""), 120.0);
    screen.type_text("a").press("enter enter enter enter enter enter").type_text("b");
    assert_eq!(height_of_message(&mut screen, "a\n\n\n\n\n\nb"), 7.0 * 22.0 + 10.0);
}

/// The width of the field is only known when it has been drawn once.
#[test]
fn a_long_message_from_last_time_can_be_read_after_the_next_frame() {
    let state_dir = empty_folder("long-message");
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo = Some(repo());
    let words = "Words that go on in the next row. ".repeat(6);
    let mut screen = fake.open(&state_dir);
    fake.bring_back(&mut screen);
    screen.press("ctrl-k").type_text(&words);
    wait_for_file(&state_dir.join("commit-messages.json"), &words);
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    let next_frame = |screen: &mut Screen| {
        screen.cx.update(|window, cx| window.simulate_next_frame(cx));
        screen.cx.run_until_parked();
    };
    next_frame(&mut screen);
    let height = height_of_message(&mut screen, &words);
    assert!(height > 142.0, "{height}");
    // Nothing asks for a frame after that, or the program would draw all the time.
    next_frame(&mut screen);
    assert_eq!(screen.cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
}

#[test]
fn without_a_message_the_keyboard_goes_there() {
    let (fake, mut screen) = open(repo());
    screen.press("alt-0").click("button:Commit").type_text(" ").press("ctrl-enter");
    fake.settle(&mut screen);
    assert!(commits(&fake).is_empty());
    message(&mut screen, " ");
}

#[test]
fn with_nothing_staged_it_offers_to_stage_everything() {
    let (fake, mut screen) = open(repo());
    fake.change_repo(&mut screen, |repo| repo.files.remove(0).staged = None);
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    fake.settle(&mut screen);
    assert!(commits(&fake).is_empty());
    assert!(screen.sees("commit says:Nothing is staged for a commit yet.") && !screen.sees("button:Commit"));
    screen.press("tab").press_button();
    fake.settle(&mut screen);
    assert!(screen.sees("change:Staged:b:M") && !screen.sees("button:Stage all"));
    screen.press("ctrl-k ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);
    assert!(!screen.sees("button:Stage all"), "there is nothing left");
}

/// People double-click, or click again if nothing seems to happen. The button for the commit is there as soon as everything is staged.
#[test]
fn a_second_click_on_stage_all_never_commits() {
    let (fake, mut screen) = open(repo());
    fake.change_repo(&mut screen, |repo| repo.files.remove(0).staged = None);
    screen.press("ctrl-k").type_text("message");
    let button = screen.cx.debug_bounds("button:Stage all").unwrap();
    for place in [button.origin, button.center(), button.bottom_right() - gpui::point(px(1.0), px(1.0))] {
        fake.change_repo(&mut screen, |own| {
            own.files = repo().files;
            own.files.remove(0);
        });
        screen.cx.simulate_click(place, gpui::Modifiers::none());
        fake.settle(&mut screen);
        assert!(screen.sees("button:Commit"));
        screen.cx.simulate_click(place, gpui::Modifiers::none());
        fake.settle(&mut screen);
        assert!(commits(&fake).is_empty());
    }
}

#[test]
fn nothing_is_committed_while_files_are_staged() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message");
    fake.state().git_waits = true;
    screen.click("button:Stage b").press("ctrl-k ctrl-enter").click("button:Commit");
    assert!(screen.sees("commit says:Changing what is staged…") && !screen.sees("work:Committing… 0 s"));
    // The files are staged now, but the list does not show it yet.
    fake.take_messages();
    fake.state().git_waits = false;
    fake.do_git_work();
    fake.state().git_waits = true;
    screen.cx.run_until_parked();
    screen.press("ctrl-enter");
    assert!(screen.sees("commit says:Changing what is staged…") && !screen.sees("work:Committing… 0 s"));
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    assert!(commits(&fake).is_empty() && !screen.sees("commit says:Changing what is staged…"));
    screen.press("ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);
    assert!(!screen.sees("button:Dismiss"));

    // The same without anything staged before, and for a single change in the view of differences.
    fake.change_repo(&mut screen, |own| {
        own.files = vec![FileStatus { path: path("b"), staged: None, unstaged: Some(Modified) }];
        *own.hunks(&path("b"), Side::Unstaged) = vec![hunk(0, 0, "+one"), hunk(9, 10, "+two")];
    });
    screen.press("alt-0 end down down down enter");
    fake.settle(&mut screen);
    fake.state().git_waits = true;
    screen.click("button:Stage");
    assert!(screen.sees("commit says:Changing what is staged…") && !screen.sees("button:Commit"));
}

/// The answer about the list can be from before the click. It does not know what was staged since.
#[test]
fn an_answer_from_before_does_not_end_the_staging() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message");
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    screen.click("button:Stage b");
    fake.take_messages();
    fake.state().git_waits = false;
    fake.do_git_work();
    fake.state().git_waits = true;
    screen.cx.run_until_parked();
    screen.press("ctrl-k ctrl-enter");
    assert!(screen.sees("commit says:Changing what is staged…") && !screen.sees("work:Committing… 0 s"));
}

/// Otherwise the user would not find it again among several.
#[test]
fn a_long_first_line_is_cut_off_in_the_status_bar() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k enter").type_text(&"ä".repeat(51)).press("enter").type_text("more").press("ctrl-enter");
    fake.settle(&mut screen);
    assert!(screen.sees(&format!("work:Committed: {}…", "ä".repeat(50))));
}

/// While the user looks at what is staged, an agent stages something else. It can do that between any two answers of Git.
#[test]
fn a_commit_never_takes_more_than_the_view_shows() {
    let mut commits_made = 0;
    for steps in 0..8 {
        let (fake, mut screen) = open(repo());
        fake.change_repo(&mut screen, |repo| *repo.hunks(&path("a"), Side::Staged) = vec![hunk(0, 0, "+mine")]);
        screen.press("ctrl-k").type_text("message").double_click("change:Staged:a:M");
        fake.settle(&mut screen);
        assert!(screen.sees("row:new line 1: mine") || screen.sees("keyboard:Change 1 of 1, line 1"));
        fake.say(Event::GitChanged, &mut screen);
        for _ in 0..steps {
            fake.take_messages();
            fake.do_git_work();
            fake.do_file_work();
            fake.tell(true);
            screen.cx.run_until_parked();
        }
        *fake.state().repo.as_mut().unwrap().hunks(&path("a"), Side::Staged) = vec![hunk(0, 0, "+agent")];
        fake.work(&mut screen);
        let is_seen = screen.sees("row:new line 1: agent");
        screen.press("ctrl-k ctrl-enter");
        fake.settle(&mut screen);
        assert!(is_seen || commits(&fake).is_empty(), "{steps}");
        commits_made += commits(&fake).len();
    }
    assert!(commits_made > 0 && commits_made < 8, "{commits_made}");
}

/// The view is not asked about while another tab is in front, but the list is. And one of the two questions can fail.
#[test]
fn nothing_is_committed_while_the_view_in_front_is_older_than_the_list() {
    let text = "Nothing was committed, because the changes in front were not up to date. Look at them again first.";
    let staged = |fake: &Fake, line: &str| {
        *fake.state().repo.as_mut().unwrap().hunks(&path("a"), Side::Staged) = vec![hunk(0, 0, line)];
    };
    for fails in [false, true] {
        let (fake, mut screen) = open(repo());
        staged(&fake, "+mine");
        fake.change_repo(&mut screen, |_| {});
        screen.press("ctrl-k").type_text("message").double_click("change:Staged:a:M");
        fake.settle(&mut screen);
        if fails {
            let answer = |screen: &mut Screen| {
                assert!(fake.take_messages() && fake.do_git_work());
                screen.cx.run_until_parked();
            };
            staged(&fake, "+agent");
            fake.say(Event::GitChanged, &mut screen);
            answer(&mut screen);
            fake.say(Event::GitChanged, &mut screen);
            fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("index.lock exists".into()));
            answer(&mut screen);
            fake.state().repo.as_mut().unwrap().failure = None;
            fake.work(&mut screen);
        } else {
            screen.press("alt-insert");
            staged(&fake, "+agent");
            fake.change_repo(&mut screen, |_| {});
            screen.press("ctrl-tab");
        }
        let sees = |screen: &mut Screen, text| screen.sees(&format!("{}:Change 1 of 1, line 1", text));
        assert!(sees(&mut screen, "row") || sees(&mut screen, "keyboard"));
        assert!(!screen.sees("row:new line 1: agent"), "{fails}");
        screen.press("ctrl-k ctrl-enter");
        assert!(screen.sees(&format!("notice:{text}")), "{fails}");
        // It is asked again at once.
        fake.settle(&mut screen);
        assert!(screen.sees("row:new line 1: agent") && commits(&fake).is_empty());
        screen.press("ctrl-enter");
        fake.settle(&mut screen);
        assert_eq!(commits(&fake), ["message"]);
    }
    // If nothing has changed meanwhile, there is nothing to wait for.
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message").double_click("change:Staged:a:M");
    fake.settle(&mut screen);
    screen.press("alt-insert");
    fake.settle(&mut screen);
    screen.press("ctrl-tab ctrl-k ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);
    // Nor behind a view that shows nothing yet.
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message").double_click("change:Staged:a:M").press("ctrl-k ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);
}

/// Otherwise the user sees a list, and beside it a view that is older.
#[test]
fn the_list_changes_only_after_the_view_in_front() {
    let (fake, mut screen) = open(repo());
    screen.press("alt-0").double_click("change:Staged:a:M");
    fake.settle(&mut screen);
    {
        let mut state = fake.state();
        let repo = state.repo.as_mut().unwrap();
        *repo.hunks(&path("a"), Side::Staged) = vec![hunk(0, 0, "+agent")];
        repo.files.push(FileStatus { path: path("agent"), staged: Some(Added), unstaged: None });
    }
    fake.say(Event::GitChanged, &mut screen);
    let mut steps = 0;
    while !screen.sees("change:Staged:agent:A") {
        assert!(steps < 20);
        steps += 1;
        fake.take_messages();
        let _ = fake.do_git_work() || fake.do_file_work() || fake.tell(true);
        screen.cx.run_until_parked();
    }
    assert!(screen.sees("row:new line 1: agent"));
}

/// Agents stage files and switch branches while the user writes.
#[test]
fn a_commit_of_something_else_than_what_is_shown_is_not_made() {
    let agents: [fn(&mut Repo); 2] = [
        |repo| repo.branch = "other".into(),
        |repo| repo.files.push(FileStatus { path: path("agent"), staged: Some(Added), unstaged: None }),
    ];
    for agent in agents {
        let (fake, mut screen) = open(repo());
        screen.press("ctrl-k").type_text("message");
        agent(fake.state().repo.as_mut().unwrap());
        screen.press("ctrl-enter");
        fake.settle(&mut screen);
        assert!(commits(&fake).is_empty());
        let text = "Nothing was committed, because the branch or what is staged has changed in the meantime. \
            Look at the list again first.";
        assert!(screen.sees(&format!("notice:{text}")) && !screen.sees("output:The commit was not made"));
        message(&mut screen, "message");
        assert!(screen.sees("branch:other") || screen.sees("change:Staged:agent:A"));
        screen.press("ctrl-enter");
        fake.settle(&mut screen);
        assert_eq!(commits(&fake), ["message"], "now it was seen");
    }
}

#[test]
fn a_click_that_began_with_another_list_neither_stages_nor_commits() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message");
    let agent = |fake: &Fake, screen: &mut Screen, staged| {
        let file = FileStatus { path: path("agent"), staged, unstaged: staged.xor(Some(Added)) };
        fake.change_repo(screen, |repo| repo.files.push(file));
    };
    screen.click_during("button:Commit", |screen| agent(&fake, screen, Some(Added)));
    fake.settle(&mut screen);
    assert!(commits(&fake).is_empty());
    // An agent that only writes files changes nothing about the commit.
    screen.click_during("button:Commit", |screen| agent(&fake, screen, None));
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);

    let (fake, mut screen) = open(repo());
    fake.change_repo(&mut screen, |repo| repo.files.remove(0).staged = None);
    screen.press("alt-0").click_during("button:Stage all", |screen| agent(&fake, screen, None));
    fake.settle(&mut screen);
    assert!(screen.sees("group:Staged:0") && screen.sees("group:Changes:2"));
    // The key too, on the button that has the keyboard.
    screen.press("ctrl-k tab enter");
    fake.change_repo(&mut screen, |repo| drop(repo.files.pop()));
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    screen.cx.simulate_event(gpui::KeyUpEvent { keystroke });
    fake.settle(&mut screen);
    assert!(screen.sees("group:Staged:0") && screen.sees("group:Changes:1"));
    screen.click("button:Stage all");
    fake.settle(&mut screen);
    assert!(screen.sees("group:Staged:1"));
}

#[test]
fn shift_escape_hides_the_panel_from_everywhere_in_it() {
    for keys in ["ctrl-k", "ctrl-k tab"] {
        let (_, mut screen) = open(repo());
        screen.press(keys).press("shift-escape");
        assert!(!screen.sees("changes"), "{keys}");
        screen.check_keyboard();
    }
}

/// Both show the same folder, and there is one place for its message.
#[test]
fn a_window_takes_away_only_its_own_message() {
    let state_dir = empty_folder("commit");
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo = Some(repo());
    let other = Fake::with_files(&[("a", "a")]);
    other.state().repo = Some(repo());
    let mut first = fake.open(&state_dir);
    let mut second = other.open(&state_dir);
    fake.settle(&mut first);
    first.press("ctrl-k").type_text("first");
    wait_for_file(&state_dir.join("commit-messages.json"), "first"); // Whoever writes last has the place.
    second.press("ctrl-k").type_text("second");
    wait_for_file(&state_dir.join("commit-messages.json"), "second");
    second.kill();
    first.press("ctrl-enter");
    fake.settle(&mut first);
    assert_eq!(commits(&fake), ["first"]);
    message(&mut first, "");
    first.kill();
    let mut second = other.open(&state_dir);
    message(second.press("ctrl-k"), "second");
    // It came from there, so it is this window's own now.
    second.press("ctrl-k ctrl-a backspace");
    wait_for_file(&state_dir.join("commit-messages.json"), "{}");
    second.kill();
    message(other.open(&state_dir).press("ctrl-k"), "");
}

/// Then the state folder still has the one before, and that is this window's too.
#[test]
fn a_message_that_could_not_be_kept_does_not_leave_an_old_one_behind() {
    let state_dir = empty_folder("commit");
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo = Some(repo());
    let mut screen = fake.open(&state_dir);
    screen.press("ctrl-k").type_text("old");
    wait_for_file(&state_dir.join("commit-messages.json"), "old");
    let in_the_way = state_dir.join("commit-messages.json.new");
    fs::create_dir(&in_the_way).unwrap();
    screen.type_text("er");
    screen.wait_until_sees("button:Dismiss", true);
    fs::remove_dir(&in_the_way).unwrap();
    screen.press("ctrl-a backspace");
    wait_for_file(&state_dir.join("commit-messages.json"), "{}");
    screen.kill();
    message(fake.open(&state_dir).press("ctrl-k"), "");
}

/// A hook can take minutes.
#[test]
fn while_a_commit_is_under_way_the_window_works_on_and_says_how_long() {
    let (fake, mut screen) = open(repo());
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("first").press("ctrl-enter ctrl-enter");
    screen.wait(2000);
    assert!(screen.sees("work:Committing… 2 s") && screen.sees("commit says:Committing… 2 s"));
    assert!(!screen.sees("button:Commit"));
    screen.wait(60_000);
    let hint = ". A hook may still be running, or a password is asked for in another window.";
    assert!(screen.sees(&format!("commit says:Committing… 62 s{hint}")));
    screen.type_text(" and next");
    screen.press("alt-1").double_click("tree:b");
    fake.work(&mut screen);
    screen.type_text("1").shows("1b");
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["first"], "once, and with the text from then");
    screen.press("alt-0");
    message(&mut screen, "first and next");
}

/// Starts a commit that waits for a hook, and presses "Stop" after a second.
fn stop() -> (Fake, Screen) {
    let (fake, mut screen) = open(repo());
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    screen.wait(990);
    assert!(!screen.sees("button:Stop the commit"), "most commits are over before anybody can read it");
    screen.wait(1010);
    assert!(!fake.is_told_to_stop() && !screen.sees("notice:Committing… 2 s"), "the panel says it");
    screen.click("button:Stop the commit");
    // It takes a moment, and there is nothing more to press.
    screen.wait(6000);
    assert!(screen.sees("work:Stopping the commit…") && screen.sees("commit says:Stopping the commit…"));
    assert!(!screen.sees("button:Stop the commit") && !screen.sees("button:Commit"));
    (fake, screen)
}

#[test]
fn a_commit_can_be_stopped_and_the_message_stays() {
    let (fake, mut screen) = stop();
    fake.stop_commit(Some(false), "linting…", &mut screen);
    assert!(
        screen.sees("output:The commit was stopped, and there is no new one") && screen.sees("output says:linting…")
    );
    assert!(commits(&fake).is_empty() && !screen.sees("button:Dismiss"));
    message(&mut screen, "message");
    // The next one is a new one.
    fake.state().git_waits = true;
    screen.press("ctrl-k ctrl-enter").wait(2000);
    assert!(screen.sees("work:Committing… 2 s") && screen.sees("button:Stop the commit"));
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);
}

/// The hook after a commit can hang too.
#[test]
fn a_commit_that_was_made_before_it_was_stopped_is_shown_as_made() {
    let (fake, mut screen) = stop();
    fake.stop_commit(Some(true), "", &mut screen);
    assert!(screen.sees("output:The commit was made, and what ran after it was stopped"));
    assert!(screen.sees("output says:Nothing was printed.") && screen.sees("work:Committed: message"));
    assert!(!screen.sees("button:Dismiss"));
    // However long the title is, its buttons stay in a narrow window.
    screen.cx.simulate_resize(size(px(420.0), px(400.0)));
    for button in ["button:Copy", "button:Close"] {
        let place = screen.cx.debug_bounds(button).unwrap();
        assert!(place.right() <= px(420.0) && place.size.width > px(20.0), "{button} at {place:?}");
    }
    message(&mut screen, "");
}

#[test]
fn a_stopped_commit_of_which_nobody_knows_whether_it_was_made_says_so() {
    let (fake, mut screen) = stop();
    fake.stop_commit(None, "", &mut screen);
    let text = "Nobody knows whether the commit was made. Look at the last commit before you try again.";
    assert!(screen.sees(&format!("notice:{text}")) && screen.sees("output:The commit was stopped, but maybe too late"));
    assert!(!screen.sees("work:Committed: message"));
    message(&mut screen, "message");
}

/// People double-click, or click again if nothing seems to happen.
#[test]
fn a_second_click_on_commit_does_not_stop_it() {
    let (fake, mut screen) = open(repo());
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("message");
    let button = screen.cx.debug_bounds("button:Commit").unwrap();
    let height = height_of_message(&mut screen, "message");
    screen.click("button:Commit").wait(2000);
    let stop = screen.cx.debug_bounds("button:Stop the commit").unwrap();
    assert!(hears(&mut screen, "Button").iter().any(|button| button["label"] == "Stop the commit"));
    assert!(!stop.intersects(&button), "{stop:?} {button:?}");
    assert_eq!(height_of_message(&mut screen, "message"), height);
}

#[test]
fn a_commit_is_stopped_with_the_keyboard_too() {
    let (fake, mut screen) = open(repo());
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("message").press("ctrl-enter").wait(1000);
    screen.press("tab").press_button();
    assert!(fake.is_told_to_stop());
    screen.check_keyboard();
    fake.stop_commit(Some(false), "", &mut screen);
    screen.check_keyboard();
}

#[test]
fn what_a_hook_says_is_shown_and_the_message_stays() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    let said = "\u{1b}[31mlint\u{1b}[0m: a:1\r\n\ttoo long";
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed(said.into()));
    fake.take_messages();
    fake.do_git_work();
    fake.state().repo.as_mut().unwrap().failure = None;
    fake.settle(&mut screen);
    let shown = "[31mlint[0m: a:1\n\ttoo long";
    assert!(screen.sees("output:The commit was not made") && screen.sees(&format!("output says:{shown}")));
    message(&mut screen, "message");
    screen.type_text("!");
    message(&mut screen, "message!");
    screen.click("button:Copy");
    let copied = screen.cx.update(|_, cx| cx.read_from_clipboard()).unwrap().text();
    assert_eq!(copied.as_deref(), Some(shown));

    // The next try takes it away.
    screen.press("ctrl-k ctrl-enter");
    assert!(!screen.sees("output:The commit was not made"));
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message!"]);
    screen.check_keyboard();
}

#[test]
fn a_commit_that_fails_is_not_mistaken_for_the_one_before() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("one").press("ctrl-enter");
    fake.settle(&mut screen);
    assert!(screen.sees("work:Committed: one"));
    fake.change_repo(&mut screen, |own| own.files = repo().files);
    screen.press("ctrl-k").type_text("two").press("ctrl-enter");
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("no".into()));
    fake.settle(&mut screen);
    assert!(screen.sees("output:The commit was not made") && !screen.sees("work:Committed: one"));
}

/// Lets a commit fail with this text, while the problems are open.
fn fail(said: &str) -> (Fake, Screen) {
    let (fake, mut screen) = open(repo());
    screen.press("alt-6 ctrl-k").type_text("message").press("ctrl-enter");
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed(said.into()));
    fake.settle(&mut screen);
    (fake, screen)
}

#[test]
fn the_output_takes_the_place_of_the_problems_until_it_is_closed() {
    let (_, mut screen) = fail("no");
    let is_icon_on = |screen: &mut Screen| {
        let icon = hears(screen, "Button").into_iter().find(|button| button["label"] == "Problems").unwrap();
        icon["toggled"] == "True"
    };
    assert!(screen.sees("output says:no") && !screen.sees("problems:0") && !is_icon_on(&mut screen));
    screen.click("button:Close");
    assert!(!screen.sees("output says:no") && screen.sees("problems:0") && is_icon_on(&mut screen));
    screen.check_keyboard();
    let (_, mut screen) = fail("no");
    screen.press("alt-6");
    assert!(!screen.sees("output says:no") && screen.sees("problems:0"));
    let (_, mut screen) = fail("no");
    screen.click("output").press("escape alt-1");
    assert!(screen.sees("output says:no"));
    screen.click("output").press("shift-escape");
    assert!(!screen.sees("output says:no"));
    screen.check_keyboard();
}

/// There is one place below the text for all three.
#[test]
fn the_output_takes_the_place_of_the_debugger_too() {
    let icon = |screen: &mut Screen| {
        let icon = hears(screen, "Button").into_iter().find(|button| button["label"] == "Debug panel").unwrap();
        icon["toggled"] == "True"
    };
    let fail_again = |fake: &Fake, screen: &mut Screen| {
        fake.state().repo.as_mut().unwrap().failure = None;
        fake.say(Event::GitChanged, screen);
        fake.settle(screen);
        screen.press("ctrl-k ctrl-enter");
        fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("no".into()));
        fake.settle(screen);
        assert!(screen.sees("output says:no") && !screen.sees("printout") && !screen.sees("problems:0"));
    };
    let (fake, mut screen) = fail("no");
    screen.press("alt-5");
    assert!(!screen.sees("output says:no") && screen.sees("printout") && !screen.sees("problems:0"));
    assert!(icon(&mut screen));
    fail_again(&fake, &mut screen);
    assert!(!icon(&mut screen));
    // Whoever closes it is back where they were.
    screen.click("button:Close");
    assert!(!screen.sees("output says:no") && screen.sees("printout"));
    screen.check_keyboard();

    // The keyboard was in the panel that it hides.
    screen.press("alt-5");
    fail_again(&fake, &mut screen);
    screen.press("alt-5");
    assert!(screen.sees("printout") && !screen.sees("output says:no"));
    screen.press("alt-6");
    assert!(!screen.sees("printout") && screen.sees("problems:0"));
}

#[test]
fn a_long_output_is_cut_and_scrolls_with_the_keyboard() {
    let all: String = (0..5000).map(|number| format!("{number}\n")).collect();
    let (_, mut screen) = fail(&all);
    let shown = format!("output says:… only the end is shown\n{}", &all[all.len() - 20_000..]);
    // Git's own spaces at the end are not taken off here.
    assert!(screen.sees(&shown));
    let (_, mut screen) = fail(&"é".repeat(20_000));
    assert!(screen.sees(&format!("output says:{}", "é".repeat(20_000))), "all of it is shown");
    let short: String = (0..100).map(|number| format!("{number}\n")).collect();
    let (_, mut screen) = fail(&short);
    let place = format!("output says:{short}");
    screen.click("output");
    let start = screen.place(&place).unwrap().y;
    let mut moved = |keys| (start - screen.press(keys).place(&place).unwrap().y).as_f32();
    assert_eq!(moved("up"), 0.0);
    assert_eq!(moved("down down down"), 60.0);
    assert_eq!(moved("up"), 40.0);
}

#[test]
fn a_backend_that_ends_meanwhile_leaves_the_message_and_says_what_is_not_known() {
    let (fake, mut screen) = open(repo());
    fake.state().git_waits = true;
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    fake.take_messages();
    fake.end(&mut screen);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    let text = "Nobody knows whether the commit was made, because the backend ended meanwhile. \
        Look at the last commit before you try again.";
    assert!(screen.sees(&format!("notice:{text}")));
    message(&mut screen, "message");
    screen.press("ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);
}

#[test]
fn without_a_backend_nothing_is_committed() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message");
    fake.state().cannot_start = true;
    fake.end(&mut screen);
    screen.press("ctrl-enter");
    assert!(!screen.sees("work:Committing… 0 s") && !screen.sees("button:Dismiss"));
    message(&mut screen, "message");
}

#[test]
fn the_message_is_there_after_the_panel_the_window_or_the_program_was_closed() {
    let state_dir = empty_folder("commit");
    let fake = Fake::with_files(&[("a", "a")]);
    fake.state().repo = Some(repo());
    let mut screen = fake.open(&state_dir);
    screen.press("ctrl-k").type_text("half a mess").press("shift-escape alt-0 alt-0 alt-1 ctrl-k").type_text("age");
    message(&mut screen, "half a message");
    wait_for_file(&state_dir.join("commit-messages.json"), "half a message");
    screen.kill();
    let mut other = Screen::open(fake.connect(), &state_dir, &path("folder"));
    other.click("button:Trust").press("ctrl-k");
    message(&mut other, "");
    other.kill();
    let mut screen = fake.open(&state_dir);
    screen.press("ctrl-k");
    message(&mut screen, "half a message");

    fake.settle(&mut screen);
    screen.press("ctrl-k ctrl-end").type_text("!").press("ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["half a message!"]);
    wait_for_file(&state_dir.join("commit-messages.json"), "{}");
    screen.kill();
    message(fake.open(&state_dir).press("ctrl-k"), "");
}

#[test]
fn it_is_said_if_a_message_cannot_be_kept() {
    let state_dir = empty_folder("commit");
    let fake = Fake::with_files(&[]);
    let mut screen = fake.open(&state_dir);
    fs::create_dir(state_dir.join("commit-messages.json")).unwrap();
    screen.press("ctrl-k").type_text("a");
    screen.wait_until_sees("button:Dismiss", true);
    message(&mut screen, "a");
}

/// The field is no place for a commit without Git. But it is never taken away from someone who writes.
#[test]
fn without_a_repository_there_is_no_message_unless_it_is_in_use() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("commit"));
    fake.settle(&mut screen);
    screen.press("ctrl-k");
    assert!(screen.sees("changes") && !screen.sees("commit message:"));
    screen.check_keyboard();

    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k");
    let fail = |repo: &mut Repo| repo.failure = Some(Failure::Failed("no".into()));
    fake.change_repo(&mut screen, fail);
    screen.type_text("still here");
    message(&mut screen, "still here");
    screen.press("escape");
    message(&mut screen, "still here");
}

#[test]
fn unsaved_text_is_not_in_a_commit_and_that_is_said() {
    let (fake, mut screen) = open(repo());
    screen.double_click("tree:a");
    fake.work(&mut screen);
    let files = "files have changes that are not saved. They will not be in it.";
    screen.press("ctrl-k");
    assert!(screen.sees("button:Commit") && !screen.sees(&format!("commit says:0 {files}")));
    screen.press("escape").type_text("1").press("ctrl-k");
    assert!(screen.sees("commit says:a has changes that are not saved. They will not be in it."));
    screen.press("alt-1").double_click("tree:b");
    fake.work(&mut screen);
    screen.type_text("1").press("alt-0");
    assert!(screen.sees(&format!("commit says:2 {files}")));
}

/// Agents stage and commit at any time.
#[test]
fn the_button_follows_what_others_stage() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message");
    fake.change_repo(&mut screen, |repo| repo.files.clear());
    assert!(screen.sees("changes say:Nothing has changed since the last commit."));
    screen.press("ctrl-enter");
    fake.change_repo(&mut screen, |repo| {
        repo.files = vec![FileStatus { path: path("new"), staged: Some(Added), unstaged: None }];
    });
    fake.say(Event::GitChanged, &mut screen);
    fake.settle(&mut screen);
    assert!(commits(&fake).is_empty());
    screen.press("ctrl-enter");
    fake.settle(&mut screen);
    assert_eq!(commits(&fake), ["message"]);
}

#[test]
fn closing_the_window_during_a_commit_asks_first() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    // The first answer has the keyboard, and Escape does the same.
    let harmless: [fn(&mut Screen) -> &mut Screen; 2] = [Screen::press_button, |screen| screen.press("escape")];
    for answer in harmless {
        assert!(!screen.cx.simulate_close());
        assert!(screen.sees("question:A commit is still running"));
        answer(&mut screen);
        assert!(screen.is_open() && !screen.sees("question:A commit is still running"));
    }
    assert!(!screen.cx.simulate_close());
    screen.click("button:Close");
    assert!(!screen.is_open());
    assert_eq!(commits(&fake), [""; 0]);
}

/// Another folder in the same window stops Git as closing does, and the question names what closes.
#[test]
fn another_folder_during_a_commit_asks_first() {
    let (fake, mut screen) = open(repo());
    screen.press("ctrl-k").type_text("message").press("ctrl-enter alt-shift-o enter");
    screen.cx.simulate_path_prompt_response(|_| Some(vec![empty_folder("other")]));
    screen.cx.run_until_parked();
    assert!(screen.sees("detail:If the folder closes now, Git and its hooks are stopped, and there may be no commit."));
    assert!(screen.sees("folder:project") && !screen.sees("button:Keep the window open"));
    screen.click("button:Keep the folder open");
    fake.settle(&mut screen);
    assert!(screen.sees("folder:project") && commits(&fake) == ["message"]);
}

/// Otherwise the answer to the question would close the window, and nobody would ask about the commit.
#[test]
fn no_commit_can_start_under_the_question_about_texts() {
    let (fake, mut screen) = open(repo());
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-k").type_text("message");
    assert!(!screen.cx.simulate_close());
    screen.click("button:Commit").press("ctrl-enter tab tab tab ctrl-enter");
    assert!(!screen.sees("work:Committing… 0 s"));
    screen.click("button:Discard");
    fake.settle(&mut screen);
    assert!(!screen.is_open() && commits(&fake).is_empty());
}

#[test]
fn a_commit_can_end_under_the_question_about_it() {
    for (answer, is_open) in [("Keep the window open", true), ("Close", false)] {
        let (fake, mut screen) = open(repo());
        screen.press("ctrl-k").type_text("message").press("ctrl-enter");
        assert!(!screen.cx.simulate_close());
        fake.settle(&mut screen);
        assert_eq!(commits(&fake), ["message"]);
        assert!(screen.is_open() && screen.sees("question:A commit is still running"));
        screen.click(&format!("button:{answer}"));
        assert_eq!(screen.is_open(), is_open);
        if is_open {
            message(&mut screen, "");
            assert!(screen.cx.simulate_close(), "nothing is in the way any more");
        }
    }
}

#[test]
fn texts_are_asked_about_after_the_commit() {
    let (fake, mut screen) = open(repo());
    screen.double_click("tree:a");
    fake.settle(&mut screen);
    screen.type_text("1").press("ctrl-k").type_text("message").press("ctrl-enter");
    assert!(!screen.cx.simulate_close());
    screen.click("button:Close");
    assert!(screen.is_open());
    screen.click("button:Discard");
    assert!(!screen.is_open());
}

/// The window waits for a save when the commit starts.
#[test]
fn a_commit_keeps_a_window_open_that_was_about_to_close() {
    let (fake, mut screen) = open(repo());
    screen.double_click("tree:a");
    fake.settle(&mut screen);
    screen.press("ctrl-k").type_text("message").click("tab:a").type_text("1").press("ctrl-s");
    assert!(!screen.cx.simulate_close());
    screen.press("ctrl-k ctrl-enter");
    fake.settle(&mut screen);
    assert!(screen.is_open());
    assert_eq!((commits(&fake), fake.read("a").unwrap()), (vec!["message".into()], "1a".into()));
}
