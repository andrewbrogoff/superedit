//! Looking into a paused program: what an expression gives there, and the value of the name under the mouse or at the caret.

use super::{PANEL, Story, TEXT, frame, two_frames, variable};
use crate::buttons::hears;
use gpui::{Modifiers, point, px, size};
use protocol::{DebugRequest, Event, Failure, Response, Step};

const FIELD: &str = "Work out an expression:";

/// Types an expression into the field, which must have the keyboard, and has it worked out.
fn type_in(story: &mut Story, expression: &str) {
    story.screen.type_text(expression).press("enter");
}

fn in_field() -> Story {
    let mut story = Story::stopped();
    story.screen.press(PANEL).press("tab");
    story
}

fn evaluate(frame: i64, expression: &str) -> DebugRequest {
    DebugRequest::Evaluate { frame, expression: expression.into() }
}

fn value_of(frame: i64, names: &[&str]) -> DebugRequest {
    DebugRequest::Value { frame, names: names.iter().map(|name| name.to_string()).collect() }
}

fn one(name: &str, value: &str, reference: i64) -> Response {
    Response::Variables(vec![variable(name, value, reference)])
}

/// What a screen reader says about it without being asked.
fn is_said(story: &mut Story, text: &str) -> bool {
    hears(&mut story.screen, "Status").iter().any(|aria| aria["label"] == text)
}

#[test]
fn an_expression_is_worked_out_in_the_chosen_function_and_its_answer_can_be_opened() {
    let mut story = Story::stopped();
    story.screen.click("function:main:b.py:5");
    story.fake.work(&mut story.screen);
    story.describe_function(vec![variable("result", "3", 0)]);
    story.screen.press("tab");
    type_in(&mut story, "[result]");
    assert_eq!(story.asked(), [evaluate(11, "[result]")]);
    story.answer(one("[result]", "[3]", 8));
    assert!(story.sees("variable:[result]=[3]") && is_said(&mut story, "[result] = [3]"));
    let [answer, groups] =
        ["variable:[result]=[3]", "variable:Locals="].map(|name| story.screen.place(name).unwrap().y);
    assert!(answer < groups);

    // It may have changed something, so the variables are asked for again. What was there stays so long.
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 11 }]);
    assert!(story.sees("variable:result=3"));
    story.describe_function(vec![variable("result", "4", 0)]);
    assert!(story.sees("variable:result=4") && story.sees("variable:[result]=[3]"));

    story.screen.press("tab right");
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 8 }], "the answer is the chosen one");
    story.answer(one("0", "3", 0));
    assert!(story.sees("variable:0=3"));
    story.screen.press("shift-tab shift-tab shift-tab");
    story.screen.check_keyboard();
}

#[test]
fn an_error_is_said_as_the_debugger_says_it_until_the_next_answer() {
    let mut story = in_field();
    type_in(&mut story, "x");
    let reason = "NameError: name 'x' is not defined";
    story.fake.answer_debugging(Err(Failure::Failed(reason.into())), &mut story.screen);
    assert!(story.sees(&format!("expression says:{reason}")) && is_said(&mut story, reason));
    assert!(story.sees("variable:a=1"), "the variables are still there");
    story.describe_function(vec![variable("a", "1", 0)]);
    // The next one takes its place in the field.
    type_in(&mut story, "a");
    assert_eq!(story.asked(), [evaluate(10, "a")]);
    story.answer(one("a", "1", 0));
    assert!(story.sees("expression says:") && story.sees("variable:a=1"));
    story.describe_function(vec![]);
    type_in(&mut story, "slow()");
    story.screen.wait(500);
    assert!(is_said(&mut story, "Working it out…") && !is_said(&mut story, "a = 1"));
}

