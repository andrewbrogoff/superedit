//! The superedit program. It reads the command line and starts the interface, or the backend if the interface asks for that.

use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use superedit::{connect, finish_cleanup, folder_to_open, run_backend, state_folder};

const USAGE: &str = "usage: superedit [folder]
       superedit --smoke

  --smoke  show some code until the standard input ends (for automated tests)";

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    let (folder, smoke) = match arguments.as_slice() {
        [] => (None, false),
        [only] if only == "--smoke" => (None, true),
        // Only for our own use: this is how the interface starts its backend.
        [only] if only == "--backend" => {
            run_backend(backend::run);
            return ExitCode::SUCCESS;
        }
        [folder] if !folder.as_encoded_bytes().starts_with(b"-") => (Some(folder), false),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match options(folder, smoke) {
        Ok(options) => {
            ui::run(connect, options);
            finish_cleanup();
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("superedit: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn options(folder: Option<&OsString>, smoke: bool) -> Result<ui::Options, String> {
    let folder = folder.map(|folder| folder_to_open(Path::new(folder))).transpose()?;
    Ok(ui::Options { folder, state_dir: state_folder()?, smoke })
}
