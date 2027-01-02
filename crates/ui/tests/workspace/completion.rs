//! The list of suggestions: when it appears, what it shows, and what choosing from it does to the text.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{EntityInputHandler, Modifiers, ScrollDelta, ScrollEvent, point, px, size};
use proptest::prelude::*;
use protocol::{Completion, Event, Failure, LanguageAsk, Response, TextEdit, ToolState};
use text::{Buffer, MAX_BYTES, Point};

/// Opens a window with one file in front, and puts the caret at its end.
fn open(text: &str) -> (Fake, Screen) {
    open_file("a.py", text)
}

fn open_file(name: &str, text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[(name, text)]);
    let mut screen = fake.open(&empty_folder("completion"));
    screen.double_click(&format!("tree:{name}"));
    fake.work(&mut screen);
    screen.press("ctrl-end");
    (fake, screen)
}

fn edit(line: u32, columns: (u32, u32), insert: &str) -> TextEdit {
    let place = |utf16| Point { line, utf16 };
    TextEdit { start: place(columns.0), end: place(columns.1), insert: insert.into() }
}

/// A suggestion that writes its label over these columns.
fn suggestion(line: u32, columns: (u32, u32), label: &str) -> Completion {
    Completion { label: label.into(), detail: None, edits: vec![edit(line, columns, label)] }
}

/// Suggestions that write their labels over these columns of the first line.
fn suggest(columns: (u32, u32), labels: &[&str]) -> Result<Response, Failure> {
    Ok(Response::Completions(labels.iter().map(|label| suggestion(0, columns, label)).collect()))
}

/// Whether the list has these lines, and no others beside the ones that are listed here. The first is the chosen one.
#[track_caller]
fn lists(screen: &mut Screen, labels: &[&str]) {
    for (index, label) in labels.iter().enumerate() {
        let name = if index == 0 { "chosen" } else { "choice" };
        assert!(screen.sees(&format!("{name}:{label}:")), "{label} is not there as {name}");
    }
    assert_eq!(screen.sees("popup"), !labels.is_empty());
}

#[test]
fn a_name_is_completed_while_it_is_typed() {
    let (fake, mut screen) = open("");
    screen.type_text("p");
    let (at, ask) = fake.questions().remove(0);
    assert_eq!((at.path, at.point, ask), (path("a.py"), Point { line: 0, utf16: 1 }, LanguageAsk::Complete));
    let texts = fake.state().received.clone();
    let text_of = |message: &protocol::ToBackend| match message {
        protocol::ToBackend::Sync(snapshot) if snapshot.version == at.version => Some(snapshot.text.clone()),
        _ => None,
    };
    assert_eq!(texts.iter().find_map(text_of).as_deref(), Some("p"), "the backend must know the text first");

    fake.answer(suggest((0, 1), &["print", "pass", "Path"]), &mut screen);
    lists(&mut screen, &["print", "pass", "Path"]);
    screen.press("down enter").shows("pass");
    lists(&mut screen, &[]);
    screen.type_text("1").shows("pass1").press("ctrl-z").shows("pass").press("ctrl-z").shows("p");
}

#[test]
fn it_appears_where_a_name_is_written_and_nowhere_else() {
    let cases = [
        ("", "x", true),
        ("", "_", true),
        ("x = é", "a", true),
        ("name", ".", true),
        ("f()", ".", true),
        ("Vec:", ":", true),
        ("pointer-", ">", true),
        ("x1", ".", true),
        ("", " ", false),
        ("1", ".", false),
        ("0.", ".", false),
        ("", "7", false),
        ("0x", "f", false),
        ("a", ":", false),
        ("a", ">", false),
        ("a.b", "\n", false),
    ];
    for (text, typed, is_asked) in cases {
        let (fake, mut screen) = open(text);
        if typed == "\n" {
            screen.press("enter");
        } else {
            screen.type_text(typed);
        }
        assert_eq!(!fake.questions().is_empty(), is_asked, "{typed:?} after {text:?}");
    }
    // Nobody can complete plain text, data or a shell script.
    for name in ["notes.txt", "notes.md", "a.json", "a.toml", "a.yaml", "a.sh"] {
        let (fake, mut screen) = open_file(name, "");
        screen.type_text("x");
        assert!(fake.questions().is_empty(), "{name}");
    }
}

#[test]
fn moving_deleting_and_pasting_do_not_ask() {
    let (fake, mut screen) = open("name = other");
    screen.press("left right backspace shift-home ctrl-c ctrl-v ctrl-z");
    assert!(fake.questions().is_empty());
}

/// A key that deletes counts as typing, also where there is nothing to delete.
#[test]
fn a_key_that_changes_nothing_closes_the_list() {
    let (fake, mut screen) = open("");
    screen.press("ctrl-space");
    fake.answer(suggest((0, 0), &["print"]), &mut screen);
    lists(&mut screen, &["print"]);
    screen.press("backspace").shows("");
    lists(&mut screen, &[]);
}