#[test]
fn up_and_down_bring_back_what_was_typed_before() {
    let mut story = in_field();
    story.screen.press("up enter").type_text("  ").press("enter").press("backspace backspace");
    assert_eq!(story.asked(), [], "there is nothing yet");
    for expression in ["a", "b", "a", "c"] {
        type_in(&mut story, expression);
        story.answer(one(expression, "1", 0));
        story.describe_function(vec![]);
    }
    // `a` was worked out twice, and is there once. What was not worked out stays the last one.
    story.screen.press("end").type_text("d");
    let steps = [
        ("up", "c"),
        ("up", "a"),
        ("up", "b"),
        ("up", "b"),
        ("down", "a"),
        ("down", "c"),
        ("down", "cd"),
        ("down", "cd"),
    ];
    for (key, text) in steps {
        story.screen.press(key);
        assert!(story.sees(&format!("{FIELD}{text}")), "{key} {text}");
    }
    story.screen.press("ctrl-a").type_text("new").press("up up up");
    assert_eq!(story.asked(), []);
    story.screen.press("enter");
    assert!(matches!(&story.asked()[..], [DebugRequest::Evaluate { .. }]));
}

/// An expression can take as long as it wants, and there is only one debugger.
#[test]
fn while_an_expression_is_worked_out_there_is_no_second_one() {
    let mut story = in_field();
    type_in(&mut story, "slow()");
    assert!(!story.sees("expression says:Working it out…"), "most answers come at once");
    story.screen.wait(500);
    assert!(story.sees("expression says:Working it out…") && is_said(&mut story, "Working it out…"));
    story.screen.press("enter enter");
    rest_on(&mut story, 1, 5);
    assert_eq!(story.asked(), [evaluate(10, "slow()")], "and the mouse does not hold up the next step either");
    story.screen.press("f8");
    assert_eq!(story.asked().last(), Some(&DebugRequest::Step { thread: 1, step: Step::Over }));
    story.answer(one("slow()", "1", 0));
    assert!(!story.sees("variable:slow()=1"), "the program has run on");
    story.answer(Response::Done);
    story.stop("step");
    story.describe(two_frames(), vec![]);
    story.screen.type_text("b").press("enter");
    assert_eq!(story.asked(), [evaluate(10, "b")], "the keyboard is still there");
}

#[test]
fn an_answer_is_not_shown_for_another_function_or_another_stop() {
    let mut story = in_field();
    type_in(&mut story, "a");
    story.screen.click("function:main:b.py:5");
    story.fake.work(&mut story.screen);
    story.screen.wait(500);
    assert!(!story.sees("expression says:Working it out…"));
    let news = "expression says:The last expression is still being worked out…";
    story.screen.press("tab enter");
    assert!(story.sees(news), "the first one holds up the second");
    story.answer(one("a", "17", 0));
    assert!(!story.sees("variable:a=17") && !story.sees(news));
    story.describe_function(vec![variable("result", "3", 0)]);
    assert!(!story.sees("variable:a=17") && story.sees("variable:result=3"));

    // One that is there goes with its function.
    story.screen.press("ctrl-a");
    type_in(&mut story, "b");
    story.answer(one("b", "18", 0));
    story.describe_function(vec![]);
    assert!(story.sees("variable:b=18"));
    story.screen.click("function:add:a.py:2");
    story.describe_function(vec![]);
    assert!(!story.sees("variable:b=18"));
    // The next program can be asked again, although this one has never answered.
    story.screen.press("tab ctrl-a");
    type_in(&mut story, "endless()");
    story.say(Event::DebugEnded { exit: Some(1) });
    story.fake.answer_debugging(Err(Failure::Failed("it has ended".into())), &mut story.screen);
    assert!(!story.sees("variables") && !story.sees("expression says:it has ended"));
}

/// After a step, the panel shows the function of before until all is known about the new one.
#[test]
fn nothing_is_worked_out_in_another_function_than_the_one_on_the_screen() {
    let mut story = in_field();
    story.screen.press("f8");
    story.answer(Response::Done);
    story.stop("step");
    story.answer(Response::Frames(vec![frame(20, "inner", Some(("a.py", 0)))]));
    type_in(&mut story, "x()");
    assert!(story.sees("chosen function:add:a.py:2"));
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 20 }]);
    story.describe_function(vec![]);
    story.screen.press("enter");
    assert_eq!(story.asked(), [evaluate(20, "x()")]);
}

