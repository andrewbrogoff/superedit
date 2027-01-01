//! Finds the journals that a crashed window left behind, and turns each back into a document.

use crate::sync::{file_numbers, sync};
use crate::writer::{Files, create_private};
use crate::{Document, Journal, Journals, random_number};
use serde::de::DeserializeOwned;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;
use text::{Buffer, Change, Group, MAX_BYTES};

/// What was found for one folder.
pub struct Recovery<Stamp> {
    /// The unsaved documents, each with its last text. Its journal goes on from exactly that text.
    pub documents: Vec<(Document<Stamp>, Journal)>,
    /// What could not be read, or only in part. Nothing here was thrown away, and the user should be told where it is.
    /// A damaged journal can belong to another folder if the damage hides that. Damage that still reads as a valid change
    /// is not noticed.
    pub damaged: Vec<PathBuf>,
}

impl Journals {
    /// Takes over the journals of the documents that were open together with `folder`, except those still in use.
    ///
    /// Unlike all else here, this waits for the disk. First it lets the writer finish, which may still be busy with a journal that
    /// was let go.
    pub fn recover<Stamp: DeserializeOwned>(&self, folder: &str) -> io::Result<Recovery<Stamp>> {
        self.wait(Duration::MAX);
        fs::create_dir_all(&self.folder)?;
        // One window at a time. Each briefly locks the journals of other folders too, to see whose they are, and a window
        // that is looking for those at the same moment would take them for journals in use.
        let turn = File::options().write(true).create(true).truncate(false).open(self.folder.join("turn"))?;
        turn.lock()?;

        let mut recovery = Recovery { documents: Vec::new(), damaged: Vec::new() };
        for entry in fs::read_dir(&self.folder)? {
            let journal = entry?.path();
            if !journal.is_dir() {
                continue;
            }
            match self.recover_one(&journal, folder, &mut recovery.damaged) {
                Ok(found) => recovery.documents.extend(found),
                // Another window has it open.
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(_) => recovery.damaged.push(journal),
            }
        }
        Ok(recovery)
    }

    /// Recovers one document, or returns `None` if it belongs to another folder or has no readable file.
    fn recover_one<Stamp: DeserializeOwned>(
        &self,
        journal: &Path,
        folder: &str,
        damaged: &mut Vec<PathBuf>,
    ) -> io::Result<Option<(Document<Stamp>, Journal)>> {
        let path = journal.join("lock");
        let lock = match File::options().write(true).open(&path) {
            // Another window is just creating or deleting this journal.
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            lock => lock?,
        };
        lock.try_lock()?;
        // Another window deleted it after we opened the lock. From here on that cannot happen, because we hold the lock.
        if !fs::exists(path)? {
            return Ok(None);
        }
        for number in file_numbers(journal)?.into_iter().rev() {
            let path = journal.join(number.to_string());
            let kept = journal.with_extension(format!("{:016x}.damaged", random_number()));
            let mut file = File::options().read(true).write(true).open(&path)?;
            let Some(replayed) = replay::<Stamp>(&mut BufReader::new(&file))? else {
                // If even the first line is incomplete, the file was still being started, and nothing relied on it yet.
                if fs::read(&path)?.contains(&b'\n') {
                    fs::rename(&path, &kept)?;
                    damaged.push(kept);
                }
                continue;
            };
            if replayed.document.folder != folder {
                return Ok(None);
            }
            if replayed.damaged {
                let mut copy = create_private(&kept)?;
                // A piece at a time, because a journal can be large. Between two files, the system would copy it in one go and give up if
                // a signal came in the middle. `dyn` hides from it that this is a file.
                io::copy(&mut File::open(&path)? as &mut dyn Read, &mut copy)?;
                // It must be on the disk before the original is cut below.
                sync(journal, &copy)?;
                damaged.push(kept);
            }
            // The next change must follow the last good line.
            file.set_len(replayed.good_bytes)?;
            file.seek(SeekFrom::End(0))?;

            let files = Files::taken_over(journal.to_path_buf(), lock, number, file, self.written.clone());
            return Ok(Some((replayed.document, self.open(files))));
        }
        Ok(None)
    }
}

/// What the lines of one journal file add up to.
struct Replayed<Stamp> {
    /// The document after the last good change.
    document: Document<Stamp>,
    /// The length of the lines that were used.
    good_bytes: u64,
    /// Whether a complete line made no sense. An incomplete last line is normal: it is a change that was being written.
    damaged: bool,
}

/// Applies each change to the text in the first line, up to the first line that is incomplete or invalid.
///
/// Returns `None` if that already is the first line.
fn replay<Stamp: DeserializeOwned>(lines: &mut impl BufRead) -> io::Result<Option<Replayed<Stamp>>> {
    let mut line = Vec::new();
    let mut good_bytes = lines.read_until(b'\n', &mut line)?;
    let Some(mut document) = parse::<Document<Stamp>>(&line) else { return Ok(None) };
    let Ok(mut buffer) = Buffer::new(&document.text) else { return Ok(None) };
    let mut fresh_at = good_bytes;
    loop {
        // The buffer keeps every change for undo. A fresh one forgets them, or a long journal could need more memory than there is.
        if good_bytes - fresh_at >= MAX_BYTES {
            buffer = Buffer::new(&buffer.text()).expect("no edit makes a buffer too large");
            fresh_at = good_bytes;
        }
        line.clear();
        let bytes = lines.read_until(b'\n', &mut line)?;
        let applied = parse::<Change>(&line).is_some_and(|change| buffer.edit(change.edits, Group::New).is_ok());
        if !applied {
            break;
        }
        good_bytes += bytes;
    }
    document.text = buffer.text();
    Ok(Some(Replayed { document, good_bytes: good_bytes as u64, damaged: line.ends_with(b"\n") }))
}

/// Reads one line of JSON, or returns `None` if it is incomplete or invalid.
fn parse<T: DeserializeOwned>(line: &[u8]) -> Option<T> {
    serde_json::from_slice(line.strip_suffix(b"\n")?).ok()
}
