//! Debugs programs through a backend: first with the pretend debugger of the `dap` crate, then with the three real ones.
//!
//! The backend runs in a process of its own, because it must find other tools than this one.

use crate::git::Home;
use crate::program_run::run;
use crate::support::{Interface, PATIENCE, empty_folder, text_of};
use crate::test_run::{debug_test, run_tests};
use crate::{end, start};
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::{self, Config};
use protocol::{DebugRequest, Event, Failure, Launch, Request, Response, Step, TestRunner, TestScope};
use serde_json::json;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

/// Starts a backend whose user has these settings, and opens a trusted folder. Each tool in `path` is on `PATH`.
pub fn start_backend(name: &str, tools: &serde_json::Value, path: Option<&Path>) -> (Child, Interface, PathBuf) {
    start_in_home(&Home::new(name, ""), tools, path)
}

pub fn start_in_home(home: &Home, tools: &serde_json::Value, path: Option<&Path>) -> (Child, Interface, PathBuf) {
    home.set_tools(tools);
    let project = home.0.join("project");
    fs::create_dir(&project).unwrap();
    let mut program = home.command();
    // Many start an editor in the folder of their program. The one who runs the tests may use an environment of their own,
    // and an empty name means none.
    program.current_dir(&project).env("VIRTUAL_ENV", "").env("PYTHONPATH", "of the user");
    if let Some(path) = path {
        program.env("PATH", path);
    }
    let (child, mut interface) = start(&mut program);
    interface.open(&project, true);
    (child, interface, project)
}

/// The command for this program as a debugger that does these tricks. `fake_adapter.rs` explains them.
fn fake(tricks: &[&str]) -> Vec<String> {
    let program = text_of(&env::current_exe().unwrap());
    [&[program.as_str(), "--debugger"], tricks].concat().into_iter().map(String::from).collect()
}

pub fn launch(program: &str) -> Request {
    let cwd = env!("CARGO_TARGET_TMPDIR").into();
    Request::Debug(DebugRequest::Launch(Launch { program: program.into(), args: vec![], cwd, breakpoints: vec![] }))
}

pub fn stop() -> Request {
    Request::Debug(DebugRequest::Stop)
}

pub fn stack() -> Request {
    Request::Debug(DebugRequest::Stack { thread: 7 })
}

pub fn failed(reason: &str) -> Result<Response, Failure> {
    Err(Failure::Failed(reason.into()))
}

fn is_start(event: &Event) -> bool {
    matches!(event, Event::DebugStarted { .. })
}

pub fn is_end(event: &Event) -> bool {
    matches!(event, Event::DebugEnded { .. })
}

pub fn one_after_another() {
    let (child, mut interface, _) =
        start_backend("one-after-another", &json!({ "lldb-dap": fake(&["continue:end"]) }), None);
    let none = failed("no program is being debugged");
    assert_eq!(interface.ask(stack()), none);
    assert_eq!(interface.ask(stop()), Ok(Response::Done));

    assert_eq!(interface.ask(launch("first")), Ok(Response::Done));
    assert_eq!(interface.ask(launch("second")), failed("a program is already being debugged"));
    assert!(matches!(interface.ask(stack()), Ok(Response::Frames(_))), "the first program goes on");
    let again = [stop(), launch("first")].map(|request| interface.request(request));
    assert_eq!(again.map(|id| interface.answer(id)), [Ok(Response::Done), Ok(Response::Done)]);

    let step = DebugRequest::Step { thread: 7, step: Step::Continue };
    assert_eq!(interface.ask(Request::Debug(step)), Ok(Response::Done));
    let starts_and_ends: Vec<_> =
        (0..4).map(|_| interface.wait_for(|event| is_start(event) || is_end(event))).collect();
    assert_eq!(starts_and_ends.iter().map(is_start).collect::<Vec<_>>(), [true, false, true, false]);
    assert_eq!(interface.ask(stack()), failed("the program has ended"));
    // The user can start it again as soon as they see that it has ended.
    assert_eq!(interface.ask(launch("first")), Ok(Response::Done));
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    assert_eq!(interface.ask(stack()), none);
    end(child, interface);
}

