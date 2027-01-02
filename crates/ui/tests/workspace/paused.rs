//! A paused program: its line, the functions, the variables and the steps. And what happens when any of that ends or comes too late.

use crate::command_list::{run, why_not};
use crate::fake::{FOLDER, Fake, Repo, hunk, path};
use crate::screen::{Screen, empty_folder};
use crate::starting::REFUSED;
use gpui::{Bounds, EntityInputHandler, Modifiers, Pixels, px, size};
use protocol::{
    ChangeKind, DebugRequest, Diagnostic, Event, Failure, FileStatus, Frame, LanguageAsk, Response, Severity, Side,
    Step, TerminalAction, ToBackend, Variable,
};
use std::path::Path;

mod evaluate;

const TEXT: &str = "def add(a, b):\n    total = a + b\n    return total\n\nprint(add(1, 2))\n";
const PANEL: &str = "alt-5";

/// A program that runs, and the window that shows it.
struct Story {
    fake: Fake,
    screen: Screen,
    /// Where the text of the document is.
    area: Bounds<Pixels>,
}

fn variable(name: &str, value: &str, reference: i64) -> Variable {
    Variable { name: name.into(), value: value.into(), reference }
}

fn frame(id: i64, name: &str, place: Option<(&str, u32)>) -> Frame {
    Frame { id, name: name.into(), place: place.map(|(name, line)| (path(name), line)) }
}

/// `add` in `a.py`, called by `main` in `b.py`.
fn two_frames() -> Vec<Frame> {
    vec![frame(10, "add", Some(("a.py", 1))), frame(11, "main", Some(("b.py", 4)))]
}

impl Story {
    /// `a.py` is in front.
    fn new() -> Self {
        Self::with_files(&[("a.py", TEXT), ("b.py", TEXT)], &["tree:a.py"])
    }

    /// The last one of `opened` is in front, and is the program.
    fn with_files(files: &[(&str, &str)], opened: &[&str]) -> Self {
        let fake = Fake::with_files(files);
        let mut screen = fake.open(&empty_folder("paused"));
        for name in opened {
            screen.double_click(name);
            fake.work(&mut screen);
        }
        // Later there is another text below.
        let area = screen.cx.debug_bounds("text").unwrap();
        let mut story = Self { fake, screen, area };
        story.start();
        story
    }

    fn start(&mut self) {
        self.screen.press("shift-f9");
        self.say(Event::DebugStarted { pid: Some(7) });
        self.answer(Response::Done);
        assert!(self.sees("program is:Running"));
    }

    fn say(&mut self, event: Event) {
        self.fake.say(event, &mut self.screen);
    }

    fn stop(&mut self, reason: &str) {
        self.say(Event::Stopped { thread: 1, reason: reason.into() });
    }

    #[track_caller]
    fn answer(&mut self, response: Response) {
        self.fake.answer_debugging(Ok(response), &mut self.screen);
    }

    /// Answers what a stop asks for, if the first function has source.
    #[track_caller]
    fn describe(&mut self, frames: Vec<Frame>, variables: Vec<Variable>) {
        assert_eq!(self.asked(), [DebugRequest::Stack { thread: 1 }]);
        self.answer(Response::Frames(frames));
        self.fake.work(&mut self.screen);
        self.describe_function(variables);
    }

    /// Answers with one group of variables.
    #[track_caller]
    fn describe_function(&mut self, variables: Vec<Variable>) {
        assert!(matches!(self.asked()[..], [DebugRequest::Scopes { .. }]));
        self.answer(Response::Variables(vec![variable("Locals", "", 100), variable("Globals", "", 101)]));
        assert_eq!(self.asked(), [DebugRequest::Variables { reference: 100 }]);
        self.answer(Response::Variables(variables));
    }

    /// Stops at the second line of `a.py`.
    fn stopped() -> Self {
        let mut story = Self::new();
        story.stop("breakpoint");
        story.describe(two_frames(), vec![variable("a", "1", 0), variable("list", "[1, 2]", 7)]);
        story
    }

    fn asked(&self) -> Vec<DebugRequest> {
        self.fake.debugging()
    }

    fn sees(&mut self, name: &str) -> bool {
        self.screen.sees(name)
    }

    /// Checks that nothing looks as if there was a paused program, and that no step can be made.
    #[track_caller]
    fn is_not_paused(&mut self) {
        assert_eq!(self.screen.paused_line(), None);
        assert!(!self.sees("stack") && !self.sees("variables"));
        let before = self.asked().len();
        self.screen.press("f8 f9").click("button:Step into");
        assert_eq!(self.asked().len(), before);
    }
}

fn step(step: Step) -> DebugRequest {
    DebugRequest::Step { thread: 1, step }
}

#[test]
fn a_stop_shows_its_line_the_functions_and_the_variables() {
    let mut story = Story::stopped();
    assert!(story.sees("lower panel"), "it opened when the program started");
    assert!(story.sees("why:Stopped at a breakpoint") && story.sees("program is:Paused"));
    assert!(story.sees(&format!("chosen function:add:a.py:{}", 2)) && story.sees("function:main:b.py:5"));
    for name in ["variable:Locals=", "variable:a=1", "variable:list=[1, 2]", "variable:Globals="] {
        assert!(story.sees(name), "{name}");
    }
    assert_eq!((story.screen.paused_line(), story.screen.caret()), (Some(1), 15));
    story.screen.type_text("#").shows(&TEXT.replacen("    total", "#    total", 1));
}

#[test]
fn a_file_that_is_not_open_is_opened_at_the_line() {
    let mut story = Story::new();
    story.stop("breakpoint");
    story.describe(vec![frame(1, "main", Some(("b.py", 4)))], vec![]);
    assert!(story.sees("front:b.py") && story.sees("variable:=Nothing is in here"));
    assert_eq!((story.screen.paused_line(), story.screen.caret()), (Some(4), TEXT.find("print").unwrap()));
    story.screen.click("tab:a.py");
    assert_eq!(story.screen.paused_line(), None);
}

#[test]
fn the_keys_and_the_buttons_go_through_the_program_whatever_has_the_keyboard() {
    let keys = [("f9", Step::Continue), ("f8", Step::Over), ("f7", Step::Into), ("shift-f8", Step::Out)];
    for before in ["escape", "alt-1", PANEL, "alt-1 tab"] {
        for (key, expected) in keys {
            let mut story = Story::stopped();
            story.screen.press(before).press(key);
            assert_eq!(story.asked(), [step(expected)], "{key} after {before}");
        }
    }
    for (button, expected) in ["Resume", "Step over", "Step into", "Step out"].iter().zip(keys) {
        let mut story = Story::stopped();
        story.screen.click(&format!("button:{button}"));
        assert_eq!(story.asked(), [step(expected.1)]);
    }
}

#[test]
fn the_list_of_commands_has_those_for_a_program() {
    let mut story = Story::new();
    assert_eq!(why_not(&mut story.screen, "Stop"), "");
    assert_eq!(why_not(&mut story.screen, "Resume"), "No program is paused.");
    let mut story = Story::stopped();
    for name in ["Stop", "Resume", "Step over"] {
        assert_eq!(why_not(&mut story.screen, name), "", "{name}");
    }
    story.screen.press(PANEL).press("tab");
    assert_eq!(why_not(&mut story.screen, "Copy"), "", "a variable can be copied");
    story.screen.click("close:a.py");
    assert!(!story.sees("front:a.py"));
    assert_ne!(why_not(&mut story.screen, "Find…"), "", "the keyboard is not in what the program prints");
    story.say(Event::Output { text: "printed".into() });
    story.screen.click("printout");
    for _ in 0..2 {
        run(&mut story.screen, "Find…"); // The second time from the bar that finds.
        assert!(story.sees("find"));
    }
}

