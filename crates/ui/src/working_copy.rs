//! What Git's own files say about a folder: which repository it is a working copy of, and which branch it is on.
//!
//! The list of recent folders shows this, see `folders.rs`. Those folders are not open, and nobody may have trusted them. So this
//! reads the start of a few small files and never runs Git, which would run what the folder's settings name.
//!
//! Trust in all working copies of a repository needs more, because any folder can name any repository: see [`repository_of`].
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
        Some(file) => match git_dir_of(&file).and_then(|name| named(folder, name)) {
            Some(git_dir) => git_dir,
            None => return Ok(None),
        },
        None => dot_git,
    };
    let Some(head) = start_of(&git_dir.join("HEAD")) else { return Ok(None) };
    let shared =
        start_of(&git_dir.join("commondir")).and_then(|shared| named(&git_dir, shared.trim())).unwrap_or(git_dir);
    let repository = shared.canonicalize().unwrap_or(shared);
    Ok(Some(WorkingCopy { repository, branch: branch_of(&head) }))
}

/// The Git folder of the repository that has `folder` as a working copy, by its real path with a slash at its end. What the folder claims
/// counts for nothing: either its own `.git` is that Git folder, or the repository names the folder, in a file that Git keeps for each
/// further working copy. So there is none for a folder that was moved by hand, and none for a submodule.
pub fn repository_of(folder: &Path) -> Option<String> {
    let dot_git = folder.join(".git");
    // A link can lead into any repository, and Git makes none.
    let kind = fs::symlink_metadata(&dot_git).ok()?;
    if kind.is_dir() {
        start_of(&dot_git.join("HEAD"))?;
        return Some(real_name(&dot_git)? + "/");
    }
    if !kind.is_file() {
        return None;
    }
    let git_dir = named(folder, git_dir_of(&start_of(&dot_git)?)?)?.canonicalize().ok()?;
    let worktrees = git_dir.parent().filter(|around| around.ends_with("worktrees"))?;
    let named_back = named(&git_dir, start_of(&git_dir.join("gitdir"))?.trim())?;
    if real_name(&named_back)? != real_name(&dot_git)? {
        return None;
    }
    Some(real_name(worktrees.parent()?)? + "/")
}

/// The working copies of a repository, given as [`repository_of`] names it. At the place of one that was moved can be something else now.
pub fn copies_of(repository: &str) -> Vec<String> {
    let linked = fs::read_dir(Path::new(repository).join("worktrees")).into_iter().flatten().flatten();
    let linked = linked.filter_map(|entry| {
        let git_dir = entry.path();
        named(&git_dir, start_of(&git_dir.join("gitdir"))?.trim())
    });
    let folders = linked.chain([repository.into()]).filter_map(|dot_git| real_name(dot_git.parent()?));
    folders.filter(|folder| repository_of(Path::new(folder)).as_deref() == Some(repository)).collect()
}

/// The real path of something, without the signs that Windows puts before it. Two names of the same thing become one.
fn real_name(path: &Path) -> Option<String> {
    let name = path.canonicalize().ok()?.into_os_string().into_string().ok()?;
    let Some(plain) = name.strip_prefix(r"\\?\") else { return Some(name) };
    Some(plain.strip_prefix(r"UNC\").map_or(plain.into(), |share| format!(r"\\{share}")))
}

/// The path that a file of Git in `folder` names. A name on another computer is none, because Windows would sign the user in there.
pub fn named(folder: &Path, name: &str) -> Option<PathBuf> {
    let computer = computer_of(name);
    (computer.is_none() || computer == computer_of(folder.to_str()?)).then(|| folder.join(name))
}

/// The `server` of a path such as `\\server\share`, which Git writes with other slashes and Windows also as `\\?\UNC\server\share`.
fn computer_of(path: &str) -> Option<String> {
    let path = path.replace('\\', "/").to_lowercase();
    let path = path.strip_prefix("//")?;
    path.strip_prefix("?/unc/").unwrap_or(path).split('/').next().map(Into::into)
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
