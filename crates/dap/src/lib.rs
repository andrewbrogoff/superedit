//! Runs a program under a debugger.
//!
//! We do not debug anything ourselves. A separate program, a "debug adapter", does the work, and all adapters speak the same
//! language, the Debug Adapter Protocol: JSON messages with commands such as `setBreakpoints` and events such as `stopped`.
//! This crate starts the right adapter, talks to it, and turns what it says into the types of the `protocol` crate.
//!
//! - [`Session`] is one debugged program, from launch to end. Its file, `session.rs`, is the place to start reading.
//! - [`Adapter`] names the three debuggers we use. `adapter.rs` starts them and holds what differs between them.
//! - [`replies`] reads the adapters' messages.

mod adapter;
pub mod replies;
mod session;

pub use adapter::{Adapter, PYTHON_HINT, Python};
pub use session::Session;

use protocol::Failure;

/// A failure with a reason for the user.
fn failed(reason: impl ToString) -> Failure {
    Failure::Failed(reason.to_string())
}
