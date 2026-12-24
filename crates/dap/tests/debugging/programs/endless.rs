//! Starts a child, and runs until the debugger ends both. Their connections to the test show when that happens.
use std::io::{Read, Write};
use std::{env, net::TcpStream, process::Command, time::Duration};

fn main() {
    let port: u16 = env::args().nth(1).unwrap().parse().unwrap();
    let mut connection = TcpStream::connect(("127.0.0.1", port)).unwrap();
    if env::args().len() == 2 {
        Command::new(env::current_exe().unwrap()).args([&port.to_string(), "child"]).spawn().unwrap();
        // Only now: a breakpoint that is set while the child is being started makes lldb stop inside that start.
        writeln!(connection, "{}", env::current_dir().unwrap().display()).unwrap();
    } else {
        writeln!(connection, "child-of-debugged-program").unwrap();
    }
    connection.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
    let mut turn = 0;
    // If the test fails to end the program, it ends with the test, because the connection closes.
    while connection.read(&mut [0]).is_err_and(|error| error.kind() != std::io::ErrorKind::ConnectionReset) {
        turn += 1;
        std::hint::black_box(&turn);
    }
}
