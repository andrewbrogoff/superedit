//! The question before a program in a terminal ends because a tab or the window closes.

use crate::closing::has_journals;
use crate::fake::{Fake, Repo, path};
use crate::screen::{Screen, empty_folder};
use crate::terminals::started;
use gpui::{App, EntityInputHandler, Window};
use protocol::{ChangeKind, Event, FileStatus, Request, Response, TerminalAction, ToBackend};
use std::path::Path;

const STUCK: &str = "question:Programs may still run in the terminal";
const LATE: &str = "detail:There was no answer within two seconds. If you go on, all of them end.";

/// A window with two open documents, of which `a` is in front, and two shells, `bash` and `bash 2`, which is in front.
struct Story {
    fake: Fake,
    screen: Screen,
    shells: [u64; 2],
}

impl Story {
    fn new() -> Self {
        Self::at(&empty_folder("ending"))
    }

    fn at(state_dir: &Path) -> Self {
        let fake = Fake::with_files(&[("a", "text"), ("b", "text")]);
        let mut screen = fake.open(state_dir);
        screen.double_click("tree:b");
        fake.work(&mut screen);
        screen.double_click("tree:a");
        fake.work(&mut screen);
        let start = |screen: &mut Screen| {
            let id = *fake.terminals().last().unwrap();
            fake.respond(id, started());
            screen.cx.run_until_parked();
            id
        };
        screen.press("alt-7");
        let first = start(&mut screen);
        screen.press_exactly("ctrl-shift-t");
        let shells = [first, start(&mut screen)];
        Self { fake, screen, shells }
    }

    /// Lets a program run in each of these shells, by their position.
    fn run(&self, programs: &[(usize, &str)]) {
        self.fake.state().programs =
            programs.iter().map(|(shell, name)| (self.shells[*shell], name.to_string())).collect();
    }

    /// Clicks something, or closes the window if it has no name. Returns whether anything is asked then.
    fn close(&mut self, button: Option<&str>) -> bool {
        match button {
            Some(button) => drop(self.screen.click(button)),
            None => assert!(!self.screen.cx.simulate_close(), "the backend was not asked"),
        }
        self.work()
    }

    /// Lets the backend answer. Returns whether there is a question.
    fn work(&mut self) -> bool {
        self.fake.work(&mut self.screen);
        self.screen.is_open() && self.screen.sees("words")
    }

    /// Answers the last check, although everything else is stuck.
    fn answer_check(&mut self, programs: &[(usize, &str)]) {
        self.fake.take_messages();
        let id = self.fake.state().received.iter().rev().find_map(|message| match message {
            ToBackend::Request { id, body: Request::Running { .. } } => Some(*id),
            _ => None,
        });
        let programs = programs.iter().map(|(shell, name)| (self.shells[*shell], name.to_string())).collect();
        self.fake.respond(id.unwrap(), Ok(Response::Running { programs }));
        self.screen.cx.run_until_parked();
    }

    /// Starts a commit that does not end.
    fn commit(&mut self) {
        let staged = FileStatus { path: path("a"), staged: Some(ChangeKind::Modified), unstaged: None };
        self.fake.state().repo = Some(Repo { files: vec![staged], ..Repo::default() });
        self.fake.say(Event::GitChanged, &mut self.screen);
        self.fake.settle(&mut self.screen);
        self.fake.state().git_waits = true;
        self.screen.press("alt-1 ctrl-k").type_text("message").press("ctrl-enter");
    }

    fn was_stopped(&self, shell: usize) -> bool {
        self.fake.told(self.shells[shell]).contains(&TerminalAction::Stop)
    }

    /// Which terminals the backend was asked about, each time.
    fn checks(&self) -> Vec<Vec<u64>> {
        self.fake.take_messages();
        let check = |message: &ToBackend| match message {
            ToBackend::Request { body: Request::Running { terminals }, .. } => Some(terminals.clone()),
            _ => None,
        };
        self.fake.state().received.iter().filter_map(check).collect()
    }
}

