//! Adapters that never answer. This takes as long as the session's patience, so it runs after the other tests.

use dap::{Adapter, Session};
use protocol::{DebugRequest, Failure, Launch, Response, ToUi, ToolCommand};
use std::sync::mpsc::sync_channel;
use std::time::Duration;

/// This is what happens if the user's setting names only Python, without what it has to run.
#[test]
fn a_python_that_says_nothing_gives_a_hint() {
    let program = env!("CARGO_BIN_EXE_fake_adapter").into();
    let adapter = Adapter::Debugpy(ToolCommand { program, args: vec!["initialize:ignore".into()] }, None);
    let launch = Launch { program: "/program.py".into(), args: vec![], cwd: "/".into(), breakpoints: vec![] };
    let (send, received) = sync_channel(100);
    let _session = Session::launch(0, adapter, launch, send);
    let answer = received.recv_timeout(Duration::from_secs(60)).unwrap();
    let ToUi::Response { result: Err(Failure::Failed(reason)), .. } = answer else { panic!("{answer:?}") };
    assert!(reason.contains("within 20 seconds") && reason.contains("tools.json"), "{reason}");
}

#[test]
fn a_request_without_an_answer_fails_after_a_while_and_the_next_one_works() {
    let program = env!("CARGO_BIN_EXE_fake_adapter").into();
    let adapter = Adapter::Lldb(ToolCommand { program, args: vec!["stackTrace:ignore".into()] });
    let launch = Launch { program: "/program".into(), args: vec![], cwd: "/".into(), breakpoints: vec![] };
    let (send, received) = sync_channel(100);
    let session = Session::launch(0, adapter, launch, send);
    session.request(1, DebugRequest::Stack { thread: 7 });
    session.request(2, DebugRequest::Breakpoints { path: "/a".into(), lines: vec![] });
    let messages = std::iter::from_fn(|| received.recv_timeout(Duration::from_secs(60)).ok());
    let answers = messages.filter_map(|message| match message {
        ToUi::Response { id, result } => Some((id, result)),
        ToUi::Event(_) => None,
    });
    let silence = Failure::Failed("the debugger did not answer within 20 seconds".into());
    assert_eq!(
        answers.take(3).collect::<Vec<_>>(),
        [(0, Ok(Response::Done)), (1, Err(silence)), (2, Ok(Response::Done))]
    );
}

/// debugpy and js-debug wait as long as the expression runs.
#[test]
fn an_expression_that_does_not_end_is_given_up_with_a_reason() {
    let program = env!("CARGO_BIN_EXE_fake_adapter").into();
    let adapter = Adapter::Debugpy(ToolCommand { program, args: vec!["evaluate:ignore".into()] }, None);
    let launch = Launch { program: "/program.py".into(), args: vec![], cwd: "/".into(), breakpoints: vec![] };
    let (send, received) = sync_channel(100);
    let session = Session::launch(0, adapter, launch, send);
    session.request(1, DebugRequest::Evaluate { frame: 1, expression: "forever()".into() });
    let messages = std::iter::from_fn(|| received.recv_timeout(Duration::from_secs(60)).ok());
    let mut answers = messages.filter_map(|message| match message {
        ToUi::Response { id: 1, result } => Some(result),
        _ => None,
    });
    let reason = "This takes longer than 20 seconds. The program cannot go on before it ends. Stop ends both.";
    assert_eq!(answers.next(), Some(Err(Failure::Failed(reason.into()))));
}