#[test]
fn the_variables_stay_until_all_of_the_new_ones_are_there() {
    let mut story = in_field();
    type_in(&mut story, "b");
    story.answer(one("b", "2", 0));
    story.screen.click("variable:list=[1, 2]");
    assert_eq!(story.asked(), [DebugRequest::Scopes { frame: 10 }], "the number of the old list may be worthless");
    let groups = || Response::Variables(vec![variable("Locals", "", 100), variable("Globals", "", 101)]);
    let locals = |a| Response::Variables(vec![variable("a", a, 0), variable("list", "[1, 2]", 9)]);
    let is_as_before = |story: &mut Story| {
        ["variable:b=2", "variable:a=1", "variable:list=[1, 2]", "variable:Globals="]
            .iter()
            .all(|name| story.sees(name))
    };
    story.answer(groups());
    assert!(is_as_before(&mut story));
    story.answer(locals("1"));
    assert!(is_as_before(&mut story));
    assert_eq!(story.asked(), [DebugRequest::Variables { reference: 9 }]);
    story.answer(one("0", "1", 0));
    assert!(is_as_before(&mut story) && story.sees("variable:0=1"));

    // The next answer can come before the variables that belong to the last one.
    story.screen.press("shift-tab");
    for expression in ["b + 1", "b + 2"] {
        story.screen.press("ctrl-a");
        type_in(&mut story, expression);
        if expression == "b + 1" {
            story.answer(one(expression, "3", 0));
        }
    }
    story.answer(groups());
    assert_eq!(story.asked(), [evaluate(10, "b + 2"), DebugRequest::Variables { reference: 100 }]);
    story.answer(one("b + 2", "4", 0));
    assert!(story.sees("variable:a=1") && story.sees("variable:0=1"));
    story.answer(locals("old"));
    story.answer(groups());
    story.answer(locals("5"));
    story.answer(one("0", "1", 0));
    assert!(story.sees("variable:b + 2=4") && story.sees("variable:a=5") && story.sees("variable:0=1"));

    // But not if the program runs on meanwhile.
    story.screen.press("enter");
    story.answer(one("b + 2", "4", 0));
    story.screen.press("f8").wait(200);
    assert!(!story.sees("variable:a=5"));
}

/// The next expression can be a slow one, and then the variables of the last one wait behind it.
#[test]
fn what_is_said_about_an_expression_does_not_wait_for_the_variables() {
    let mut story = in_field();
    type_in(&mut story, "b");
    story.answer(one("b", "2", 0));
    type_in(&mut story, "slow()");
    story.answer(Response::Variables(vec![variable("Locals", "", 100)]));
    story.screen.wait(500);
    assert!(story.sees("expression says:Working it out…") && story.sees("variable:a=1"));
    story.screen.press("enter");
    assert!(story.sees("expression says:The last expression is still being worked out…"));
    story.fake.answer_debugging(Err(Failure::Failed("too slow".into())), &mut story.screen);
    assert!(story.sees("expression says:too slow") && !story.sees("variable:b=2") && story.sees("variable:a=1"));
}

#[test]
fn old_variables_go_if_there_are_no_new_ones() {
    let mut story = in_field();
    type_in(&mut story, "a = 99");
    story.answer(one("a = 99", "99", 0));
    assert!(story.sees("variable:a=1"));
    story.fake.answer_debugging(Err(Failure::Failed("not now".into())), &mut story.screen);
    assert!(!story.sees("variable:a=1") && story.sees("note:There are no variables to see: not now"));
}

#[test]
fn a_backend_that_ends_takes_the_question_along() {
    let mut story = in_field();
    type_in(&mut story, "endless()");
    story.fake.end(&mut story.screen);
    story.fake.bring_back(&mut story.screen);
    story.fake.work(&mut story.screen);
    story.screen.press("escape");
    story.start();
    story.stop("breakpoint");
    story.describe(two_frames(), vec![]);
    // The panel gives the keyboard to where it was last.
    story.screen.press(PANEL).press("ctrl-a");
    type_in(&mut story, "b");
    assert_eq!(story.asked(), [evaluate(10, "b")]);
}

