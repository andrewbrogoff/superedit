//! The superedit program. It reads the command line and starts the interface.

use std::process::ExitCode;

const USAGE: &str = "usage: superedit [--smoke]

  --smoke  open the window, draw it twice and exit (for automated tests)";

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
    ui::run(ui::Options { smoke });
    ExitCode::SUCCESS
}
