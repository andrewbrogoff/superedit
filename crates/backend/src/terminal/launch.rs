//! Which program starts a terminal, and when its presence alone should count as work.

use protocol::ToolCommand;

/// The settings of a shell can start another one in its place, for example bash can start fish. That is still a shell without work.
pub(super) const SHELLS: [&str; 14] =
    ["ash", "bash", "csh", "dash", "elvish", "fish", "ksh", "mksh", "nu", "pwsh", "sh", "tcsh", "xonsh", "zsh"];

/// Only a shell can have idle prompt helpers.
pub enum Launch {
    /// A prompt waiting for commands.
    Shell(ToolCommand),
    /// A program that counts as work even before the first key.
    Program(ToolCommand),
}