#[test]
fn the_field_has_a_name_and_room_in_a_small_window() {
    let mut story = in_field();
    type_in(&mut story, "a");
    story.fake.answer_debugging(Err(Failure::Failed("no ".repeat(3000))), &mut story.screen);
    story.describe_function(vec![variable("a", "1", 0)]);
    story.screen.cx.simulate_resize(size(px(420.0), px(400.0)));
    for name in ["Work out an expression:a", "variable:a=1"] {
        let place = story.screen.cx.debug_bounds(name).unwrap();
        assert!(place.right() <= px(420.0) && place.size.width > px(100.0), "{name}: {place:?}");
    }
    assert!(story.screen.fields().iter().any(|[_, name, text]| name == "Work out an expression" && text == "a"));
}

/// The line numbers have one digit.
fn move_to(story: &mut Story, line: u32, column: u32) {
    let place = story.area.origin + point(px(7.8) * (column as f32 + 4.5), px(22.0) * (line as f32 + 0.5));
    story.screen.cx.simulate_mouse_move(place, None, Modifiers::none());
}

fn rest_on(story: &mut Story, line: u32, column: u32) {
    move_to(story, line, column);
    story.screen.wait(600);
}

#[test]
fn the_mouse_shows_the_value_above_the_documentation() {
    for is_value_first in [true, false] {
        let mut story = Story::stopped();
        rest_on(&mut story, 1, 12);
        assert_eq!(story.asked(), [value_of(10, &["a"])]);
        let Story { fake, screen, .. } = &mut story;
        let mut value = Some(one("a", "1", 0));
        let mut tell_value = |screen: &mut _| {
            if let Some(value) = value.take() {
                fake.answer_debugging(Ok(value), screen);
            }
        };
        if is_value_first {
            tell_value(screen);
            assert!(screen.sees("value:a = 1") && screen.documentation().is_none());
        }
        assert_eq!(fake.questions().len(), 1);
        fake.answer(Ok(Response::Documentation("a number".into())), screen);
        tell_value(screen);
        assert_eq!(screen.documentation().as_deref(), Some("a number"));
        let [value, documentation] = ["value:a = 1", "documentation"].map(|name| screen.cx.debug_bounds(name).unwrap());
        assert!(value.bottom() <= documentation.top());
        assert!(is_said(&mut story, "a = 1"));
    }
}

#[test]
fn the_key_shows_the_value_at_the_caret() {
    let mut story = Story::stopped();
    story.screen.press("home ctrl-q");
    assert_eq!(story.asked(), [value_of(10, &["total"])]);
    story.answer(one("total", "\u{1b}[31m3\u{7}", 0));
    assert!(story.sees("value:total =  [31m3 "), "no signs that change how the rest looks");
    // With the next step, that is the value of before.
    story.screen.press("f8");
    assert!(!story.sees("popup"));
}

#[test]
fn a_long_value_leaves_room_for_the_documentation() {
    let mut story = Story::stopped();
    story.screen.press("home ctrl-q");
    story.answer(one("total", &"long\n".repeat(100_000), 0));
    story.fake.answer(Ok(Response::Documentation("a number".into())), &mut story.screen);
    let value = format!("value:total = {}…", "long\n".repeat(400));
    let value = story.screen.cx.debug_bounds(value.leak()).unwrap();
    let documentation = story.screen.cx.debug_bounds("documentation").unwrap();
    assert!(value.size.height < px(200.0) && value.bottom() <= documentation.top());
}

/// Not every name has a value, and the mouse often rests somewhere by chance.
#[test]
fn no_value_is_no_error_and_a_late_one_opens_nothing() {
    let mut story = Story::stopped();
    rest_on(&mut story, 1, 5);
    story.fake.answer_debugging(Err(Failure::Failed("no such name".into())), &mut story.screen);
    assert!(!story.sees("popup") && !story.sees("button:Dismiss"));
    for by_mouse in [true, false] {
        if by_mouse {
            rest_on(&mut story, 1, 12);
            move_to(&mut story, 3, 30);
        } else {
            story.screen.press("home ctrl-q right");
        }
        story.answer(one("a", "1", 0));
        assert!(!story.sees("popup"), "{by_mouse}");
    }
    // The function of the value is not the chosen one any more.
    story.screen.press("home ctrl-q").click("function:main:b.py:5");
    story.answer(one("total", "1", 0));
    assert!(!story.sees("popup"));
}