#[test]
fn typing_on_filters_the_list_and_asks_for_a_new_one() {
    let (fake, mut screen) = open("");
    screen.type_text("p");
    fake.answer(suggest((0, 1), &["Path", "print", "•printer", "parent_int"]), &mut screen);
    screen.type_text("r");
    // Those that only have the letters come last.
    lists(&mut screen, &["print", "•printer", "parent_int"]);
    assert!(!screen.sees("choice:Path:"));
    screen.type_text("int");
    lists(&mut screen, &["print", "•printer", "parent_int"]);
    screen.press("backspace backspace backspace");
    lists(&mut screen, &["print", "•printer", "parent_int"]);
    // The question about "pr" is answered late, when the text is another one again. So it is asked once more.
    screen.type_text("i");
    fake.answer(suggest((0, 2), &["wrong"]), &mut screen);
    lists(&mut screen, &["print", "•printer", "parent_int"]);
    let questions = fake.questions();
    assert_eq!((questions.len(), questions[0].0.point.utf16), (1, 3), "only the newest text matters");
    fake.answer(suggest((0, 3), &["prison", "print"]), &mut screen);
    lists(&mut screen, &["prison", "print"]);
    screen.type_text("x");
    lists(&mut screen, &[]);
}

/// An accent on a Mac, or a name in another script.
#[test]
fn an_input_method_can_write_a_part_of_a_name() {
    let (fake, mut screen) = open("caf");
    let editor = screen.cx.update(|_, cx| screen.workspace.read(cx).editor().cloned()).unwrap();
    screen.cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.replace_and_mark_text_in_range(None, "´", None, window, cx);
            editor.replace_text_in_range(None, "é", window, cx);
        });
    });
    screen.cx.run_until_parked();
    screen.shows("café");
    fake.answer(suggest((0, 4), &["café_open"]), &mut screen);
    lists(&mut screen, &["café_open"]);
}

#[test]
fn what_was_typed_since_the_answer_is_replaced_too() {
    let (fake, mut screen) = open("x = 1\ny = a.\nz");
    screen.press("up end").type_text("b");
    let import = edit(0, (0, 0), "import q\n");
    let edits = vec![import, edit(1, (6, 7), "bottom")];
    let bottom = Completion { label: "bottom".into(), detail: Some("int".into()), edits };
    fake.answer(Ok(Response::Completions(vec![bottom])), &mut screen);
    assert!(screen.sees("chosen:bottom:int"));
    screen.type_text("ot").press("tab").shows("import q\nx = 1\ny = a.bottom\nz");
    screen.press("ctrl-z").shows("x = 1\ny = a.bot\nz");
}

/// Choosing would change nothing, so the key does what it does without a list.
#[test]
fn enter_starts_a_new_line_after_a_whole_name() {
    let (fake, mut screen) = open("");
    screen.type_text("pass");
    fake.answer(suggest((0, 4), &["passed", "pass"]), &mut screen);
    lists(&mut screen, &["pass", "passed"]);
    screen.press("enter").shows("pass\n");
}

