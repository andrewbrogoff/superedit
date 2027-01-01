//! What goes to the program in a terminal: keys, what is pasted, and what an input method makes. The backend is not real.

use crate::fake::{FOLDER, Fake};
use crate::screen::{Screen, empty_folder};
use crate::terminals::{Story, TEXT, started};
use gpui::{
    ClipboardItem, Context, EntityInputHandler, KeyDownEvent, Keystroke, Modifiers, OperatingSystem, PlatformInput,
    PromptLevel, Window,
};
use proptest::prelude::*;
use protocol::{Event, MOST_TERMINAL_INPUT, TerminalAction};
use std::cell::RefCell;
use std::collections::HashMap;
use ui::Workspace;

const SYSTEMS: [OperatingSystem; 3] = [OperatingSystem::Linux, OperatingSystem::Mac, OperatingSystem::Windows];

const BUSY: &str = "detail:It is busy. Paste again.";

/// What some keys send, on every system, as in xterm. `the_keys_are_those_of_xterm_256color` has all those with a name.
const KEYS: &[(&str, &str)] = &[
    ("enter", "\r"),
    ("tab", "\t"),
    ("shift-tab", "\x1b[Z"),
    ("backspace", "\x7f"),
    ("ctrl-backspace", "\x08"),
    ("escape", "\x1b"),
    ("alt-enter", "\x1b\r"),
    ("alt-backspace", "\x1b\x7f"),
    ("alt-escape", "\x1b\x1b"),
    ("up", "\x1b[A"),
    ("home", "\x1b[H"),
    ("end", "\x1b[F"),
    ("delete", "\x1b[3~"),
    ("pageup", "\x1b[5~"),
    ("f1", "\x1bOP"),
    ("f5", "\x1b[15~"),
    ("shift-up", "\x1b[1;2A"),
    ("alt-shift-left", "\x1b[1;4D"),
    ("ctrl-right", "\x1b[1;5C"),
    ("ctrl-alt-shift-f4", "\x1b[1;8S"),
    ("ctrl-delete", "\x1b[3;5~"),
    ("ctrl-a", "\x01"),
    ("ctrl-c", "\x03"),
    ("ctrl-@", "\0"),
    ("ctrl-[", "\x1b"),
    ("ctrl-\\", "\x1c"),
    ("ctrl-^", "\x1e"),
    ("ctrl-_", "\x1f"),
    ("ctrl-/", "\x1f"),
    ("ctrl-?", "\x7f"),
    ("ctrl-~", "\x1e"),
    ("ctrl-space", "\0"),
    ("ctrl-1", ""),
    ("ctrl-3", "\x1b"),
    ("ctrl-7", "\x1f"),
    ("ctrl-8", "\x7f"),
    ("ctrl-9", ""),
    ("ctrl-.", ""),
    ("ctrl-shift-c", ""),
    ("cmd-c", ""),
    ("cmd-up", ""),
    ("space", " "),
    ("shift-a", "A"),
    ("ß", "ß"),
];

/// Those with Alt, on Linux and Windows.
const WITH_ALT: &[(&str, &str)] = &[
    ("ctrl-2", "\0"),
    ("alt-right", "\x1b[1;3C"),
    ("alt-left", "\x1b[1;3D"),
    ("alt-a->a", "\x1ba"),
    ("alt-shift-a->A", "\x1bA"),
    ("alt-ß->ß", "\x1bß"),
    ("alt-.->.", "\x1b."),
    ("alt-2->2", "\x1b2"),
    ("alt-`", ""),
    ("ctrl-alt-a", "\x1b\x01"),
    ("ctrl-alt-space", "\x1b\0"),
    ("ctrl-alt-shift-a", ""),
];

const ON_LINUX: &[(&str, &str)] = &[("alt-up", "\x1b[1;3A"), ("alt-f4", "\x1b[1;3S")];

/// Option types what it types everywhere. The words are those of the shells there.
const ON_A_MAC: &[(&str, &str)] = &[
    ("alt-right", "\x1bf"),
    ("alt-left", "\x1bb"),
    ("alt-up", "\x1b[1;3A"),
    ("ctrl-alt-left", "\x1b[1;7D"),
    ("alt-shift-right", "\x1b[1;4C"),
    ("alt-a->å", "å"),
    ("alt-shift-a->Å", "Å"),
    ("alt-space->\u{a0}", "\u{a0}"),
    ("ctrl-alt-5", ""),
];

