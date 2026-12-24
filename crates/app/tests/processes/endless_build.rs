//! The build script of a project that Cargo never finishes checking.

use std::io::{Read, Write};
use std::{env, net::TcpStream, process};

fn main() {
    let mut test = TcpStream::connect(env::var("SUPEREDIT_TEST_ADDRESS").unwrap()).unwrap();
    writeln!(test, "build-script {}", process::id()).unwrap();
    // If the test fails to end it, it ends with the test.
    let _ = test.read(&mut [0]);
}
