//! Tests in which the test itself plays the language server, so it can do what real servers do rarely or never.
//!
//! - `conversation`: a server that behaves.
//! - `fixes`: what a server can do about a problem.
//! - `readiness`: when a rename is asked, and which warning comes with it, for each kind of server.
//! - `saved_text`: where the problems of the saved text are shown after more typing.
//! - `trouble`: servers that break, hang or lie.

mod conversation;
mod fake;
mod fixes;
#[path = "../folder/mod.rs"]
mod folder;
mod readiness;
mod saved_text;
mod trouble;
