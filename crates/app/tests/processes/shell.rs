//! Someone who opens a terminal in the real workspace, with the real `connect` and a real shell. As for the typist, only the screen is not real.

use crate::typist::{screen::Screen, until};
use crate::{empty_folder, roles, superedit::Superedit};
use std::io::Write;
use std::{env, fs};

/// Runs a command, and goes on once its output can be read in the window. Then the shell ends, and the window says how.
pub fn user() {
    let mut test = roles::report("interface");
    let folder = env::current_dir().unwrap();
    let mut screen = Screen::open(::superedit::connect, &folder.with_file_name("state"), folder.to_str().unwrap());
    // The messages come from other threads, which the test screen does not expect.
    screen.cx.executor().allow_parking();
    screen.click("button:Trust").press("alt-7");
    until(&mut screen, |screen| screen.sees("terminal front:sh"));
    screen.type_text("echo $((6 * 7)) in ${PWD##*/}").press("enter");
    let shown = |screen: &mut Screen, text: &str| screen.fields().iter().any(|[_, _, value]| value.contains(text));
    until(&mut screen, |screen| shown(screen, "\n42 in project\n"));
    screen.type_text("exit 3").press("enter");
    until(&mut screen, |screen| screen.sees("terminal says:Ended with exit code 3"));
    assert!(shown(&mut screen, "42 in project"), "the last picture stays");
    writeln!(test, "1").unwrap();
    screen.kill();
    ::superedit::finish_cleanup();
}

pub fn test() {
    let folder = empty_folder("shell").join("project");
    fs::create_dir(&folder).unwrap();
    let mut superedit = Superedit::prepare();
    superedit.run_with("user of a shell", &folder, "", |command| {
        // Nothing of the person who runs the tests: neither their shell nor its settings.
        command.env("SHELL", "/bin/sh").env("HOME", &folder).env_remove("ENV");
    });
    superedit.meet("interface").wait_for_number(1);
    superedit.meet("backend").wait_until_gone();
}
