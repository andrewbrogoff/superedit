//! The three real debuggers, with programs in all six languages.
//!
//! These tests need the tools that `ci/install-debuggers.sh` installs, and fail without them.

use crate::fake::{accept, expect_end};
use crate::user::{User, last_event_is_the_end};
use dap::Adapter;
use protocol::{DebugRequest, Event, Failure, Frame, Launch, Response, Step, ToolCommand, Variable};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

fn tool(program: &str, args: &[&str]) -> ToolCommand {
    ToolCommand { program: program.into(), args: args.iter().map(ToString::to_string).collect() }
}

fn debugpy() -> Adapter {
    // Many start an editor in the folder of their program. This one has a `json.py`, which debugpy must not use.
    env::set_current_dir(source("json.py").parent().unwrap()).unwrap();
    Adapter::Debugpy(tool("python", &["-P", "-m", "debugpy.adapter"]), None)
}

fn js_debug() -> Adapter {
    let script = env::var("SUPEREDIT_JS_DEBUG").expect("SUPEREDIT_JS_DEBUG names js-debug's dapDebugServer.js");
    Adapter::JsDebug(tool("node", &[&script]))
}

fn lldb() -> Adapter {
    Adapter::Lldb(tool("lldb-dap", &[]))
}

/// A folder for what the tests build. Unlike the system's temporary folder, its path has no links in it.
fn folder() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

fn source(name: &str) -> PathBuf {
    let programs: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "debugging", "programs", name].iter().collect();
    assert!(programs.exists(), "{programs:?}");
    programs
}

/// Builds a program for lldb-dap to run. Returns the program's path.
fn build(source: &Path) -> String {
    let name = source.file_name().unwrap().to_str().unwrap();
    let program = folder().join(format!("{}{}", name.replace('.', "-"), env::consts::EXE_SUFFIX));
    let mut command = match name.rsplit('.').next().unwrap() {
        "rs" => Command::new("rustc"),
        "c" => Command::new("clang"),
        "cpp" => Command::new("clang++"),
        "zig" => Command::new("zig"),
        other => panic!("no compiler for {other}"),
    };
    if name.ends_with("zig") {
        // Zig's own code generator writes no variables that lldb can read.
        command.args(["build-exe", "-fllvm"]).arg(format!("-femit-bin={}", program.display()));
    } else {
        command.arg("-g").arg("-o").arg(&program);
    }
    let output = command.arg(source).current_dir(folder()).output().expect("the compiler is installed");
    assert!(output.status.success(), "{output:?}");
    program.to_str().unwrap().into()
}

/// The number of the first line that contains `text`, from zero.
fn line_of(source: &Path, text: &str) -> u32 {
    fs::read_to_string(source).unwrap().lines().position(|line| line.contains(text)).unwrap() as u32
}

fn launch(adapter: Adapter, program: &str, args: &[&str], breakpoints: Vec<(String, Vec<u32>)>) -> User {
    let args = args.iter().map(ToString::to_string).collect();
    let launch = Launch { program: program.into(), args, cwd: folder().to_str().unwrap().into(), breakpoints };
    User::launch(adapter, launch).unwrap_or_else(|failure| panic!("{failure:?}"))
}

fn is_at(frame: &Frame, source: &Path, line: u32) -> bool {
    // Debuggers may write the same path in another way, for example with a small drive letter.
    let is_source = |path: &str| fs::canonicalize(path).ok() == Some(fs::canonicalize(source).unwrap());
    frame.place.as_ref().is_some_and(|(path, found)| *found == line && is_source(path))
}

#[track_caller]
fn assert_at(frame: &Frame, source: &Path, line: u32) {
    assert!(is_at(frame, source, line), "{frame:?} is not at line {line} of {source:?}");
}

fn variable<'a>(variables: &'a [Variable], name: &str) -> &'a Variable {
    let found = variables.iter().find(|variable| variable.name == name);
    found.unwrap_or_else(|| panic!("no {name} in {variables:?}"))
}