#[test]
fn while_it_runs_no_line_is_marked_and_no_step_can_be_made() {
    let mut story = Story::new();
    story.is_not_paused();
    let mut story = Story::stopped();
    story.screen.press("f9");
    assert_eq!(story.screen.paused_line(), None);
    story.answer(Response::Done);
    assert!(story.sees("variable:a=1") && story.sees("program is:Paused"), "a short step does not flicker");
    story.screen.press("f8 f8").click("function:main:b.py:5").click("variable:list=[1, 2]");
    assert_eq!(story.asked(), [], "but what is still shown cannot be used");
    story.screen.wait(200);
    assert!(story.sees("why:Running") && story.sees("program is:Running"));
    story.is_not_paused();
}

#[test]
fn after_a_step_all_of_the_new_stop_appears_at_once() {
    let mut story = Story::stopped();
    story.screen.click("variable:list=[1, 2]");
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 7 }]);
    story.answer(Response::Variables(vec![variable("0", "1", 0), variable("1", "2", 0)]));
    assert!(story.sees("variable:0=1") && story.sees("variable:1=2"));

    story.screen.press("f8");
    story.answer(Response::Done);
    story.stop("step");
    story.answer(Response::Frames(vec![frame(20, "add", Some(("a.py", 2))), frame(21, "main", Some(("b.py", 4)))]));
    assert!(story.sees("why:Stopped at a breakpoint") && story.sees("variable:a=1"), "not all is known yet");
    story.describe_function(vec![variable("a", "5", 0), variable("list", "[1, 3]", 9)]);
    assert!(story.sees("variable:a=1"));
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 9 }], "what was open stays open");
    story.answer(Response::Variables(vec![variable("0", "1", 0), variable("1", "3", 0), variable("2", "4", 0)]));

    assert!(story.sees("why:Stopped after a step") && story.sees("chosen function:add:a.py:3"));
    for name in ["changed:a=5", "changed:list=[1, 3]", "variable:0=1", "changed:1=3", "variable:2=4"] {
        assert!(story.sees(name), "{name}");
    }
    assert_eq!(story.screen.paused_line(), Some(2));
}

/// The user makes a step and presses the mouse button at once. When they release it, the program has stopped elsewhere.
#[test]
fn a_click_that_began_on_another_line_does_nothing() {
    for (clicked, is_still_there) in
        [("function:main:b.py:5", false), ("variable:list=[1, 2]", false), ("variable:Globals=", true)]
    {
        let mut story = Story::stopped();
        story.screen.press("f7");
        story.answer(Response::Done);
        let Story { fake, screen, .. } = &mut story;
        screen.click_during(clicked, |screen| {
            fake.say(Event::Stopped { thread: 1, reason: "step".into() }, screen);
            let mut frames = two_frames();
            frames.insert(0, frame(9, "inner", Some(("a.py", 0))));
            fake.answer_debugging(Ok(Response::Frames(frames)), screen);
            fake.work(screen);
            let groups = vec![variable("Locals", "", 100), variable("Globals", "", 101)];
            fake.answer_debugging(Ok(Response::Variables(groups)), screen);
            let inside = vec![variable("other", "{}", 8), variable("more", "{}", 9)];
            fake.answer_debugging(Ok(Response::Variables(inside)), screen);
            assert!(screen.sees("chosen function:inner:a.py:1") && screen.sees("variable:more={}"));
        });
        let asked = if is_still_there { vec![DebugRequest::Variables { reference: 101 }] } else { vec![] };
        assert_eq!(story.asked(), asked, "{clicked}");
        assert!(story.sees("chosen function:inner:a.py:1"));
    }
}

/// The key closes a variable, and the click comes before the window is drawn again.
#[test]
fn a_click_opens_the_variable_that_the_user_saw() {
    let mut story = Story::stopped();
    story.screen.click("variable:list=[1, 2]");
    story.answer(Response::Variables(vec![variable("0", "1", 0), variable("1", "2", 0)]));
    story.screen.press_and_click("left", "variable:Globals=");
    assert!(!story.sees("variable:0=1"));
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 101 }]);
}

/// The program pauses in a file with a conflict of its own while the button is down.
#[test]
fn a_click_on_the_conflict_of_another_file_asks_nothing() {
    let mut story = Story::new();
    story.screen.double_click("tree:b.py");
    story.fake.work(&mut story.screen);
    for name in ["tab:b.py", "tab:a.py"] {
        story.screen.click(name).type_text("#");
    }
    story.fake.write("a.py", Some("theirs"));
    story.fake.write("b.py", Some("theirs"));
    story.fake.work(&mut story.screen);
    story.screen.wait(5000).click_during("button:Choose", |screen| {
        story.fake.say(Event::Stopped { thread: 1, reason: "breakpoint".into() }, screen);
        let frames = vec![frame(1, "main", Some(("b.py", 4)))];
        story.fake.answer_debugging(Ok(Response::Frames(frames)), screen);
        assert!(screen.sees("front:b.py") && screen.sees("button:Choose"));
    });
    assert!(!story.sees("button:Save mine"));
}

#[test]
fn a_slow_answer_after_a_step_does_not_keep_the_old_stop_on_the_screen() {
    let mut story = Story::stopped();
    story.screen.press("f8");
    story.answer(Response::Done);
    story.stop("step");
    story.screen.wait(200);
    assert!(story.sees("why:Stopped after a step") && !story.sees("variable:a=1"));
    story.describe(two_frames(), vec![variable("a", "1", 0)]);
    assert!(story.sees("variable:a=1"));
}

/// Who presses F8 three times quickly wants to see what these three steps have changed.
#[test]
fn steps_faster_than_the_answers_still_mark_what_has_changed() {
    let mut story = Story::stopped();
    story.screen.press("f8");
    story.answer(Response::Done);
    story.stop("step");
    // The functions are not known yet.
    story.screen.press("f8");
    story.answer(Response::Frames(two_frames()));
    story.answer(Response::Done);
    story.stop("step");
    story.answer(Response::Frames(two_frames()));
    // Now only the variables are missing.
    story.screen.press("f8");
    story.answer(Response::Variables(Vec::new()));
    story.answer(Response::Done);
    story.stop("step");
    story.describe(two_frames(), vec![variable("a", "5", 0), variable("list", "[1, 2]", 7)]);
    assert!(story.sees("changed:a=5") && story.sees("variable:list=[1, 2]"));
}

/// In another function, a variable with the same name is another variable.
#[test]
fn only_the_same_function_can_have_changed_values() {
    let mut story = Story::stopped();
    story.screen.press("f7");
    story.answer(Response::Done);
    story.stop("step");
    let mut frames = two_frames();
    frames.insert(0, frame(9, "add", Some(("a.py", 1))));
    story.describe(frames, vec![variable("a", "9", 0)]);
    assert!(story.sees("variable:a=9"));
}

