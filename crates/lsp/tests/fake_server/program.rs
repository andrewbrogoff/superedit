//! Stands in for a language server, so that a test can say anything a server could say.
//!
//! It has no opinions: what superedit writes goes to the test over a local connection, and what the test writes goes to
//! superedit. When the test hangs up, the program prints its last words and ends, unless it was told to be stubborn.
//!
//! Usage: `fake-language-server PORT LAST_WORDS`. The last words `stubborn` make it stay until it is killed.

use std::io::{self, Write};
use std::net::{Shutdown, TcpStream};
use std::thread;

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let (port, last_words) = (arguments[1].parse::<u16>().unwrap(), arguments[2].as_str());
    let mut from_test = TcpStream::connect(("127.0.0.1", port)).unwrap();
    from_test.set_nodelay(true).unwrap();
    let mut to_test = from_test.try_clone().unwrap();
    let is_stubborn = last_words == "stubborn";
    let hears_superedit = thread::spawn(move || {
        let _ = forward(&mut io::stdin(), &mut to_test);
        if !is_stubborn {
            let _ = to_test.shutdown(Shutdown::Write);
        }
    });
    let _ = forward(&mut from_test, &mut io::stdout());
    if is_stubborn {
        let _ = hears_superedit.join();
        loop {
            thread::park();
        }
    }
    eprintln!("{last_words}");
}

/// Copies bytes as they come. `io::copy` would hold some back, because standard output waits for the end of a line.
fn forward(input: &mut impl io::Read, output: &mut impl Write) -> io::Result<()> {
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