/// Windows closes the window with one of these, and opens its menu with the other.
const ON_WINDOWS: &[(&str, &str)] = &[("alt-f4", ""), ("alt-space", ""), ("ctrl-f4", "\x1b[1;5S")];

impl Story {
    /// With the keys of another system than the one that runs the tests.
    fn on(os: OperatingSystem) -> (Self, u64) {
        let fake = Fake::with_files(&[("a", TEXT)]);
        let mut screen = Screen::on(os, fake.connect(), &empty_folder("terminal-input"));
        screen.open_folder(FOLDER);
        screen.click("button:Trust");
        fake.work(&mut screen);
        screen.double_click("tree:a");
        fake.work(&mut screen);
        screen.click("button:Terminal");
        let mut story = Self { fake, screen, printed: HashMap::new() };
        let id = story.answer(started());
        (story, id)
    }

    /// Each message from the keyboard to the program.
    pub fn inputs(&self, id: u64) -> Vec<String> {
        let input = |action| match action {
            TerminalAction::Input(bytes) => Some(String::from_utf8(bytes).unwrap()),
            _ => None,
        };
        self.fake.told(id).into_iter().filter_map(input).collect()
    }

    /// Pastes, and again if the thread of the terminal got no time, as on a computer that runs other tests too.
    pub fn paste(&mut self, text: &str) {
        self.paste_once(text);
        self.until("the terminal answers in time", |story| {
            let is_busy = story.sees(BUSY);
            if is_busy {
                story.screen.click("button:Dismiss");
                story.paste_once(text);
            }
            !is_busy
        });
    }