/// Looks at all news so far. Nothing may be running any more.
fn starts_and_ends_take_turns(interface: &mut Interface) {
    interface.has_news();
    let news: Vec<_> = interface.news.drain(..).filter(|event| is_start(event) || is_end(event)).collect();
    assert!(news.len().is_multiple_of(2), "{news:?}");
    assert!(news.chunks(2).all(|pair| is_start(&pair[0]) && is_end(&pair[1])), "{news:?}");
}

/// The first launch fails, but its debugger takes a moment to end. Some of the others come in that moment.
pub fn during_the_end() {
    let tools = json!({ "js-debug": fake(&["launch:refuse", "terminate:slow"]), "lldb-dap": fake(&[]) });
    let (child, mut interface, _) = start_backend("during-the-end", &tools, None);
    let mut launches = vec![interface.request(launch("a.js"))];
    let start = Instant::now();
    while interface.news.iter().filter(|event| is_start(event)).count() < 2 {
        assert!(start.elapsed() < PATIENCE, "the second program did not start");
        launches.push(interface.request(launch("program")));
        thread::sleep(Duration::from_millis(5));
        interface.has_news();
    }
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    assert_eq!(interface.answer(launches[0]), failed("I refuse"));
    let started = launches[1..].iter().filter(|id| interface.answer(**id).is_ok()).count();
    assert_eq!(started, 1);
    starts_and_ends_take_turns(&mut interface);
    end(child, interface);
}

/// Whatever is asked, and however fast: each request gets one answer, which `Interface` checks, and starts and ends take turns.
pub fn any_order() {
    let tools = json!({
        "lldb-dap": fake(&["continue:end"]),
        "js-debug": fake(&["launch:refuse"]),
        PYTHON: fake(&["configurationDone:die"]),
    });
    let (child, interface, project) = start_backend("any-order", &tools, None);
    fs::write(project.join("pytest.py"), "").unwrap();
    let interface = std::cell::RefCell::new(interface);
    let open = Request::OpenFolder { path: text_of(&project), trusted: true, chosen: Vec::new(), history: None };
    let step = Request::Debug(DebugRequest::Step { thread: 7, step: Step::Continue });
    let programs = ["program", "program", "a.js", "a.py"].map(launch);
    let test = debug_test(&project.join("test_a.py"), "test_a", &[]);
    fs::write(project.join("plain.py"), "").unwrap();
    let plain = ["plain.py", "gone"].map(|name| run(&project.join(name), &[]));
    let requests =
        [&programs[..], &plain, &[test, run_tests(TestRunner::Pytest), stop(), stack(), step, open.clone()]].concat();
    let strategy = prop::collection::vec((select(requests.to_vec()), any::<bool>()), 0..12);
    // All cases share a backend, so after a failure a shorter example would say nothing.
    let config = Config { cases: 60, max_shrink_iters: 0, failure_persistence: None, ..Config::default() };
    let mut runner = test_runner::TestRunner::new(config);
    let result = runner.run(&strategy, |requests| {
        let mut interface = interface.borrow_mut();
        let mut waiting = Vec::new();
        for (request, is_patient) in requests {
            let id = interface.request(request);
            if is_patient {
                let _ = interface.answer(id);
            } else {
                waiting.push(id);
            }
        }
        // The folder is opened again, so nothing of this round may be left. The answer to `Stop` comes after all that.
        let last = [open.clone(), stop()].map(|request| interface.request(request));
        waiting.extend(last);
        for id in waiting {
            let _ = interface.answer(id);
        }
        starts_and_ends_take_turns(&mut interface);
        Ok(())
    });
    result.unwrap();
    end(child, interface.into_inner());
}

