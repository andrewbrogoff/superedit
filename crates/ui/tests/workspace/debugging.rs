//! What a user does with a debugger: set a breakpoint, start, look at a variable, take a step and stop. It is the same script for six
//! languages, with the real debuggers, the real backend and real files. Only the window is that of the tests.
//!
//! `ci/install-debuggers.sh` installs them. A missing one fails the tests.

use crate::breakpoints::click_number;
use crate::real::{PATIENCE, Story};
use crate::screen::{ALONE, empty_folder};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

#[test]
fn python() {
    in_own_process("python", || script("story.py"));
}

#[test]
fn javascript() {
    in_own_process("javascript", || script("story.js"));
}

#[test]
fn rust() {
    in_own_process("rust", || script("story.rs"));
}

#[test]
fn c() {
    in_own_process("c", || script("story.c"));
}

#[test]
fn cpp() {
    in_own_process("cpp", || script("story.cpp"));
}

#[test]
fn zig() {
    in_own_process("zig", || script("story.zig"));
}

#[test]
fn output_and_exit_code() {
    in_own_process("output_and_exit_code", || {
        let folder = empty_folder("debugging-output");
        fs::write(folder.join("a.py"), "import sys\nprint('\\033[1mhello')\nsys.exit(3)\n").unwrap();
        let mut story = Story::open(folder, empty_folder("state"), "Trust");
        story.sees("tree:a.py").screen.double_click("tree:a.py");
        story.sees("front:a.py").screen.press("shift-f9");
        story.sees("why:Ended with exit code 3").screen.wait(100).press("alt-5 ctrl-a ctrl-c");
        let copied = story.screen.cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("hello\n"));
        nothing_is_left(&mut story);
        story.end();
    });
}

#[test]
fn an_error_in_python() {
    let reason = "JSONDecodeError: Expecting value: line 1 column 2 (char 1)";
    in_own_process("an_error_in_python", || error("error.py", "return json.loads(text)", reason));
}

#[test]
fn an_error_in_javascript() {
    let reason = "TypeError: Cannot read properties of undefined (reading 'name')";
    in_own_process("an_error_in_javascript", || error("error.js", "JSON.parse(text)", reason));
}

#[test]
fn an_error_in_rust() {
    in_own_process("an_error_in_rust", || error("error.rs", "number.expect", "a panic, and the output says why"));
}

/// An error that nobody handles pauses the program, and the line is that of the user's own function, not where the library found it.
fn error(source: &str, line: &str, reason: &str) {
    let folder = real_folder(&format!("debugging-{source}"));
    fs::copy(programs().join(source), folder.join(source)).unwrap();
    let built = build(source, &folder);
    let mut story = Story::open(folder, empty_folder("state"), "Trust");
    let row = format!("tree:{source}");
    story.sees(&row).screen.double_click(&row);
    let front = format!("front:{source}");
    story.sees(&front).screen.press("shift-f9");
    if let Some(built) = built {
        story.screen.cx.simulate_path_prompt_response(|_| Some(vec![built]));
    }
    story.sees("why:Stopped because of an error");
    story.until("the line is marked", |screen| screen.paused_line().is_some());
    let text = story.screen.text();
    let found = text.lines().nth(story.screen.paused_line().unwrap() as usize).unwrap();
    assert!(found.contains(line) && story.screen.sees(&front), "{found}");
    assert!(story.screen.sees(&format!("note:{reason}")));
    story.screen.press("ctrl-f2");
    nothing_is_left(&mut story);
    story.end();
}

/// An empty folder without links in its name. Windows would give it a name that debuggers do not understand.
fn real_folder(name: &str) -> PathBuf {
    let folder = empty_folder(name);
    if cfg!(windows) { folder } else { folder.canonicalize().unwrap() }
}

fn programs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("dap").join("tests/debugging/programs")
}

