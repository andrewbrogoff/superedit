//! Which program starts a terminal, and when its presence alone should count as work.

use protocol::ToolCommand;

/// Only a shell can have idle prompt helpers.
pub enum Launch {
    /// A prompt waiting for commands.
    Shell(ToolCommand),
    /// A program that counts as work even before the first key.
    Program(ToolCommand),
}
