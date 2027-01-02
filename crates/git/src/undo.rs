//! What Git has of a file, for taking its changes back: the text of the last commit, to compare with, and the staged version, to
//! write in the place of the file.
//!
//! `git restore` would write the file itself, but it cannot be told what the user has seen: it replaces whatever is there by then, and
//! deletes a folder that stands in the way. So this only gives the bytes that it would write, and the backend writes them as it saves.

use crate::patch::Patch;
use crate::records::entries;
use crate::{LITERAL, Repo, first_line, is_small_file, is_unusable};
use protocol::{Failure, Response, Side, Stamp};
use std::fs;
use std::path::{MAIN_SEPARATOR, Path};
use text::MAX_BYTES;

/// What `git restore` would do with a file.
pub struct ToUndo {
    /// What to write.
    pub content: Vec<u8>,
    /// Whether the file may be run, if that changes too.
    pub may_run: Option<bool>,
    /// Whether that is only staged. Otherwise the last commit has it.
    pub is_staged: bool,
    /// The stamp of the changes that go, and of all that comes in their place.
    pub changes: Stamp,
}

impl Repo {
    /// Finds what undoing all changes of a file takes that are not staged. Whoever writes it must have read the file before this, or a
    /// change in between would be lost that is not in `changes`.
    pub fn to_undo(&self, path: &str) -> Result<ToUndo, Failure> {
        let name = self.name(path)?;
        let entry = self.staged_entry(&name)?.ok_or_else(|| unsupported("Git does not follow it yet"))?;
        let is_staged = self.committed_entry(&name)?.as_ref() != Some(&entry);
        let (mode, blob) = entry;
        let content = self.content(&name, &mode, &blob)?;
        // After the content, because something else can be staged while a filter is at work.
        let diff = self.diff(path, Side::Unstaged)?;
        if diff.is_empty() {
            return Err(Failure::Stale); // Nothing is changed any more.
        }
        let header = Patch::parse(&diff).ok_or(Failure::Stale)?.header;
        let says = |what: &[&str]| header.iter().any(|line| what.iter().any(|what| line.starts_with(what.as_bytes())));
        // With `git add --intent-to-add`, only the name is staged. An empty file would take the place of the text.
        if says(&["new file mode "]) {
            return Err(unsupported("nothing of it is staged or committed yet"));
        }
        let may_run = says(&["old mode ", "deleted file mode "]).then_some(mode == "100755");
        let changes = Stamp::of(&[mode.as_bytes(), &diff, &content].concat());
        Ok(ToUndo { content, may_run, is_staged, changes })
    }

    /// The text of a file in the last commit, for comparing it with the one in the window.
    pub(crate) fn last_commit(&self, path: &str) -> Result<Response, Failure> {
        let name = self.name(path)?;
        self.staged_entry(&name)?; // Not in a conflict: the last commit is only one of its sides.
        let (mode, blob) = self.committed_entry(&name)?.ok_or_else(|| unsupported("it is not in the last commit"))?;
        let text = String::from_utf8(self.content(&name, &mode, &blob)?).ok().filter(|text| !text.contains('\0'));
        let text = text.ok_or_else(|| unsupported("the last commit has no text in UTF-8 of it"))?;
        let text = self.with_endings_of(path, text, &name, &blob);
        let text = self.with_unchanged_lines_of(path, &text, &name, &blob).unwrap_or(text);
        Ok(Response::File { stamp: Stamp::of(text.as_bytes()), text, through_link: false })
    }

    /// Git can be told to take both kinds of line endings for the same, as it is on Windows. Then a file may have other ones than Git
    /// would write, and that is no change. So the text gets those of the file, if Git says that it is still the same one.
    fn with_endings_of(&self, path: &str, text: String, name: &str, blob: &str) -> String {
        let has_returns = |text: &[u8]| {
            text.split_inclusive(|byte| *byte == b'\n').next().is_some_and(|line| line.ends_with(b"\r\n"))
        };
        let Some(file) = is_small_file(path).then(|| fs::read(path).ok()).flatten() else { return text };
        let other = match (has_returns(text.as_bytes()), has_returns(&file)) {
            (true, false) => text.replace("\r\n", "\n"),
            (false, true) => text.replace('\n', "\r\n"),
            _ => return text,
        };
        if self.is_same(&other, name, blob) { other } else { text }
    }