#[test]
fn nobody_is_asked_about_shells_that_wait_for_a_command() {
    let mut story = Story::new();
    let [first, second] = story.shells;
    assert!(!story.close(Some("button:Close bash 2")));
    assert!(story.was_stopped(1) && !story.screen.sees("terminal front:bash 2"));
    assert!(!story.close(None));
    assert!(!story.screen.is_open());
    assert_eq!(story.checks(), [vec![second], vec![first]]);
}

/// Neither a shell that is starting nor one that has ended has anything to lose, so the backend is not even asked.
#[test]
fn nothing_waits_for_a_shell_that_does_not_run() {
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    for id in story.shells {
        story.fake.say(Event::TerminalEnded { id, code: Some(0), reason: String::new() }, &mut story.screen);
    }
    story.screen.click("button:New terminal").click("button:Close bash 2");
    assert!(!story.screen.sees("terminal behind:bash 2"));
    assert!(story.screen.sees("terminal says:The shell is starting…"));
    assert!(story.screen.cx.simulate_close());
    assert!(story.checks().is_empty());
}

#[test]
fn the_question_names_each_program_and_its_tab() {
    let mut story = Story::new();
    story.run(&[(1, "node")]);
    assert!(!story.close(Some("button:Close bash")), "nothing runs in this one");
    assert!(story.was_stopped(0));

    let mut story = Story::new();
    story.run(&[(0, "cargo"), (0, "rustc"), (1, "node")]);
    assert!(story.close(Some("button:Close bash 2")));
    assert!(story.screen.sees("question:End node in bash 2?"));
    assert!(story.screen.sees("detail:Everything that runs there ends, also background jobs with nohup."));
    story.screen.click("button:End");
    assert!(story.was_stopped(1) && !story.was_stopped(0) && story.screen.sees("terminal front:bash"));

    let mut story = Story::new();
    story.run(&[(0, "cargo"), (0, "rustc"), (1, "node")]);
    assert!(story.close(None));
    assert!(story.screen.sees("question:End cargo and rustc in bash and node in bash 2?"));
    story.screen.click("button:End");
    assert!(!story.screen.is_open());
}

/// Cancel is the answer of whoever just presses Enter.
#[test]
fn cancel_leaves_everything_running() {
    for button in [Some("button:Close bash 2"), None] {
        for with_escape in [false, true] {
            let mut story = Story::new();
            story.run(&[(1, "node")]);
            assert!(story.close(button));
            if with_escape {
                story.screen.press("escape");
            } else {
                story.screen.press_button();
            }
            assert!(!story.work() && story.screen.is_open(), "{button:?}");
            assert!(!story.was_stopped(0) && !story.was_stopped(1));
            story.screen.type_text("x");
            assert!(story.fake.told(story.shells[1]).contains(&TerminalAction::Input("x".into())));
            assert!(story.close(button), "it asks again");
        }
    }
}

#[test]
fn what_ends_while_the_question_is_open_is_no_obstacle() {
    let mut story = Story::new();
    story.run(&[(1, "node")]);
    assert!(story.close(Some("button:Close bash 2")));
    let id = story.shells[1];
    story.fake.say(Event::TerminalEnded { id, code: Some(0), reason: String::new() }, &mut story.screen);
    story.screen.click("button:End");
    assert!(!story.work() && !story.screen.sees("terminal front:bash 2"));

    story.run(&[(0, "node")]);
    assert!(story.close(None));
    story.fake.end(&mut story.screen);
    story.screen.click("button:End");
    assert!(!story.screen.is_open());
}

/// All shells end with the backend. So nothing is left to ask about.
#[test]
fn a_backend_that_is_lost_does_not_keep_the_window_open() {
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(None));
    story.fake.end(&mut story.screen);
    assert!(!story.screen.is_open());
}

