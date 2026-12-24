//! Runs the real program, as a user would.

use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn superedit() -> Command {
    Command::new(env!("CARGO_BIN_EXE_superedit"))
}

/// Runs a program to its end. Fails if it takes longer than a minute, which only a window that never draws does.
fn finish(command: &mut Command) -> Output {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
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
fn a_real_window_draws_twice_and_closing_it_ends_the_program() {
    let output = finish(superedit().arg("--smoke"));
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("drawing 2"), "{output:?}");
}

#[test]
fn an_unknown_argument_shows_how_to_use_the_program() {
    let output = finish(superedit().arg("--smok"));
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("usage: superedit"));
}

/// Without this check the program would wait forever, with nothing on screen or in the terminal.
#[cfg(target_os = "linux")]
#[test]
fn without_a_display_the_program_says_so_and_ends() {
    let output = finish(superedit().env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("there is no display"));
}

#[cfg(target_os = "linux")]
#[test]
fn without_graphics_drivers_the_program_gives_the_reason_and_ends() {
    let nowhere = "/no/such/folder";
    let output = finish(
        superedit().env("VK_DRIVER_FILES", nowhere).env("__EGL_VENDOR_LIBRARY_FILENAMES", nowhere).arg("--smoke"),
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("could not open its window"));
}