#[test]
fn the_keyboard_and_the_mouse_choose() {
    let (fake, mut screen) = open("");
    let many: Vec<_> = (0..30).map(|number| format!("name{number:02}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    screen.type_text("n");
    fake.answer(suggest((0, 1), &many), &mut screen);
    screen.press("up");
    assert!(screen.sees("chosen:name00:") && !screen.sees("choice:name20:"));
    screen.press(&["down"; 20].join(" "));
    assert!(screen.sees("chosen:name20:") && !screen.sees("choice:name00:"));
    screen.press(&["down"; 20].join(" "));
    assert!(screen.sees("chosen:name29:"));
    screen.click("choice:name25:").shows("name25").type_text("!").shows("name25!");

    screen.press("ctrl-space");
    fake.answer(suggest((0, 7), &["one"]), &mut screen);
    lists(&mut screen, &["one"]);
    screen.press("escape");
    lists(&mut screen, &[]);
    screen.press("enter").shows("name25!\n");
}

/// The same line stays chosen when the list for the next letter comes.
#[test]
fn a_new_list_keeps_the_choice() {
    let (fake, mut screen) = open("");
    screen.type_text("na");
    fake.answer(suggest((0, 2), &["name", "nap", "nation"]), &mut screen);
    screen.press("ctrl-space down");
    fake.answer(suggest((0, 2), &["nation", "name", "nap"]), &mut screen);
    assert!(screen.sees("chosen:nap:"));
    screen.press("ctrl-space");
    fake.answer(suggest((0, 2), &["nation", "name"]), &mut screen);
    assert!(screen.sees("chosen:nation:"));
}

#[test]
fn an_answer_about_an_older_text_or_another_place_shows_nothing() {
    for gone_on in ["left", "enter", "ctrl-z", "alt-1", "alt-insert"] {
        let (fake, mut screen) = open("some");
        screen.type_text("x").press(gone_on);
        fake.answer(suggest((0, 5), &["somex"]), &mut screen);
        lists(&mut screen, &[]);
        assert!(fake.questions().is_empty(), "{gone_on}");
    }
}

/// The caret is where it was, but the user has done something else. After Escape, Enter must start a new line.
#[test]
fn whoever_did_something_else_gets_no_list() {
    for (gone_on, text) in [("escape", "x\n"), ("right left", "x\n"), ("ctrl-a", "\n"), ("shift-f6 escape", "x\n")] {
        let (fake, mut screen) = open("");
        screen.type_text("x").press("left").press("ctrl-space").press(gone_on);
        fake.answer(suggest((0, 1), &["xylophone"]), &mut screen);
        while !fake.questions().is_empty() {
            fake.answer(suggest((0, 1), &["xylophone"]), &mut screen);
        }
        lists(&mut screen, &[]);
        screen.press("end").press(if gone_on == "ctrl-a" { "ctrl-a enter" } else { "enter" }).shows(text);
    }
    let (fake, mut screen) = open("");
    screen.type_text("x");
    let place = screen.place("tab:a.py").unwrap();
    screen.cx.simulate_click(place, Modifiers::none());
    fake.answer(suggest((0, 1), &["xylophone"]), &mut screen);
    lists(&mut screen, &[]);
}

/// Enter would otherwise put the suggestion there, and not replace what is selected.
#[test]
fn selecting_everything_closes_the_list() {
    let (fake, mut screen) = open("");
    screen.type_text("x");
    fake.answer(suggest((0, 1), &["xylophone"]), &mut screen);
    lists(&mut screen, &["xylophone"]);
    screen.press("ctrl-a enter").shows("\n");
}

/// While the list is open, a step in it is not the end of the wait for a better one.
#[test]
fn a_better_list_comes_also_after_a_step_in_the_last_one() {
    let (fake, mut screen) = open("");
    screen.type_text("p");
    fake.answer(suggest((0, 1), &["print", "property"]), &mut screen);
    screen.type_text("r").press("down");
    fake.answer(suggest((0, 2), &["prefix", "property", "print"]), &mut screen);
    assert!(screen.sees("choice:prefix:") && screen.sees("chosen:property:"));
}

/// The answer for "pri" lacks what fits only "pr".
#[test]
fn deleting_a_letter_asks_again() {
    let (fake, mut screen) = open("");
    screen.type_text("pri");
    fake.answer(suggest((0, 3), &["print"]), &mut screen);
    lists(&mut screen, &["print"]);
    assert!(fake.questions().is_empty());
    screen.press("backspace");
    let questions = fake.questions();
    assert_eq!((questions.len(), questions[0].0.point.utf16), (1, 2));
}

#[test]
fn a_late_list_does_not_take_the_place_of_the_box_for_a_new_name() {
    let (fake, mut screen) = open("");
    screen.type_text("pr").press("shift-f6");
    assert!(screen.sees("new name"));
    fake.answer(suggest((0, 2), &["print"]), &mut screen);
    assert!(screen.sees("new name") && !screen.sees("chosen:print:"));
}

/// Another language has another server, and that one is quick.
#[test]
fn a_silent_server_does_not_stop_the_others() {
    let fake = Fake::with_files(&[("a.py", ""), ("b.rs", "")]);
    let mut screen = fake.open(&empty_folder("completion"));
    for name in ["tree:b.rs", "tree:a.py"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.type_text("x").press("ctrl-tab").type_text("p");
    let asked: Vec<_> = fake.questions().into_iter().map(|(at, _)| at.path).collect();
    assert_eq!(asked, [path("a.py"), path("b.rs")]);
    // The same file is still asked about once at a time.
    screen.press("ctrl-tab").type_text("y");
    assert_eq!(fake.questions().len(), 2);
    fake.answer(suggest((0, 1), &["wrong"]), &mut screen);
    let questions = fake.questions();
    assert_eq!((questions.len(), &questions[1].0.path, questions[1].0.point.utf16), (2, &path("a.py"), 2));
}

/// The letters typed since the question belong to one caret only.
#[test]
fn the_list_closes_when_several_carets_type() {
    let (fake, mut screen) = open("pri\npri");
    screen.press("ctrl ctrl-up ctrl-space");
    let columns = |line| Ok(Response::Completions(vec![suggestion(line, (0, 3), "print")]));
    let line = fake.questions()[0].0.point.line;
    fake.answer(columns(line), &mut screen);
    lists(&mut screen, &["print"]);
    screen.press("backspace");
    lists(&mut screen, &[]);
    screen.press("enter").shows("pr\n\npr\n");
}

/// A bracket or a quote ends the name, also where the caret only steps over it.
#[test]
fn a_bracket_or_a_quote_closes_the_list() {
    for (before, typed, after) in [("", "(", "x()"), ("", "\"", "x\""), ("(", ")", "(x)"), ("[", "]", "[x]")] {
        let (fake, mut screen) = open("");
        screen.type_text(before).type_text("x");
        let column = before.len() as u32;
        fake.answer(suggest((column, column + 1), &["xylophone"]), &mut screen);
        lists(&mut screen, &["xylophone"]);
        screen.press("ctrl-space").type_text(typed);
        lists(&mut screen, &[]);
        fake.answer(suggest((column, column + 1), &["xylophone"]), &mut screen);
        lists(&mut screen, &[]);
        assert!(fake.questions().is_empty());
        screen.shows(after);
    }
}

/// What the editor closed by itself stays closed, and is stepped over as always.
#[test]
fn a_suggestion_is_chosen_between_closed_signs() {
    for key in ["enter", "tab"] {
        let (fake, mut screen) = open("");
        screen.type_text("(p").shows("(p)");
        fake.answer(suggest((1, 2), &["print"]), &mut screen);
        screen.press(key).shows("(print)").type_text("();").shows("(print();)").press("backspace");
        screen.type_text(");").shows("(print());");
    }
}

/// The server knows what is behind the caret, and says how much of it the suggestion replaces.
#[test]
fn a_suggestion_can_bring_brackets_or_replace_those_that_are_there() {
    for (behind, columns, label, after) in [
        ("", (0, 1), "print()", "print();"),
        ("()", (0, 1), "print", "print;()"),
        ("()", (0, 3), "print()", "print();"),
    ] {
        let (fake, mut screen) = open(behind);
        screen.press("home").type_text("p");
        fake.answer(suggest(columns, &[label]), &mut screen);
        lists(&mut screen, &[label]);
        screen.type_text("r").press("enter").type_text(";").shows(after);
    }
}

/// Then Enter does what it does between two brackets.
#[test]
fn enter_after_a_whole_name_goes_a_level_deeper_where_the_code_does() {
    let (fake, mut screen) = open("if x:");
    screen.press("ctrl-space");
    fake.answer(suggest((0, 5), &["if x:"]), &mut screen);
    lists(&mut screen, &["if x:"]);
    screen.press("enter").shows("if x:\n    ");
}

/// Two edits of one suggestion want to replace the same text.
#[test]
fn a_suggestion_that_contradicts_itself_is_not_shown() {
    let (fake, mut screen) = open("ab");
    screen.press("ctrl-space");
    let wrong = |first, second| {
        let edits = vec![edit(0, first, "x"), edit(0, second, "about")];
        Completion { label: "abstract".into(), detail: None, edits }
    };
    let beside =
        Completion { edits: vec![edit(0, (0, 0), "x "), edit(0, (0, 2), "about")], ..suggestion(0, (0, 2), "about") };
    let found = vec![wrong((0, 1), (0, 2)), wrong((1, 2), (0, 2)), beside];
    fake.answer(Ok(Response::Completions(found)), &mut screen);
    lists(&mut screen, &["about"]);
    assert!(!screen.sees("choice:abstract:"));
    screen.press("enter").shows("x about");
}

/// The list changed after the last drawing, so the click is meant for a line that is not there any more.
#[test]
fn a_click_on_a_line_that_is_gone_does_nothing() {
    for (found, clicked, left) in [
        (["print", "pass", "pull"], "pass", &["print"][..]),
        (["pass", "print", "private"], "print", &["print", "private"]),
    ] {
        let (fake, mut screen) = open("");
        screen.type_text("p");
        fake.answer(suggest((0, 1), &found), &mut screen);
        screen.press_and_click("r", &format!("choice:{clicked}:"));
        screen.shows("pr");
        lists(&mut screen, left);
    }
}

/// The list changes while the button is down, and another line is under the mouse.
#[test]
fn a_click_that_began_on_another_line_does_nothing() {
    let (fake, mut screen) = open("");
    screen.type_text("p");
    fake.answer(suggest((0, 1), &["pass", "print", "private"]), &mut screen);
    let editor = screen.cx.update(|_, cx| screen.workspace.read(cx).editor().cloned()).unwrap();
    // As dictation does it. A key would end the click.
    let write = |screen: &mut Screen, text| {
        screen.cx.update(|window, cx| {
            editor.update(cx, |editor, cx| editor.replace_text_in_range(None, text, window, cx));
        });
        lists(screen, &["print", "private"]);
    };
    screen.click_during("chosen:pass:", |screen| write(screen, "r"));
    lists(screen.shows("pr"), &["print", "private"]);
    screen.click_during("choice:private:", |screen| write(screen, "i"));
    screen.shows("private");
}

/// A new answer comes while the button is down. Its line looks the same, but adds another import.
#[test]
fn a_click_that_began_on_another_import_does_nothing() {
    let (fake, mut screen) = open("\n");
    let import = |module: &str| {
        let edits = vec![edit(0, (0, 0), &format!("from {module} import Path\n")), edit(1, (0, 1), "Path")];
        Ok(Response::Completions(vec![Completion { label: "Path".into(), detail: None, edits }]))
    };
    screen.press("ctrl-end").type_text("P");
    fake.answer(import("pathlib"), &mut screen);
    for (module, text) in [("path", "\nP"), ("path", "from path import Path\n\nPath")] {
        screen.press("ctrl-space");
        screen.click_during("chosen:Path:", |screen| fake.answer(import(module), screen));
        screen.shows(text);
    }
}

/// Tab and Enter choose from the list. This key has a job of its own.
#[test]
fn shift_enter_starts_a_line_below_also_while_the_list_is_open() {
    let (fake, mut screen) = open("");
    screen.type_text("p");
    fake.answer(suggest((0, 1), &["print"]), &mut screen);
    lists(&mut screen, &["print"]);
    screen.press("shift-enter").shows("p\n");
    lists(&mut screen, &[]);
}

#[test]
fn the_list_is_as_wide_as_its_longest_line_up_to_a_limit() {
    let width = |label: &str, detail: &str| {
        let (fake, mut screen) = open("");
        screen.press("ctrl-space");
        let long = Completion { detail: Some(detail.into()), ..suggestion(0, (0, 0), label) };
        let found = vec![suggestion(0, (0, 0), "short"), long];
        fake.answer(Ok(Response::Completions(found)), &mut screen);
        f32::from(screen.cx.debug_bounds("popup").unwrap().size.width)
    };
    let narrow = width("a_name", "int");
    assert!((90.0..150.0).contains(&narrow), "{narrow}");
    let wider = width("a_much_longer_name", "a function");
    assert!((wider - narrow - 19.0 * 7.8).abs() < 2.0, "{wider}");
    assert_eq!(width(&"long".repeat(50), ""), 460.0);
}

#[test]
fn the_list_closes_when_the_user_or_the_text_goes_on() {
    for gone_on in ["left", "ctrl-z", "alt-1", "alt-insert", "backspace", "shift-left", "delete"] {
        let (fake, mut screen) = open("some  ");
        screen.press("left").type_text("x");
        fake.answer(suggest((5, 6), &["xylophone"]), &mut screen);
        lists(&mut screen, &["xylophone"]);
        screen.press(gone_on);
        lists(&mut screen, &[]);
    }
    // Another program writes the file, so the edits of the suggestions belong to other places.
    let (fake, mut screen) = open("a\nb");
    screen.press("ctrl-space");
    fake.answer(Ok(Response::Completions(vec![suggestion(1, (0, 1), "bee")])), &mut screen);
    lists(&mut screen, &["bee"]);
    fake.write("a.py", Some("new\na\nb"));
    fake.work(&mut screen);
    screen.shows("new\na\nb").type_text("e");
    lists(&mut screen, &[]);
}

/// Simulated keys do not say that Ctrl stays down, or Option on a Mac. A real keyboard does.
fn hold_caret_key(screen: &mut Screen) {
    let held = if cfg!(target_os = "macos") { Modifiers::alt() } else { Modifiers::control() };
    screen.cx.simulate_modifiers_change(held);
}

#[test]
fn every_caret_with_the_same_name_gets_the_choice() {
    let (fake, mut screen) = open("pr\nxpr\nab\npr");
    // Four carets, each at the end of its line.
    hold_caret_key(&mut screen);
    screen.press("ctrl ctrl-up ctrl-up ctrl-up").type_text("i");
    screen.shows("pri\nxpir\nabi\npri");
    fake.answer(Ok(Response::Completions(vec![])), &mut screen);
    screen.press("ctrl-space");
    let import = edit(0, (0, 0), "import q\n");
    let print = Completion { edits: vec![import, edit(0, (0, 3), "print()")], ..suggestion(0, (0, 3), "print") };
    fake.answer(Ok(Response::Completions(vec![print])), &mut screen);
    screen.press("enter").shows("import q\nprint()\nxpir\nabi\nprint()");
    screen.type_text("!").shows("import q\nprint()!\nxpi!r\nabi!\nprint()!");
    screen.press("ctrl-z ctrl-z").shows("pri\nxpir\nabi\npri");
}

/// The question is about the last caret here, and the name goes on behind the carets.
#[test]
fn the_choice_replaces_the_whole_name_at_every_caret() {
    let (fake, mut screen) = open("a prxx\nb prxx");
    screen.press("ctrl-home right right right right ctrl ctrl-down").type_text("i").shows("a prixx\nb prixx");
    let (at, _) = fake.questions().remove(0);
    assert_eq!(at.point, Point { line: 1, utf16: 5 });
    fake.answer(Ok(Response::Completions(vec![suggestion(1, (2, 7), "print")])), &mut screen);
    screen.press("enter").type_text("!").shows("a print!\nb print!");
}

/// Two of the names only look like the first one.
#[test]
fn another_name_is_left_alone() {
    let (fake, mut screen) = open(" pri\nxpri\n prix");
    hold_caret_key(&mut screen);
    screen.press("left ctrl ctrl-up ctrl-up ctrl-space");
    assert_eq!(fake.questions()[0].0.point, Point { line: 0, utf16: 4 });
    fake.answer(suggest((1, 4), &["print"]), &mut screen);
    screen.press("enter").shows(" print\nxpri\n prix");
    // Here the edit itself has nothing of the name in it.
    for (text, keys, at, insert, after) in [
        ("pri\nxyz", "", 3, "nt", "print\nxyz"),
        ("prx\npry", "left", 2, "int", "printx\npry"),
        ("pri\npri", "", 3, "nt", "print\nprint"),
    ] {
        let (fake, mut screen) = open(text);
        if !keys.is_empty() {
            screen.press(keys);
        }
        screen.press("ctrl ctrl-up ctrl-space");
        let rest = Completion { edits: vec![edit(0, (at, at), insert)], ..suggestion(0, (0, 0), "print") };
        fake.answer(Ok(Response::Completions(vec![rest])), &mut screen);
        screen.press("enter").shows(after);
    }
}

#[test]
fn an_import_can_be_added_to_an_empty_file() {
    let (fake, mut screen) = open("");
    screen.press("ctrl-space");
    let edits = vec![edit(0, (0, 0), "from os import path\n"), edit(0, (0, 0), "path")];
    fake.answer(Ok(Response::Completions(vec![Completion { edits, ..suggestion(0, (0, 0), "path") }])), &mut screen);
    screen.press("enter").shows("from os import path\npath").type_text(".").shows("from os import path\npath.");
}

/// The caret is elsewhere already, so the edits of the list would change the wrong text.
#[test]
fn a_click_after_the_caret_has_moved_changes_nothing() {
    for key in ["ctrl-end", "home"] {
        let (fake, mut screen) = open("x = pri\nmore()");
        screen.press("up end ctrl-space");
        fake.answer(suggest((4, 7), &["print"]), &mut screen);
        lists(&mut screen, &["print"]);
        screen.press_and_click(key, "chosen:print:");
        screen.shows("x = pri\nmore()");
        lists(&mut screen, &[]);
    }
}

#[test]
fn undo_puts_the_caret_back_into_the_name() {
    let (fake, mut screen) = open("pxx");
    screen.press("home right").type_text("r");
    fake.answer(suggest((0, 4), &["print"]), &mut screen);
    screen.press("enter").shows("print");
    screen.press("ctrl-z").shows("prxx").type_text("!").shows("pr!xx");
}

/// rust-analyzer can put the name into something: it deletes what is before the name, and writes the whole thing over the name.
#[test]
fn a_suggestion_can_change_what_is_before_the_name() {
    let wrap = || Completion {
        label: "if".into(),
        detail: None,
        edits: vec![edit(0, (0, 2), ""), edit(0, (2, 2), "if x {}")],
    };
    let (fake, mut screen) = open("x");
    screen.type_text(".");
    fake.answer(Ok(Response::Completions(vec![wrap()])), &mut screen);
    screen.type_text("i");
    lists(&mut screen, &["if"]);
    screen.press("enter").shows("if x {}").press("ctrl-z").shows("x.i");

    // It is about this `x` only.
    let (fake, mut screen) = open("x.\ny.");
    screen.press("ctrl ctrl-up ctrl-space");
    fake.answer(Ok(Response::Completions(vec![wrap()])), &mut screen);
    screen.press("enter").shows("if x {}\ny.");
}

#[test]
fn other_carets_follow_if_only_the_name_and_an_import_change() {
    for (text, keys, line, edits, after) in [
        (
            "import a\npri\npri",
            "ctrl ctrl-up",
            1,
            vec![edit(0, (7, 8), "a, print"), edit(1, (0, 3), "print")],
            "import a, print\nprint\nprint",
        ),
        (
            "pri\npri",
            "ctrl ctrl-up",
            0,
            vec![edit(0, (0, 0), "import a\n"), edit(0, (0, 3), "print")],
            "import a\nprint\nprint",
        ),
        // These would leave a half of the change at the other caret.
        (
            "pri,\npri,",
            "left ctrl ctrl-up",
            0,
            vec![edit(0, (0, 0), "&"), edit(0, (0, 3), "print")], // rust-analyzer borrows like this.
            "&print,\npri,",
        ),
        (
            "pri()\npri()",
            "home right right ctrl ctrl-up",
            0,
            vec![edit(0, (0, 3), "print()"), edit(0, (3, 5), "")],
            "print()\npri()",
        ),
        (
            "pri\npri",
            "up left ctrl ctrl-down",
            1,
            vec![edit(1, (0, 3), "print"), edit(1, (3, 3), "()")],
            "pri\nprint()",
        ),
        ("Pri\nPri", "ctrl ctrl-up", 0, vec![edit(0, (0, 1), "p"), edit(0, (3, 3), "nt")], "print\nPri"),
    ] {
        let (fake, mut screen) = open(text);
        screen.press(keys).press("ctrl-space");
        assert_eq!(fake.questions()[0].0.point.line, line);
        fake.answer(
            Ok(Response::Completions(vec![Completion { edits, ..suggestion(0, (0, 3), "print") }])),
            &mut screen,
        );
        screen.press("enter").shows(after).press("ctrl-z").shows(text);
    }
}

/// The text repeats itself, so what is replaced at one caret reaches over the place of the caret before.
#[test]
fn carets_whose_places_overlap_do_not_all_follow() {
    let text = ".b.b.b.b.b.b";
    let (fake, mut screen) = open(text);
    screen.press("ctrl-home right shift-right").press(&"alt-j ".repeat(5)).press("right ctrl-space");
    assert_eq!(fake.questions()[0].0.point, Point { line: 0, utf16: 12 });
    fake.answer(suggest((8, 12), &["both"]), &mut screen);
    screen.press("enter").shows("bothbothboth").press("ctrl-z").shows(text);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 100, failure_persistence: None, ..ProptestConfig::default() })]

    /// A server can send any edits. If they are shown, they do what they say, and also replace what was typed since the question.
    #[test]
    fn a_suggestion_does_what_the_server_said(
        (before, behind) in (0..=2_u32, 0..=3_u32),
        others in prop::collection::vec(((0..4_u32, 0..9_u32), (0..4_u32, 0..9_u32), "[YZ]{0,2}"), 0..3),
        typed in "q{0,2}",
    ) {
        let text = "é ab\ncd ef.gh ij\n😀 k";
        let (fake, mut screen) = open(text);
        screen.press("ctrl-home down").press("right right right right right right right right").press("ctrl-space");
        let main = edit(1, (8 - before, 8 + behind), "X");
        let place = |(line, utf16)| Point { line, utf16 };
        let others = others.into_iter().map(|(one, other, insert)| {
            TextEdit { start: place(one.min(other)), end: place(one.max(other)), insert }
        });
        let edits: Vec<_> = others.chain([main.clone()]).collect();
        let found = Completion { label: "ghqq".into(), detail: None, edits: edits.clone() };
        fake.answer(Ok(Response::Completions(vec![found])), &mut screen);
        screen.type_text(&typed);
        let before = screen.text();

        let is_elsewhere = |edit: &TextEdit| edit.end < place((1, 6)) || edit.start > main.end;
        let all_fit = edits.iter().all(|edit| *edit == main || is_elsewhere(edit));
        let buffer = Buffer::new(text).unwrap();
        let places: Option<Vec<_>> = edits.iter().map(|edit| {
            Some((buffer.offset(edit.start)?..buffer.offset(edit.end)?, &edit.insert))
        }).collect();
        let mut places = places.unwrap_or_default();
        places.sort_by_key(|(range, _)| (range.start, range.end));
        let is_possible = !places.is_empty() && places.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start);
        let is_shown = screen.sees("chosen:ghqq:");
        prop_assert!(is_possible || !is_shown);
        prop_assert!(is_shown || !(is_possible && all_fit));
        if is_shown {
            let mut wanted = text.to_owned();
            for (range, insert) in places.into_iter().rev() {
                wanted.replace_range(range, insert);
            }
            screen.press("enter").shows(&wanted).press("ctrl-z").shows(&before);
        }
    }
}

