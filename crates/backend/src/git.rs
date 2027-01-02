//! Answers Git requests with the `git` crate, which runs the user's own Git program.

use ::git::Repo;
use protocol::{Event, Failure, GitRequest, Response};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Carries out one request in the open folder, which the user trusts. It runs on a thread of its own and may be slow. `stop` and `tell`
/// are for what the user can stop, see [`Repo::run`].
pub fn run(folder: &Path, request: GitRequest, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<Response, Failure> {
    // A submodule, or a project in the open folder, has commits of its own. The panel is about the open folder.
    let file_folder = match &request {
        GitRequest::ChangedLines { path } => Path::new(path).parent().filter(|parent| is_inside(folder, parent)),
        _ => None,
    };
    match Repo::find(file_folder.unwrap_or(folder))? {
        Some(repo) => repo.run(request, stop, tell),
        None if matches!(request, GitRequest::ChangedLines { .. }) => {
            Ok(Response::ChangedLines { stamp: None, changes: Vec::new() })
        }
        None => Err(Failure::Unsupported(format!("{} is not in a Git repository.", folder.display()))),
    }
}

/// Whether `inner` really is in the open folder. A repository that a link leads to is not trusted, and its settings can start programs.
fn is_inside(folder: &Path, inner: &Path) -> bool {
    matches!((fs::canonicalize(folder), fs::canonicalize(inner)), (Ok(folder), Ok(inner)) if inner.starts_with(&folder))
}