/// Stops at a breakpoint, steps in, over and out, moves the breakpoint, reads variables and runs to the end.
fn story(adapter: Adapter, source: &Path, program: &str) {
    let knows_exit = !matches!(adapter, Adapter::JsDebug(_));
    let path = source.to_str().unwrap().to_string();
    let call = line_of(source, "= add(40, 2)");
    let comment = line_of(source, "cannot hold a breakpoint");
    // debugpy moves such a breakpoint up, the others down. This also says how many steps later `second` has its value.
    let (moved, steps) = if matches!(adapter, Adapter::Debugpy(..)) { (comment - 1, 2) } else { (comment + 1, 1) };
    let mut user = launch(adapter, program, &["hello"], vec![(path.clone(), vec![call, call + 1])]);

    let pid = user.wait_for(|event| if let Event::DebugStarted { pid } = event { Some(*pid) } else { None });
    assert!(pid.is_some());
    let (thread, reason) = user.wait_for_stop();
    assert_eq!(reason, "breakpoint");
    assert_at(&user.stack(thread)[0], source, call);
    user.wait_for_breakpoints(&path, &[Some(call), Some(call + 1)]);

    // The interface sends the same list again after Undo, and an empty one for any other text that it has open.
    let notes = folder().join("notes.md").to_str().unwrap().to_string();
    for (path, lines) in [(&path, vec![call, call + 1]), (&notes, vec![]), (&path, vec![call + 1, call])] {
        let places = lines.iter().copied().map(Some).collect();
        let before = user.events.len();
        assert_eq!(user.ask(DebugRequest::Breakpoints { path: path.clone(), lines }), Ok(Response::Done));
        let told = user.events[before..].iter().rfind(|event| matches!(event, Event::Breakpoints { .. }));
        assert_eq!(told, Some(&Event::Breakpoints { path: path.clone(), lines: places }));
    }

    user.step(thread, Step::Into);
    let frames = user.stack(thread);
    assert!(frames[0].name.contains("add"), "{frames:?}");
    assert_at(&frames[1], source, call);

    // An edit can bring two into the same line.
    let lines = vec![comment, comment, call + 1];
    assert_eq!(user.ask(DebugRequest::Breakpoints { path: path.clone(), lines }), Ok(Response::Done));
    user.wait_for_breakpoints(&path, &[Some(moved), Some(moved), Some(call + 1)]);
    user.step(thread, Step::Continue);
    assert_at(&user.stack(thread)[0], source, moved);
    let locals = user.locals(thread);
    assert_eq!(["a", "b", "first"].map(|name| variable(&locals, name).value.as_str()), ["40", "2", "42"]);
    look_at_names(&mut user, thread);

    for _ in 0..steps {
        user.step(thread, Step::Over);
    }
    assert_eq!(variable(&user.locals(thread), "second").value, "43");
    user.step(thread, Step::Out);
    let frame = &user.stack(thread)[0];
    assert!(!frame.name.contains("add"), "{frame:?}");

    // The program does not pause at the one that is no longer in the list.
    assert_eq!(user.ask(DebugRequest::Breakpoints { path, lines: vec![comment] }), Ok(Response::Done));
    assert_eq!(user.ask(DebugRequest::Step { thread, step: Step::Continue }), Ok(Response::Done));
    assert_eq!(user.wait_for_end(), knows_exit.then_some(3));
    assert_eq!(user.ask(DebugRequest::Stack { thread }), Err(Failure::Failed("the program has ended".into())));
    assert!(user.output().contains("hello 43"), "{:?}", user.output());
}