/// The debuggers here are stuck, at the start or later when they already have a program. They do not end by themselves.
pub fn stuck_debuggers() {
    for (freeze, has_program) in [("launch:freeze", false), ("stackTrace:freeze", true)] {
        for (index, ending) in ["stop", "another folder"].into_iter().enumerate() {
            let (listener, tools) = fake_with_program(freeze);
            let name = format!("stuck-{has_program}-{index}");
            let (child, mut interface, project) = start_backend(&name, &tools, None);
            let mut requests = vec![interface.request(launch("program"))];
            let mut witnesses = vec![accept(&listener)];
            if has_program {
                witnesses.push(accept(&listener));
                assert_eq!(interface.answer(requests.remove(0)), Ok(Response::Done));
            }
            requests.push(interface.request(stack()));
            // The rest of the backend does not notice.
            let read = Request::ReadDir { path: text_of(&project) };
            assert_eq!(interface.ask(read), Ok(Response::Entries(vec![])));

            if ending == "stop" {
                assert_eq!(interface.ask(stop()), Ok(Response::Done));
            } else {
                interface.open(&project, false);
            }
            for request in requests {
                // If the backend had waited until the debugger's time was over, this would say so.
                assert_eq!(interface.answer(request), failed("the program was stopped"), "{freeze}, {ending}");
            }
            witnesses.into_iter().for_each(expect_end);
            end(child, interface);
        }
    }
}

pub fn end_of_the_backend() {
    let (listener, tools) = fake_with_program("no:trick");
    let (child, mut interface, _) = start_backend("end-of-the-backend", &tools, None);
    assert_eq!(interface.ask(launch("program")), Ok(Response::Done));
    let witnesses = [accept(&listener), accept(&listener)];
    end(child, interface);
    witnesses.into_iter().for_each(expect_end);
}

/// Settings for a pretend debugger with a program. First the debugger connects to the listener, and then the program.
pub fn fake_with_program(trick: &str) -> (TcpListener, serde_json::Value) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let program = format!("program:{}", listener.local_addr().unwrap());
    (listener, json!({ "lldb-dap": fake(&[trick, &program]) }))
}

pub fn missing_debuggers() {
    let empty = empty_folder("no-debuggers");
    let (child, mut interface, _) = start_backend("missing-debuggers", &json!({}), Some(&empty));
    for (program, tool, hint) in [
        ("a.py", PYTHON, "pip install debugpy"),
        ("a.js", "js-debug", "vscode-js-debug/releases"),
        ("a.mjs", "js-debug", "tools.json"),
        ("a.cjs", "js-debug", "Node"),
        ("a", "lldb-dap", "lldb.llvm.org"),
        ("a.exe", "lldb-dap", "tools.json"),
    ] {
        let answer = interface.ask(launch(program));
        let Err(Failure::Unsupported(reason)) = answer else { panic!("{program}: {answer:?}") };
        assert!(reason.starts_with(&format!("{tool} was not found on PATH. ")) && reason.contains(hint), "{reason}");
    }
    end(child, interface);

    // Here the user must correct the setting, and not install something.
    let (child, mut interface, _) = start_backend("wrong-setting", &json!({ "lldb-dap": [] }), Some(&empty));
    assert_eq!(interface.ask(launch("a")), failed("tools.json gives no program for lldb-dap"));
    end(child, interface);
}

/// Before a program with types starts, Node is asked whether it can leave them out. Meanwhile the user can change their mind.
pub fn stopped_before_the_start() {
    let home = Home::new("stopped-before-the-start", "");
    let node = "require('fs').writeFileSync(process.argv.includes('--print') ? 'asked' : 'ran', ''); setTimeout(() => {}, 60000);";
    fs::write(home.0.join("node.cjs"), node).unwrap();
    fs::write(home.0.join("a.ts"), "").unwrap();
    home.set_tools(&json!({ "node": ["node", "node.cjs"] }));
    let (child, mut interface) = start(&mut home.command());
    interface.open(&home.0, true);
    let start = interface.request(run(&home.0.join("a.ts"), &[]));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("asked")));
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    assert_eq!(interface.answer(start), failed("the program was stopped"));
    assert!(!home.0.join("ran").exists());
    end(child, interface);
}

