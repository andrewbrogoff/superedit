//! A backend in a process of its own, so that a test can choose where it looks for language servers. Under the name of a server,
//! such as `ty`, it is a fake one, played by the test.
//!
//! A fake server has no opinions. What the backend writes goes to the test over a local connection, and what the test writes goes
//! to the backend. It ends when the test hangs up, and only then, so a test can also play a server that does not want to stop.

use protocol::{content_length, frame};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{env, fs, thread};

fn main() {
    let mut arguments = env::args();
    let program = arguments.next().unwrap();
    let name = Path::new(&program).file_stem().unwrap().to_str().unwrap();
    if name == "backend-or-fake-server" {
        return backend::run(io::stdin(), |message| frame::write_frame(&mut io::stdout(), message)).unwrap();
    }
    let arguments: Vec<_> = arguments.collect();
    let explicit = name == "rustup" && arguments == ["run", "stable", "rust-analyzer"];
    match name {
        "rustup" if arguments == ["helper"] => return thread::sleep(Duration::from_secs(20)),
        "rustup" if !explicit && !Path::new("hang").exists() => {
            assert_eq!(env::var("RUSTUP_AUTO_INSTALL").unwrap(), "0");
            // What the user chose comes this way, and before the files.
            let channel = env::var("RUSTUP_TOOLCHAIN")
                .or_else(|_| fs::read_to_string("rust-toolchain"))
                .or_else(|_| fs::read_to_string("rust-toolchain.toml"))
                .unwrap_or("stable".into());
            if arguments == ["toolchain", "list", "-v"] {
                print!("{}", fs::read_to_string("../toolchains").unwrap());
                return;
            }
            if arguments == ["which", "rust-analyzer"] {
                if component_is_missing() {
                    eprintln!("error: unknown binary 'rust-analyzer' in toolchain '{channel}'\nmore details");
                    std::process::exit(1);
                }
                println!("installed");
                return;
            }
            assert_eq!(arguments, ["show", "active-toolchain"]);
            if channel == "none" {
                eprintln!("error: no active toolchain");
                std::process::exit(1);
            }
            if channel == "flood" {
                println!("{}", "a".repeat(65536));
                std::process::exit(1);
            }
            if channel == "helper" {
                // It keeps the error output open, so nobody can know whether all of it is there.
                let mut helper = Command::new(env::current_exe().unwrap());
                helper.arg("helper").stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
                eprintln!("error: a helper goes on");
                std::process::exit(1);
            }
            if channel == "gone" {
                eprintln!("error: override toolchain 'gone' is not installed");
                std::process::exit(1);
            }
            let reason = match channel.as_str() {
                "environment" => "overridden by environment variable RUSTUP_TOOLCHAIN",
                "first" => "overridden by 'a project (1)/rust-toolchain'",
                "second" => "directory override for 'a project'",
                _ => "default",
            };
            println!("{channel} ({reason})");
            return;
        }
        "rust-analyzer" if component_is_missing() => {
            eprintln!("error: Unknown binary 'rust-analyzer' in official toolchain 'stable'.");
            std::process::exit(1);
        }
        // Each says the version that stands in a file beside its folder.
        "rustc" => {
            assert_eq!(arguments, ["--version"]);
            let version = fs::read_to_string(Path::new(&program).parent().unwrap().with_file_name("version")).unwrap();
            println!("rustc {version}");
            return;
        }
        "python" if arguments == ["--version"] => return println!("Python 3.12.1 :: Anaconda, Inc."),
        "git" => return println!("git version 2.56.1"),
        // Windows runs `zig.custom.exe`, and only `.exe` is taken off there.
        "zig" | "zig.custom" => {
            assert_eq!(arguments, ["version"]);
            println!("{}", if Path::new("broken-zig").exists() { "unknown" } else { "0.17.1" });
            return;
        }
        "zls" if arguments == ["--version"] => {
            println!("{}", fs::read_to_string("version").unwrap());
            return;
        }
        _ => {}
    }
    let port: u16 = env::var("FAKE_SERVER_PORT").unwrap().parse().unwrap();
    let mut from_test = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut to_test = from_test.try_clone().unwrap();
    let mut variables = if name == "rust-analyzer" || explicit {
        ["RUSTUP_AUTO_INSTALL", "PATH", "RUSTUP_TOOLCHAIN"]
    } else {
        ["VIRTUAL_ENV", "PATH", "CONDA_PREFIX"]
    }
    .map(|name| env::var(name).ok());
    if name == "rustup" && !explicit {
        #[cfg(unix)]
        let group = rustix::process::getpgrp();
        #[cfg(windows)]
        let group = std::process::id();
        variables[0] = Some(group.to_string());
    }
    let hello = (name, arguments, env::current_dir().unwrap(), variables);
    content_length::write_frame(&mut to_test, &hello).unwrap();
    thread::spawn(move || forward(&mut io::stdin(), &mut to_test));
    let _ = forward(&mut from_test, &mut io::stdout());
}

/// Each look adds a letter to the file, so that a test can count them.
fn component_is_missing() -> bool {
    let file = fs::OpenOptions::new().append(true).open("../missing-component");
    file.is_ok_and(|mut file| file.write_all(b"x").is_ok())
}

/// Copies bytes as they come. `io::copy` would hold some back, because standard output waits for the end of a line.
fn forward(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        output.write_all(&buffer[..count])?;
        output.flush()?;
    }
}