#[test]
fn a_suggestion_can_fill_a_document_but_not_more() {
    let half = "x".repeat(MAX_BYTES / 2);
    let suggest = |line, insert: &str| {
        let edits = vec![edit(line, (0, 1), insert)];
        Ok(Response::Completions(vec![Completion { label: "x".into(), detail: None, edits }]))
    };
    let (fake, mut screen) = open("");
    screen.type_text("x");
    fake.answer(suggest(0, &half.repeat(2)), &mut screen);
    screen.press("enter");
    assert_eq!(screen.text().len(), MAX_BYTES);

    let (fake, mut screen) = open("\n");
    screen.press("ctrl ctrl-up").type_text("x");
    fake.answer(suggest(0, &format!("{half}x")), &mut screen);
    screen.press("enter");
    assert!(screen.sees("question:This text is too large"));
    screen.click("button:OK").shows("x\nx");

    // It fits if the other caret gets nothing, because it is at another name.
    let (fake, mut screen) = open("x\ny");
    screen.press("ctrl ctrl-up ctrl-space");
    fake.answer(suggest(0, &format!("{half}x")), &mut screen);
    screen.press("enter");
    assert_eq!(screen.text().len(), half.len() + 3);
}

/// `print` is only the rest of the name here, as some servers send it.
#[test]
fn the_rest_of_a_name_needs_its_start() {
    let print = Completion { edits: vec![edit(0, (3, 3), "nt")], ..suggestion(0, (0, 3), "print") };
    let (fake, mut screen) = open("pri");
    screen.press("ctrl-space");
    fake.answer(Ok(Response::Completions(vec![print, suggestion(0, (0, 3), "prince")])), &mut screen);
    lists(&mut screen, &["print", "prince"]);
    for (keys, left) in [("backspace", &["prince"][..]), ("n", &["prince"]), ("backspace i", &["print", "prince"])] {
        screen.press(keys);
        lists(&mut screen, left);
        assert_eq!(screen.sees("choice:print:") || screen.sees("chosen:print:"), left.len() == 2, "{keys}");
    }
    screen.press("n");
    lists(&mut screen, &["print", "prince"]);
    screen.press("enter").shows("print");
}

