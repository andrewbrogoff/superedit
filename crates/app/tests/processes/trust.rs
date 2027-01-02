//! Someone who takes their trust in a folder back while everything that it can start is busy, in the real workspace with the real
//! `connect`. All of it ignores polite signals. Only the screen is not real, as for the typist.

use crate::superedit::{Superedit, Witness};
use crate::typist::{screen::Screen, until};
use crate::{empty_folder, roles, without_settings};
use std::io::Write;
use std::process::Command;
use std::{env, fs};

pub fn user() {
    let mut test = roles::report("interface");
    let folder = env::current_dir().unwrap();
    let mut screen = Screen::open(::superedit::connect, &folder.with_file_name("state"), folder.to_str().unwrap());
    // The messages come from other threads, which the test screen does not expect.
    screen.cx.executor().allow_parking();
    screen.click("button:Trust").press("alt-7");
    until(&mut screen, |screen| screen.sees("terminal front:sh") && screen.sees("tree:a.rs"));
    screen.double_click("tree:a.rs");
    until(&mut screen, |screen| !screen.texts().is_empty());
    screen.press("alt-shift-f10 ctrl-k");
    until(&mut screen, |screen| screen.sees("button:Stage all"));
    screen.type_text("message").click("button:Stage all");
    until(&mut screen, |screen| screen.sees("button:Commit"));
    screen.press("ctrl-enter");

    let is_told = |name: &str| folder.with_file_name(name).exists();
    until(&mut screen, |_| is_told("stop"));
    screen.press("alt-1 alt-shift-o").type_text("stop tru").press("enter").click("button:Stop trusting");
    until(&mut screen, |screen| screen.sees("output:The commit was stopped, and there is no new one"));
    assert!(screen.sees("button:Trust…"));
    until(&mut screen, |_| is_told("leave"));
    // With a slow disk, it closes by itself once the answer is written.
    if screen.cx.simulate_close() {
        screen.cx.update(|window, _| window.remove_window());
    }
    until(&mut screen, |screen| {
        // A disk that takes longer than a few seconds leads to a question.
        if screen.is_open() && screen.sees("button:Close anyway") {
            screen.click("button:Close anyway");
        }
        !screen.is_open()
    });
    ::superedit::finish_cleanup();
    writeln!(test, "1").unwrap();
}

pub fn test() {
    let folder = empty_folder("trust").join("project");
    let settings = folder.join(".config/superedit");
    fs::create_dir_all(&settings).unwrap();
    let program = env::current_exe().unwrap();
    // None of them ever answers. What the backend adds for the real tool is for the shell, which ignores it.
    let tool = |name: &str| ["/bin/sh".into(), "-c".into(), format!("exec '{}' tool {name}", program.display())];
    let tools = serde_json::json!({ "rust-analyzer": tool("server"), "cargo": tool("tests") });
    fs::write(settings.join("tools.json"), tools.to_string()).unwrap();
    fs::write(folder.join("Cargo.toml"), "").unwrap();
    fs::write(folder.join("a.rs"), "one").unwrap();
    let stubborn = format!("trap '' HUP INT TERM\n'{}' tool stubborn\n", program.display());
    let shell_settings = folder.with_file_name("settings");
    fs::write(&shell_settings, &stubborn).unwrap();
    let mut git = Command::new("git");
    without_settings(&mut git, &folder);
    assert!(git.args(["init", "--quiet"]).current_dir(&folder).status().unwrap().success());
    let hook = folder.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\n{stubborn}")).unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let mut superedit = Superedit::prepare();
    superedit.run_with("user who stops trusting", &folder, "", |command| {
        without_settings(command, &folder);
        command.env("SHELL", "/bin/sh").env("HOME", &folder).env("ENV", &shell_settings);
    });
    let names = ["stubborn", "child-of-stubborn", "stubborn", "child-of-stubborn", "server", "tests", "backend"];
    let running = names.map(|name| superedit.meet(name));
    let mut interface = superedit.meet("interface");
    fs::write(folder.with_file_name("stop"), "").unwrap();
    running.into_iter().for_each(Witness::wait_until_gone);
    let next = superedit.meet("backend");
    // Also shells and Git, which do not connect to us.
    #[cfg(target_os = "linux")]
    {
        let start = std::time::Instant::now();
        let mut expected = [&interface, &next].map(|witness| witness.process.clone());
        expected.sort();
        while superedit.all_processes() != expected {
            assert!(start.elapsed() < crate::PATIENCE, "{:?} are left, not {expected:?}", superedit.all_processes());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    fs::write(folder.with_file_name("leave"), "").unwrap();
    interface.wait_for_number(1);
    interface.wait_until_gone();
    next.wait_until_gone();
}
