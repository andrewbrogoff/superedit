//! What the superedit program does before and around its window.
//!
//! superedit runs as two processes of the same program: the interface, which has the window, and the backend, which works with
//! files and outside tools. This crate starts the second one and makes sure that nothing is left when either of them ends,
//! even if it is killed.
//!
//! - `main.rs` reads the arguments and starts one of the two, or the server for agents.
//! - `startup.rs` finds out which folder to open and where to keep unsaved text.
//! - `connection.rs` is the interface's side: it starts a backend and carries the messages.
//! - `cleanup.rs` is the backend's side, and what both sides need to end the programs that are left.
//! - `mcp.rs` answers a program that runs an AI agent. It has no window.
//! - `agent.rs` keeps its private backend only while the same folder is trusted.

mod agent;
mod cleanup;
mod connection;
mod mcp;
mod startup;

pub use cleanup::{Output, run_backend};
pub use connection::{connect, finish_cleanup, new_window};
pub use mcp::serve_agent;
#[cfg(target_os = "linux")]
pub use startup::restart_with_memory_setting;
pub use startup::{folder_to_open, state_folder, window_to_open};