    fn paste_once(&mut self, text: &str) {
        self.screen.cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        self.screen.press_exactly(if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-shift-v" });
    }

    /// Confirmation asks for the mode again. Repeat the whole interaction only if that request was refused as busy.
    fn until_pasted(&mut self, id: u64, attempt: impl Fn(&mut Self)) {
        let before = self.inputs(id);
        self.until("the terminal accepts the confirmed paste", |story| {
            attempt(story);
            if !story.sees(BUSY) {
                return true;
            }
            assert_eq!(story.inputs(id), before);
            story.screen.click("button:Dismiss");
            false
        });
    }

    /// Prints something, and does not wait until the terminal has read it. That takes a few milliseconds.
    fn print_much(&mut self, id: u64, end: &str) {
        let output = "x".repeat(20_000) + end;
        *self.printed.entry(id).or_default() += output.len() as u64;
        self.say(Event::TerminalOutput { id, bytes: output.into() });
    }

    pub fn compose(&mut self, text: &str) {
        self.with_system(|system, window, cx| system.replace_and_mark_text_in_range(None, text, None, window, cx));
    }

    fn with_system<R>(&mut self, act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R) -> R {
        let workspace = self.screen.workspace.clone();
        let result = self.screen.cx.update(|window, cx| workspace.update(cx, |system, cx| act(system, window, cx)));
        self.screen.cx.run_until_parked();
        result
    }

    /// Presses a key as the system reports it, and returns whether the system may type its text.
    fn leaves_to_system(&mut self, key: &str, prefer_character_input: bool) -> bool {
        let keystroke = Keystroke::parse_with_os(key, OperatingSystem::Windows).unwrap();
        let event = PlatformInput::KeyDown(KeyDownEvent { keystroke, is_held: false, prefer_character_input });
        self.screen.cx.update(|window, cx| window.dispatch_event(event, cx).propagate)
    }
}

/// The system need not send a text event with Tab.
#[test]
fn tab_reaches_the_shell_without_a_text_event() {
    let (mut story, id) = Story::on(OperatingSystem::Windows);
    assert!(!story.leaves_to_system("tab", false));
    assert_eq!(story.typed(id), "\t");
}

#[test]
fn every_key_goes_to_the_program_and_none_to_the_window() {
    for (os, others) in
        SYSTEMS.into_iter().zip([[WITH_ALT, ON_LINUX].concat(), ON_A_MAC.into(), [WITH_ALT, ON_WINDOWS].concat()])
    {
        let (mut story, id) = Story::on(os);
        let mut before = String::new();
        for (key, sent) in [KEYS, &others].concat() {
            story.screen.press_exactly(key);
            before += sent;
            assert_eq!(story.typed(id), before, "{key} on {os:?}");
        }
        assert!(story.sees("lower panel") && story.sees("front:a") && !story.sees("picker"));
        assert_eq!((story.screen.text(), story.fake.saves().len()), (TEXT.into(), 0));
    }
}

/// A program looks up in this list what the keys send, after it has printed `smkx`.
#[cfg(target_os = "linux")]
#[test]
fn the_keys_are_those_of_xterm_256color() {
    let Ok(list) = std::process::Command::new("infocmp").args(["-x", "-1", "xterm-256color"]).output() else {
        return eprintln!("infocmp is not installed, so the keys were not compared");
    };
    let list = String::from_utf8(list.stdout).unwrap().replace("\\E", "\x1b");
    let entries: HashMap<_, _> =
        list.lines().filter_map(|line| line.trim().trim_end_matches(',').split_once('=')).collect();
    let (mut story, id) = Story::with_shell();
    let mut before = String::new();
    let mut check = |story: &mut Story, key: &str, name: &str| {
        story.screen.press_exactly(key);
        before += entries[name];
        assert_eq!(story.typed(id), before, "{key}, which is {name}");
    };
    // With Shift, some of them scroll back on the other screen.
    story.print(id, &format!("\x1b[?1049h{}", entries["smkx"]));
    check(&mut story, "begin", "kbeg");
    let held =
        [("shift-", ""), ("alt-", "3"), ("alt-shift-", "4"), ("ctrl-", "5"), ("ctrl-shift-", "6"), ("ctrl-alt-", "7")];
    for (key, plain, name) in [
        ("up", "kcuu1", "kUP"),
        ("down", "kcud1", "kDN"),
        ("right", "kcuf1", "kRIT"),
        ("left", "kcub1", "kLFT"),
        ("home", "khome", "kHOM"),
        ("end", "kend", "kEND"),
        ("insert", "kich1", "kIC"),
        ("delete", "kdch1", "kDC"),
        ("pageup", "kpp", "kPRV"),
        ("pagedown", "knp", "kNXT"),
    ] {
        check(&mut story, key, plain);
        for (held, number) in held.into_iter().filter(|(held, _)| (key, *held) != ("insert", "shift-")) {
            check(&mut story, &format!("{held}{key}"), &format!("{name}{number}"));
        }
    }
    for number in 1..=63 {
        let held = ["", "shift-", "ctrl-", "ctrl-shift-", "alt-", "alt-shift-"][(number - 1) / 12];
        check(&mut story, &format!("{held}f{}", (number - 1) % 12 + 1), &format!("kf{number}"));
    }
}

#[test]
fn what_the_system_makes_of_keys_is_left_to_it() {
    let (mut story, id) = Story::on(OperatingSystem::Windows);
    assert!(story.leaves_to_system("ctrl-alt-q->@", true), "AltGr");
    assert!(story.leaves_to_system("ctrl-alt-shift-a->A", false), "no key of a program");
    for code in [["alt-1", "alt-3", "alt-0"], ["alt-end", "alt-pagedown", "alt-insert"]] {
        story.screen.cx.simulate_modifiers_change(Modifiers::alt());
        assert!(code.into_iter().all(|key| story.leaves_to_system(key, false)), "{code:?}");
        story.screen.cx.simulate_modifiers_change(Modifiers::none());
    }
    assert_eq!(story.typed(id), "");
    assert!(!story.leaves_to_system("alt-insert", false), "the code has ended");
    assert_eq!(story.typed(id), "\x1b[2;3~");

    // A dead key composes before it is pressed. On a French keyboard, `^` is where Americans have `[`, and GPUI says so.
    let (mut story, id) = Story::on(OperatingSystem::Linux);
    story.compose("^");
    story.screen.press_exactly("ctrl-[");
    assert_eq!(story.typed(id), "");
    story.compose("");
    story.screen.press_exactly("ctrl-[");
    assert_eq!(story.typed(id), "\x1b");
}

/// GPUI says that a dead key has begun a sign, but on Linux not that a key with Ctrl or Alt has ended that.
#[test]
fn a_dead_key_does_not_keep_later_keys_from_the_program() {
    let marked = |story: &mut Story| story.with_system(|system, window, cx| system.marked_text_range(window, cx));
    let (mut story, id) = Story::on(OperatingSystem::Linux);
    story.compose("´");
    story.screen.press_exactly("ctrl-cacute"); // GPUI makes one name of both.
    assert_eq!((story.typed(id), marked(&mut story)), (String::new(), None));
    story.screen.press_exactly("ctrl-c");
    assert_eq!(story.typed(id), "\x03");
    story.compose("^");
    story.screen.press_exactly("alt-a->â");
    assert_eq!((story.typed(id), marked(&mut story)), ("\x03\x1bâ".into(), None));

    // An input method that has passed on such a key still has its text.
    story.compose("ni");
    story.screen.press_exactly("ctrl-c");
    story.compose("nih");
    assert_eq!(marked(&mut story), Some(0..3));
    story.with_system(|system, window, cx| system.replace_text_in_range(None, "你", window, cx));
    assert_eq!(story.typed(id), "\x03\x1bâ你");

    // On a Mac, that would lead Enter past it.
    let (mut story, id) = Story::on(OperatingSystem::Mac);
    story.compose("ni");
    story.screen.press_exactly("ctrl-c");
    assert_eq!((story.typed(id), marked(&mut story)), (String::new(), Some(0..2)));
}

/// The text of a composition is not for the program until the user has chosen.
#[test]
fn an_input_method_sends_what_is_chosen() {
    let (mut story, id) = Story::with_shell();
    story.with_system(|system, window, cx| {
        assert_eq!(system.marked_text_range(window, cx), None);
        system.replace_and_mark_text_in_range(None, "nǐ𝄞", None, window, cx);
        assert_eq!(system.marked_text_range(window, cx), Some(0..4));
        assert_eq!(system.selected_text_range(false, window, cx).unwrap().range, 4..4);
        system.replace_text_in_range(Some(0..4), "你", window, cx);
        assert_eq!(system.marked_text_range(window, cx), None);
        system.replace_and_mark_text_in_range(None, "x", None, window, cx);
        system.replace_text_in_range(Some(0..1), "", window, cx);
        assert_eq!(system.marked_text_range(window, cx), None);
        // A click ends the composition, and the input method forgets it. So it goes out now, or never.
        system.replace_and_mark_text_in_range(None, "好", None, window, cx);
        system.unmark_text(window, cx);
        system.unmark_text(window, cx);
        assert_eq!(system.marked_text_range(window, cx), None);
    });
    assert_eq!(story.inputs(id), ["你", "好"]);
}

/// The input method knows nothing of tabs. It goes on with the same text wherever the keyboard is.
#[test]
fn a_composition_stays_with_the_keyboard() {
    let (mut story, first) = Story::with_shell();
    story.screen.press_exactly("ctrl-shift-t");
    let second = story.answer(started());
    let marked = |story: &mut Story| story.with_system(|system, window, cx| system.marked_text_range(window, cx));
    story.compose("ni");
    story.screen.press("ctrl-tab");
    assert_eq!(marked(&mut story), Some(0..2));
    story.with_system(|system, window, cx| system.replace_text_in_range(None, "你", window, cx));
    assert_eq!((story.inputs(first), story.inputs(second)), (vec!["你".to_string()], vec![]));

    story.compose("hao");
    story.screen.press("alt-1").press("alt-7");
    assert_eq!(marked(&mut story), None, "it went to the text");
    story.with_system(|system, window, cx| system.unmark_text(window, cx));
    assert_eq!(story.inputs(first).len(), 1);
}

#[test]
fn a_program_hears_whether_it_has_the_keyboard_if_it_asks() {
    let (mut story, first) = Story::with_shell();
    let reports = |story: &Story, id| {
        let answer = |action| if let TerminalAction::Answer(bytes) = action { bytes } else { Vec::new() };
        String::from_utf8(story.fake.told(id).into_iter().flat_map(answer).collect::<Vec<_>>()).unwrap()
    };
    let activate = |story: &mut Story| {
        story.screen.cx.update(|window, _| window.activate_window());
        story.screen.cx.run_until_parked();
    };
    activate(&mut story);
    // Whoever does not ask gets nothing that it would take for keys.
    story.screen.press("alt-1").press("alt-7");
    story.print(first, "\x1b[?1004h");
    assert_eq!(reports(&story, first), "");
    let expect = |story: &mut Story, id, expected: &str| {
        story.until(expected, |story| reports(story, id).len() >= expected.len());
        assert_eq!(reports(story, id), expected);
    };
    story.screen.press("alt-1");
    expect(&mut story, first, "\x1b[O");
    story.screen.press("alt-7");
    expect(&mut story, first, "\x1b[O\x1b[I");
    story.screen.cx.deactivate_window();
    expect(&mut story, first, "\x1b[O\x1b[I\x1b[O");
    activate(&mut story);
    expect(&mut story, first, "\x1b[O\x1b[I\x1b[O\x1b[I");
    story.screen.press_exactly("ctrl-shift-t");
    let second = story.answer(started());
    expect(&mut story, first, "\x1b[O\x1b[I\x1b[O\x1b[I\x1b[O");
    story.print(second, "\x1b[?1004h");
    story.screen.press("ctrl-tab");
    expect(&mut story, second, "\x1b[O");
    assert_eq!(story.typed(first) + &story.typed(second), "", "they are no input of the user");
}

/// Pieces of a text, and what the program gets of each.
const PIECES: [(&str, &str); 13] = [
    ("a", "a"),
    ("界", "界"),
    ("\t", "\t"),
    ("[201~", "[201~"),
    ("\n", "\r"),
    ("\r", "\r"),
    ("\r\n", "\r"),
    ("\n\r", "\r\r"),
    ("\x1b", ""),
    ("\x1b[201~", ""),
    ("\x03", ""),
    ("\x7f", ""),
    ("\u{9b}", ""),
];

#[test]
fn a_program_that_asks_gets_a_paste_with_marks_and_no_control_characters() {
    let (mut story, id) = Story::with_shell();
    story.print(id, "\x1b[?2004h");
    let shared = RefCell::new(story);
    let config = ProptestConfig { cases: 100, failure_persistence: None, ..ProptestConfig::default() };
    proptest!(config, |(pieces in prop::collection::vec(0..PIECES.len(), 1..12))| {
        // The space keeps the pieces from making another one together.
        let join = |part: fn(&(&'static str, &'static str)) -> &'static str| {
            pieces.iter().map(|index| part(&PIECES[*index]).to_string() + " ").collect::<String>()
        };
        let mut story = shared.borrow_mut();
        story.paste(&join(|piece| piece.0));
        prop_assert_eq!(story.inputs(id).pop().unwrap(), format!("\x1b[200~{}\x1b[201~", join(|piece| piece.1)));
    });
    let mut story = shared.into_inner();
    // Without the mark in the middle, another one would be left.
    story.paste("a\x1b[20\x1b[201~1~\nb");
    assert_eq!(story.inputs(id).pop().unwrap(), "\x1b[200~a[201~\rb\x1b[201~");
    let count = story.inputs(id).len();
    story.paste("\x1b");
    assert_eq!(story.inputs(id).len(), count);
    assert!(story.sees("question:bash did not get the text.") && story.sees("detail:It has only control characters."));
    story.screen.press_button();
    story.paste("first\nsecond");
    story.screen.type_text("x");
    let marked = "\x1b[200~first\rsecond\x1b[201~";
    assert_eq!(story.inputs(id)[count..], [marked, "x"]);
    if !cfg!(target_os = "macos") {
        // Shift+Insert asks for the mode too. Only a busy refusal permits another try with the same clipboard.
        story.until("the terminal accepts Shift+Insert", |story| {
            story.screen.press_exactly("shift-insert");
            if !story.sees(BUSY) {
                return true;
            }
            assert_eq!(story.inputs(id)[count..], [marked, "x"]);
            story.screen.click("button:Dismiss");
            false
        });
        assert_eq!(story.inputs(id)[count..], [marked, "x", marked]);
    }
}