#[test]
fn a_function_of_that_name_in_another_file_is_another_one() {
    let mut story = Story::stopped();
    story.screen.press("f8");
    story.answer(Response::Done);
    story.stop("step");
    story.describe(
        vec![frame(10, "add", Some(("b.py", 1))), frame(11, "main", Some(("b.py", 4)))],
        vec![variable("a", "9", 0)],
    );
    assert!(story.sees("variable:a=9"));
}

/// A function without source called the one that is shown. When it has returned, that is still the same function.
#[test]
fn a_function_that_was_not_the_first_can_have_changed_values() {
    let mut story = Story::new();
    story.stop("breakpoint");
    let main = || frame(11, "main", Some(("a.py", 4)));
    story.describe(vec![frame(10, "puts", None), main()], vec![variable("a", "1", 7), variable("b", "1", 0)]);
    story.screen.click("variable:a=1");
    story.answer(Response::Variables(vec![]));
    story.screen.press("f8");
    story.answer(Response::Done);
    story.stop("step");
    story.describe(vec![main()], vec![variable("a", "2", 0), variable("b", "1", 0)]);
    assert!(story.sees("changed:a=2") && story.sees("variable:b=1"));
    assert_eq!(story.asked(), [], "it was open, but now it has nothing inside");
    assert!(!story.sees("note:There is no source code for main. The line shown is the one that led there."));
}

/// On Windows, a debugger may write the name of the open folder in its own way. Elsewhere that is another folder.
#[test]
fn a_folder_in_other_letters_is_the_open_one_only_on_windows() {
    let mut story = Story::new();
    story.stop("breakpoint");
    let mut frame = frame(1, "main", Some(("a.py", 4)));
    let (name, _) = frame.place.as_mut().unwrap();
    *name = name.replacen(FOLDER, &FOLDER.to_uppercase(), 1);
    story.answer(Response::Frames(vec![frame]));
    story.fake.work(&mut story.screen);
    story.describe_function(vec![]);
    assert_eq!(story.sees("chosen function:main:a.py:5"), cfg!(windows));
}

#[test]
fn a_place_without_source_shows_the_function_that_has_some() {
    let mut story = Story::new();
    story.stop("pause");
    let frames =
        vec![frame(1, "sleep", None), frame(2, "wait", Some(("gone.py", 3))), frame(3, "main", Some(("b.py", 4)))];
    story.describe(frames, vec![variable("x", "1", 0)]);
    assert!(story.sees("why:Paused") && story.sees("front:b.py"));
    assert!(story.sees("note:There is no source code for sleep. The line shown is the one that led there."));
    assert!(story.sees("function:sleep:") && story.sees("function:wait:") && story.sees("chosen function:main:b.py:5"));
    assert_eq!(story.screen.paused_line(), Some(4));

    story.screen.click("function:sleep:");
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 1 }]);
    assert_eq!(story.screen.paused_line(), None);
    story.answer(Response::Variables(vec![]));
    assert!(story.sees("chosen function:sleep:") && !story.sees("button:Dismiss"));
}

#[test]
fn a_program_without_any_source_still_shows_its_functions() {
    let mut story = Story::new();
    story.stop("");
    story.describe(vec![frame(1, "poll", None), frame(2, "start", Some(("gone.py", 3)))], vec![]);
    assert!(story.sees("note:There is no source code for this place.") && story.sees("chosen function:poll:"));
    assert_eq!(story.screen.paused_line(), None);
    story.screen.press("f9");
    assert_eq!(story.asked(), [step(Step::Continue)]);
}

#[test]
fn an_error_is_told_in_full() {
    let mut story = Story::new();
    story.stop("ZeroDivisionError: division by zero");
    story.describe(two_frames(), vec![]);
    assert!(story.sees("why:Stopped because of an error"));
    assert!(story.sees("note:ZeroDivisionError: division by zero"));
}

#[test]
fn the_reason_is_in_plain_words() {
    for (reason, words) in [
        ("breakpoint", "Stopped at a breakpoint"),
        ("pause", "Paused"), // `debugger;` in JavaScript.
        ("", "Paused"),
    ] {
        let mut story = Story::new();
        story.stop(reason);
        assert!(story.sees(&format!("why:{words}")), "{reason}");
        assert!(!story.sees(&format!("note:{reason}")));
    }
}

#[test]
fn choosing_a_function_shows_its_line_and_its_variables() {
    let mut story = Story::stopped();
    story.screen.click("function:main:b.py:5");
    story.fake.work(&mut story.screen);
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 11 }]);
    story.describe_function(vec![variable("result", "3", 0)]);
    assert!(story.sees("front:b.py") && story.sees("variable:result=3") && !story.sees("variable:a=1"));
    assert_eq!(story.screen.paused_line(), Some(4));

    // The keyboard is still in the list.
    story.screen.press("up");
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 10 }]);
    assert!(story.sees("front:a.py"));
    story.screen.press("up").type_text("x").shows(TEXT);
    story.screen.press("down down enter");
    assert!(story.sees("front:b.py"));
    story.screen.type_text("x").shows(&TEXT.replace("print", "xprint"));
}

#[test]
fn a_function_in_a_very_large_file_shows_its_line_too() {
    let mut story = Story::new();
    story.fake.write("b.py", Some("large file\nmore"));
    story.stop("breakpoint");
    story.describe(vec![frame(1, "main", Some(("b.py", 0)))], vec![]);
    assert!(story.sees("front:b.py"));
    assert_eq!(story.screen.paused_line(), Some(0));
    story.screen.type_text("x").shows(crate::fake::LARGE);
    story.fake.settle(&mut story.screen);
    let is_start = |message: &ToBackend| matches!(message, ToBackend::Sync(text) if text.path == path("b.py"));
    let is_sent = story.fake.state().received.iter().any(is_start);
    assert!(!is_sent, "language servers would find problems at the cut");
}

#[test]
fn a_chosen_function_whose_file_is_gone_says_so() {
    let mut story = Story::new();
    story.stop("breakpoint");
    let frames = vec![frame(1, "add", Some(("a.py", 1))), frame(2, "main", Some(("gone.py", 3)))];
    story.describe(frames, vec![]);
    story.screen.click("function:main:gone.py:4");
    story.fake.work(&mut story.screen);
    assert!(story.sees("button:Dismiss") && story.sees("chosen function:main:gone.py:4"));
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 2 }]);
    assert_eq!(story.screen.paused_line(), None);
}

#[test]
fn the_keyboard_opens_closes_and_copies_variables() {
    let mut story = Story::stopped();
    // The first list has the functions. The keyboard starts at the group.
    story.screen.press(PANEL).press("tab tab right right");
    assert_eq!(story.asked(), [], "there is nothing inside a number");
    story.screen.press("down right");
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 7 }]);
    story.answer(Response::Variables(vec![variable("0", "one\ntwo", 0)]));
    story.screen.press("right ctrl-c");
    let copied = story.screen.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("one\ntwo"));
    story.screen.press("left left");
    assert!(!story.sees("variable:0=one\ntwo"), "first to the list around it, then that is closed");
    story.screen.press("enter");
    assert!(story.sees("variable:0=one\ntwo"));
    assert_eq!(story.asked(), [], "it is known already");
    story.screen.press("up up up up enter");
    assert!(!story.sees("variable:a=1") && story.sees("variable:Locals="));
    story.screen.press("left enter down down down down down enter");
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 101 }]);
    story.screen.press("escape").type_text("#");
    assert_ne!(story.screen.text(), TEXT);
}

