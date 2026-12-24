//! Tests in which the test itself plays the language server, so it can do what real servers do rarely or never.
//!
//! - `conversation`: a server that behaves.
//! - `readiness`: when a rename is asked, and which warning comes with it, for each kind of server.
//! - `trouble`: servers that break, hang or lie.

mod conversation;
mod fake;
#[path = "../folder/mod.rs"]
mod folder;
mod readiness;
mod trouble;