#[test]
fn lines_are_shown_before_a_shell_without_marks_runs_them() {
    let (mut story, id) = Story::with_shell();
    story.paste("echo a\tb");
    assert_eq!(story.inputs(id), ["echo a\tb"], "it only stands there");
    let detail = "detail:Each line break is like Enter, so commands run at once.";
    story.paste("ls\r\n");
    assert!(story.sees("question:Paste 1 line into bash?") && story.sees(&format!("{detail}\n\nls\n")));
    story.screen.press_button();
    assert!(!story.sees("question:Paste 1 line into bash?"));
    story.paste("ls\nrm \x1bx");
    assert!(story.sees("question:Paste 2 lines into bash?") && story.sees(&format!("{detail}\n\nls\nrm x")));
    story.screen.press("escape").type_text("y");
    assert_eq!(story.inputs(id)[1..], ["y"]);
    story.until_pasted(id, |story| {
        story.paste("ls\nrm x");
        story.screen.click("button:Paste").type_text("z");
    });
    assert_eq!(story.inputs(id)[2..], ["ls\rrm x", "z"]);

    // A long text says how much of it cannot be seen.
    let preview = "界\n".repeat(500);
    story.paste(&preview);
    assert!(story.sees(&format!("{detail}\n\n{preview}")));
    story.screen.press("escape");

    // The program starts asking for marks while the question is open.
    let long = format!("{preview}ab");
    story.until_pasted(id, |story| {
        story.print(id, "\x1b[?2004l");
        story.paste(&long);
        assert!(story.sees("question:Paste 501 lines into bash?"));
        assert!(story.sees(&format!("{detail} Only the first 1000 of 1002 characters are shown.\n\n{preview}")));
        story.print(id, "\x1b[?2004h");
        story.screen.click("button:Paste");
    });
    assert_eq!(story.inputs(id)[4..], [format!("\x1b[200~{}\x1b[201~", long.replace('\n', "\r"))]);

    story.print(id, "\x1b[?2004l");
    story.paste("a\nb");
    story.say(Event::TerminalEnded { id, code: Some(0), reason: String::new() });
    story.screen.click("button:Paste");
    assert_eq!(story.inputs(id).len(), 5);
    assert!(story.sees("notice:bash did not get the text. No shell runs there."));
    assert!(!story.sees("notice:bash did not get the text, because another question came up."));
}