#[test]
fn what_is_inside_a_variable_is_further_right_and_leads_back_to_it() {
    let mut story = Story::stopped();
    story.screen.click("variable:list=[1, 2]");
    story.answer(Response::Variables(vec![variable("0", "1", 0), variable("1", "2", 0)]));
    let mut left = |name| f32::from(story.screen.cx.debug_bounds(name).unwrap().left());
    let row = left("variable:Locals=");
    let places = ["arrow:Locals", "arrow:list", "arrow:1"].map(|name| left(name) - row);
    assert!(places[0] < 10.0 && places[1] > places[0] + 10.0 && places[2] > places[1] + 10.0, "{places:?}");
    // From the second one up to the list, and then the list is closed.
    story.screen.press("down down left left");
    assert!(!story.sees("variable:0=1") && story.sees("variable:list=[1, 2]"));
}

#[test]
fn a_screen_reader_hears_what_is_chosen_and_what_can_be_opened() {
    let mut story = Story::stopped();
    story.screen.cx.simulate_accessibility_activation();
    let nodes = story.screen.cx.update(|window, _| window.debug_a11y_tree_json()).unwrap();
    let nodes: serde_json::Value = serde_json::from_str(&nodes).unwrap();
    let nodes: Vec<_> = nodes["nodes"].as_object().unwrap().values().map(|node| &node["aria"]).collect();
    let about = |label: &str| {
        let node = nodes.iter().find(|aria| aria["label"] == label).unwrap_or_else(|| panic!("{label}: {nodes:#?}"));
        (node["selected"].as_bool(), node["expanded"].as_bool())
    };
    assert_eq!(about("Locals "), (Some(true), Some(true)));
    assert_eq!(about("a 1"), (Some(false), None));
    assert_eq!(about("list [1, 2]"), (Some(false), Some(false)));
}

#[test]
fn groups_that_the_debugger_makes_come_after_the_variables() {
    let mut story = Story::new();
    story.stop("breakpoint");
    let names = [("special variables", "", 5), ("b", "", 0), ("a", "[1]", 7)];
    story.describe(two_frames(), names.map(|(name, value, reference)| variable(name, value, reference)).to_vec());
    let places = ["variable:b=", "variable:a=[1]", "variable:special variables=", "variable:Globals="];
    let places = places.map(|name| story.screen.place(name).unwrap().y);
    assert!(places.is_sorted(), "{places:?}");
    story.screen.click("variable:special variables=");
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 5 }]);
}

#[test]
fn what_is_inside_a_variable_may_not_be_there() {
    let mut story = Story::stopped();
    story.screen.click("variable:list=[1, 2]");
    story.fake.answer_debugging(Err(Failure::Failed("it is gone".into())), &mut story.screen);
    assert!(story.sees("variable:=it is gone"));
    let mut story = Story::new();
    story.stop("breakpoint");
    story.answer(Response::Frames(two_frames()));
    story.fake.answer_debugging(Err(Failure::Failed("not now".into())), &mut story.screen);
    assert!(story.sees("note:There are no variables to see: not now"));
    let mut story = Story::new();
    story.stop("breakpoint");
    story.fake.answer_debugging(Err(Failure::Failed("not now".into())), &mut story.screen);
    assert!(story.sees("note:The debugger cannot say where: not now"));
}

/// Such as in a Rust function that has two variables `x`, one after the other.
#[test]
fn two_variables_of_the_same_name_are_opened_one_by_one() {
    let mut story = Story::new();
    story.stop("breakpoint");
    story.describe(two_frames(), vec![variable("x", "[1]", 1), variable("x", "[2]", 2)]);
    story.screen.click("variable:x=[2]");
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 2 }]);
}

/// JavaScript puts the variables of the block before those of the function.
#[test]
fn the_groups_up_to_the_local_one_are_open() {
    let mut story = Story::new();
    story.stop("breakpoint");
    story.answer(Response::Frames(two_frames()));
    let groups = ["Block: add", "Local: add", "Global"].iter().zip(1..);
    story.answer(Response::Variables(groups.map(|(name, reference)| variable(name, "", reference)).collect()));
    assert_eq!(story.asked(), [1, 2].map(|reference| DebugRequest::Variables { reference }));
}

#[test]
fn a_long_value_is_cut_in_its_line_and_whole_at_the_mouse() {
    let mut story = Story::new();
    let long = "word ".repeat(10_000);
    story.stop("breakpoint");
    story.describe(two_frames(), vec![variable("short", "1", 0), variable("long", &long, 0)]);
    let height = |story: &mut Story, name: String| story.screen.cx.debug_bounds(name.leak()).unwrap().size.height;
    assert_eq!(height(&mut story, format!("variable:long={long}")), height(&mut story, "variable:short=1".into()));
    for (name, is_shown) in [("variable:short=1".into(), false), (format!("variable:long={long}"), true)] {
        let place = story.screen.place(&name).unwrap();
        story.screen.cx.simulate_mouse_move(place, None, Modifiers::none());
        story.screen.wait(600);
        assert_eq!(story.sees("whole value"), is_shown);
    }
    let window = story.screen.cx.update(|window, _| window.viewport_size());
    assert_eq!(height(&mut story, "whole value".into()), window.height / 2.0);
}

#[test]
fn the_panel_says_that_lines_may_be_wrong_after_a_change() {
    let mut story = Story::stopped();
    let note = "note:Changed since the start, so lines may be wrong: a.py";
    assert!(!story.sees(note));
    story.screen.press("up enter");
    assert!(story.sees(note));
    assert_eq!(story.screen.paused_line(), Some(2), "the mark goes where its line goes");
    story.screen.press("ctrl-z");
    assert!(!story.sees(note));
    // The mark went away with its line, and comes back with it.
    story.screen.press("ctrl-home down ctrl-y");
    assert_eq!(story.screen.paused_line(), None);
    story.screen.press("ctrl-z");
    assert_eq!(story.screen.paused_line(), Some(1));
}

/// The program still runs the old file, and its breakpoints are in that one. Whatever the debugger says about those of the new file, and
/// whatever is undone there, is not about them.
#[test]
fn a_text_that_goes_to_another_file_leaves_the_program_with_the_old_one() {
    let mut story = Story::stopped();
    // The breakpoint in the last line goes away with it, and Undo would bring it back.
    story.screen.press("ctrl-f8 ctrl-end up ctrl-f8").type_text("#").press("ctrl-y ctrl-home down");
    assert_eq!(story.screen.breakpoints(), [1]);
    story.fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    story.screen.press("ctrl-s");
    story.fake.work(&mut story.screen);
    story.fake.state().save_failure = None;
    story.screen.click("button:Save as");
    story.screen.cx.simulate_new_path_selection(|_| Some(path("c.py").into()));
    story.fake.work(&mut story.screen);
    assert!(story.sees("tab:c.py") && !story.sees("tab:a.py"));
    assert_eq!((story.screen.paused_line(), story.screen.breakpoints()), (None, vec![]));
    story.screen.press("ctrl-z");
    assert!(story.screen.breakpoints().is_empty());
    story.screen.press("ctrl-f8");
    story.screen.double_click("tree:a.py");
    story.fake.work(&mut story.screen);
    assert_eq!((story.screen.paused_line(), story.screen.breakpoints()), (Some(1), vec![1]));
    while !story.asked().is_empty() {
        story.answer(Response::Done);
    }
    story.say(Event::Breakpoints { path: path("c.py"), lines: vec![None] });
    story.screen.press("ctrl-home down");
    assert!(!story.sees(REFUSED));
    story.screen.click("tab:c.py");
    assert!(story.sees(REFUSED));
}