/// Without trust, nothing of a folder runs, whatever its files are made for.
#[test]
fn an_untrusted_folder_runs_nothing() {
    in_own_process("an_untrusted_folder_runs_nothing", || {
        let folder = empty_folder("debugging-untrusted");
        let trap = "open('it-ran', 'w').close()\n";
        for name in ["a.py", "debugpy.py", "sitecustomize.py", "site.py"] {
            fs::write(folder.join(name), trap).unwrap();
        }
        fs::write(folder.join(".lldbinit"), "script open('it-ran', 'w').close()\n").unwrap();
        let mut story = Story::open(folder.clone(), empty_folder("state"), "Do not trust");
        story.sees("tree:a.py").screen.double_click("tree:a.py");
        story.sees("front:a.py");
        click_number(&mut story.screen, 0);
        for start in ["shift-f9", "f9", "f8"] {
            story.screen.press(start);
            if story.screen.sees("button:Do not trust") {
                story.screen.click("button:Do not trust");
            }
        }
        assert!(story.screen.sees("program is:") && !story.screen.sees("lower panel"));
        // Once this is done, the backend would have started a program that was asked for before.
        story.screen.type_text("x").press("ctrl-s");
        story.until("saved", |screen| !screen.sees("●:a.py"));
        nothing_is_left(&mut story);
        assert!(!folder.join("it-ran").exists());
        story.end();
    });
}

/// Runs a test again, in a process that has no other children. There, js-debug is one of the user's tools.
fn in_own_process(test: &str, body: impl FnOnce()) {
    if env::var_os(ALONE).is_some() {
        return body();
    }
    let mut command = Command::new(env::current_exe().unwrap());
    command.args([&format!("debugging::{test}"), "--exact", "--nocapture"]).env(ALONE, test);
    if test.ends_with("javascript") {
        let home = empty_folder("home");
        let settings = home.join(".config/superedit");
        fs::create_dir_all(&settings).unwrap();
        let js_debug = env::var("SUPEREDIT_JS_DEBUG").expect("SUPEREDIT_JS_DEBUG names js-debug's dapDebugServer.js");
        let tools = serde_json::json!({ "js-debug": ["node", js_debug] });
        fs::write(settings.join("tools.json"), tools.to_string()).unwrap();
        command.env("HOME", &home).env("USERPROFILE", &home);
    }
    // Not through a pipe: after a failure, a debugger that stayed behind could keep that open for ever.
    let log = empty_folder(&format!("log-{test}")).join("log.txt");
    let file = File::create(&log).unwrap();
    let status = command.stdout(file.try_clone().unwrap()).stderr(file).status().unwrap();
    assert!(status.success(), "{}", fs::read_to_string(&log).unwrap());
}

fn script(source: &str) {
    let folder = real_folder(&format!("debugging-{source}"));
    for name in [source, "neighbour.py"] {
        fs::copy(programs().join(name), folder.join(name)).unwrap();
    }
    let text = fs::read_to_string(folder.join(source)).unwrap();
    let line = text.lines().position(|line| line.contains("= add(40, 2)")).unwrap() as u32;
    let built = build(source, &folder);

    let mut story = Story::open(folder.clone(), empty_folder("state"), "Trust");
    let row = format!("tree:{source}");
    story.sees(&row).screen.double_click(&row);
    story.shows(&text);
    click_number(&mut story.screen, line);
    story.screen.press("shift-f9");
    if let Some(built) = built {
        story.screen.cx.simulate_path_prompt_response(|_| Some(vec![built]));
    }
    story.sees("why:Stopped at a breakpoint");
    story.until("the line is marked", |screen| screen.paused_line() == Some(line));

    // Over the call: its result is there.
    story.screen.press("f8");
    story.sees("why:Stopped after a step");
    if source == "story.js" {
        // There are more variables than fit, and `total` is one of the last.
        story.sees("variable:exports={}").screen.click("variable:exports={}").press(&"down ".repeat(20));
    }
    story.until("the result", |screen| screen.sees("changed:total=43") || screen.sees("variable:total=43"));
    assert!(!story.screen.sees("button:Dismiss"));
    assert!(story.screen.paused_line().is_some_and(|now| now >= line));

    // Again, and now into it.
    story.screen.press("ctrl-f2");
    assert!(story.screen.paused_line().is_none());
    story.sees("program is:Stopped");
    nothing_is_left(&mut story);
    story.screen.press("shift-f9");
    story.sees("why:Stopped at a breakpoint").screen.press("f7");
    let start = text.lines().position(|line| line.contains("first = a + b")).unwrap() as u32;
    story.until("the function", |screen| screen.paused_line().is_some_and(|line| line <= start));
    if story.screen.paused_line() != Some(start) {
        // Zig stops at the head of the function first.
        story.screen.press("f7");
    }
    story.until("the first line of the function", |screen| screen.paused_line() == Some(start));
    story.until("an argument", |screen| ["variable:a=40", "changed:a=40"].iter().any(|name| screen.sees(name)));

    // What an expression gives there, and the value of a name.
    story.screen.click("hint:Work out an expression").type_text("a * b").press("enter");
    story.until("the answer", |screen| screen.sees("variable:a * b=80"));
    story.screen.press("escape end left ctrl-q");
    story.until("the value", |screen| screen.sees("value:b = 2"));
    story.screen.press("escape").click("button:Stop");
    nothing_is_left(&mut story);
    story.end();
    // The language server works in the folder until the backend has ended it, and Windows deletes no folder that is in use.
    let start = Instant::now();
    while let Err(error) = fs::remove_dir_all(&folder) {
        assert!(start.elapsed() < PATIENCE, "{error}");
        thread::sleep(Duration::from_millis(50));
    }
}

