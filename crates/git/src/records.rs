//! Git separates names with zero bytes so a file name can contain a tab, a newline or even what looks like a change.
//! Local history reads the changes without needing a repository or touching any of those files.
//! The list of branches and the settings are read here too, so that one fuzz target for each can feed them without a repository.

use std::collections::{HashMap, HashSet};

/// Each entry of a listing made with `-z` ends with a zero byte.
pub(crate) fn entries(listing: &[u8]) -> impl Iterator<Item = &[u8]> {
    listing.split(|byte| *byte == 0).filter(|entry| !entry.is_empty())
}

pub(crate) struct Change<'a> {
    pub at: &'a str,
    pub time: u64,
    pub name: &'a [u8],
    old_mode: &'a str,
    mode: &'a str,
    before: &'a str,
    after: &'a str,
    status: &'a str,
}

impl Change<'_> {
    /// A change of permissions alone is no version. A change between a file and a link counts even with the same bytes.
    pub fn is_version(&self, text: Option<&str>) -> bool {
        (self.before != self.after || self.status == "T")
            && Some(self.after) != text
            && (text.is_none() || self.mode != "120000")
    }

    pub fn is_deleted_file(&self) -> bool {
        self.status == "D" && self.old_mode != "120000"
    }
}

/// Each recording starts with `/<hash> <seconds>`. The first change after it can start on the next line.
/// Stop at an incomplete record. A partial rename must never count as a deletion.
pub(crate) fn changes(listing: &[u8]) -> impl Iterator<Item = Change<'_>> {
    let mut fields = entries(listing);
    let mut recording = None;
    std::iter::from_fn(move || {
        loop {
            let raw = str::from_utf8(fields.next()?).ok()?;
            if let Some(header) = raw.strip_prefix('/') {
                let (at, seconds) = header.split_once(' ')?;
                recording = Some((at, seconds.parse().ok()?));
                continue;
            }
            let (at, time) = recording?;
            let mut parts = raw.trim_start().strip_prefix(':')?.split_ascii_whitespace();
            let old_mode = parts.next()?;
            let mode = parts.next()?;
            let before = parts.next()?;
            let after = parts.next()?;
            let status = parts.next()?;
            let name = fields.next()?;
            // Keep the old name of a rename. Its destination is a second name, never the start of a change.
            if status.starts_with('R') {
                fields.next()?;
            }
            return Some(Change { at, time, name, old_mode, mode, before, after, status });
        }
    })
}

/// The commits that the last fetch has brought for the current branch, from the file `FETCH_HEAD`. Their lines have nothing between the two
/// tabs. All others have `not-for-merge` there.
pub(crate) fn for_merging(listing: &str) -> impl Iterator<Item = &str> {
    let commit =
        |line| str::split_once(line, '\t').filter(|(_, rest)| rest.starts_with('\t')).map(|(commit, _)| commit);
    listing.lines().filter_map(commit)
}

/// Git's settings, which `git config --null --list` prints: the files of the computer first, and those of the repository last.
pub(crate) struct Settings<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Settings<'a> {
    pub fn read(listing: &'a str) -> Self {
        // A name cannot have a new line in it, and a value can. Without a value, the setting is switched on.
        let setting = |entry: &'a str| entry.split_once('\n').unwrap_or((entry, "true"));
        Self(listing.split_terminator('\0').map(setting).collect())
    }

    /// The section and the last part of the name must be in small letters.
    pub fn all(&self, name: &str) -> impl DoubleEndedIterator<Item = &'a str> {
        self.0.iter().filter(move |(its_name, _)| *its_name == name).map(|(_, value)| *value)
    }

    /// The last one counts.
    pub fn get(&self, name: &str) -> Option<&'a str> {
        self.all(name).next_back()
    }

    /// The remote of this branch, which it can also have without following a branch there. It is `.` for this repository itself.
    pub fn remote(&self, branch: &str) -> Option<&'a str> {
        self.get(&format!("branch.{branch}.remote"))
    }

    /// The remote of the branch that this one follows, and the full name of that branch there.
    pub fn followed(&self, branch: &str) -> Option<(&'a str, &'a str)> {
        Some((self.remote(branch)?, self.get(&format!("branch.{branch}.merge"))?))
    }
}

pub(crate) const LOCAL: &str = "refs/heads/";
pub(crate) const REMOTE: &str = "refs/remotes/";

pub(crate) struct ListedBranch<'a> {
    pub name: &'a str,
    pub is_remote: bool,
    pub is_current: bool,
    /// The working copy that has it checked out, if there is one.
    pub folder: &'a str,
}

/// Reads six fields for each branch, which `Repo::branches` asks for. Each ends with a zero byte, because a folder can have any other
/// sign in its path.
pub(crate) fn listed_branches<'a>(listing: &'a str) -> Vec<ListedBranch<'a>> {
    let fields: Vec<_> = listing.split('\0').collect();
    let (listed, _) = fields.as_chunks::<6>();
    // One with another name is no stand-in, or nobody would find `release` when `fix` follows it.
    let namesakes = listed.iter().filter(|[_, name, _, _, there, _]| name == there);
    let followed: HashSet<_> = namesakes.map(|[_, _, _, upstream, _, _]| *upstream).collect();
    let branch = |&[head, name, leads_to, _, _, folder]: &[&'a str; 6]| {
        let is_current = head.ends_with('*'); // Before it is the end of the last line.
        let is_remote = name.starts_with(REMOTE);
        // `origin/HEAD` is only another name for a branch.
        if is_remote && (!leads_to.is_empty() || followed.contains(name)) {
            return None;
        }
        let name = name.strip_prefix(LOCAL).or(name.strip_prefix(REMOTE))?;
        Some(ListedBranch { name, is_remote, is_current, folder })
    };
    listed.iter().filter_map(branch).collect()
}

/// The names that were checked out last, each with its place in that order, the last one first. `moves` is what the log of `HEAD` says.
pub(crate) fn last_used(moves: &str) -> HashMap<&str, usize> {
    let mut used = HashMap::new();
    for line in moves.lines() {
        let names = line.strip_prefix("checkout: moving from ").and_then(|names| names.split_once(" to "));
        for name in names.into_iter().flat_map(|(from, to)| [to, from]) {
            let next = used.len();
            used.entry(name).or_insert(next);
        }
    }
    used
}