/// What they type next would go into another file.
#[test]
fn a_stop_does_not_interrupt_somebody_who_types() {
    let mut story = Story::new();
    let frames = || vec![frame(1, "main", Some(("b.py", 4)))];
    story.screen.type_text("#");
    story.stop("breakpoint");
    story.describe(frames(), vec![]);
    assert!(story.sees("front:a.py") && story.sees("behind:b.py"));
    story.screen.wait(2000).press("f8");
    story.answer(Response::Done);
    story.stop("step");
    story.describe(frames(), vec![]);
    assert!(story.sees("front:b.py"));

    let mut story = Story::new();
    story.screen.type_text("#").wait(2000);
    story.stop("breakpoint");
    story.describe(frames(), vec![]);
    assert!(story.sees("front:b.py"), "two seconds without a key are enough");

    let mut story = Story::new();
    story.stop("breakpoint");
    story.answer(Response::Frames(frames()));
    story.fake.take_messages();
    story.screen.press("down");
    story.fake.work(&mut story.screen);
    assert!(story.sees("front:a.py") && story.sees("behind:b.py"), "the user went on before the file was read");
}

/// An input method writes without a key.
#[test]
fn a_stop_does_not_interrupt_an_input_method_in_a_terminal() {
    for is_chosen in [false, true] {
        let mut story = Story::new();
        story.screen.press("alt-7");
        story.fake.respond(
            story.fake.terminals()[0],
            Ok(Response::TerminalStarted { shell: "/bin/bash".into(), left_out: None }),
        );
        story.stop("breakpoint");
        story.answer(Response::Frames(vec![frame(1, "main", Some(("b.py", 4)))]));
        story.fake.take_messages();
        let workspace = story.screen.workspace.clone();
        story.screen.cx.update(|window, cx| {
            workspace.update(cx, |system, cx| match is_chosen {
                true => system.replace_text_in_range(None, "你", window, cx),
                false => system.replace_and_mark_text_in_range(None, "nǐ", None, window, cx),
            });
        });
        story.fake.work(&mut story.screen);
        assert!(story.sees("front:a.py") && story.sees("behind:b.py"), "{is_chosen}");
    }
}

/// Every edit counts, not only letters. But a file that another program writes does not.
#[test]
fn a_stop_does_not_interrupt_an_edit_of_any_kind() {
    let stop = |story: &mut Story| {
        story.stop("breakpoint");
        story.describe(vec![frame(1, "main", Some(("b.py", 4)))], vec![]);
        story.sees("front:b.py")
    };
    for key in ["enter", "ctrl-v", "ctrl-d", "ctrl-z", "backspace", "ctrl-/", "ctrl-y"] {
        let mut story = Story::new();
        story.screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string("copied".into()));
        story.screen.type_text("#").wait(2000).press(key);
        if key == "ctrl-z" {
            story.answer(Response::Done); // The debugger was told again about the breakpoints.
        }
        assert!(!stop(&mut story), "{key}");
        assert!(
            story.sees("program is:Paused") && story.sees("why:Stopped at a breakpoint"),
            "but the user hears of it"
        );
    }
    let mut story = Story::new();
    story.fake.write("a.py", Some("new\n"));
    story.fake.work(&mut story.screen);
    assert!(stop(&mut story));
    // They have left the text, and gone to the panel or asked for the next stop.
    let mut story = Story::new();
    story.screen.type_text("#").press(PANEL);
    assert!(stop(&mut story));
    // They have started the program. What they type while the text is being saved is an edit again.
    for (key, goes_there) in [("left", true), ("enter", false)] {
        let mut story = Story::new();
        story.screen.press("ctrl-f2");
        story.answer(Response::Done);
        story.screen.type_text("#").press("shift-f9").press(key);
        story.fake.work(&mut story.screen);
        story.say(Event::DebugStarted { pid: Some(8) });
        story.answer(Response::Done);
        assert_eq!(stop(&mut story), goes_there, "{key}");
    }
    let mut story = Story::stopped();
    story.screen.type_text("#").press("f8");
    story.answer(Response::Done);
    assert!(stop(&mut story));
    let mut story = Story::stopped();
    story.screen.type_text("#").click("function:main:b.py:5");
    story.fake.work(&mut story.screen);
    assert!(story.sees("front:b.py"));
}

/// They may take their time there.
#[test]
fn a_stop_does_not_close_a_box_or_end_a_word_that_is_not_finished() {
    let mut story = Story::new();
    story.screen.press("ctrl-right ctrl-right shift-f6").type_text("ne").wait(5000);
    story.stop("breakpoint");
    let frames = || vec![frame(1, "main", Some(("b.py", 4)))];
    story.describe(frames(), vec![]);
    assert!(story.sees("new name") && story.sees("front:a.py") && story.sees("behind:b.py"));
    story.screen.type_text("w").press("enter");
    assert_eq!(story.fake.questions().remove(0).1, LanguageAsk::Rename { name: "new".into() });

    let mut story = Story::new();
    story.screen.press("ctrl-e").wait(5000);
    story.stop("breakpoint");
    story.describe(frames(), vec![]);
    assert!(story.sees("picker") && story.sees("front:a.py"));

    let mut story = Story::new();
    let editor = story.screen.workspace.read_with(&story.screen.cx, |workspace, _| workspace.editor().unwrap().clone());
    story.screen.cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.replace_and_mark_text_in_range(None, "ni", None, window, cx));
    });
    story.screen.wait(5000);
    story.stop("breakpoint");
    story.describe(frames(), vec![]);
    assert!(story.sees("front:a.py"));
}

/// Emptying the message is no edit of the user.
#[test]
fn a_commit_that_ends_does_not_hide_that_somebody_types() {
    let fake = Fake::with_files(&[("a.py", TEXT), ("b.py", TEXT)]);
    let staged = FileStatus { path: path("b.py"), staged: Some(ChangeKind::Modified), unstaged: None };
    fake.state().repo = Some(Repo { files: vec![staged], ..Repo::default() });
    let mut screen = fake.open(&empty_folder("paused after a commit"));
    fake.settle(&mut screen);
    screen.double_click("tree:a.py");
    fake.settle(&mut screen);
    let mut story = Story { fake, screen, area: Bounds::default() };
    story.start();
    story.fake.state().git_waits = true;
    story.screen.press("ctrl-k").type_text("message").press("ctrl-enter escape").type_text("#");
    story.fake.state().git_waits = false;
    story.fake.settle(&mut story.screen);
    assert!(story.sees("commit message:") && story.sees("front:a.py"));
    story.stop("breakpoint");
    story.describe(vec![frame(1, "main", Some(("b.py", 4)))], vec![]);
    assert!(story.sees("front:a.py") && story.sees("behind:b.py"));
}