/// In the middle of `add`, where `first` is 42. Nobody takes a command of the debugger for an expression.
fn look_at_names(user: &mut User, thread: i64) {
    let [here, caller] = [0, 1].map(|index| user.stack(thread)[index].id);
    let found = user.evaluate(here, "first * 2").unwrap();
    assert_eq!((found.name.as_str(), found.value.as_str()), ("first * 2", "84"));
    assert_eq!(user.value(here, "first").unwrap(), Variable { name: "first".into(), value: "42".into(), reference: 0 });
    for expression in ["first", "b +"] {
        assert!(user.evaluate(caller, expression).is_err(), "{expression}");
    }
    assert!(user.evaluate(here, "nowhere").unwrap_err().contains("nowhere"));
    for command in ["version", "`version", "platform shell echo"] {
        assert!(user.evaluate(here, command).is_err(), "{command}");
    }
    for more in ["first = 1", "first++", "add(1, 2)", "", "first."] {
        assert_eq!(user.value(here, more), Err("only names can be looked up".into()), "{more}");
    }
    assert!(user.value(caller, "first").is_err());
    assert_eq!(user.value(here, "first").unwrap().value, "42");
}

/// Python and JavaScript have a dot where Rust has a reference and lldb wants an arrow. Without `__0`, lldb says 0 for `self.pair.0`.
#[test]
fn names_inside_of_others_are_found_in_each_language() {
    let python = folder().join("inside.py");
    fs::write(&python, "class Shop:\n    items = [7] * 200\nshop = Shop()\nprint(shop)\n").unwrap();
    let javascript = folder().join("inside.js");
    fs::write(&javascript, "const shop = { items: Array(200).fill(7) };\nconsole.log(shop);\n").unwrap();
    let rust = source("inside.rs");
    let built = build(&rust);
    for (adapter, source, program, text, name) in [
        (debugpy(), &python, python.to_str().unwrap(), "print", "shop.items"),
        (js_debug(), &javascript, javascript.to_str().unwrap(), "console", "shop.items"),
        (lldb(), &rust, &built, "first + self", "self.items"),
    ] {
        let lines = vec![line_of(source, text)];
        let is_rust = name.starts_with("self");
        let mut user = launch(adapter, program, &[], vec![(source.to_str().unwrap().into(), lines)]);
        let (thread, _) = user.wait_for_stop();
        let frame = user.stack(thread)[0].id;
        for found in [user.evaluate(frame, name).unwrap(), user.value(frame, name).unwrap()] {
            assert_eq!(found.name, name);
            let elements = user.variables(found.reference);
            let sevens = elements.iter().filter(|element| element.value == "7").count();
            assert!(sevens == 100 && elements.len() < 110, "{name}: {elements:?}");
        }
        if is_rust {
            for ask in [User::evaluate, User::value] {
                assert_eq!(ask(&mut user, frame, "self.pair.1").unwrap().value, "5");
            }
            for refused in ["self.pair.0 + 1", "self.pair .0 + 1"] {
                assert!(user.evaluate(frame, refused).unwrap_err().contains(".__0"), "{refused}");
            }
            assert_eq!(user.evaluate(frame, r#"sizeof("v.1")"#).unwrap().value, "4");
            assert_eq!(user.evaluate(frame, "self.pair.__0 + 1").unwrap().value, "5");
        }
    }
}

/// Only these two wait for ever. lldb gives up after half a second by itself.
#[test]
fn an_expression_that_does_not_end_can_be_stopped() {
    let (python, javascript) = (source("story.py"), source("story.js"));
    for (adapter, source, endless) in
        [(debugpy(), python, "[0 for _ in iter(int, 1)]"), (js_debug(), javascript, "(() => { while (true); })()")]
    {
        let line = line_of(&source, "first = a");
        let path = source.to_str().unwrap();
        let mut user = launch(adapter, path, &["hello"], vec![(path.into(), vec![line])]);
        let (thread, _) = user.wait_for_stop();
        let frame = user.stack(thread)[0].id;
        let number = user.send(DebugRequest::Evaluate { frame, expression: endless.into() });
        thread::sleep(Duration::from_millis(300)); // By now it runs.
        let (start, (answers, events)) = (Instant::now(), user.stop());
        assert_eq!(answers, [(number, Err(Failure::Failed("the program was stopped".into())))]);
        last_event_is_the_end(&events);
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    }
}

#[test]
fn a_program_gets_its_arguments_as_they_are() {
    let sources = [
        ("words.py", "import sys\nprint(*map('[{}]'.format, sys.argv[1:]), sep='')\n"),
        ("words.js", "console.log(process.argv.slice(2).map(word => `[${word}]`).join(''));\n"),
        ("words.c", "#include <stdio.h>\nint main(int n, char **a) { while (*++a) printf(\"[%s]\", *a); }\n"),
    ];
    for ((name, text), adapter) in sources.into_iter().zip([debugpy(), js_debug(), lldb()]) {
        let source = folder().join(name);
        fs::write(&source, text).unwrap();
        let program = if name.ends_with(".c") { build(&source) } else { source.to_str().unwrap().into() };
        let mut user = launch(adapter, &program, &["--name", "", "two words", "--inspect-brk=9"], vec![]);
        user.wait_for_end();
        assert!(user.output().contains("[--name][][two words][--inspect-brk=9]"), "{name}: {:?}", user.output());
    }
}

#[test]
fn python() {
    let source = source("story.py");
    story(debugpy(), &source, source.to_str().unwrap());
}

#[test]
fn javascript() {
    let source = source("story.js");
    story(js_debug(), &source, source.to_str().unwrap());
}

/// Node puts blanks in the place of the types, so each line stays where it is.
#[test]
fn typescript() {
    let source = source("story.ts");
    story(js_debug(), &source, source.to_str().unwrap());
}

#[test]
fn rust() {
    let source = source("story.rs");
    story(lldb(), &source, &build(&source));
}

#[test]
fn c() {
    let source = source("story.c");
    story(lldb(), &source, &build(&source));
}

#[test]
fn cpp() {
    let source = source("story.cpp");
    story(lldb(), &source, &build(&source));
}

#[test]
fn zig() {
    let source = source("story.zig");
    story(lldb(), &source, &build(&source));
}

/// Counts the files that a js-debug with this number has in the temporary folder. It deletes them if it is asked to end.
fn sockets_of(js_debug: u32) -> usize {
    let start = format!("node-cdp.{js_debug}-");
    let files = fs::read_dir(env::temp_dir()).unwrap().flatten();
    files.filter(|file| file.file_name().to_string_lossy().starts_with(&start)).count()
}

/// Sets a breakpoint while the program runs, then stops the program while it is paused, and once more while it runs.
/// The child of the program must end too.
fn endless(adapter: Adapter, source: &Path, program: &str) {
    let path = source.to_str().unwrap().to_string();
    let line = line_of(source, "turn += 1");
    let is_js_debug = matches!(adapter, Adapter::JsDebug(_));
    for pause in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let mut user = launch(adapter.clone(), program, &[&port], vec![]);
        let pid = user.wait_for(|event| if let Event::DebugStarted { pid } = event { *pid } else { None });
        let mut program = BufReader::new(accept(&listener));
        let mut directory = String::new();
        program.read_line(&mut directory).unwrap();
        let mut child = BufReader::new(accept(&listener));
        child.read_line(&mut String::new()).unwrap();
        assert_eq!(fs::canonicalize(directory.trim_end()).unwrap(), fs::canonicalize(folder()).unwrap());
        if pause {
            let request = DebugRequest::Breakpoints { path: path.clone(), lines: vec![line] };
            assert_eq!(user.ask(request), Ok(Response::Done));
            let (thread, _) = user.wait_for_stop();
            assert_at(&user.stack(thread)[0], source, line);
            user.wait_for_breakpoints(&path, &[Some(line)]);
        }
        assert_eq!(sockets_of(pid), usize::from(cfg!(unix) && is_js_debug));
        let start = Instant::now();
        let events = user.stop().1;
        last_event_is_the_end(&events);
        // On a busy computer js-debug may need longer than we wait for it.
        assert!(sockets_of(pid) == 0 || start.elapsed() > Duration::from_secs(2), "js-debug could not tidy up");
        assert_eq!(events.last(), Some(&Event::DebugEnded { exit: None }), "it was stopped, so its code says nothing");
        expect_end(program.into_inner());
        expect_end(child.into_inner());
    }
}

#[test]
fn a_running_python_program_can_be_paused_and_stopped() {
    let source = source("endless.py");
    endless(debugpy(), &source, source.to_str().unwrap());
}

#[test]
fn a_running_javascript_program_can_be_paused_and_stopped() {
    let source = source("endless.js");
    endless(js_debug(), &source, source.to_str().unwrap());
}

#[test]
fn a_running_compiled_program_can_be_paused_and_stopped() {
    let source = source("endless.rs");
    endless(lldb(), &source, &build(&source));
}

/// js-debug and its program share a process group, or a job on Windows. Only the program and js-debug end here.
#[test]
fn what_a_javascript_program_leaves_running_goes_on() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let mut user = launch(js_debug(), source("endless.js").to_str().unwrap(), &[&port], vec![]);
    let program = accept(&listener);
    let mut child = BufReader::new(accept(&listener));
    child.read_line(&mut String::new()).unwrap();
    // The program ends by itself when we let go of it.
    drop(program);
    user.wait_for_end();
    user.stop();
    child.get_mut().write_all(b"still here?\n").unwrap();
    let mut echo = String::new();
    child.read_line(&mut echo).unwrap();
    assert_eq!(echo, "still here?\n");
}

