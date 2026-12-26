//! A backend in a process of its own, so that a test can choose where it looks for language servers. Under the name of a server,
//! such as `ty`, it is a fake one, played by the test.
//!
//! A fake server has no opinions. What the backend writes goes to the test over a local connection, and what the test writes goes
//! to the backend. It ends when the test hangs up, and only then, so a test can also play a server that does not want to stop.

use protocol::{content_length, frame};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::{env, thread};

fn main() {
    let mut arguments = env::args();
    let program = arguments.next().unwrap();
    let name = Path::new(&program).file_stem().unwrap().to_str().unwrap();
    if name == "backend-or-fake-server" {
        return backend::run(io::stdin(), |message| frame::write_frame(&mut io::stdout(), message)).unwrap();
    }
    let port: u16 = env::var("FAKE_SERVER_PORT").unwrap().parse().unwrap();
    let mut from_test = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut to_test = from_test.try_clone().unwrap();
    let variables = ["VIRTUAL_ENV", "PATH", "CONDA_PREFIX"].map(|name| env::var(name).ok());
    let hello = (name, arguments.collect::<Vec<_>>(), env::current_dir().unwrap(), variables);
    content_length::write_frame(&mut to_test, &hello).unwrap();
    thread::spawn(move || forward(&mut io::stdin(), &mut to_test));
    let _ = forward(&mut from_test, &mut io::stdout());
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