#[test]
fn a_backend_that_is_stuck_does_not_keep_a_tab_open() {
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(Some("button:Close bash 2")));
    story.screen.wait(2000);
    assert!(story.screen.sees(STUCK) && !story.was_stopped(1));
    story.screen.click("button:End anyway");
    assert!(story.was_stopped(1) && !story.was_stopped(0) && story.screen.sees("terminal front:bash"));
}

#[test]
fn a_backend_that_is_stuck_does_not_keep_the_window_open() {
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    // Trying again does not make the wait longer.
    for _ in 0..3 {
        assert!(!story.close(None));
        story.screen.wait(600);
    }
    assert!(!story.screen.sees("words"));
    story.screen.wait(200);
    assert!(story.screen.sees(STUCK) && story.screen.sees(LATE));
    story.screen.press_button();
    story.screen.wait(5000);
    assert!(story.screen.is_open() && !story.screen.sees("words"), "Cancel is chosen");

    assert!(!story.close(None));
    story.screen.wait(2000).click("button:Retry");
    assert!(!story.screen.sees("words"));
    story.screen.wait(2000).click("button:End anyway");
    assert!(!story.screen.is_open());
    assert_eq!(story.checks().len(), 3);
}

/// The answer about one tab says nothing about the others.
#[test]
fn the_window_does_not_wait_for_the_check_of_a_tab() {
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(Some("button:Close bash 2")) && !story.close(None));
    story.screen.wait(2000).click("button:End anyway");
    assert!(!story.screen.is_open());
    assert_eq!(story.checks(), [vec![story.shells[1]], story.shells.to_vec()]);
}

/// Closing twice asks once. The first question gives way to the second one.
#[test]
fn quitting_twice_asks_about_the_same() {
    let mut story = Story::new();
    story.run(&[(0, "node")]);
    assert!(story.close(None) && story.close(None));
    story.screen.click("button:Cancel");
    assert!(!story.work() && story.screen.is_open());
    // The window takes along the tab whose question is open.
    assert!(story.close(Some("button:Close bash")) && story.close(None));
    story.screen.click("button:End");
    assert!(!story.screen.is_open());
}

/// So nobody gives up a text and then goes on, and a text that is only in the window by then is asked about too.
#[test]
fn unsaved_texts_come_last() {
    let mut story = Story::new();
    story.run(&[(0, "node")]);
    story.screen.click("tab:a").type_text("1").shows("1text");
    assert!(story.close(None) && story.screen.sees("question:End node in bash?"));
    // Another program deletes a file that is open here.
    story.fake.write("b", None);
    story.fake.work(&mut story.screen);
    story.screen.click("button:End");
    assert!(story.screen.is_open() && story.screen.sees("question:Save the changes in 2 files?"));
    story.screen.click("button:Cancel").press("ctrl-s");
    assert!(!story.work() && story.screen.is_open(), "a later save closes nothing");
    assert!(!story.was_stopped(0) && !story.was_stopped(1));

    assert!(story.close(None));
    story.screen.click("button:End");
    assert!(story.screen.sees("question:Save the changes in b?"));
    story.screen.click("button:Discard");
    assert!(!story.screen.is_open() && story.fake.read("a").unwrap() == "1text");
}

#[test]
fn a_commit_comes_first() {
    let mut story = Story::new();
    story.run(&[(0, "node")]);
    story.commit();
    assert!(story.close(None) && story.screen.sees("question:A commit is still running"));
    story.screen.click("button:Close");
    assert!(story.work() && story.screen.sees("question:End node in bash?"));
    story.screen.click("button:End");
    assert!(!story.screen.is_open());
}

#[test]
fn a_copy_for_after_a_crash_stays_until_the_window_closes() {
    for (answers, count) in [(&["Cancel"][..], 1), (&["End", "Cancel"], 1), (&["End", "Discard"], 0)] {
        let state_dir = empty_folder("ending");
        let mut story = Story::at(&state_dir);
        story.run(&[(0, "node")]);
        story.screen.click("tab:a").type_text("1");
        assert!(has_journals(&state_dir, 1) && story.close(None));
        for answer in answers {
            story.screen.click(&format!("button:{answer}"));
        }
        story.screen.kill(); // Then nothing is written or deleted any more.
        assert!(has_journals(&state_dir, count), "{answers:?}");
    }
}