#[test]
fn an_error_is_shown_where_the_code_of_the_user_led_to_it() {
    let library = || frame(1, "check", Some(("node_modules/lib.js", 0)));
    let mut frames = vec![library(); 30];
    frames[0].place = Some(("/rustc/0/library/std/src/panicking.rs".into(), 9));
    frames[1].place = Some((format!("{}/lib.js", std::env::temp_dir().display()), 0));
    frames.push(frame(31, "main", Some(("b.py", 4))));
    frames.extend([(); 3].map(|()| frame(32, "start", None)));
    let mut story = Story::new();
    story.fake.write("node_modules/lib.js", Some(TEXT));
    story.stop("TypeError: no");
    story.describe(frames, vec![]);
    assert!(story.sees("front:b.py") && story.sees("note:TypeError: no"));
    assert!(story.sees("chosen function:main:b.py:5"), "the list has scrolled to it");
    assert!(!story.sees("note:There is no source code for check. The line shown is the one that led there."));
    // The next stop is at the top of the list again.
    story.screen.press("f9");
    story.answer(Response::Done);
    story.stop("breakpoint");
    let mut frames = vec![library(); 30];
    frames[0].name = "first".into();
    story.describe(frames, vec![]);
    let place = format!("chosen function:first:{}:1", Path::new("node_modules").join("lib.js").display());
    assert!(story.sees("front:lib.js") && story.sees(&place), "a breakpoint there was set by the user");

    // An error in code that is not theirs at all.
    let mut story = Story::new();
    story.fake.write("node_modules/lib.js", Some(TEXT));
    story.stop("TypeError: no");
    story.describe(vec![library()], vec![]);
    assert!(story.sees("front:lib.js"));

    // Python puts the libraries of a project into its folder too.
    let mut story = Story::new();
    let library = "venv/lib/python3.12/site-packages/helper.py";
    story.fake.write(library, Some(TEXT));
    story.stop("ValueError: no");
    story.describe(vec![frame(1, "check", Some((library, 0))), frame(2, "main", Some(("b.py", 4)))], vec![]);
    assert!(story.sees("front:b.py"));
}

#[test]
fn who_debugs_a_program_that_asks_for_input_hears_that_it_cannot() {
    let mut story = Story::new();
    story.stop("EOFError: EOF when reading a line");
    assert!(story.sees("note:EOFError: EOF when reading a line"));
    assert!(story.sees("note:A program cannot ask for input here yet."));
}

/// The line of the first thread would look as if the program was there.
#[test]
fn a_stop_that_cannot_be_described_leaves_no_older_line() {
    let mut story = Story::stopped();
    story.say(Event::Stopped { thread: 2, reason: "breakpoint".into() });
    assert_eq!(story.screen.paused_line(), None);
    story.fake.answer_debugging(Err(Failure::Failed("it is gone".into())), &mut story.screen);
    assert_eq!(story.screen.paused_line(), None);
    assert!(story.sees("note:The debugger cannot say where: it is gone"));
}

#[test]
fn who_works_in_the_panel_keeps_the_keyboard_there() {
    let mut story = Story::stopped();
    story.screen.press(PANEL).press("tab tab down f8");
    story.answer(Response::Done);
    story.screen.wait(200);
    story.screen.check_keyboard();
    story.screen.type_text("x").shows(TEXT);
    story.stop("step");
    story.describe(two_frames(), vec![variable("a", "1", 0), variable("list", "[1, 2]", 7)]);
    story.screen.press("ctrl-c down right");
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 7 }], "in the same list, at the same line");
    story.screen.press("shift-escape").type_text("x");
    assert!(!story.sees("lower panel") && story.screen.text() != TEXT);
}

/// Otherwise the message of a commit goes on in the code. The line comes to the front all the same.
#[test]
fn a_stop_takes_the_keyboard_only_from_a_document() {
    for (keys, is_open) in
        ["ctrl-k", "alt-0", "alt-1", "alt-6", PANEL].map(|keys| [(keys, false), (keys, true)]).concat()
    {
        let mut story = Story::new();
        story.fake.change_repo(&mut story.screen, |_| ());
        if is_open {
            story.screen.double_click("tree:b.py");
            story.fake.work(&mut story.screen);
            story.screen.click("tab:a.py");
        }
        story.screen.press(keys);
        story.stop("breakpoint");
        story.describe(vec![frame(1, "main", Some(("b.py", 4)))], vec![]);
        assert!(story.sees("front:b.py"), "{keys}");
        story.screen.check_keyboard();
        story.screen.type_text("Z").press("enter").shows(TEXT);
        assert_eq!(story.sees("commit message:Z\n"), keys == "ctrl-k", "{keys}");
    }
    // A step is asked for without leaving the message, so there is no need to wait here.
    let mut story = Story::stopped();
    story.fake.change_repo(&mut story.screen, |_| ());
    story.screen.press("ctrl-k").type_text("Fix").press("f8");
    story.answer(Response::Done);
    story.stop("step");
    story.describe(vec![frame(1, "main", Some(("b.py", 4)))], vec![]);
    story.screen.type_text("Z");
    assert!(story.sees("front:b.py") && story.sees("commit message:FixZ"));

    // From a text or its differences, the keyboard goes to the line.
    for has_differences in [false, true] {
        let mut story = Story::new();
        story.fake.change_repo(&mut story.screen, |repo| {
            repo.files = vec![FileStatus { path: path("a.py"), staged: None, unstaged: Some(ChangeKind::Modified) }];
        });
        if has_differences {
            story.screen.press("alt-0 down down down enter");
            story.fake.settle(&mut story.screen);
        }
        assert_ne!(story.sees("front:a.py"), has_differences);
        story.stop("breakpoint");
        story.describe(vec![frame(1, "main", Some(("b.py", 4)))], vec![]);
        story.screen.type_text("Z");
        assert!(story.sees("front:b.py") && story.screen.text() != TEXT, "{has_differences}");
    }
    // Also if there was nothing in the window that could have it.
    let mut story = Story::new();
    story.screen.press("ctrl-f4 alt-1");
    story.answer(Response::Done); // The debugger was told that the breakpoints of the file are as they were.
    assert!(!story.sees("tree:b.py") && !story.sees("tab:a.py"));
    story.stop("breakpoint");
    story.describe(vec![frame(1, "main", Some(("b.py", 4)))], vec![]);
    story.screen.type_text("Z");
    assert!(story.sees("front:b.py") && story.screen.text() != TEXT);
}

#[test]
fn the_panel_has_an_icon_and_a_shortcut_and_shares_its_place() {
    let mut story = Story::stopped();
    story.screen.press("alt-6");
    assert!(story.sees("problems list") || story.sees("problems:0"));
    assert!(!story.sees("stack"));
    story.screen.press(PANEL);
    assert!(story.sees("stack") && !story.sees("problems:0"));
    story.screen.press(PANEL);
    assert!(!story.sees("lower panel"));
    story.screen.type_text("x");
    assert_ne!(story.screen.text(), TEXT);
    story.screen.click("button:Debug panel");
    assert!(story.sees("stack"));
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("paused"));
    screen.press(PANEL);
    assert!(!screen.sees("lower panel"));
}

/// Everything else that is pressed there goes to the shell.
#[test]
fn the_keys_that_step_work_in_a_terminal_too() {
    let mut story = Story::stopped();
    story.screen.press("alt-7");
    story.fake.respond(
        story.fake.terminals()[0],
        Ok(Response::TerminalStarted { shell: "/bin/bash".into(), left_out: None }),
    );
    story.screen.cx.run_until_parked();
    story.screen.press_exactly("f3 f8");
    assert_eq!(story.asked(), [step(Step::Over)]);
    let told = story.fake.told(story.fake.terminals()[0]);
    let input: Vec<_> = told.into_iter().filter(|action| matches!(action, TerminalAction::Input(_))).collect();
    assert_eq!(input, [TerminalAction::Input(b"\x1bOR".to_vec())]);
}

