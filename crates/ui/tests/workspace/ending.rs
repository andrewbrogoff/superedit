//! The question before a program in a terminal ends because a tab or the window closes.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use crate::terminals::started;
use protocol::{Event, Request, TerminalAction, ToBackend};

const STUCK: &str = "question:Programs may still run in the terminal";
const LATE: &str = "detail:There was no answer within two seconds. If you go on, all of them end.";

/// A window with an open document and two shells, `bash` and `bash 2`, which is in front.
struct Story {
    fake: Fake,
    screen: Screen,
    shells: [u64; 2],
}

impl Story {
    fn new() -> Self {
        let fake = Fake::with_files(&[("a", "text")]);
        let mut screen = fake.open(&empty_folder("ending"));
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
    assert!(story.screen.sees("detail:This also ends background jobs, even with nohup."));
    story.screen.click("button:End");
    assert!(story.was_stopped(1) && !story.was_stopped(0) && story.screen.sees("terminal front:bash"));

    let mut story = Story::new();
    story.run(&[(0, "cargo"), (0, "rustc"), (1, "node")]);
    assert!(story.close(None));
    assert!(story.screen.sees("question:End cargo in bash, rustc in bash and node in bash 2?"));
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

#[test]
fn unsaved_text_comes_first_and_stays_until_the_window_closes() {
    let mut story = Story::new();
    story.run(&[(0, "node")]);
    story.screen.press("alt-1").click("tab:a").type_text("1").shows("1text");
    assert!(story.close(None));
    story.screen.click("button:Discard");
    assert!(story.work() && story.screen.sees("question:End node in bash?"));
    story.screen.click("button:Cancel");
    assert!(story.close(None) && story.screen.sees("question:Save the changes in a?"), "it is not given up yet");
    story.screen.click("button:Save");
    assert!(story.work() && story.screen.sees("question:End node in bash?"));
    assert_eq!(story.fake.read("a").unwrap(), "1text");
    story.screen.click("button:Cancel").press("ctrl-s");
    assert!(!story.work() && story.screen.is_open(), "a later save closes nothing");

    story.screen.type_text("2");
    assert!(story.close(None));
    story.screen.click("button:Discard");
    assert!(story.work());
    story.screen.click("button:End");
    assert!(!story.screen.is_open() && story.fake.read("a").unwrap() == "1text");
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

/// Another program deletes a file while the question is open. Its text is only in the window then.
#[test]
fn a_text_that_loses_its_file_meanwhile_is_not_lost() {
    let mut story = Story::new();
    story.run(&[(0, "node")]);
    assert!(story.close(None));
    story.fake.write("a", None);
    story.fake.work(&mut story.screen);
    story.screen.click("button:End");
    assert!(story.screen.is_open() && story.screen.sees("question:Save the changes in a?"));
}