/// A save that is still under way when the user tries again must not answer for them.
#[test]
fn a_save_does_not_close_the_window_under_the_question() {
    for save_first in [false, true] {
        let mut story = Story::new();
        story.run(&[(0, "node")]);
        story.screen.click("tab:a").type_text("1");
        assert!(story.close(None));
        story.screen.click("button:End").click("button:Save");
        story.fake.state().is_stuck = true;
        assert!(!story.screen.cx.simulate_close());
        if save_first {
            assert!(!story.work() && story.screen.is_open());
        }
        story.answer_check(&[(0, "node")]);
        assert!(story.work() && story.screen.sees("question:End node in bash?"));
        assert_eq!(story.fake.read("a").unwrap(), "1text");
        story.screen.click("button:Cancel").click("tab:a").press("ctrl-s");
        assert!(!story.work() && story.screen.is_open(), "nor does a later one");
        story.fake.state().is_stuck = false;
        assert!(story.close(None));
        story.screen.click("button:End");
        assert!(!story.screen.is_open());
    }
}

/// A second check starts while the first question about the texts is still open.
#[test]
fn neither_save_nor_discard_can_skip_a_later_check() {
    for (button, running) in [
        ("button:Save", true),
        ("button:Discard", true),
        ("button:Cancel", true),
        ("button:Save", false),
        ("button:Discard", false),
    ] {
        let mut story = Story::new();
        story.screen.click("tab:a").type_text("1");
        assert!(story.close(None) && story.screen.sees("question:Save the changes in a?"));
        story.fake.state().is_stuck = true;
        assert!(!story.screen.cx.simulate_close());
        story.screen.click(button);
        assert!(!story.work() && story.screen.is_open(), "{button}");
        let saved = button == "button:Save";
        assert_eq!(story.fake.read("a").unwrap(), if saved { "1text" } else { "text" });
        story.answer_check(if running { &[(0, "node")] } else { &[] });
        if !running && saved {
            assert!(!story.screen.is_open());
            continue;
        }
        if button == "button:Cancel" {
            assert!(!story.screen.sees("words"));
        } else {
            let question = if running { "question:End node in bash?" } else { "question:Save the changes in a?" };
            assert!(story.screen.sees(question), "{button}");
            story.screen.click("button:Cancel");
        }
        assert!(story.screen.is_open() && story.screen.has_unsaved_text() != saved);
    }
}

#[test]
fn a_tab_check_cannot_hold_up_quitting_after_all_shells_exit() {
    for save_first in [false, true] {
        let mut story = Story::new();
        story.screen.click("tab:a").type_text("1").press("ctrl-s");
        story.fake.state().is_stuck = true;
        story.screen.click("button:Close bash");
        for id in story.shells {
            story.fake.send(Event::TerminalEnded { id, code: Some(0), reason: String::new() });
        }
        story.screen.cx.run_until_parked();
        assert!(!story.screen.cx.simulate_close());
        if !save_first {
            story.answer_check(&[]);
        }
        assert!(!story.work() && !story.screen.is_open(), "{save_first}");
        assert_eq!(story.fake.read("a").unwrap(), "1text");
    }
}