/// One test with a breakpoint, to its end. Then the one that fails, where the debugger stops by itself.
#[test]
fn a_test_of_pytest() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    if !Command::new(python).args(["-c", "import pytest, debugpy"]).output().unwrap().status.success() {
        return; // Not everybody has them.
    }
    in_own_process("a_test_of_pytest", || {
        let folder = real_folder("debugging-pytest");
        let text = "def test_right():\n    total = 42\n    assert total\n\n\ndef test_wrong():\n    assert 1 == 2\n";
        fs::write(folder.join("test_a.py"), text).unwrap();
        let mut story = Story::open(folder, empty_folder("state"), "Trust");
        story.sees("tree:test_a.py").screen.double_click("tree:test_a.py");
        story.shows(text).sees("button:Run test_right").is_watched();
        click_number(&mut story.screen, 2);
        story.screen.press("down ctrl-shift-f9");
        story.sees("why:Stopped at a breakpoint");
        story.until("a variable", |screen| screen.paused_line() == Some(2) && screen.sees("variable:total=42"));
        story.screen.press("f9");
        story.sees("button:test_right: passed. Run again");
        // The result comes a moment before the end, and until then the next one cannot start.
        story.until("the end", |screen| !screen.sees("program is:Tests: Running, 1 of 1: 1 passed · test_right"));
        story.screen.press("ctrl-end up ctrl-shift-f9");
        story.sees("why:Stopped because of an error").sees("note:AssertionError: assert 1 == 2");
        story.until("its line", |screen| screen.paused_line() == Some(6));
        story.screen.press("f9");
        story.sees("button:test_wrong: failed. Run again");
        nothing_is_left(&mut story);
        story.end();
    });
}

/// Waits until no debugger and no debugged program is left. Language servers and the Git of the local history
/// may stay: they belong to the open folder.
fn nothing_is_left(story: &mut Story) {
    const OF_THE_FOLDER: [&str; 7] = ["clangd", "git", "ruff", "rust-analyzer", "tsc", "ty", "zls"];
    let folder = story.folder.canonicalize().unwrap();
    let us = format!("PPid:\t{}\n", std::process::id());
    story.until("everything has ended", |_| {
        // Only Linux says this in files. A program whose parent has ended has another one, but still works in the folder.
        !fs::read_dir("/proc").into_iter().flatten().flatten().any(|process| {
            let read = |name: &str| fs::read_to_string(process.path().join(name)).unwrap_or_default();
            let works_there = fs::read_link(process.path().join("cwd")).is_ok_and(|other| other.starts_with(&folder));
            let command = read("cmdline");
            let program = Path::new(command.split('\0').next().unwrap_or_default()).file_name().unwrap_or_default();
            (works_there || read("status").contains(&us))
                && !OF_THE_FOLDER.iter().any(|other| program.to_string_lossy().starts_with(other))
        })
    });
}

/// Makes the program of a source file, unless the debugger runs that itself.
fn build(source: &str, folder: &Path) -> Option<PathBuf> {
    let (_, ending) = source.split_once('.').unwrap();
    let program = folder.join(format!("built{}", env::consts::EXE_SUFFIX));
    let path = program.to_str().unwrap();
    let output = format!("-femit-bin={path}");
    let (compiler, arguments): (_, &[&str]) = match ending {
        "rs" => ("rustc", &["-g", "-o", path]),
        "c" => ("clang", &["-g", "-o", path]),
        "cpp" => ("clang++", &["-g", "-o", path]),
        // Zig's own code generator writes no variables that lldb can read.
        "zig" => ("zig", &["build-exe", "-fllvm", &output]),
        _ => return None,
    };
    let output = Command::new(compiler).args(arguments).arg(source).current_dir(folder).output();
    let output = output.expect("the compiler is installed");
    assert!(output.status.success(), "{output:?}");
    Some(program)
}
