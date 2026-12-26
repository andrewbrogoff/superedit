//! Run real terminal workers beside the other tools. The test supplies the initial shell and its first key.

use crate::{LIMIT, Side, Superedit, Witness, empty_folder, kill_each_side, roles};
use backend::terminal::{self, Session, Terminals, WindowSize};
use protocol::{Event, Request, Response, TerminalAction, ToBackend, ToUi, ToolCommand};
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, thread};

const SIZE: WindowSize = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };

pub fn start(terminals: &mut Terminals, tool: &str, output: impl Fn(&ToUi) -> io::Result<()> + Send + Clone + 'static) {
    let pending = tool == "pending";
    if pending {
        // Fill the silent interface's inbox before the session arrives. It cannot register yet.
        for _ in 0..20 {
            output(&ToUi::Event(Event::ChangesMissed)).unwrap();
        }
    }
    for id in 1..=if pending { 1 } else { 2 } {
        let (send, messages) = mpsc::sync_channel(0);
        let mut commands = terminals.add(id, send).unwrap();
        let output = output.clone();
        thread::spawn(move || {
            for message in messages {
                let _ = output(&message);
                if pending && matches!(message, ToUi::Event(Event::TerminalSession { .. })) {
                    drop(roles::report("waiting"));
                }
            }
        });
        thread::spawn(move || {
            let root = env::current_dir().unwrap();
            let script = if pending {
                "echo started > ran"
            } else if id == 2 {
                r#"trap '' HUP; exec "$0" tool sibling"#
            } else {
                r#"
                trap '' HUP
                "$0" tool helper &
                printf R
                read line
                "$0" tool detached &
                set -m
                /usr/bin/nohup "$0" tool nohup </dev/null >/dev/null 2>&1 &
                "$0" tool group &
                exec "$0" tool leader
                "#
            };
            let program = env::current_exe().unwrap().to_str().unwrap().to_owned();
            let shell = ToolCommand { program: "/bin/sh".into(), args: vec!["-c".into(), script.into(), program] };
            let launch = if id == 2 { terminal::Launch::Program(shell) } else { terminal::Launch::Shell(shell) };
            let cancelled = commands.cancelled();
            let mut result = terminal::start(
                &root,
                &root,
                launch,
                Default::default(),
                SIZE,
                |leader| commands.register(leader),
                &cancelled,
            );
            if pending {
                assert!(result.is_err());
            } else if id == 1 {
                let terminal = result.as_mut().unwrap();
                let (reader, _writer) = UnixStream::pair().unwrap();
                let mut byte = [0];
                while terminal.wait(Some(&reader), &mut byte, &[], None).unwrap().read.is_none() {}
                assert_eq!(byte, [b'R']);
                terminal.before_a_key();
                while terminal.wait(Some(&reader), &mut [], b"\n", None).unwrap().written == 0 {}
            }
            commands.run(result);
        });
    }
}

pub fn test() {
    assert!((0..3).any(|_| frozen() < LIMIT));
    kill_each_side(|side| {
        let folder = empty_folder(&format!("pending-{side:?}"));
        let mut editor = Superedit::prepare();
        editor.run("silent interface", &folder, "pending");
        let starter = editor.meet("starter");
        editor.meet("waiting").wait_until_gone();
        let pending = kill(editor, side, vec![starter]);
        assert!(!folder.join("ran").exists());

        let mut editor = Superedit::start_silent("shells");
        let leader = editor.meet("leader");
        let jobs = ["helper", "group", "nohup", "sibling"].map(|name| editor.meet(name));
        let mut detached = editor.meet("detached");
        leader.kill();
        leader.wait_until_gone();
        let running = kill(editor, side, jobs.into());
        assert!(detached.is_there());
        pending.max(running)
    });
    stop_one();
}

fn frozen() -> Duration {
    let mut editor = Superedit::start_silent("shells");
    let backend = editor.meet("backend");
    let sibling = editor.meet("sibling");
    let detached = editor.meet("detached");
    let _leader = editor.meet("leader");
    backend.freeze();
    let start = Instant::now();
    editor.close_input();
    sibling.wait_until_gone();
    backend.wait_until_gone();
    let elapsed = start.elapsed();
    drop(detached);
    editor.end();
    elapsed
}

fn kill(mut editor: Superedit, side: Side, jobs: Vec<Witness>) -> Duration {
    let backend = editor.meet("backend");
    let start = Instant::now();
    match side {
        Side::Interface => editor.kill_interface(),
        Side::Backend => backend.kill(),
    }
    for job in jobs.into_iter().chain([backend]) {
        job.wait_until_gone();
    }
    let elapsed = start.elapsed();
    editor.end();
    elapsed
}

fn stop_one() {
    let root = empty_folder("stop-terminal");
    let mut editor = Superedit::start_in(&root, "rust-analyzer shells");
    let mut sibling = editor.meet("sibling");
    let mut detached = editor.meet("detached");
    let jobs = ["leader", "helper", "group", "nohup"].map(|name| editor.meet(name));
    let backend = editor.meet("backend");
    let group = nix::unistd::Pid::from_raw(jobs[2].process.parse().unwrap());
    assert_eq!(nix::unistd::getpgid(Some(group)).unwrap(), group);
    // Simulate an old number now belonging to another session leader.
    assert!(Session::record(detached.process.parse().unwrap(), backend.process.parse().unwrap()).is_err());
    assert!(Session::record(jobs[2].process.parse().unwrap(), jobs[0].process.parse().unwrap()).is_err());
    assert!(Session::record(0, 0).is_err());
    assert!(Session::record(1, 0).is_err());
    let list = Request::Running { terminals: vec![1, 2, 999] };
    let Ok(Response::Running { programs }) = editor.ask(list.clone()) else { panic!("no program list") };
    assert_eq!(programs.len(), 2, "{programs:?}");
    for (id, name) in &programs {
        assert!(matches!(id, 1 | 2) && name.starts_with("processes") && !name.contains(' '), "{programs:?}");
    }
    assert_eq!(programs[0].0, 1);
    assert_eq!(programs[1].0, 2);
    editor.send(ToBackend::Terminal { id: 1, action: TerminalAction::Stop });
    editor.wait_for(|event| matches!(event, Event::TerminalEnded { id: 1, reason, .. } if reason.is_empty()));
    jobs.into_iter().for_each(Witness::wait_until_gone);
    assert_eq!(editor.ask(list), Ok(Response::Running { programs: programs[1..].to_vec() }));
    assert!(detached.is_there() && sibling.is_there());
    let children = std::process::Command::new("ps").args(["-A", "-o", "ppid=", "-o", "comm="]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&children.stdout)
            .lines()
            .any(|line| { line.split_whitespace().next() == Some(&backend.process) && line.contains("rust-analyzer") })
    );
    sibling.kill();
    editor
        .wait_for(|event| matches!(event, Event::TerminalEnded { id: 2, reason, .. } if reason == "Ended by signal 9"));
    editor.end();
    sibling.wait_until_gone();
    backend.wait_until_gone();
    assert!(detached.is_there());
}
