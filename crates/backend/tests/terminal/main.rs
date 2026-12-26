//! Run the terminal tests in their own process so they can count file descriptors and start the same binary.

#[cfg(unix)]
mod pipe;
#[cfg(unix)]
#[path = "../support/mod.rs"]
mod support;
#[cfg(unix)]
mod unix;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match arguments.as_slice() {
        [role, rest @ ..] if role == "--terminal-child" => backend::terminal::child(rest),
        [role] if role == "--backend" => {
            support::run_backend(std::io::stdin(), std::io::stdout()).unwrap();
            std::process::ExitCode::SUCCESS
        }
        [role] if role == "--shell" => {
            println!("{:?}", backend::terminal::shell());
            std::process::ExitCode::SUCCESS
        }
        [role, program, folder] if role == "--login" => {
            pipe::login(program.to_str().unwrap(), folder.as_ref());
            std::process::ExitCode::SUCCESS
        }
        [role, folder] if role == "--deleted" => {
            unix::deleted(folder.as_ref());
            std::process::ExitCode::SUCCESS
        }
        _ => {
            unix::run();
            pipe::run();
            std::process::ExitCode::SUCCESS
        }
    }
}

#[cfg(not(unix))]
fn main() {}