#[test]
fn only_the_command_says_that_there_is_nothing() {
    let (fake, mut screen) = open("");
    screen.type_text("x");
    fake.answer(Err(Failure::Failed("the server is asleep".into())), &mut screen);
    lists(&mut screen, &[]);
    screen.type_text("y");
    fake.answer(suggest((0, 2), &[]), &mut screen);
    lists(&mut screen, &[]);
    screen.press("ctrl-space");
    fake.answer(suggest((0, 2), &["nothing like it"]), &mut screen);
    assert!(screen.sees("note:Nothing fits here."));
    // Ruff is not asked, so it does not matter here.
    for (tool, note) in [("ruff", "Nothing fits here."), ("ty", "Nothing fits here yet. Still loading: ty.")] {
        fake.say(Event::Tool { name: tool.into(), state: ToolState::Starting }, &mut screen);
        screen.press("ctrl-space");
        fake.answer(suggest((0, 2), &[]), &mut screen);
        assert!(screen.sees(&format!("note:{note}")), "{tool}");
    }
    screen.press("ctrl-space");
    fake.answer(Err(Failure::Failed("the server is asleep".into())), &mut screen);
    assert!(screen.sees("note:the server is asleep"));
    // The keys work as if it were not there.
    screen.press("enter").shows("xy\n");
    lists(&mut screen, &[]);
    screen.press("ctrl-space");
    fake.end(&mut screen);
    assert!(screen.sees("note:the backend ended"));
    screen.press("up").type_text("z").shows("zxy\n");
    fake.answer(suggest((0, 1), &["zebra"]), &mut screen);
    lists(&mut screen, &["zebra"]);
}

