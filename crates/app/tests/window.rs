//! Runs the real program, as a user would.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Nothing takes this long, so a hang fails a test and does not block it.
const LIMIT: Duration = Duration::from_secs(60);

fn superedit() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_superedit"));
    // On Linux, this keeps the tests out of the home folder.
    command.env("XDG_STATE_HOME", env!("CARGO_TARGET_TMPDIR"));
    command
}

fn run(command: &mut Command) -> Output {
    finish(command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap())
}

/// Waits for the end of a program.
fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + LIMIT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("superedit was still running after a minute: {:?}", child.wait_with_output());
        }
        thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn a_real_window_shows_code_in_colour_and_closing_it_ends_the_program() {
    let mut child = superedit().arg("--smoke").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let input = child.stdin.take();
    let output = BufReader::new(child.stdout.take().unwrap());
    let (send, lines) = mpsc::channel();
    // Reads to the end, because the program would fail if nobody read what it prints.
    thread::spawn(move || output.lines().for_each(|line| drop(send.send(line.unwrap()))));
    while lines.recv_timeout(LIMIT).expect("the program shows colours") != "in colour" {}

    thread::sleep(Duration::from_millis(500));
    assert_eq!(child.try_wait().unwrap(), None, "the window closed by itself");
    drop(input); // This closes the window.
    let status = finish(child).status;
    assert!(status.success(), "{status}");
}

#[test]
fn an_unknown_argument_shows_how_to_use_the_program() {
    let output = run(superedit().arg("--smok"));
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("usage: superedit"));
}

/// The reason must come before the window does, so it does not matter that there is no screen here.
#[test]
fn a_folder_that_cannot_be_opened_is_explained_in_the_terminal() {
    let output = run(superedit().env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY").arg("Cargo.toml"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("Cargo.toml is not a folder"));
}

/// Without this check the program would wait forever, with nothing on screen or in the terminal.
#[cfg(target_os = "linux")]
#[test]
fn without_a_display_the_program_says_so_and_ends() {
    let output = run(superedit().env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("there is no display"));
}

#[cfg(target_os = "linux")]
#[test]
fn without_graphics_drivers_the_program_gives_the_reason_and_ends() {
    let nowhere = "/no/such/folder";
    let output =
        run(superedit().env("VK_DRIVER_FILES", nowhere).env("__EGL_VENDOR_LIBRARY_FILENAMES", nowhere).arg("--smoke"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("surface"));
}
