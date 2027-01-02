//! What happens when the adapter misbehaves: every request still gets exactly one answer, and the end is told exactly once.

use crate::user::{FOREVER, User, last_event_is_the_end};
use dap::Adapter;
use proptest::prelude::*;
use proptest::sample::select;
use protocol::{DebugRequest, Event, Failure, Launch, Response, Step, ToolCommand};
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::sync_channel;
use std::thread;
#[cfg(not(windows))]
use std::time::{Duration, Instant};

fn tool(tricks: &[&str]) -> ToolCommand {
    let args = tricks.iter().map(ToString::to_string).collect();
    ToolCommand { program: env!("CARGO_BIN_EXE_fake_adapter").into(), args }
}

fn fake(tricks: &[&str]) -> Adapter {
    Adapter::Lldb(tool(tricks))
}

fn program() -> Launch {
    let breakpoints = vec![("/a".into(), vec![4, 5, 6]), ("/b".into(), vec![])];
    Launch { program: "/program".into(), args: vec![], cwd: "/".into(), breakpoints }
}

fn launch(tricks: &[&str]) -> User {
    User::launch(fake(tricks), program()).unwrap_or_else(|failure| panic!("{failure:?}"))
}

fn failed(reason: &str) -> Result<Response, Failure> {
    Err(Failure::Failed(reason.into()))
}

/// One of each request, except a second launch.
fn examples() -> Vec<DebugRequest> {
    vec![
        DebugRequest::Breakpoints { path: String::new(), lines: vec![] },
        DebugRequest::Step { thread: 7, step: Step::Continue },
        DebugRequest::Step { thread: 7, step: Step::Over },
        DebugRequest::Step { thread: 7, step: Step::Into },
        DebugRequest::Step { thread: 7, step: Step::Out },
        DebugRequest::Stack { thread: 7 },
        DebugRequest::Scopes { frame: 1 },
        DebugRequest::Variables { reference: 1 },
        DebugRequest::Evaluate { frame: 1, expression: "a.b + 1".into() },
        DebugRequest::Value { frame: 1, names: vec!["a".into(), "b".into()] },
        DebugRequest::Stop,
    ]
}

const COMMANDS: [&str; 11] = [
    "initialize",
    "launch",
    "setBreakpoints",
    "evaluate",
    "exceptionInfo",
    "configurationDone",
    "continue",
    "next",
    "stackTrace",
    "scopes",
    "variables",
];
const TRICKS: [&str; 8] = ["twice", "shapeless", "refuse", "strange", "damage", "die", "end", "early"];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// The promise the interface relies on, whatever the adapter does and whenever it does it.
    #[test]
    fn each_request_gets_one_answer_and_each_start_one_end(
        tricks in prop::collection::vec((select(&COMMANDS[..]), select(&TRICKS[..])), 0..3),
        requests in prop::collection::vec(select(examples()), 0..8),
        // Ask one thing after another, or everything at once and stop while most of it is waiting, or even do that during the launch.
        haste in 0..3,
    ) {
        let tricks: Vec<_> = tricks.iter().map(|(command, trick)| format!("{command}:{trick}")).collect();
        let tricks: Vec<_> = tricks.iter().map(String::as_str).collect();
        let mut user = User::start(fake(&tricks), program());
        let mut sent = Vec::new();
        let launched = if haste == 2 {
            sent.push(0);
            None
        } else {
            Some(user.answer(0).is_ok())
        };
        for request in requests {
            if haste == 0 {
                let _ = user.ask(request);
            } else {
                sent.push(user.send(request));
            }
        }
        let (answers, events) = user.stop();
        prop_assert_eq!(answers.iter().map(|(id, _)| *id).collect::<Vec<_>>(), sent);
        let launched = launched.unwrap_or_else(|| answers[0].1.is_ok());
        let starts = events.iter().filter(|event| matches!(event, Event::DebugStarted { .. })).count();
        let ends = events.iter().filter(|event| matches!(event, Event::DebugEnded { .. })).count();
        prop_assert!(starts == ends && starts <= 1 && (starts == 1 || !launched), "{:?} {:?}", answers, events);
        prop_assert!(ends == 0 || matches!(events.last(), Some(Event::DebugEnded { .. })), "{:?}", events);
    }
}