#[test]
fn an_earlier_question_cannot_end_a_new_shell() {
    for (button, unsaved) in [
        ("button:Save", true),
        ("button:Discard", true),
        ("button:End", false),
        ("button:End", true),
        ("button:End anyway", false),
    ] {
        let mut story = Story::new();
        if unsaved {
            story.screen.click("tab:a").type_text("1");
        }
        if button == "button:End" {
            story.run(&[(0, "cargo")]);
        }
        story.screen.click("button:New terminal");
        let new = story.fake.terminals()[2];
        if button == "button:End anyway" {
            story.fake.state().is_stuck = true;
            assert!(!story.close(None));
            story.screen.wait(2000);
        } else {
            assert!(story.close(None));
        }
        assert!(story.screen.sees(button));
        story.fake.state().is_stuck = true;
        assert!(!story.screen.cx.simulate_close());
        story.fake.respond(new, started());
        story.screen.cx.run_until_parked();
        story.answer_check(&[]);
        story.fake.state().is_stuck = false;
        story.fake.state().programs = vec![(new, "node".into())];
        story.screen.click(button);
        assert!(story.work() && story.screen.sees("question:End node in bash 3?"), "{button}");
        assert!(story.checks().last().unwrap().contains(&new));
        story.screen.click("button:Cancel");
        assert!(story.screen.is_open() && story.screen.has_unsaved_text() == unsaved);
    }
}

#[test]
fn closing_just_a_terminal_tab_cancels_a_quit_that_waits_for_a_save() {
    let mut story = Story::new();
    story.screen.click("tab:a").type_text("1");
    assert!(story.close(None));
    story.fake.state().is_stuck = true;
    story.screen.click("button:Save").click("button:Close bash");
    story.answer_check(&[]);
    assert!(story.was_stopped(0));
    assert!(!story.work() && story.screen.is_open());
    assert_eq!(story.fake.read("a").unwrap(), "1text");
}

/// When no program runs, the first close waits for the save, and the second asks what to do about it.
#[test]
fn a_second_close_can_give_up_waiting_for_a_save() {
    let mut story = Story::new();
    story.screen.click("tab:a").type_text("1").press("ctrl-s");
    story.fake.state().is_stuck = true;
    assert!(!story.screen.cx.simulate_close());
    story.answer_check(&[]);
    assert!(!story.screen.sees("words"));
    assert!(!story.screen.cx.simulate_close());
    story.answer_check(&[]);
    assert!(story.screen.sees("question:Save the changes in a?"));
    story.screen.click("button:Cancel");
    assert!(!story.work() && story.screen.is_open());
}

/// What is lost must have been named. Here `b` is moved away while the question is about `a` alone.
#[test]
fn a_text_that_was_not_asked_about_is_not_discarded() {
    let state_dir = empty_folder("ending");
    let mut story = Story::at(&state_dir);
    story.run(&[(0, "node")]);
    story.screen.click("tab:a").type_text("1");
    assert!(story.close(None));
    story.screen.click("button:End");
    assert!(story.screen.sees("question:Save the changes in a?"));
    story.fake.write("b", None);
    story.fake.work(&mut story.screen);
    story.screen.click("button:Discard");
    assert!(story.screen.is_open() && story.screen.sees("question:Save the changes in 2 files?"));
    story.screen.click("button:Cancel");
    assert!(story.screen.has_unsaved_text() && has_journals(&state_dir, 2));
    assert!(story.close(None));
    story.screen.click("button:End").click("button:Discard");
    assert!(!story.screen.is_open() && has_journals(&state_dir, 0));
}

/// Whoever has said "End" has waited long enough, also for a save that never ends.
#[test]
fn a_save_that_is_stuck_does_not_keep_the_window_open() {
    for end in ["button:End", "button:End anyway"] {
        let mut story = Story::new();
        story.screen.click("tab:a").type_text("1");
        story.fake.state().is_stuck = true;
        story.screen.press("ctrl-s");
        assert!(!story.screen.cx.simulate_close());
        if end == "button:End" {
            story.answer_check(&[(0, "node")]);
        } else {
            story.screen.wait(2000);
        }
        story.screen.click(end);
        assert!(story.screen.sees("question:Save the changes in a?"), "{end}");
        story.screen.click("button:Discard");
        assert!(!story.screen.is_open());
    }
}

