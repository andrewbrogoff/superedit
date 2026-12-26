//! A real shell in a real backend, with the screen of the window at the other end. This program plays all of them.

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match arguments.as_slice() {
        [role, rest @ ..] if role == "--terminal-child" => return backend::terminal::child(rest),
        [role] if role == "--backend" => {
            let mut output = std::io::stdout();
            backend::run(std::io::stdin(), move |message| protocol::frame::write_frame(&mut output, message)).unwrap();
        }
        _ => unix::a_shell_asks_where_the_cursor_is_and_then_floods(),
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
mod unix {
    use protocol::{Event, Outbox, Request, Response, TerminalAction, TerminalSize, ToBackend, ToUi, frame};
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};
    use std::{env, thread};
    use ui::terminal::{End, Terminal};

    const PATIENCE: Duration = Duration::from_secs(60);

    /// The answer has six bytes. Then come 5 MB, of which only the end is seen.
    const SHELL: &str = r#"#!/bin/sh
stty raw -echo
printf 'ab\033[6n'
answer=$(dd bs=1 count=6 2>/dev/null | tail -c 5)
stty sane
dd if=/dev/zero bs=1024 count=5000 2>/dev/null | tr '\0' 'x'
printf '\n<%s> LAST' "$answer"
exit 4
"#;

    pub fn a_shell_asks_where_the_cursor_is_and_then_floods() {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shell");
        fs::create_dir_all(&folder).unwrap();
        let shell = folder.with_extension("sh");
        fs::write(&shell, SHELL).unwrap();
        fs::set_permissions(&shell, Permissions::from_mode(0o700)).unwrap();
        let mut backend = Command::new(env::current_exe().unwrap())
            .arg("--backend")
            .env("SHELL", &shell)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (mut input, mut output) = (backend.stdin.take().unwrap(), backend.stdout.take().unwrap());
        let outbox = Arc::new(Outbox::new());
        let queue = outbox.clone();
        thread::spawn(move || {
            while let Some(message) = queue.next() {
                frame::write_frame(&mut input, &message).unwrap();
            }
        });
        let (send, received) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(message)) = frame::read_frame(&mut output) {
                let _ = send.send(message);
            }
        });

        let size = TerminalSize { columns: 80, rows: 24, cell_width: 8, cell_height: 16 };
        let path = folder.canonicalize().unwrap().into_os_string().into_string().unwrap();
        outbox.push(ToBackend::Request {
            id: 1,
            body: Request::OpenFolder { path, trusted: true, chosen: Vec::new(), history: None },
        });
        outbox.push(ToBackend::Request { id: 2, body: Request::StartTerminal { size } });
        let (mut terminal, _signals) = Terminal::new(2, size, [0; 259], outbox.clone());
        let texts = |terminal: &Terminal| -> Vec<String> {
            let row = |runs: &Vec<ui::terminal::Run>| runs.iter().map(|run| run.text.as_str()).collect();
            terminal.picture().rows.iter().map(row).collect()
        };
        while terminal.end().is_none() {
            match received.recv_timeout(PATIENCE).expect("the backend said nothing more") {
                ToUi::Event(Event::TerminalSession { id: 2, .. }) => {
                    outbox.push(ToBackend::Terminal { id: 2, action: TerminalAction::Registered });
                }
                ToUi::Event(Event::TerminalOutput { id: 2, bytes }) => terminal.print(bytes),
                ToUi::Event(Event::TerminalEnded { id: 2, code, reason }) => {
                    terminal.finish(End::Exited { code, reason });
                }
                ToUi::Response { result, .. } => {
                    assert!(matches!(result, Ok(Response::Done | Response::TerminalStarted { .. })), "{result:?}");
                }
                _ => {}
            }
        }
        assert_eq!(terminal.end(), Some(&End::Exited { code: Some(4), reason: String::new() }));
        let start = Instant::now();
        while texts(&terminal).last().is_none_or(|row| row != "<[1;3R> LAST") {
            assert!(start.elapsed() < PATIENCE, "{:?}", texts(&terminal));
            thread::yield_now();
        }
        outbox.close();
        assert!(backend.wait().unwrap().success());
    }
}
