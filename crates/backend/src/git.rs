//! Answers Git requests. The Git panel will connect the `git` crate here; until then the answer says that Git is missing.

use protocol::{Failure, GitRequest, Response};
use std::path::Path;

/// Carries out one request in the open folder, which the user trusts. It runs on a thread of its own and may be slow.
pub fn run(_folder: &Path, _request: GitRequest) -> Result<Response, Failure> {
    Err(Failure::Unsupported("superedit cannot use Git yet".into()))
}
