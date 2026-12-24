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
    ui::run(ui::Options { smoke });
    ExitCode::SUCCESS
}