/// With this option, each Node that can leave out types is like an older one.
pub fn node_without_types() {
    let home = Home::new("node-without-types", "");
    home.set_tools(&json!({ "js-debug": fake(&["launch:refuse"]) }));
    let reached = failed("I refuse");
    for (options, can) in [("--no-experimental-strip-types", false), ("", true)] {
        let (child, mut interface) = start(home.command().env("NODE_OPTIONS", options));
        interface.open(&home.0, true);
        for (program, is_typed) in [("a.js", false), ("a.ts", true), ("a.mts", true), ("a.cts", true)] {
            let answer = interface.ask(launch(program));
            if is_typed && !can {
                let Err(Failure::Failed(reason)) = &answer else { panic!("{program}: {answer:?}") };
                assert!(reason.contains("cannot run TypeScript") && reason.contains("22.18"), "{reason}");
            } else {
                assert_eq!(answer, reached, "{program} with {options:?}");
            }
        }
        for program in ["a.jsx", "a.tsx"] {
            for start in [launch(program), run(Path::new(program), &[])] {
                let answer = interface.ask(start);
                assert!(matches!(&answer, Err(Failure::Failed(reason)) if reason.contains("tags")), "{answer:?}");
            }
        }
        // Without a debugger too.
        let program = home.0.join("plain.ts");
        fs::write(&program, "process.exit(3 as number);").unwrap();
        let answer = interface.ask(run(&program, &[]));
        if can {
            assert_eq!(answer, Ok(Response::Done));
            // The debuggers that refused have told of an end too.
            interface.wait_for(|event| matches!(event, Event::DebugEnded { exit: Some(3) }));
        } else {
            assert!(matches!(&answer, Err(Failure::Failed(reason)) if reason.contains("22.18")), "{answer:?}");
        }
        for (name, is_typed) in [("a.test.js", false), ("a.test.ts", true)] {
            let file = home.0.join(name);
            fs::write(&file, "const a = 1;").unwrap();
            for scope in [TestScope::File(text_of(&file)), TestScope::Named { path: text_of(&file), name: "a".into() }]
            {
                let answer = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Node, scope)));
                let is_right = match &answer {
                    Err(Failure::Failed(reason)) => is_typed && !can && reason.contains("cannot run TypeScript"),
                    answer => matches!(answer, Ok(Response::TestsStarted { .. })) && (can || !is_typed),
                };
                assert!(is_right, "{name}, {can}: {answer:?}");
                assert_eq!(interface.ask(stop()), Ok(Response::Done));
            }
        }
        end(child, interface);
    }
}

/// The programs that the tests of the `dap` crate debug.
pub fn programs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("dap").join("tests/debugging/programs")
}

fn real_js_debug() -> serde_json::Value {
    let js_debug = env::var("SUPEREDIT_JS_DEBUG").expect("SUPEREDIT_JS_DEBUG names js-debug's dapDebugServer.js");
    json!({ "js-debug": ["node", js_debug] })
}

pub const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Says which environment it runs in, and so does another Python that it starts by name.
const WHERE: &str = r#"
import os, subprocess, sys
print(sys.prefix, flush=True)
if len(sys.argv) == 1:
    print(os.environ.get("VIRTUAL_ENV"), flush=True)
    subprocess.run(f'python "{__file__}" again', shell=True)
"#;