/// The program has asked for something else, but the window has not heard of it yet.
#[test]
fn a_paste_reads_the_output_before_it_first() {
    let (mut story, id) = Story::with_shell();
    story.print(id, "\x1b[?2004h");
    story.print(id, "\x1b[?2026h\x1b[?2004l"); // The picture is not finished, so all after it is held back.
    story.paste("ls\nrm x");
    assert!(story.sees("question:Paste 2 lines into bash?"));
    story.screen.press("escape");
    assert_eq!(story.inputs(id), [""; 0]);

    story.print_much(id, "\x1b[?2004h\x1b[?1h");
    story.paste("a\nb");
    story.screen.press("up").type_text("1");
    story.paste("c\nd");
    let expected = ["\x1b[200~a\rb\x1b[201~", "\x1bOA", "1", "\x1b[200~c\rd\x1b[201~"];
    assert_eq!(story.inputs(id), expected, "in this order, and at once");
}

/// If the question came late, Enter would run what stands there already.
#[test]
fn a_key_after_a_paste_meets_the_question() {
    let (mut story, id) = Story::with_shell();
    story.screen.type_text("echo early > before");
    story.print_much(id, "");
    story.paste("paste.txt\n");
    story.screen.press_button();
    story.print(id, "done"); // By now, all has happened that could.
    assert!(!story.sees("question:Paste 1 line into bash?"), "Enter was for Cancel");
    assert_eq!(story.typed(id), "echo early > before");
}

