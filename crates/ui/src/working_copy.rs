//! What Git's own files say about a folder: which repository it is a working copy of, and which branch it is on.
//!
//! The list of recent folders shows this, see `folders.rs`. Those folders are not open, and nobody may have trusted them. So this
//! reads the start of a few small files and never runs Git, which would run what the folder's settings name.
//!
//! This file uses only the standard library, so that its fuzz target can take it as it is.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Git's own files here are a line long. A folder can hold anything under their names.
const LONGEST: u64 = 4096;

/// A folder in which the user works on a repository, which can have several of them.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkingCopy {
    /// The folder that all working copies of the repository share, by its real path. It is mostly called `.git`.
    pub repository: PathBuf,
    /// The branch that it is on, or the start of the commit if it is on none. Empty if Git's file says neither.
    pub branch: String,
}

impl WorkingCopy {
    /// The name of the repository: that of the folder around `.git` or `.bare`, or its own if it does not start with a dot.
    pub fn name(&self) -> String {
        let name_of = |folder: &Path| folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let name = name_of(&self.repository);
        match self.repository.parent() {
            Some(around) if name.starts_with('.') => name_of(around),
            _ => name,
        }
    }
}

/// Looks at a folder. It is an error if it cannot be read, such as when it is gone, and `None` if it is no working copy.
pub fn working_copy(folder: &Path) -> io::Result<Option<WorkingCopy>> {
    fs::read_dir(folder)?;
    let dot_git = folder.join(".git");
    // Each further working copy, and a submodule, has a file there that names its folder in the repository.
    let git_dir = match start_of(&dot_git) {
        Some(file) => match git_dir_of(&file) {
            Some(named) => folder.join(named),
            None => return Ok(None),
        },
        None => dot_git,
    };
    let Some(head) = start_of(&git_dir.join("HEAD")) else { return Ok(None) };
    let shared = start_of(&git_dir.join("commondir")).map_or(git_dir.clone(), |shared| git_dir.join(shared.trim()));
    let repository = shared.canonicalize().unwrap_or(shared);
    Ok(Some(WorkingCopy { repository, branch: branch_of(&head) }))
}

fn start_of(file: &Path) -> Option<String> {
    // A pipe under such a name would never answer.
    if !fs::metadata(file).ok()?.is_file() {
        return None;
    }
    let mut start = String::new();
    File::open(file).ok()?.take(LONGEST).read_to_string(&mut start).ok()?;
    Some(start)
}

/// The folder that a `.git` file names, such as `gitdir: /project/.git/worktrees/fix`.
pub fn git_dir_of(file: &str) -> Option<&str> {
    Some(file.strip_prefix("gitdir:")?.trim())
}

/// The branch that a `HEAD` file names, such as `ref: refs/heads/main`. Without a branch, it has a commit, of which Git shows the
/// first seven letters. A repository that keeps its branches in a table names `.invalid` there, which says nothing.
pub fn branch_of(head: &str) -> String {
    let head = head.lines().next().unwrap_or_default().trim();
    match head.strip_prefix("ref:").map(str::trim_start) {
        Some("refs/heads/.invalid") => String::new(),
        Some(name) => name.strip_prefix("refs/heads/").unwrap_or(name).into(),
        None => head.chars().take(7).collect(),
    }
}