/// None of these environments has debugpy.
pub fn python_environments() {
    let (child, mut interface, project) = start_backend("python environments", &json!({}), None);
    let make = |folder: &Path| {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("where.py"), WHERE).unwrap();
        let mut python = Command::new(PYTHON);
        let status = python.args(["-m", "venv", "--without-pip", ".venv"]).current_dir(folder).status().unwrap();
        assert!(status.success());
    };
    // Returns the environment of the program, the one it was told, and the one of the Python that it starts.
    let run = |interface: &mut Interface, folder: &Path| {
        let program = folder.join("where.py");
        let mut output = String::new();
        // Under the debugger, and without it.
        for start in [launch(&text_of(&program)), crate::program_run::run(&program, &[])] {
            assert_eq!(interface.ask(start), Ok(Response::Done));
            interface.wait_for(|event| {
                if let Event::Output { text } = event {
                    output += text;
                }
                is_end(event)
            });
        }
        output.lines().map(|line| fs::canonicalize(line).unwrap_or_else(|_| line.into())).collect::<Vec<_>>()
    };
    let environment = |folder: &Path| vec![fs::canonicalize(folder.join(".venv")).unwrap(); 6];

    let part = project.join("part");
    let elsewhere = project.with_file_name("elsewhere");
    make(&part);
    make(&elsewhere);
    // The program runs in the debugger's own Python, because only the open folder counts.
    assert_eq!(run(&mut interface, &part)[1], Path::new(""));
    make(&project);
    assert_eq!(run(&mut interface, &project), environment(&project));
    assert_eq!(run(&mut interface, &part), environment(&project));
    // What the user chose comes before that, from the next start on.
    let choose =
        |choice: Option<&Path>| Request::ChooseEnvironment { language: "Python".into(), choice: choice.map(text_of) };
    assert_eq!(interface.ask(choose(Some(&elsewhere.join(".venv")))), Ok(Response::Done));
    assert_eq!(run(&mut interface, &project), environment(&elsewhere));
    assert_eq!(interface.ask(choose(None)), Ok(Response::Done));
    assert_eq!(run(&mut interface, &project), environment(&project));

    // As after an update that took the old Python away. The first is what remains on Windows.
    let broken = project.join(".venv");
    let python = broken.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    let refuses = |interface: &mut Interface| {
        let program = project.join("where.py");
        for start in [launch(&text_of(&program)), crate::program_run::run(&program, &[])] {
            let answer = interface.ask(start);
            let Err(Failure::Failed(reason)) = &answer else { panic!("{answer:?}") };
            assert!(reason.starts_with(&format!("The Python environment {} is broken", text_of(&broken))), "{reason}");
        }
    };
    let settings = fs::read_to_string(broken.join("pyvenv.cfg")).unwrap();
    for wrong in [&*format!("home = {}\n", text_of(&project.join("gone"))), "version = 3.14\n"] {
        fs::write(broken.join("pyvenv.cfg"), wrong).unwrap();
        refuses(&mut interface);
    }
    fs::write(broken.join("pyvenv.cfg"), settings).unwrap();
    assert_eq!(run(&mut interface, &project), environment(&project));
    fs::remove_file(&python).unwrap();
    refuses(&mut interface);
    #[cfg(unix)]
    {
        // The user can stop the start of a Python that hangs.
        fs::write(&python, "#!/bin/sh\necho $$ > \"$0.runs\"\nwhile [ -e \"$0.hangs\" ]; do sleep 0.1; done\n")
            .unwrap();
        fs::set_permissions(&python, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let hangs = python.with_added_extension("hangs");
        fs::write(&hangs, "").unwrap();
        let id = interface.request(launch(&text_of(&project.join("where.py"))));
        let wait_until = |is_so: &dyn Fn() -> bool| {
            let end = Instant::now() + PATIENCE;
            while !is_so() {
                assert!(Instant::now() < end, "the Python did not start, or it did not end");
                thread::sleep(Duration::from_millis(20));
            }
        };
        let number = || fs::read_to_string(python.with_added_extension("runs")).unwrap_or_default();
        wait_until(&|| number().ends_with('\n'));
        assert_eq!(interface.ask(stop()), Ok(Response::Done));
        assert_eq!(interface.answer(id), failed("the program was stopped"));
        let is_running = || Command::new("kill").args(["-0", number().trim()]).output().unwrap().status.success();
        wait_until(&|| !is_running());
        fs::remove_file(&hangs).unwrap();

        fs::remove_dir_all(&broken).unwrap();
        std::os::unix::fs::symlink("gone", &broken).unwrap();
        refuses(&mut interface);
        fs::remove_file(&broken).unwrap();
        // This is not an environment.
        fs::write(&broken, "").unwrap();
        assert_eq!(run(&mut interface, &project)[1], Path::new(""));
        fs::remove_file(&broken).unwrap();
    }
    end(child, interface);

    // The environment in which the user started superedit comes first, also if the folder has a good one.
    make(&project);
    let home = Home(project.parent().unwrap().into());
    // This user starts debugpy through another program.
    #[cfg(unix)]
    home.set_tools(&json!({ PYTHON: ["env", "-u", "NOTHING", PYTHON, "-P", "-m", "debugpy.adapter"] }));
    let (child, mut interface) = start(home.command().env("VIRTUAL_ENV", elsewhere.join(".venv")));
    interface.open(&project, true);
    assert_eq!(run(&mut interface, &project), environment(&elsewhere));
    assert_eq!(reasons(&mut interface), ["VIRTUAL_ENV named it when superedit was started", "in the open folder"]);
    // It may be the good environment of another project, so nobody is told to delete anything in this one.
    fs::remove_dir_all(elsewhere.join(".venv")).unwrap();
    let answer = interface.ask(launch(&text_of(&project.join("where.py"))));
    let Err(Failure::Failed(reason)) = &answer else { panic!("{answer:?}") };
    assert!(reason.contains("started with VIRTUAL_ENV") && !reason.contains("Delete"), "{reason}");
    end(child, interface);

    // Mostly the user has activated the environment of this very folder. It is offered once.
    let (child, mut interface) = start(home.command().env("VIRTUAL_ENV", project.join(".venv")));
    interface.open(&project, true);
    assert_eq!(reasons(&mut interface), ["VIRTUAL_ENV named it when superedit was started"]);
    end(child, interface);
}