/// Without its marks, Vim would take the text for commands, also a text without a line break. And Enter would run what stands there without it.
#[test]
fn a_terminal_that_is_too_busy_to_know_the_marks_gets_nothing() {
    let (mut story, id) = Story::with_shell();
    story.paste("first\nsecond");
    // 18 kB, but reading them takes a second with a release build, and many without. The three pastes wait for 0.2 seconds each.
    let bytes = "a\x1b[65535b".repeat(2000).into();
    story.say(Event::TerminalOutput { id, bytes });
    for text in ["", "dd", "first\nsecond"] {
        if text.is_empty() {
            story.screen.click("button:Paste"); // The answer to the question from before.
        } else {
            story.paste_once(text);
        }
        assert!(story.sees(BUSY) && !story.sees("button:Paste"), "{text:?}");
        story.screen.press_button();
        assert!(!story.sees(BUSY));
    }
    story.screen.type_text("x");
    assert_eq!(story.typed(id), "x", "only now the terminal has the keyboard again");
}

/// The question would take the keyboard, and what is composed would be lost.
#[test]
fn a_question_does_not_interrupt_a_composition() {
    let (mut story, id) = Story::with_shell();
    story.compose("ni");
    story.paste("ls\nrm x");
    assert!(story.sees("notice:bash did not get the text. Finish what you are composing first."));
    story.paste("ls");
    assert_eq!(story.inputs(id), ["ls"]);
    assert_eq!(story.with_system(|system, window, cx| system.marked_text_range(window, cx)), Some(0..2));
}

