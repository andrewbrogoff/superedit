//! Only saved source files of the agent's own working copy may be sent for checking. Repeat these checks before delivery.

use crate::{files, names, walk};
use git::Repo;
use protocol::{Failure, Response};
use same_file::Handle;
use std::path::Path;
use std::sync::OnceLock;
use std::{fs, io};

/// Keep both directories open so that a replacement cannot inherit their numbers.
#[derive(Default)]
pub struct Copy(OnceLock<Option<[Handle; 2]>>);

impl Copy {
    pub fn read(&self, root: &Path, path: &str) -> Result<Response, Failure> {
        let file = Path::new(path);
        // An agent must not learn whether an ignored path exists.
        let refused = || {
            Failure::Unsupported(
                "Choose a regular source file in this copy that exists, has no links and is not ignored.".into(),
            )
        };
        check(root, file).map_err(|_| refused())?;
        let repo = match Repo::find(root) {
            Err(Failure::Unsupported(_)) if !root.ancestors().any(|p| p.join(".git").exists()) => None,
            result => result?,
        };
        let identity = match repo {
            Some(repo) => {
                let [top, git] = repo.source_copy(file)?.ok_or_else(refused)?;
                let open = |path| Handle::from_path(path).map_err(|_| Failure::Stale);
                Some([open(top)?, open(git)?])
            }
            None => {
                // Outside Git, use the same ignore rules as the file picker.
                if ignored(root, file).map_err(|_| refused())? {
                    return Err(refused());
                }
                None
            }
        };
        if let Err(now) = self.0.set(identity)
            && self.0.get() != Some(&now)
        {
            return Err(Failure::Stale);
        }
        let input = names::source(root, file).map_err(|_| refused())?;
        files::read_text(path, input)
    }
}

fn check(root: &Path, path: &Path) -> io::Result<()> {
    let relative = protocol::tree_path(root, path)?;
    if !protocol::source_path(relative) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut place = root.to_owned();
    for part in relative {
        // The spelling that Git sees matters even on disks where case or Unicode normalization does not.
        if !fs::read_dir(&place)?.flatten().any(|entry| entry.file_name() == part) {
            return Err(io::ErrorKind::NotFound.into());
        }
        place.push(part);
        let info = place.symlink_metadata()?;
        if info.is_symlink() || info.is_dir() && place.join(".git").try_exists()? {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    if !place.is_file() || !place.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn ignored(root: &Path, file: &Path) -> io::Result<bool> {
    // A local exception takes precedence over the user's global rules.
    let (global, error) = ignore::gitignore::GitignoreBuilder::new(root).build_global();
    if let Some(error) = error {
        // As with .gitignore below, a partial set of rules cannot tell us what may be read.
        return Err(io::Error::other(error));
    }
    let mut rules = vec![global];
    let mut parent = root.to_owned();
    for part in protocol::tree_path(root, file)? {
        let path = parent.join(".gitignore");
        if path.try_exists()? {
            let info = path.symlink_metadata()?;
            let mut builder = ignore::gitignore::GitignoreBuilder::new(&parent);
            if !info.is_file() || info.len() > walk::MOST_RULES || builder.add(path).is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            rules.push(builder.build().map_err(io::Error::other)?);
        }
        parent.push(part);
        let mut matches = rules.iter().rev().map(|rules| rules.matched(&parent, parent != file));
        if matches.find(|rule| !rule.is_none()).is_some_and(|rule| rule.is_ignore()) {
            return Ok(true);
        }
    }
    Ok(false)
}
