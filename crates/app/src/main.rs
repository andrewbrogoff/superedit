//! The superedit program. It reads the command line and starts the interface.

use std::process::ExitCode;

const USAGE: &str = "usage: superedit [--smoke]

  --smoke  show some code until the standard input ends (for automated tests)";

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let smoke = match arguments.as_slice() {
        [] => false,
        [only] if only == "--smoke" => true,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let connect = || Err(std::io::Error::other("the builder of the processes replaces this"));
    ui::run(connect, ui::Options { folder: None, state_dir: std::env::temp_dir(), smoke });
    ExitCode::SUCCESS
}