/// The backend still looks for programs in it, and would say that nothing runs there while the question is open.
#[test]
fn a_terminal_does_not_close_under_a_paste() {
    let (mut story, id) = Story::with_shell();
    story.until_pasted(id, |story| {
        story.screen.click("button:Close bash");
        story.paste("ls\nrm x");
        story.fake.settle(&mut story.screen);
        story.screen.click("button:Paste");
        assert!(story.sees("terminal front:bash"));
    });
    assert_eq!(story.inputs(id), ["ls\rrm x"]);
}

#[test]
fn a_question_that_loses_its_place_to_another_is_told() {
    let (mut story, id) = Story::with_shell();
    story.paste("ls\nrm x");
    story.screen.cx.update(|window, cx| drop(window.prompt(PromptLevel::Info, "Other?", None, &["Yes"], cx)));
    story.screen.cx.run_until_parked();
    assert!(story.sees("notice:bash did not get the text, because another question came up."));
    story.screen.press("escape");
    story.paste("ls\n");
    story.screen.press("escape");
    assert!(story.sees("terminal") && story.inputs(id).is_empty());
}

#[test]
fn a_failed_shell_is_not_still_starting_when_text_is_pasted() {
    let (mut story, _) = Story::with_shell();
    story.screen.press_exactly("ctrl-shift-t");
    let failed = story.answer(Err(protocol::Failure::Failed("no shell".into())));
    // The reply can arrive before TerminalEnded.
    story.paste_once("x");
    assert!(story.sees("notice:shell did not get the text. No shell runs there."));
    assert!(story.inputs(failed).is_empty());
}

#[test]
fn a_paste_that_cannot_arrive_is_told() {
    let (mut story, id) = Story::with_shell();
    let refused = "detail:It is longer than a megabyte.";
    let most = "x".repeat(MOST_TERMINAL_INPUT);
    story.paste(&most);
    assert!(story.inputs(id) == [&*most] && !story.sees(refused));
    story.paste(&(most.clone() + "x"));
    assert!(story.sees(refused));
    story.screen.press_button();
    assert!(!story.sees(refused) && story.inputs(id).len() == 1, "Enter runs nothing");
    story.print(id, "\x1b[?2004h");
    story.paste(&most[12..]);
    assert_eq!(story.inputs(id).pop().unwrap().len(), MOST_TERMINAL_INPUT);
    story.paste(&most[11..]);
    story.screen.press_button();
    assert_eq!(story.inputs(id).len(), 2);

    story.screen.press_exactly("ctrl-shift-t");
    story.paste("a\nb");
    assert!(story.sees("notice:shell did not get the text. Its shell is still starting."));
    let second = story.answer(started());
    story.say(Event::TerminalEnded { id: second, code: Some(0), reason: String::new() });
    story.paste("a");
    assert!(story.sees("notice:bash 2 did not get the text. No shell runs there."));
    assert_eq!(story.inputs(second), [""; 0]);
}

#[test]
fn input_that_nobody_reads_is_told() {
    let (mut story, id) = Story::with_shell();
    story.say(Event::InputRefused { id });
    let message = "notice:bash did not get what you typed or pasted last. Its program has not read what came before.";
    assert!(story.sees(message));
}