/// Why each Python environment that can be chosen was found.
fn reasons(interface: &mut Interface) -> Vec<String> {
    let answer = interface.ask(Request::Environment { language: "Python".into() });
    let Ok(Response::Environment { offers, .. }) = answer else { panic!("{answer:?}") };
    offers[1..].iter().map(|offer| offer.about.rsplit(" · ").next().unwrap().to_owned()).collect()
}

/// js-debug does not say which process it started, so when it is gone, nobody could end that by its number. Its program ignores
/// polite requests, and so does what that has started.
pub fn lost_js_debug() {
    let kill: &[&str] = if cfg!(windows) { &["taskkill", "/F", "/PID"] } else { &["kill", "-KILL"] };
    let freeze: &[&str] = &["kill", "-STOP"];
    // Windows cannot freeze programs.
    for (index, disable) in [kill, freeze].into_iter().take(if cfg!(windows) { 1 } else { 2 }).enumerate() {
        let (child, mut interface, project) = start_backend(&format!("lost-js-debug-{index}"), &real_js_debug(), None);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let launch = Launch {
            program: text_of(&programs().join("endless.js")),
            args: vec![listener.local_addr().unwrap().port().to_string()],
            cwd: text_of(&project),
            breakpoints: vec![],
        };
        assert_eq!(interface.ask(Request::Debug(DebugRequest::Launch(launch))), Ok(Response::Done));
        let programs = [accept(&listener), accept(&listener)];
        let Event::DebugStarted { pid: Some(js_debug) } = interface.wait_for(is_start) else { panic!("no number") };
        let status = Command::new(disable[0]).args(&disable[1..]).arg(js_debug.to_string()).status().unwrap();
        assert!(status.success());
        interface.open(&project, false);
        interface.wait_for(is_end);
        programs.into_iter().for_each(expect_end);
        end(child, interface);
    }
}