/// Left to themselves, both debuggers make the program wait forever for its first child.
#[test]
fn programs_that_start_others_run_to_their_end() {
    for (adapter, name) in [(debugpy(), "children.py"), (js_debug(), "children.js")] {
        let mut user = launch(adapter, source(name).to_str().unwrap(), &[], vec![]);
        user.wait_for_end();
        assert!(user.output().contains("the child has ended"), "{name}: {:?}", user.output());
    }
}

/// As with `uv run python …`. debugpy needs a real Python to start the program, and must not be told to use the other tool.
#[cfg(unix)]
#[test]
fn a_debugger_that_starts_through_another_tool_runs_a_program_in_its_own_python() {
    let through_env = tool("env", &["-u", "NOTHING", "python", "-P", "-m", "debugpy.adapter"]);
    let python =
        dap::Python { interpreter: "python".into(), variables: vec![("CHILD_SAYS", "hello from the child".into())] };
    let adapter = Adapter::Debugpy(through_env, Some(python));
    let mut user = launch(adapter, source("children.py").to_str().unwrap(), &[], vec![]);
    user.wait_for_end();
    assert!(user.output().contains("hello from the child"), "{:?}", user.output());
}

/// As with `python -m calendar 2026`.
#[test]
fn a_module_of_python_runs_by_its_name() {
    let mut user = launch(debugpy(), "calendar", &["2026"], vec![]);
    user.wait_for_end();
    assert!(user.output().contains("December"), "{:?}", user.output());
}

