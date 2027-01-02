//! Answers Git requests with the `git` crate, which runs the user's own Git program. It also writes the files whose changes are undone.

use crate::names::{self, Rights};
use crate::{files, save};
use ::git::Repo;
use protocol::{Event, Failure, FileState, GitRequest, Response};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use text::MAX_BYTES;

/// Carries out one request in the open folder, which the user trusts. It runs on a thread of its own and may be slow. `stop` and `tell`
/// are for what the user can stop, see [`Repo::run`].
pub fn run(folder: &Path, request: GitRequest, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<Response, Failure> {
    // A submodule, or a project in the open folder, has commits of its own. The panel is about the open folder.
    let file_folder = match &request {
        GitRequest::ChangedLines { path } | GitRequest::LastCommit { path } => {
            Path::new(path).parent().filter(|parent| is_inside(folder, parent))
        }
        _ => None,
    };
    match Repo::find(file_folder.unwrap_or(folder))? {
        Some(repo) => repo.run(request, stop, tell),
        None if matches!(request, GitRequest::ChangedLines { .. }) => {
            Ok(Response::ChangedLines { stamp: None, changes: Vec::new() })
        }
        None => Err(no_repository(folder)),
    }
}

fn no_repository(folder: &Path) -> Failure {
    Failure::Unsupported(format!("{} is not in a Git repository.", folder.display()))
}

/// Carries out a [`protocol::Request::UndoFile`].
pub fn undo_file(folder: &Path, path: &str, seen: Option<FileState>) -> Result<Response, Failure> {
    let repo = Repo::find(folder)?.ok_or_else(|| no_repository(folder))?;
    let file = files::exact(path)?;
    // Before Git looks at the changes. So whatever changes after this is noticed, there or by the save.
    let stamp = match fs::symlink_metadata(file) {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => None,
        Ok(found) if !found.is_file() => {
            return Err(Failure::Unsupported("a folder or a link has its name".into()));
        }
        found => {
            // Of a larger file, the stamp would not name all of it, and nothing could be found again.
            if found.is_ok_and(|found| found.len() > MAX_BYTES as u64) {
                return Err(Failure::TooLarge);
            }
            Some(files::read_with_stamp(file).map_err(|error| files::failed(path, error))?.1)
        }
    };
    let undo = repo.to_undo(path)?;
    let is_text = files::to_unicode(undo.content.clone()).is_ok();
    let now = FileState { file: stamp, changes: undo.changes, is_staged: undo.is_staged, is_text };
    let Some(seen) = seen else { return Ok(Response::ToUndo(now)) };
    if seen != now {
        return Err(Failure::Stale);
    }
    if stamp.is_some() {
        save::put(file, &undo.content, stamp)?.ok_or(Failure::Stale)?;
    } else {
        // Without links, because none may lead to the new file.
        let name = file.strip_prefix(repo.root()).map_err(|_| Failure::Stale)?;
        let root = fs::canonicalize(repo.root()).map_err(|error| files::failed(path, error))?;
        let place = root.join(name);
        names::create_whole(&root, &place, undo.content.as_slice(), Rights::Usual)
            .map_err(|error| names::not_made(&place, &error))?;
    }
    #[cfg(unix)]
    if let Some(may_run) = undo.may_run {
        set_may_run(file, may_run).map_err(|error| files::failed(path, error))?;
    }
    Ok(Response::Done)
}

/// Lets everyone run the file who may read it, or nobody, as Git does.
#[cfg(unix)]
fn set_may_run(file: &Path, may_run: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let file = fs::File::open(file)?;
    let mut rights = file.metadata()?.permissions();
    let mode = rights.mode() & !0o111;
    rights.set_mode(if may_run { mode | (mode & 0o444) >> 2 } else { mode });
    file.set_permissions(rights)
}

/// Whether `inner` really is in the open folder. A repository that a link leads to is not trusted, and its settings can start programs.
fn is_inside(folder: &Path, inner: &Path) -> bool {
    matches!((fs::canonicalize(folder), fs::canonicalize(inner)), (Ok(folder), Ok(inner)) if inner.starts_with(&folder))
}
