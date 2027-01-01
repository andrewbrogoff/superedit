//! Someone who opens a terminal in the real workspace, with the real `connect` and a real shell. As for the typist, only the screen is not real.

use crate::typist::{screen::Screen, until};
use crate::{empty_folder, roles, superedit::Superedit};
use gpui::ClipboardItem;
use std::io::Write;
use std::{env, fs};

/// What the shell prints once its settings have started the helper. Before that, the first key would be too early.
const SETTINGS_READ: &str = "settings read";

/// Runs a command, and goes on once its output can be read in the window. Then the shell ends, and the window says how. What is pasted runs
/// only when the user wants it.
/// After that, tabs and the window close, and the window asks only if that ends a program.
pub fn user() {
    let mut test = roles::report("interface");
    let folder = env::current_dir().unwrap();
    let mut screen = Screen::open(::superedit::connect, &folder.with_file_name("state"), folder.to_str().unwrap());
    // The messages come from other threads, which the test screen does not expect.
    screen.cx.executor().allow_parking();
    screen.click("button:Trust").press("alt-7");
    until(&mut screen, |screen| screen.sees("terminal front:sh"));
    screen.type_text("echo $((6 * 7)) in ${PWD##*/}").press("enter");
    let shown = |screen: &mut Screen, text: &str| terminal_text(screen).contains(text);
    until(&mut screen, |screen| shown(screen, "\n42 in project\n"));
    screen.type_text("exit 3").press("enter");
    until(&mut screen, |screen| screen.sees("terminal says:Ended with exit code 3"));
    assert!(shown(&mut screen, "42 in project"), "the last picture stays");

    // The shell has started a helper before the first key, as some prompts do. Nobody is asked about that one.
    screen.press_exactly("ctrl-shift-t");
    until(&mut screen, |screen| screen.sees("terminal front:sh 2") && shown(screen, SETTINGS_READ));
    screen.type_text("jobs").press("enter");
    until(&mut screen, |screen| shown(screen, "sleep 1000"));
    screen.click("button:Close sh 2");
    until(&mut screen, |screen| !screen.sees("terminal front:sh 2"));

    screen.click("button:Start again");
    until(&mut screen, |screen| !screen.sees("button:Start again") && shown(screen, SETTINGS_READ));
    let echoes = |screen: &mut Screen, text: &str| {
        screen.type_text(text).press("enter");
        until(screen, |screen| shown(screen, &format!("{text}\n{text}")));
    };
    // Let sh start cat after Bash exits. Typing the next command during the handoff can lose it.
    let ready = "echo ready; cat";
    if cfg!(target_os = "linux") {
        screen.type_text(&format!("PS1='bash> ' bash --norc; {ready}")).press("enter");
        until(&mut screen, |screen| shown(screen, "\nbash>"));
        paste(&mut screen, "echo first\necho $((40 + 2))\n", None);
        until(&mut screen, |screen| shown(screen, "echo $((40 + 2))"));
        assert!(!shown(&mut screen, "\nfirst"), "nothing runs before Enter");
        screen.press("enter");
        until(&mut screen, |screen| shown(screen, "\nfirst\n42\nbash>"));
        assert_eq!(terminal_text(&mut screen).lines().filter(|line| *line == "first").count(), 1);
        screen.type_text("exit").press("enter");
    } else {
        screen.type_text(ready).press("enter");
    }
    until(&mut screen, |screen| shown(screen, "\nready"));
    echoes(&mut screen, "one");
    paste(&mut screen, "three\nfour\n", Some("button:Cancel"));
    paste(&mut screen, "five\nsix\n", Some("button:Paste"));
    until(&mut screen, |screen| shown(screen, "\nsix\nsix") || shown(screen, "\nsix\nfive\nsix"));
    assert!(!shown(&mut screen, "three"), "the user has said no");
    screen.click("button:Close sh");
    until(&mut screen, |screen| screen.sees("question:End cat in sh?"));
    screen.click("button:Cancel");
    echoes(&mut screen, "two");
    // By now both the terminal and cat have echoed each pasted line once.
    let output = terminal_text(&mut screen);
    for word in ["five", "six"] {
        assert_eq!(output.lines().filter(|line| *line == word).count(), 2, "{output}");
    }
    assert!(!screen.cx.simulate_close());
    until(&mut screen, |screen| screen.sees("question:End cat in sh?"));
    screen.click("button:End");
    assert!(!screen.is_open());
    writeln!(test, "1").unwrap();
    ::superedit::finish_cleanup();
}

fn terminal_text(screen: &mut Screen) -> String {
    screen.fields().into_iter().find_map(|[role, _, text]| (role == "Terminal").then_some(text)).unwrap_or_default()
}

fn paste(screen: &mut Screen, text: &str, choice: Option<&str>) {
    const BUSY: &str = "detail:It is busy. Paste again.";
    screen.cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    until(screen, |screen| {
        screen.press_exactly(if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-shift-v" });
        if !screen.sees(BUSY)
            && let Some(button) = choice
        {
            assert!(screen.sees("question:Paste 2 lines into sh?"));
            screen.click(button);
        }
        // Confirming asks the terminal for its mode a second time.
        if !screen.sees(BUSY) {
            return true;
        }
        screen.click("button:Dismiss");
        let output = terminal_text(screen);
        assert!(!text.lines().any(|line| output.contains(line)), "{output}");
        false
    });
}

pub fn test() {
    let folder = empty_folder("shell").join("project");
    fs::create_dir(&folder).unwrap();
    let settings = folder.with_file_name("settings");
    fs::write(&settings, format!("sleep 1000 &\necho {SETTINGS_READ}\n")).unwrap();
    let mut superedit = Superedit::prepare();
    superedit.run_with("user of a shell", &folder, "", |command| {
        // Nothing of the person who runs the tests: neither their shell nor its settings. `sh` reads ENV.
        command.env("SHELL", "/bin/sh").env("HOME", &folder).env("ENV", &settings);
    });
    superedit.meet("interface").wait_for_number(1);
    superedit.meet("backend").wait_until_gone();
}