/// js-debug says that something ended when the program shuts it out, and again when the program itself ends.
#[test]
fn a_javascript_program_that_shuts_the_debugger_out_runs_to_its_end() {
    let mut user = launch(js_debug(), source("detached.js").to_str().unwrap(), &[], vec![]);
    user.wait_for_end();
    assert!(user.output().contains("still here"), "{:?}", user.output());
}

/// Asked for everything at once, both debuggers need so long that the session seems frozen.
#[test]
fn a_large_array_shows_its_first_elements() {
    let (js, c) = (source("large.js"), source("large.c"));
    let (js_line, c_line) = (line_of(&js, "console.log"), line_of(&c, "return add(pair)"));
    let c_program = build(&c);
    for (adapter, source, program, line, length, first) in
        [(js_debug(), &js, js.to_str().unwrap(), js_line, 100_000, "0"), (lldb(), &c, &c_program, c_line, 20_000, "5")]
    {
        let mut user = launch(adapter, program, &[], vec![(source.to_str().unwrap().into(), vec![line])]);
        let (thread, _) = user.wait_for_stop();
        let locals = user.locals(thread);
        let is_whole = |elements: &[Variable]| elements.iter().all(|element| element.name != "…");
        let hundred = user.variables(variable(&locals, "hundred").reference);
        let elements = hundred.iter().filter(|element| element.name.trim_matches(['[', ']']).parse::<u32>().is_ok());
        assert!(is_whole(&hundred) && elements.count() == 100, "{hundred:?}");
        let elements = user.variables(variable(&locals, "large").reference);
        assert_eq!(elements[0].value, first);
        assert!((100..=102).contains(&elements.len()), "{}", elements.len());
        assert_eq!(elements.last().unwrap().value, format!("only the first 100 of {length} are shown"));
        // lldb-dap gives this the number that the large array had.
        user.step(thread, Step::Into);
        let locals = user.locals(thread);
        let small = user.variables(variable(&locals, "small").reference);
        assert!(is_whole(&small), "{small:?}");
        assert_eq!(["first", "second"].map(|name| variable(&small, name).value.as_str()), ["1", "2"]);
    }
}