#[test]
fn harmless_nonsense_changes_nothing() {
    let run = |trick: &str| {
        let tricks = COMMANDS.map(|command| format!("{command}:{trick}"));
        let mut user = launch(&tricks.each_ref().map(String::as_str));
        let answers: Vec<_> = examples().into_iter().map(|request| user.ask(request)).collect();
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
        (answers, user.stop().1)
    };
    let normal = run("none");
    assert_eq!(run("strange"), normal);
    assert_eq!(run("twice"), normal);
    assert_eq!(
        normal.1,
        [
            // The adapter answers with one place too few, and only the first of them is good.
            Event::Breakpoints { path: "/a".into(), lines: vec![Some(5), None, None] },
            Event::Breakpoints { path: "/b".into(), lines: vec![] },
            Event::DebugStarted { pid: None },
            Event::Stopped { thread: 7, reason: "signal SIGSEGV".into() },
            Event::Breakpoints { path: "".into(), lines: vec![] },
            Event::Stopped { thread: 7, reason: "continue".into() },
            Event::Stopped { thread: 7, reason: "next".into() },
            Event::Stopped { thread: 7, reason: "stepIn".into() },
            Event::Stopped { thread: 7, reason: "stepOut".into() },
            Event::DebugEnded { exit: None },
        ]
    );
}

#[test]
fn an_adapter_that_dies_says_why_and_later_requests_say_so_too() {
    let mut user = launch(&["stackTrace:die"]);
    let reason = failed("the debugger stopped working\nI feel unwell");
    assert_eq!(user.ask(DebugRequest::Stack { thread: 7 }), reason);
    assert_eq!(user.wait_for_end(), None);
    assert_eq!(user.ask(DebugRequest::Scopes { frame: 1 }), reason);
    assert_eq!(user.ask(DebugRequest::Stop), Ok(Response::Done));
}

#[test]
fn nothing_comes_after_the_end() {
    // This adapter tells the end first. Then it answers, and even says that the program has stopped.
    let mut user = launch(&["continue:end"]);
    let step = DebugRequest::Step { thread: 7, step: Step::Continue };
    assert!(!user.has_ended());
    assert_eq!(user.ask(step.clone()), Ok(Response::Done), "the program did run on, to its end");
    // Windows calls this crash 0xC0000005.
    assert_eq!(user.wait_for_end(), Some(-1_073_741_819));
    assert_eq!(user.ask(step), failed("the program has ended"));
    assert_eq!(user.ask(DebugRequest::Stack { thread: 7 }), failed("the program has ended"));
    let known = DebugRequest::Breakpoints { path: "/b".into(), lines: vec![] };
    assert_eq!(user.ask(known), failed("the program has ended"));
    assert_eq!(user.ask(DebugRequest::Stop), Ok(Response::Done));
    last_event_is_the_end(&user.stop().1);
}

/// The user may set one at the moment when the program ends.
#[test]
fn breakpoints_that_come_too_late_are_no_failure() {
    let launch = Launch { breakpoints: vec![], ..program() };
    let mut user = User::launch(fake(&["setBreakpoints:end"]), launch).ok().unwrap();
    let request = DebugRequest::Breakpoints { path: "/a".into(), lines: vec![1] };
    assert_eq!(user.ask(request.clone()), Ok(Response::Done));
    assert_eq!(user.ask(request), failed("the program has ended"));
}

/// It may have taken the list and only answered too late.
#[test]
fn after_a_failure_the_debugger_is_told_the_breakpoints_again() {
    for other in [vec![], vec![1, 2], vec![2]] {
        let launch = Launch { breakpoints: vec![], ..program() };
        let mut user = User::launch(fake(&["setBreakpoints:take one"]), launch).ok().unwrap();
        let mut set = |lines| user.ask(DebugRequest::Breakpoints { path: "/a".into(), lines });
        assert_eq!(set(vec![1]), Ok(Response::Done));
        assert_eq!(set(vec![1]), Ok(Response::Done), "it has them already");
        let refused = set(other);
        assert!(refused.is_err(), "it was told about the change");
        assert_eq!(set(vec![1]), refused, "it was asked again");
    }
}