/// As many texts are unsaved as before, but another one.
#[test]
fn a_text_that_takes_the_place_of_a_saved_one_is_not_discarded() {
    let mut story = Story::new();
    story.screen.click("tab:a").type_text("1").press("ctrl-s");
    story.fake.state().is_stuck = true;
    assert!(!story.screen.cx.simulate_close());
    story.answer_check(&[(0, "node")]);
    story.screen.click("button:End");
    assert!(story.screen.sees("question:Save the changes in a?"));
    story.fake.write("b", None);
    story.fake.work(&mut story.screen);
    assert_eq!(story.fake.read("a").unwrap(), "1text");
    story.screen.click("button:Discard");
    assert!(story.screen.is_open() && story.screen.sees("question:Save the changes in b?"));
}

/// "End" and "Save" were said, but the window stays, and so do the programs.
#[test]
fn a_conflict_at_the_end_leaves_everything_running() {
    let mut story = Story::new();
    story.run(&[(0, "node")]);
    story.screen.click("tab:a").type_text("1");
    story.fake.write("a", Some("theirs"));
    assert!(story.close(None));
    story.screen.click("button:End").click("button:Save");
    assert!(story.work() && story.screen.sees("button:Save mine"));
    story.screen.press("escape");
    assert!(!story.work() && story.screen.is_open());
    assert!(!story.was_stopped(0) && !story.was_stopped(1));
}

#[test]
fn the_end_of_a_tab_does_not_close_the_window_at_the_next_save() {
    let mut story = Story::new();
    story.run(&[(1, "node")]);
    story.screen.click("tab:a").type_text("1");
    assert!(story.close(Some("button:Close bash 2")));
    story.screen.click("button:End").click("tab:a").press("ctrl-s");
    assert!(!story.work() && story.screen.is_open());
    assert_eq!(story.fake.read("a").unwrap(), "1text");
}

/// The user closes the window again while a question about that is open. "Cancel" is about both.
#[test]
fn cancel_ends_the_check_under_the_question_too() {
    for is_committing in [false, true] {
        let mut story = Story::new();
        story.run(&[(0, "sleep")]);
        if is_committing {
            story.commit();
        }
        assert!(story.close(None));
        if is_committing {
            story.fake.state().git_waits = false;
            story.fake.settle(&mut story.screen);
        }
        story.fake.state().is_stuck = true;
        assert!(!story.screen.cx.simulate_close());
        story.screen.press("escape");
        story.answer_check(&[]);
        assert!(story.screen.is_open(), "{is_committing}");
        story.screen.wait(5000);
        assert!(!story.screen.sees("words"), "{is_committing}");
    }
}

/// Neither a new shell nor one that replaces another was among those the backend was asked about.
#[test]
fn a_shell_that_starts_during_a_check_keeps_the_window_open() {
    for button in ["button:New terminal", "button:Start again"] {
        let mut story = Story::new();
        let [first, second] = story.shells;
        story.fake.say(Event::TerminalEnded { id: second, code: Some(0), reason: String::new() }, &mut story.screen);
        story.fake.state().is_stuck = true;
        assert!(!story.close(None));
        story.screen.click(button);
        let new = *story.fake.terminals().last().unwrap();
        story.answer_check(&[]);
        assert!(story.screen.is_open() && story.screen.sees("terminal says:The shell is starting…"));

        // Another check begins before the new shell is ready.
        assert!(!story.close(None));
        story.fake.respond(new, started());
        story.screen.cx.run_until_parked();
        story.answer_check(&[]);
        assert!(story.screen.is_open() && !story.screen.sees("words"));

        story.fake.state().is_stuck = false;
        story.fake.state().programs = vec![(new, "node".into())];
        assert!(story.close(None));
        assert_eq!(story.checks(), [vec![first], vec![first], vec![first, new]]);
        story.screen.click("button:End");
        assert!(!story.screen.is_open());
    }
}

#[test]
fn a_new_shell_does_not_keep_another_tab_open() {
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(Some("button:Close bash")));
    story.screen.click("button:New terminal");
    story.fake.respond(story.fake.terminals()[2], started());
    story.screen.cx.run_until_parked();
    story.answer_check(&[]);
    assert!(story.was_stopped(0) && story.screen.sees("terminal front:bash 3"));
}