/// The stack has far more functions than can be listed in one answer.
#[test]
fn a_crash_deep_in_a_recursion_shows_the_newest_functions() {
    let source = source("recursion.c");
    let mut user = launch(lldb(), &build(&source), &[], vec![]);
    let (thread, _) = user.wait_for_stop();
    let frames = user.stack(thread);
    assert_eq!(frames.len(), 1000);
    let others: Vec<_> = frames.iter().filter(|frame| !frame.name.contains("deeper")).collect();
    assert!(others.is_empty(), "{} others: {:?}", others.len(), &others[..others.len().min(5)]);
}

/// An error that the program handles itself does not. Neither does `sys.exit(3)`, which is an error for Python: see [`story`].
#[test]
fn an_error_that_nobody_handles_pauses_the_program_where_it_happened() {
    let (python, javascript, rust) = (source("error.py"), source("error.js"), source("error.rs"));
    let thrown = source("thrown.js");
    let built = build(&rust);
    for (adapter, source, program, text, expected) in [
        (debugpy(), &python, python.to_str().unwrap(), "return json.loads", "JSONDecodeError: Expecting value: line 1"),
        (js_debug(), &javascript, javascript.to_str().unwrap(), "const fail", "TypeError: Cannot read properties of"),
        // This is not the end of a step.
        (js_debug(), &thrown, thrown.to_str().unwrap(), "throw", "an error: \"step\""),
        (lldb(), &rust, &built, "number.expect", "a panic"),
    ] {
        let mut user = launch(adapter, program, &[], vec![]);
        let (thread, reason) = user.wait_for_stop();
        assert!(reason.starts_with(expected), "{reason}");
        let (frames, line) = (user.stack(thread), line_of(source, text));
        assert!(frames.iter().any(|frame| is_at(frame, source, line)), "{frames:?}");
        assert_eq!(user.ask(DebugRequest::Step { thread, step: Step::Continue }), Ok(Response::Done));
        user.wait_for_end();
        assert!(user.output().contains("went on"), "{:?}", user.output());
    }
}

#[test]
fn a_debugger_that_cannot_start_says_why() {
    let reason = |adapter, program: &str| {
        let launch = Launch { program: program.into(), args: vec![], cwd: ".".into(), breakpoints: vec![] };
        match User::launch(adapter, launch).err().unwrap() {
            (Failure::Failed(reason), events) => {
                // Only js-debug has a number that somebody must know from the start.
                assert!(
                    events.is_empty() || matches!(events[..], [Event::DebugStarted { .. }, Event::DebugEnded { .. }])
                );
                reason
            }
            other => panic!("{other:?}"),
        }
    };
    let missing = reason(Adapter::Debugpy(tool("python", &["-m", "no_such_debugger"]), None), "a.py");
    assert!(missing.contains("No module named no_such_debugger"), "{missing}");
    let missing = reason(Adapter::JsDebug(tool("node", &["no-such-debugger.js"])), "a.js");
    assert!(missing.contains("Cannot find module"), "{missing}");
    let missing = reason(lldb(), "/no/such/program");
    assert!(missing.contains("does not exist"), "{missing}");
}