/// All of them say it in another way, and some old versions do not say it at all.
#[test]
fn what_an_error_is_called_depends_on_the_debugger() {
    let python = |details: &str| {
        let adapter = Adapter::Debugpy(tool(&[&format!("stopped:{details}")]), None);
        User::launch(adapter, program()).ok().unwrap().wait_for_stop().1
    };
    assert_eq!(python(r#"{"reason":"exception","text":"KeyError","description":"'a'"}"#), "KeyError: 'a'");
    assert_eq!(python(r#"{"reason":"exception","text":"MyError","description":""}"#), "MyError");
    assert_eq!(python(r#"{"reason":"exception"}"#), "exception");
    let without_message =
        |name| format!(r#"{{"reason":"exception","text":"{name}","description":"exception: no description"}}"#);
    assert_eq!(python(&without_message("AssertionError")), "AssertionError");
    assert_eq!(python(&without_message("step")), "an error: \"step\"", "this is no step");
    assert_eq!(python(r#"{"reason":"step"}"#), "step");
    let lldb = |tricks: &[&str]| launch(tricks).wait_for_stop().1;
    assert_eq!(lldb(&[]), "signal SIGSEGV");
    // The fake adapter gives the place of a panic the number 9.
    let at = |number| format!(r#"stopped:{{"reason":"breakpoint","hitBreakpointIds":[{number}]}}"#);
    assert!(lldb(&[&at(9)]).starts_with("a panic"));
    assert_eq!(lldb(&[&at(1)]), "breakpoint");
    assert_eq!(lldb(&[&at(9), "evaluate:refuse"]), "breakpoint");
}

#[test]
fn a_launch_that_fails_gives_the_reason_and_no_events() {
    let reason = |tricks: &[&str]| User::launch(fake(tricks), program()).err().unwrap();
    let because = |text: &str| Failure::Failed(text.into());
    assert_eq!(reason(&["launch:refuse"]), (because("I refuse"), vec![]));
    assert_eq!(reason(&["launch:early", "configurationDone:refuse"]).0, because("I refuse"));
    for trick in ["initialize:die", "initialize:die first"] {
        assert_eq!(reason(&[trick]), (because("the debugger stopped working\nI feel unwell"), vec![]));
    }
    let damaged = reason(&["initialize:damage"]);
    assert!(format!("{damaged:?}").contains("the debugger sent something we cannot read"), "{damaged:?}");

    let missing = ToolCommand { program: "no-such-debugger".into(), args: vec![] };
    let mut user = User::start(Adapter::Lldb(missing), program());
    // The user pressed the key twice.
    let second = user.send(DebugRequest::Launch(program()));
    let Err(Failure::Failed(reason)) = user.answer(0) else { panic!() };
    assert!(reason.starts_with("could not start no-such-debugger: "), "{reason}");
    assert_eq!(user.answer(second), failed(&reason));
    assert_eq!(user.ask(DebugRequest::Stack { thread: 7 }), failed(&reason));
}

/// Its first connection has started the program when it asks for the second, here with nonsense, and does not get it.
#[test]
fn js_debug_can_fail_after_the_program_has_started() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    // js-debug says that all is over, but it does not know everything that the program has started.
    let helper = format!("helper:{}", listener.local_addr().unwrap());
    let adapter = Adapter::JsDebug(tool(&["launch:strange", "startDebugging:accept", "terminate:end", &helper]));
    let events = User::launch(adapter, program()).err().unwrap().1;
    assert!(matches!(events[0], Event::DebugStarted { pid: Some(_) }), "{events:?}");
    last_event_is_the_end(&events);
    let mut helper = accept(&listener);
    // Windows can lose this when the helper is killed.
    let _ = helper.read(&mut [0; 4]);
    expect_end(helper);
}

/// The user need not wait until the adapter's time is over.
#[test]
fn a_launch_can_be_stopped_while_the_adapter_keeps_it_waiting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let mut adapters: Vec<_> = ["initialize:freeze", "launch:freeze", "configurationDone:freeze"]
        .map(|freeze| fake(&[freeze, &format!("program:{address}")]))
        .into();
    // This one never says where it waits for connections.
    adapters.push(Adapter::JsDebug(tool(&[&format!("silent:{address}")])));
    for adapter in adapters {
        let is_js_debug = matches!(adapter, Adapter::JsDebug(_));
        let mut user = User::start(adapter, program());
        let adapter = accept(&listener);
        let (stack, stop) = (user.send(DebugRequest::Stack { thread: 7 }), user.send(DebugRequest::Stop));
        let (answers, events) = user.stop();
        // If the session had waited until the adapter's time was over, the reason would say so.
        let stopped = || failed("the program was stopped");
        assert_eq!(answers, [(0, stopped()), (stack, stopped()), (stop, Ok(Response::Done))]);
        // js-debug has a number that somebody must know from the start.
        let has_started = events.iter().any(|event| matches!(event, Event::DebugStarted { .. }));
        assert_eq!(has_started, is_js_debug, "{events:?}");
        expect_end(adapter);
    }
}

/// Python says so itself, but not what to do about it.
#[test]
fn a_python_without_debugpy_gives_a_hint() {
    let reason = User::launch(Adapter::Debugpy(tool(&["initialize:die"]), None), program()).err().unwrap().0;
    let Failure::Failed(reason) = reason else { panic!("{reason:?}") };
    assert!(reason.contains("I feel unwell") && reason.contains("pip install debugpy"), "{reason}");
    // Later, something else must be wrong.
    let mut user = User::launch(Adapter::Debugpy(tool(&["stackTrace:die"]), None), program()).ok().unwrap();
    assert_eq!(user.ask(DebugRequest::Stack { thread: 7 }), failed("the debugger stopped working\nI feel unwell"));
}

/// Some versions of lldb-dap do it in this order.
#[test]
fn the_launch_may_be_answered_before_the_breakpoints_are_set() {
    let events = launch(&["launch:early"]).stop().1;
    assert!(matches!(events[0], Event::Breakpoints { .. }), "{events:?}");
}

#[test]
fn an_answer_of_the_wrong_shape_fails_only_that_request() {
    let mut user = launch(&["stackTrace:shapeless", "variables:refuse"]);
    let stack = user.ask(DebugRequest::Stack { thread: 7 });
    assert!(format!("{stack:?}").contains("the debugger gave an answer we cannot read"), "{stack:?}");
    assert_eq!(user.ask(DebugRequest::Variables { reference: 1 }), failed("I refuse"));
    assert!(user.ask(DebugRequest::Scopes { frame: 1 }).is_ok());
    assert_eq!(user.ask(DebugRequest::Launch(program())), failed("a program is already being debugged"));
}

/// The program shares the adapter's error output, so the adapter's last words are complete only once the program is gone too.
///
/// Not on Windows: there, the fake adapter's program also inherits the pipe for the messages, so nothing shows that the adapter is gone.
#[test]
#[cfg(not(windows))]
fn an_adapter_that_dies_takes_its_program_along() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("program:{}", listener.local_addr().unwrap());
    let mut user = launch(&[&address, "stackTrace:die"]);
    let _adapter = accept(&listener);
    let mut program = accept(&listener);
    program.read_exact(&mut [0; 4]).unwrap();
    let reason = failed("the debugger stopped working\nI feel unwell");
    assert_eq!(user.ask(DebugRequest::Stack { thread: 7 }), reason);
    expect_end(program);
}

/// The helper holds the error output open, so nobody hears that the adapter's last words are over.
///
/// Not on Windows, for the same reason as above.
#[test]
#[cfg(not(windows))]
fn an_adapter_that_dies_is_believed_while_its_helper_lives() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut user = launch(&[&format!("helper:{}", listener.local_addr().unwrap()), "stackTrace:die"]);
    let _helper = accept(&listener);
    let start = Instant::now();
    assert_eq!(user.ask(DebugRequest::Stack { thread: 7 }), failed("the debugger stopped working\nI feel unwell"));
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
}

/// The debugger holds the program, so neither ends by itself.
#[test]
fn stopping_a_frozen_adapter_ends_it_and_its_program() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("program:{}", listener.local_addr().unwrap());
    let mut user = launch(&[&address, "stackTrace:freeze"]);
    let adapter = accept(&listener);
    let mut program = accept(&listener);
    program.read_exact(&mut [0; 4]).unwrap();
    let pid = user.wait_for(|event| if let Event::DebugStarted { pid } = event { Some(*pid) } else { None });
    assert!(pid.is_some());

    let stack = user.send(DebugRequest::Stack { thread: 7 });
    let scopes = user.send(DebugRequest::Scopes { frame: 1 });
    let stop = user.send(DebugRequest::Stop);
    let (answers, events) = user.stop();
    let stopped = || failed("the program was stopped");
    assert_eq!(answers, [(stack, stopped()), (scopes, stopped()), (stop, Ok(Response::Done))]);
    assert_eq!(events.last(), Some(&Event::DebugEnded { exit: None }));
    expect_end(program);
    expect_end(adapter);
}

/// We hear of the program only after we have asked the adapter to end it, and the adapter does not do that.
#[test]
fn a_program_that_starts_after_a_refused_launch_is_ended() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("program:{}", listener.local_addr().unwrap());
    let tricks = [&address, "configurationDone:late", "disconnect:refuse"];
    let (failure, events) = User::launch(fake(&tricks), program()).err().unwrap();
    assert_eq!(Err(failure), failed("I refuse"));
    last_event_is_the_end(&events);
    let _adapter = accept(&listener);
    let mut program = accept(&listener);
    // Windows can lose this when the program is killed.
    let _ = program.read(&mut [0; 4]);
    expect_end(program);
}

/// An adapter can report a number that belongs to a stranger, for example an old one, or one from inside a container.
#[test]
#[cfg(unix)]
fn a_reported_program_is_left_alone_only_if_it_is_known_to_be_a_stranger() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let program = env!("CARGO_BIN_EXE_fake_adapter");

    let mut stranger = Command::new(program);
    let mut stranger = stranger.args(["--run in a new session", &address]).stdout(Stdio::null()).spawn().unwrap();
    let mut connection = accept(&listener);
    connection.read_exact(&mut [0; 4]).unwrap();
    launch(&[&format!("pid:{}", stranger.id())]).stop();
    // It ends by itself when we let go of it.
    drop(connection);
    assert!(stranger.wait().unwrap().success(), "the stranger was killed");

    // The first program of this group, a shell, is gone. So its session is not known.
    let mut first = Command::new("sh");
    first.args(["-c", r#""$0" --run "$1" &"#, program, &address]).process_group(0).stdout(Stdio::null());
    let mut first = first.spawn().unwrap();
    first.wait().unwrap();
    let mut child = accept(&listener);
    child.read_exact(&mut [0; 4]).unwrap();
    launch(&[&format!("pid:{}", first.id())]).stop();
    expect_end(child);
}

#[test]
fn a_program_that_prints_without_end_can_be_stopped() {
    let mut user = launch(&["continue:flood"]);
    user.send(DebugRequest::Step { thread: 7, step: Step::Continue });
    user.wait_for(|event| matches!(event, Event::Output { .. }).then_some(()));
    assert_eq!(user.stop().1.last(), Some(&Event::DebugEnded { exit: None }));
}

/// Waits until a program connects to the test. Neither this nor a later read waits longer than [`FOREVER`].
pub fn accept(listener: &TcpListener) -> TcpStream {
    let listener = listener.try_clone().unwrap();
    let (send, connected) = sync_channel(1);
    thread::spawn(move || send.send(listener.accept()));
    let (program, _) = connected.recv_timeout(FOREVER).expect("a program connects").unwrap();
    program.set_read_timeout(Some(FOREVER)).unwrap();
    program
}

/// Waits until the program at the other end is gone. Windows reports a killed program as an error instead of the end.
pub fn expect_end(mut program: TcpStream) {
    use std::io::ErrorKind::{ConnectionReset, UnexpectedEof};
    // Unlike `read`, this goes on after an interruption.
    let end = program.read_exact(&mut [0]).map_err(|error| error.kind());
    assert!(matches!(end, Err(UnexpectedEof | ConnectionReset)), "the program is still running: {end:?}");
}