#[test]
fn nothing_is_asked_in_a_folder_that_is_not_trusted() {
    let fake = Fake::with_files(&[("a.py", "")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("completion"), crate::fake::FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.type_text("x").press("ctrl-space");
    assert!(fake.questions().is_empty() && !screen.sees("popup"));
    screen.press("ctrl-s");
    fake.work(&mut screen);
    screen.press("alt-insert").type_text("x").press("ctrl-space");
    assert!(fake.questions().is_empty());
}

#[test]
fn the_list_stays_beside_its_line_and_inside_the_window() {
    let labels: Vec<_> = (0..20).map(|number| format!("name{number}")).collect();
    let labels: Vec<_> = labels.iter().map(String::as_str).collect();
    for (width, height) in [(900.0, 600.0), (420.0, 400.0), (420.0, 230.0)] {
        for (lines, columns) in [(0, 0), (8, 30), (30, 60)] {
            let (fake, mut screen) = open("");
            screen.press("alt-1 alt-1").cx.simulate_resize(size(px(width), px(height)));
            screen.press("ctrl-v").type_text(&"\n".repeat(lines)).type_text(&" ".repeat(columns)).type_text("n");
            let here = (columns as u32, columns as u32 + 1);
            let found = labels.iter().map(|label| suggestion(lines as u32, here, label)).collect();
            fake.answer(Ok(Response::Completions(found)), &mut screen);
            let what = format!("{lines} lines and {columns} columns in {width} x {height}");
            let list = screen.cx.debug_bounds("popup").expect("there is room for a list");
            assert!(list.left() >= px(0.0) && list.right() <= px(width), "{what}: {list:?}");
            assert!(list.top() >= px(0.0) && list.bottom() <= px(height), "{what}: {list:?}");
            // The line of the caret can still be read.
            let text = screen.cx.debug_bounds("text").unwrap();
            let in_view = (lines as f32).min(((text.size.height / px(22.0)) - 1.0).max(0.0));
            let line = text.top() + px(22.0) * in_view;
            assert!(list.top() >= line + px(21.0) || list.bottom() <= line + px(1.0), "{what}: {list:?}, {line:?}");
        }
    }
}

#[test]
fn the_list_closes_when_its_line_is_scrolled_away() {
    let (fake, mut screen) = open(&"\n".repeat(100));
    screen.type_text("x");
    fake.answer(Ok(Response::Completions(vec![suggestion(100, (0, 1), "xylophone")])), &mut screen);
    let position = screen.place("text").unwrap();
    let delta = ScrollDelta::Lines(point(0.0, 50.0));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    lists(&mut screen, &[]);
    screen.press("enter");
    assert!(screen.text().ends_with("x\n"));
}

/// A click on the small window is not a click on the text behind it.
#[test]
fn the_text_behind_the_list_gets_no_clicks() {
    let (fake, mut screen) = open("a\nb\nc\nd");
    screen.press("ctrl-space");
    fake.answer(Err(Failure::Failed("a note\nof\nmany\nlines".into())), &mut screen);
    screen.press("up up up ctrl-space");
    fake.answer(Err(Failure::Failed("a note\nof\nmany\nlines".into())), &mut screen);
    let note = screen.cx.debug_bounds("popup").unwrap();
    screen.cx.simulate_click(note.origin + point(px(3.0), px(30.0)), Modifiers::none());
    screen.type_text("x").shows("ax\nb\nc\nd");
}