#[test]
fn when_the_program_ends_nothing_looks_paused() {
    let mut story = Story::stopped();
    story.say(Event::DebugEnded { exit: Some(3) });
    assert!(story.sees("why:Ended with exit code 3") && story.sees("program is:Ended with exit code 3"));
    story.is_not_paused();

    let mut story = Story::stopped();
    story.screen.press("f8");
    story.say(Event::DebugEnded { exit: None });
    story.answer(Response::Done);
    assert!(story.sees("program is:Ended"));
    story.is_not_paused();

    let mut story = Story::stopped();
    story.screen.press("ctrl-f2");
    assert!(story.sees("program is:Stopping…"));
    story.is_not_paused();
    assert_eq!(story.asked(), [DebugRequest::Stop]);

    let mut story = Story::stopped();
    story.fake.end(&mut story.screen);
    story.fake.work(&mut story.screen);
    assert!(story.sees("program is:The backend ended, and the program with it"));
    story.is_not_paused();

    let mut story = Story::stopped();
    story.fake.write("sub/c.py", Some(""));
    story.screen.open_folder(Path::new(FOLDER).join("sub"));
    assert!(story.sees("program is:"));
    story.is_not_paused();
}

#[test]
fn an_answer_that_comes_after_the_program_ran_on_is_dropped() {
    let mut story = Story::stopped();
    story.screen.click("variable:list=[1, 2]").press("f8");
    story.answer(Response::Variables(vec![variable("late", "1", 0)]));
    story.answer(Response::Done);
    story.stop("step");
    // A second thread stops before the first is described.
    story.stop("breakpoint");
    story.answer(Response::Frames(vec![frame(1, "late", Some(("a.py", 0)))]));
    assert_eq!(story.asked(), [DebugRequest::Stack { thread: 1 }]);
    story.describe(two_frames(), vec![variable("a", "1", 0)]);
    assert!(story.sees("chosen function:add:a.py:2") && story.sees("front:a.py") && !story.sees("variable:late=1"));
    assert!(story.sees("why:Stopped at a breakpoint"));

    // The file is read only after the program ran on.
    story.stop("breakpoint");
    story.answer(Response::Frames(vec![frame(1, "main", Some(("b.py", 4)))]));
    story.screen.press("f8");
    story.fake.work(&mut story.screen);
    assert!(!story.sees("behind:b.py") && !story.sees("front:b.py"));
}

#[test]
fn a_step_that_the_debugger_refuses_leaves_the_program_where_it_is() {
    let mut story = Story::stopped();
    story.screen.press("f8");
    story.fake.answer_debugging(Err(Failure::Failed("busy".into())), &mut story.screen);
    story.describe(two_frames(), vec![variable("a", "1", 0)]);
    assert!(story.sees("button:Dismiss") && story.sees("why:Paused") && story.sees("variable:a=1"));
    assert_eq!(story.screen.paused_line(), Some(1));
    story.screen.press("f8");
    assert_eq!(story.asked(), [step(Step::Over)]);
}

#[test]
fn a_line_that_the_text_does_not_have_marks_nothing() {
    let mut story = Story::new();
    story.stop("breakpoint");
    story.describe(vec![frame(1, "add", Some(("a.py", 6)))], vec![]);
    assert_eq!(story.screen.paused_line(), None);
    assert!(story.sees("chosen function:add:a.py:7"));
}

#[test]
fn everything_has_room_in_a_small_window() {
    let mut story = Story::stopped();
    story.screen.cx.simulate_resize(size(px(420.0), px(400.0)));
    let edge = px(420.0);
    for name in ["button:Resume", "button:Step out", "chosen function:add:a.py:2", "variable:a=1"] {
        let place = story.screen.cx.debug_bounds(name).unwrap();
        assert!(place.right() <= edge && place.size.width > px(20.0), "{name}: {place:?}");
    }
}

/// There, the output and the lists take turns, and so does the keyboard.
#[test]
fn in_a_narrow_window_the_keyboard_goes_to_what_is_shown() {
    let mut story = Story::stopped();
    story.say(Event::Output { text: "printed".into() });
    story.screen.wait(100);
    let copied = |story: &mut Story, keys| {
        story.screen.press(keys).press("ctrl-c");
        story.screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap()
    };
    story.screen.cx.simulate_resize(size(px(600.0), px(500.0)));
    story.screen.click("variable:a=1");
    assert_eq!(copied(&mut story, "down"), "[1, 2]");
    story.screen.click("button:Show output");
    assert_eq!(copied(&mut story, "ctrl-a"), "printed");
    story.screen.click("button:Show variables");
    assert_eq!(copied(&mut story, "up"), "1");
}

/// The problems panel can have the keyboard when the program starts.
#[test]
fn starting_gives_the_place_of_the_problems_to_the_panel() {
    let mut story = Story::stopped();
    story.screen.press("ctrl-f2");
    story.answer(Response::Done);
    let start = text::Point { line: 0, utf16: 0 };
    let item = Diagnostic {
        start,
        end: start,
        severity: Severity::Error,
        message: "x".into(),
        source: "y".into(),
        code: None,
    };
    story.say(Event::Diagnostics {
        unchecked_types: None,
        tool: "ty".into(),
        path: path("a.py"),
        version: None,
        items: vec![item],
    });
    story.screen.press("alt-6");
    story.start();
    assert!(!story.sees("problems:1") && story.sees("why:Running"));
    story.screen.check_keyboard();
}

/// The view of differences has the key too, for the next change.
#[test]
fn f7_steps_only_while_a_program_is_paused() {
    let mut story = Story::stopped();
    let hunks = vec![hunk(0, 0, "-a\n+b"), hunk(40, 40, "-a\n+b")];
    story.fake.change_repo(&mut story.screen, |repo| {
        *repo.hunks(&path("a.py"), Side::Unstaged) = hunks;
        repo.files = vec![FileStatus { path: path("a.py"), staged: None, unstaged: Some(ChangeKind::Modified) }];
    });
    story.screen.press("alt-0 down down down enter");
    story.fake.settle(&mut story.screen);
    assert!(story.sees("keyboard:Change 1 of 2, line 1"));

    story.screen.press("f7");
    assert_eq!(story.asked(), [step(Step::Into)]);
    assert!(story.sees("keyboard:Change 1 of 2, line 1"));
    // The next stop is most likely about to come, so a key that is pressed too early does not go anywhere else.
    story.answer(Response::Done);
    story.screen.press("f7");
    assert!(story.sees("keyboard:Change 1 of 2, line 1") && story.asked().is_empty());
    // The program runs on.
    story.screen.wait(1000);
    story.screen.press("f7");
    assert!(story.sees("keyboard:Change 2 of 2, line 41"));
    story.say(Event::DebugEnded { exit: Some(0) });
    story.screen.press("shift-f7 shift-f7 f7");
    assert!(story.sees("keyboard:Change 2 of 2, line 41") && story.asked().is_empty());
}

#[test]
fn a_paused_program_stays_so_behind_the_box_for_a_new_project() {
    let mut story = Story::stopped();
    story.screen.press("alt-shift-o down enter").type_text("shop").press("f9 f8 f7 shift-f8");
    assert!(story.sees("Name:shop") && story.asked().is_empty());
}