/// The program was started after the backend was asked, so its answer knows nothing of it.
#[test]
fn who_goes_on_typing_in_a_terminal_does_not_want_it_to_close() {
    for button in [Some("button:Close bash 2"), None] {
        for input in ["key", "commit", "preedit"] {
            let mut story = Story::new();
            story.fake.state().is_stuck = true;
            assert!(!story.close(button));
            if input == "key" {
                story.screen.press("enter");
            } else {
                let workspace = story.screen.workspace.clone();
                let write = |window: &mut Window, cx: &mut App| {
                    workspace.update(cx, |system, cx| {
                        if input == "preedit" {
                            system.replace_and_mark_text_in_range(None, "nǐ", None, window, cx);
                        } else {
                            system.replace_text_in_range(None, "你", window, cx);
                        }
                    });
                };
                story.screen.cx.update(write);
            }
            story.answer_check(&[]);
            assert!(story.screen.is_open() && !story.was_stopped(1), "{button:?} {input}");
            story.screen.wait(5000);
            assert!(!story.screen.sees("words"), "{button:?} {input}");
        }
    }

    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(Some("button:Close bash")));
    story.screen.press("enter");
    story.answer_check(&[]);
    assert!(story.was_stopped(0) && !story.was_stopped(1), "it was typed in the other one");

    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(Some("button:Close bash 2")));
    let workspace = story.screen.workspace.clone();
    story.screen.cx.update(|window, cx| {
        workspace.update(cx, |system, cx| system.replace_and_mark_text_in_range(None, "", None, window, cx));
    });
    story.answer_check(&[]);
    assert!(story.was_stopped(1), "clearing the preedit is not typing");
}

/// The same while the window only waits for a save.
#[test]
fn who_goes_on_typing_in_a_terminal_keeps_the_window_open() {
    let mut story = Story::new();
    story.screen.click("tab:a").type_text("1");
    assert!(story.close(None));
    story.screen.click("button:Save").click("terminal front:bash 2").press("enter");
    assert!(!story.work() && story.screen.is_open());
    assert_eq!(story.fake.read("a").unwrap(), "1text");
}

/// What the user types next is for the document, if they have gone there by then.
#[test]
fn a_tab_that_closes_late_does_not_take_the_keyboard() {
    for programs in [&[][..], &[(1, "node")]] {
        for goes_on in [false, true] {
            let mut story = Story::new();
            story.fake.state().is_stuck = true;
            assert!(!story.close(Some("button:Close bash 2")));
            if goes_on {
                story.screen.click("tab:a");
            }
            story.answer_check(programs);
            if !programs.is_empty() {
                story.screen.click("button:End");
            }
            assert!(story.was_stopped(1) && story.screen.sees("terminal front:bash"));
            story.screen.type_text("x");
            let is_in_shell = story.fake.told(story.shells[0]).contains(&TerminalAction::Input("x".into()));
            assert_eq!((is_in_shell, story.screen.text() == "xtext"), (!goes_on, goes_on), "{programs:?}");
        }
    }
    // A panel that was hidden meanwhile stays so, and one without a tab goes.
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(Some("button:Close bash 2")));
    story.screen.press("alt-7");
    story.answer_check(&[]);
    assert!(story.was_stopped(1) && !story.screen.sees("lower panel"));
    story.screen.press("alt-7");
    assert!(!story.close(Some("button:Close bash")));
    story.screen.press("alt-1");
    story.answer_check(&[]);
    story.screen.type_text("x");
    assert!(!story.screen.sees("lower panel") && story.screen.text() == "text", "the files have the keyboard");
}

/// The user goes on writing while the backend takes its time.
#[test]
fn who_goes_on_writing_does_not_want_to_quit_any_more() {
    let mut story = Story::new();
    story.fake.state().is_stuck = true;
    assert!(!story.close(None));
    story.screen.click("tab:a").type_text("1").wait(5000);
    assert!(!story.screen.sees("words") && story.screen.is_open());
}