    /// Whether Git would keep this text of the file as the version that it has already.
    fn is_same(&self, text: &str, name: &str, blob: &str) -> bool {
        let hash = self.git(&["hash-object", &format!("--path={name}"), "--stdin"], text.as_bytes());
        hash.is_ok_and(|hash| first_line(&hash).is_ok_and(|hash| hash == blob))
    }

    /// An agent can leave both kinds of line endings in one file. Then the lines that Git calls unchanged get the endings that they have
    /// there. `None` if the file has only one kind, or if that is another text for Git.
    fn with_unchanged_lines_of(&self, path: &str, text: &str, name: &str, blob: &str) -> Option<String> {
        let file = is_small_file(path).then(|| fs::read_to_string(path).ok()).flatten()?;
        if [0, file.matches('\n').count()].contains(&file.matches("\r\n").count()) {
            return None;
        }
        let Response::ChangedLines { changes, .. } = self.changed_lines(path).ok()? else { return None };
        let (mut old, mut new) = (text.split_inclusive('\n'), file.split_inclusive('\n'));
        let (mut lines, mut done) = (String::with_capacity(text.len()), 0);
        for change in changes {
            let unchanged = (change.start - done) as usize;
            lines.extend(new.by_ref().take(unchanged));
            old.by_ref().take(unchanged).for_each(drop);
            lines.extend(old.by_ref().take(change.removed as usize));
            done = change.start + change.added;
            new.by_ref().take(change.added as usize).for_each(drop);
        }
        lines.extend(new);
        self.is_same(&lines, name, blob).then_some(lines)
    }

    /// The bytes that Git would write into the folder, after its filters.
    fn content(&self, name: &str, mode: &str, blob: &str) -> Result<Vec<u8>, Failure> {
        if !mode.starts_with("100") {
            return Err(unsupported("Git keeps it as a link or as a repository of its own"));
        }
        // Git reads all of it at once, and a filter can still change its size.
        let size = self.git(&["cat-file", "-s", blob], b"")?;
        if first_line(&size)?.parse().is_ok_and(|size: usize| size > MAX_BYTES) {
            return Err(Failure::TooLarge);
        }
        let content = self.git(&["cat-file", "--filters", &format!("--path={name}"), blob], b"")?;
        if content.len() > MAX_BYTES { Err(Failure::TooLarge) } else { Ok(content) }
    }

    /// The mode and the hash of what is staged of a file, which is as in the last commit if nothing else is. `None` if Git does not
    /// follow it.
    fn staged_entry(&self, name: &str) -> Result<Option<(String, String)>, Failure> {
        // `100644 <hash> <stage><Tab><name>`
        let listing = self.git(&[LITERAL, "ls-files", "--stage", "-z", "--", name], b"")?;
        let listing: Vec<_> = entries(&listing).map(String::from_utf8_lossy).collect();
        // If a folder has taken its place, Git also lists what is in there.
        let entry = listing.iter().filter_map(|entry| entry.split_once('\t')).find(|(_, other)| *other == name);
        let Some((entry, _)) = entry else { return Ok(None) };
        let fields: Vec<_> = entry.split(' ').collect();
        match fields[..] {
            [mode, blob, "0"] => Ok(Some((mode.into(), blob.into()))),
            _ => Err(unsupported("a merge left it in conflict. Solve that first")),
        }
    }

    /// The same of the last commit.
    fn committed_entry(&self, name: &str) -> Result<Option<(String, String)>, Failure> {
        let (_, commit) = self.head()?;
        // `100644 blob <hash><Tab><name>`
        let listing = self.git(&[LITERAL, "ls-tree", "-z", &commit, "--", name], b"")?;
        let entry = entries(&listing).next().map(String::from_utf8_lossy);
        let entry = entry.as_deref().and_then(|entry| entry.split_once('\t')?.0.split_once(" blob "));
        Ok(entry.map(|(mode, blob)| (mode.into(), blob.into())))
    }

    /// The name of a file as Git knows it.
    fn name(&self, path: &str) -> Result<String, Failure> {
        if is_unusable(path) {
            return Err(unsupported(crate::UNUSABLE));
        }
        if let Some(link) = self.link_above(Path::new(path)) {
            return Err(unsupported(&format!("it is behind the link {}. Open it in its real folder", link.display())));
        }
        Ok(self.inside(path).to_string().replace(MAIN_SEPARATOR, "/"))
    }
}

fn unsupported(reason: &str) -> Failure {
    Failure::Unsupported(reason.into())
}