#[test]
fn moving_a_folder_checks_source_the_debugger_is_still_opening() {
    let mut story = Story::new();
    story.fake.write("src/link.py", Some("same"));
    story.fake.write("other/config.py", Some("same"));
    story.say(Event::DirChanged { path: FOLDER.into() });
    story.fake.work(&mut story.screen);
    story.stop("breakpoint");
    story.answer(Response::Frames(vec![frame(1, "main", Some(("src/link.py", 0)))]));
    story.screen.click("tree:src").press("shift-f6").type_text("other/moved").press("enter");
    story.fake.take_messages();
    assert!(story.fake.do_file_work() && story.fake.tell(true));
    story.screen.cx.run_until_parked();
    story.screen.click("tab:link.py").type_text("my ").press("ctrl-s");
    assert!(story.fake.saves().is_empty());
    // Only the file worker sees that link.py is a link. It needs its name to refuse the move.
    assert!(story.fake.state().received.iter().any(|message| {
        matches!(message, ToBackend::Request { body: protocol::Request::Move { open, .. }, .. } if open == &[path("src/link.py")])
    }));
    story.fake.work(&mut story.screen);
    assert_eq!(story.fake.read("src/link.py").as_deref(), Some("my same"));
    assert_eq!(story.fake.read("other/config.py").as_deref(), Some("same"));
}

#[test]
fn a_pending_source_read_can_also_open_the_tab_for_the_user() {
    for ended in [true, false] {
        let mut story = Story::new();
        story.stop("breakpoint");
        story.answer(Response::Frames(vec![frame(1, "main", Some(("b.py", 4)))]));
        story.screen.double_click("tree:b.py");
        if ended {
            story.say(Event::DebugEnded { exit: None });
        }
        story.fake.take_messages();
        assert!(story.fake.do_file_work() && !story.fake.do_file_work() && story.fake.tell(true));
        story.screen.cx.run_until_parked();
        assert!(story.sees("front:b.py"));
        assert_eq!(story.screen.caret(), 0);
    }
}

#[test]
fn the_debugger_skips_both_names_while_a_file_moves() {
    for name in ["b.py", "moved.py"] {
        let mut story = Story::new();
        story.screen.click("tree:b.py").press("shift-f6").type_text("moved").press("enter");
        story.stop("breakpoint");
        story.answer(Response::Frames(vec![frame(1, "main", Some((name, 0)))]));
        assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 1 }], "{name}");
    }
}

#[test]
fn a_paused_function_follows_a_successful_rename_until_the_program_ends() {
    let mut story = Story::stopped();
    story.screen.click("tree:a.py").press("shift-f6 b enter");
    story.fake.work(&mut story.screen);
    assert!(story.sees("chosen function:add:a.py:2"));
    story.screen.press("escape").click("tree:a.py").press("shift-f6 c enter");
    story.fake.work(&mut story.screen);
    assert!(story.sees("front:c.py") && story.sees("function:main:b.py:5"));
    assert_eq!(story.screen.paused_line(), Some(1));

    story.screen.press("escape ctrl-home").click("chosen function:add:c.py:2");
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 10 }]);
    assert_eq!(story.screen.caret(), 15);
    story.describe_function(vec![]);
    story.screen.press("enter ctrl-f4");
    assert_eq!(story.asked(), [DebugRequest::Breakpoints { path: path("a.py"), lines: vec![] }]);
    story.answer(Response::Done);
    story.fake.work(&mut story.screen);
    story.screen.click("chosen function:add:c.py:2").double_click("tree:c.py");
    story.fake.take_messages();
    assert!(story.fake.do_file_work() && !story.fake.do_file_work() && story.fake.tell(true));
    story.fake.work(&mut story.screen);
    story.describe_function(vec![]);
    assert!(story.sees("front:c.py") && !story.sees("note:Changed since the start, so lines may be wrong: c.py"));
    assert_eq!(story.screen.paused_line(), Some(1));

    story.say(Event::DebugEnded { exit: Some(0) });
    story.fake.write("a.py", Some(TEXT));
    story.fake.work(&mut story.screen);
    story.start();
    story.stop("breakpoint");
    story.describe(two_frames(), vec![]);
    assert!(story.sees("front:a.py") && story.sees("chosen function:add:a.py:2"));
}

#[test]
fn a_folder_move_during_a_step_reaches_both_stops_and_files_not_yet_open() {
    let mut story = Story::new();
    story.fake.write("src/add.py", Some(TEXT));
    story.fake.write("src/other.py", Some(TEXT));
    story.say(Event::DirChanged { path: FOLDER.into() });
    story.fake.work(&mut story.screen);
    let stack = |line, caller| vec![frame(1, "add", Some(("src/add.py", line))), frame(2, "main", Some((caller, 4)))];
    story.stop("breakpoint");
    story.describe(stack(1, "a.py"), vec![variable("a", "1", 0)]);
    story.screen.press("f8");
    story.answer(Response::Done);
    story.screen.click("tree:src").press("shift-f6").type_text("lib").press("enter");
    // The fake moves one entry. Move the contents along with the folder.
    story.fake.write("src", Some(""));
    story.fake.take_messages();
    assert!(story.fake.do_file_work());
    story.fake.write("lib", None);
    story.fake.write("src/add.py", None);
    story.fake.write("src/other.py", None);
    story.fake.write("lib/add.py", Some(TEXT));
    story.fake.write("lib/other.py", Some(TEXT));
    story.fake.work(&mut story.screen);
    let file = Path::new("lib").join("add.py");
    assert!(story.sees(&format!("chosen function:add:{}:2", file.display())));

    story.stop("step");
    story.describe(stack(2, "src/other.py"), vec![variable("a", "2", 0)]);
    assert!(story.sees("changed:a=2") && story.sees(&format!("chosen function:add:{}:3", file.display())));
    assert_eq!(story.screen.paused_line(), Some(2));
    story.screen.click(&format!("function:main:{}:5", Path::new("lib").join("other.py").display()));
    story.fake.work(&mut story.screen);
    assert!(story.sees("front:other.py"));
    assert_eq!(story.screen.paused_line(), Some(4));
}

#[test]
fn breakpoints_keep_the_debuggers_name_across_renames() {
    let mut story = Story::stopped();
    story.screen.press("ctrl-f8").click("tree:a.py").press("shift-f6 c enter");
    story.fake.work(&mut story.screen);
    story.say(Event::Breakpoints { path: path("a.py"), lines: vec![Some(2)] });
    story.answer(Response::Done);
    assert_eq!(story.screen.breakpoints(), [2]);
    story.screen.click("tree:c.py").press("shift-f6 d enter");
    story.fake.work(&mut story.screen);
    story.say(Event::Breakpoints { path: path("a.py"), lines: vec![Some(1)] });
    assert_eq!(story.screen.breakpoints(), [1]);
    story.screen.press("escape ctrl-f8");
    assert_eq!(story.asked(), [DebugRequest::Breakpoints { path: path("a.py"), lines: vec![] }]);
    story.answer(Response::Done);

    story.fake.write("a.py", Some(TEXT));
    story.fake.work(&mut story.screen);
    story.screen.double_click("tree:a.py");
    story.fake.work(&mut story.screen);
    story.screen.press("ctrl-f8");
    assert!(story.asked().is_empty(), "this file did not start the program");
    assert_eq!(story.screen.paused_line(), None);
}