/// The debugger does one thing after the other.
#[test]
fn the_name_that_is_wanted_last_is_looked_up_when_the_debugger_is_free() {
    let mut story = Story::stopped();
    rest_on(&mut story, 1, 12);
    rest_on(&mut story, 1, 16);
    story.screen.press("home ctrl-q");
    assert_eq!(story.asked(), [value_of(10, &["a"])]);
    story.answer(one("a", "1", 0));
    assert_eq!(story.asked(), [value_of(10, &["total"])]);
    story.answer(one("total", "3", 0));
    assert!(story.sees("value:total = 3"));

    for is_still_there in [true, false] {
        let mut story = in_field();
        type_in(&mut story, "b");
        rest_on(&mut story, 1, 12);
        if !is_still_there {
            move_to(&mut story, 3, 30);
        }
        story.answer(one("b", "2", 0));
        assert_eq!(story.asked().contains(&value_of(10, &["a"])), is_still_there);
    }
}

#[test]
fn escape_also_ends_the_wait_for_a_value() {
    let mut story = Story::stopped();
    rest_on(&mut story, 1, 12);
    rest_on(&mut story, 1, 16);
    for _ in story.fake.questions() {
        story.fake.answer(Ok(Response::Documentation("a number".into())), &mut story.screen);
    }
    assert!(story.sees("popup"));
    story.screen.press("escape");
    story.answer(one("a", "1", 0));
    assert!(story.asked().is_empty() && !story.sees("popup"));
}

/// Pauses at a line of a file, and says what is asked about the name behind `|` there.
fn asked_at(name: &str, marked: &str, line: u32) -> Option<Vec<String>> {
    let at = marked.find('|').unwrap();
    let text = marked.replace('|', "");
    let mut story = Story::with_files(&[("a.py", TEXT), (name, &text)], &[&format!("tree:{name}"), "tree:a.py"]);
    story.stop("breakpoint");
    story.describe(vec![frame(1, "inner", Some((name, line)))], vec![]);
    let before = &text[..at];
    let column = before.rsplit('\n').next().unwrap().len();
    let keys = "down ".repeat(before.matches('\n').count()) + &"right ".repeat(column);
    story.screen.press(format!("ctrl-home {keys}ctrl-q").trim());
    match &story.asked()[..] {
        [] => None,
        [DebugRequest::Value { frame: 1, names }] => Some(names.clone()),
        asked => panic!("{asked:?}"),
    }
}

/// `line` is the one at which the program is paused.
#[track_caller]
fn names(name: &str, marked: &str, line: u32, expected: Option<&str>) {
    let asked = asked_at(name, marked, line).map(|names| names.join(" "));
    assert_eq!(asked.as_deref(), expected, "{marked}");
}

#[test]
fn in_python_only_names_of_the_paused_function_are_asked_for() {
    for (code, expected) in [
        ("x = |self.items", Some("self")),
        ("x = self.|items", Some("self items")),
        ("x = self.items.|more.last", Some("self items more")),
        ("|x = 1", Some("x")),
        ("x = |run(1)", Some("run")),
        ("x = run(|size)", Some("size")),
        ("x = run(size=|size)", Some("size")),
        ("x = run(|size=1)", None),
        ("x = run(1).|items", None),
        ("x = self[0].|items", None),
        ("x = [self].|items", None),
        ("x = 'self |items'", None),
        ("x = f'self |items'", None),
        ("x = f'{|self}'", Some("self")),
        ("x = 1 # |self", None),
        ("x = |1", None),
        ("if |x: x()", Some("x")),
        ("import os.|path", None),
        ("x = (self # |note\n    .items)", None),
        ("lambda: |x", None),
    ] {
        names("x.py", &format!("def f(self):\n    {code}\n    y = 1\n"), 2, expected);
    }
    names("x.py", "x = 1\ndef f(y):\n    |x = y\n", 0, None);
    names("x.py", "def g(x):\n    |x\ndef f(y):\n    y\n", 3, None);
    names("x.py", "|x = 1\ny = 2\n", 1, Some("x"));
    // The line that makes a function is not inside of it.
    for sign in ["def", "async def"] {
        names("x.py", &format!("y = 1\n{sign} f(x):\n    |x\n"), 1, None);
        names("x.py", &format!("|y = 1\n{sign} f(x):\n    x\n"), 1, Some("y"));
    }
    names("x.py", "async def f(x):\n    async for y in |x:\n        y\n", 1, Some("x"));
}