/// Needs the tools that `ci/install-debuggers.sh` installs, and fails without them.
pub fn all_seven_languages() {
    let (child, mut interface, project) = start_backend("seven-languages", &real_js_debug(), None);
    let programs = programs();
    // debugpy must not use this one, which fails.
    fs::copy(programs.join("json.py"), project.join("json.py")).unwrap();
    for name in ["story.py", "story.js", "story.ts", "story.rs", "story.c", "story.cpp", "story.zig"] {
        let source = programs.join(name);
        let path = text_of(&source);
        let text = fs::read_to_string(&source).unwrap();
        let line = text.lines().position(|line| line.contains("= add(40, 2)")).unwrap() as u32;
        let program = build(&source, &project);
        let breakpoints = vec![(path, vec![line])];
        let launch = Launch { program: text_of(&program), args: vec![], cwd: text_of(&project), breakpoints };
        assert_eq!(interface.ask(Request::Debug(DebugRequest::Launch(launch))), Ok(Response::Done), "{name}");
        let Event::Stopped { thread, reason } =
            interface.wait_for(|event| matches!(event, Event::Stopped { .. }) || is_end(event))
        else {
            panic!("{name} ended without a stop");
        };
        assert_eq!(reason, "breakpoint", "{name}");
        let Ok(Response::Frames(frames)) = interface.ask(Request::Debug(DebugRequest::Stack { thread })) else {
            panic!("{name} has no stack");
        };
        let (path, found) = frames[0].place.as_ref().unwrap();
        // Debuggers may write the same path in another way.
        assert_eq!(fs::canonicalize(path).unwrap(), fs::canonicalize(&source).unwrap());
        assert_eq!(*found, line, "{name}");
        assert_eq!(interface.ask(stop()), Ok(Response::Done));
        interface.wait_for(is_end);
    }
    end(child, interface);
}

/// Gives the program to debug: the source itself, or what a compiler makes of it.
fn build(source: &Path, folder: &Path) -> PathBuf {
    let compiler: &[&str] = match source.extension().unwrap().to_str().unwrap() {
        "rs" => &["rustc", "-g", "-o"],
        "c" => &["clang", "-g", "-o"],
        "cpp" => &["clang++", "-g", "-o"],
        // Zig's own code generator writes no variables that lldb can read.
        "zig" => &["zig", "build-exe", "-fllvm"],
        _ => return source.into(),
    };
    let program = folder.join(source.file_name().unwrap()).with_extension(format!("built{}", env::consts::EXE_SUFFIX));
    let mut command = Command::new(compiler[0]);
    command.args(&compiler[1..]);
    if compiler[0] == "zig" {
        command.arg(format!("-femit-bin={}", program.display()))
    } else {
        command.arg(&program)
    };
    let output = command.arg(source).current_dir(folder).output().expect("the compiler is installed");
    assert!(output.status.success(), "{output:?}");
    program
}

/// Waits until a program connects to the test.
pub fn accept(listener: &TcpListener) -> TcpStream {
    let listener = listener.try_clone().unwrap();
    let (send, connected) = mpsc::channel();
    thread::spawn(move || send.send(listener.accept()));
    let (program, _) = connected.recv_timeout(PATIENCE).expect("a program connects").unwrap();
    program.set_read_timeout(Some(PATIENCE)).unwrap();
    program
}

/// Waits until the program at the other end is gone. Windows reports a killed program as an error instead of the end.
pub fn expect_end(mut program: TcpStream) {
    // Unlike `read`, this goes on after an interruption.
    if let Err(error) = program.read_to_end(&mut Vec::new()) {
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
    }
}