#[test]
fn in_other_languages_too() {
    for (name, marked, expected) in [
        ("x.js", "function f(a) {\n  a.b.|c;\n}\n", Some("a b c")),
        ("x.js", "function f(a) {\n  this.|c = 1;\n}\n", Some("this c")),
        ("x.js", "function f(a) {\n  a().|c;\n}\n", None),
        ("x.js", "function f(a) {\n  a[0].|c;\n}\n", None),
        ("x.js", "function f(a) {\n  `${a} |c`;\n}\n", None),
        ("x.js", "function f(a) {\n  ({|c: 1});\n}\n", None),
        ("x.js", "function f(a) {\n  a /* |b */ .c;\n}\n", None),
        ("x.js", "function f(a) {\n  a /* b */ .|c;\n}\n", Some("a c")),
        ("x.js", "const f = (a) => {\n  |a;\n}\n", Some("a")),
        ("x.ts", "function f(a: string) {\n  a.|c;\n}\n", Some("a c")),
        ("x.rs", "fn f(a: A) {\n  a.|c;\n}\n", Some("a c")),
        ("x.rs", "fn f(&self) {\n  self.c.|0;\n}\n", Some("self c 0")),
        ("x.rs", "fn f(a: A) {\n  a.|c();\n}\n", Some("a c")),
        ("x.rs", "fn f(a: A) {\n  a.c().|d;\n}\n", None),
        ("x.rs", "fn f(a: A) {\n  println!(\"{}\", a.|c);\n}\n", None),
        ("x.rs", "fn f(a: A) {\n  println!(\"{}\", a. /* b */ |c);\n}\n", None),
        ("x.rs", "fn f(a: A) {\n  println!(\"{}\", |a.c);\n}\n", Some("a")),
        ("x.rs", "fn f(a: A) {\n  println!(\"{c}\", |c = a.c);\n}\n", None),
        ("x.rs", "fn f(a: A) {\n  vec![Shop { |c: 1 }];\n}\n", None),
        ("x.rs", "fn f(a: A) {\n  io::|stdin();\n}\n", None),
        ("x.cpp", "int f() {\n  N::|c;\n}\n", None),
        ("x.c", "int f(struct a *a) {\n  a->|c;\n}\n", Some("a c")),
        ("x.cpp", "int A::f() {\n  this->|c;\n}\n", Some("this c")),
        ("x.zig", "fn f(a: A) void {\n  a.|c;\n}\n", Some("a c")),
    ] {
        names(name, marked, 1, expected);
    }
}

#[test]
fn a_text_that_was_changed_since_the_start_has_other_names() {
    let mut story = Story::stopped();
    story.screen.type_text("#").press("ctrl-z").press("home ctrl-q");
    assert_eq!(story.asked().last(), Some(&value_of(10, &["total"])), "it is the same text again");
    story.answer(Response::Done); // The breakpoints, which are at their lines again.
    story.answer(one("total", "1", 0));
    story.screen.type_text("x").press("home ctrl-q");
    assert_eq!(story.asked(), []);
}

#[test]
fn a_program_that_runs_is_not_asked() {
    let mut story = Story::new();
    rest_on(&mut story, 1, 5);
    assert_eq!((story.asked().len(), story.fake.questions().len()), (0, 1));
    assert_eq!(story.screen.text(), TEXT);
    let mut story = Story::stopped();
    story.screen.press("f9");
    rest_on(&mut story, 1, 5);
    assert_eq!(story.asked().len(), 1, "only to go on");
}
