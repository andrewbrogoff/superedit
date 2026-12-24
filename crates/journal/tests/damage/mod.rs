//! Leaves a journal behind as a crash would, damages it, and checks what recovery makes of it.
//!
//! The property tests and the fuzz target `journal` both use it, so a crash found by the fuzzer can be replayed as a test.

use crate::session::{act, document};
use journal::{Document, Journals, Recovery};
use std::fs;
use std::path::{Path, PathBuf};
use text::Buffer;

/// The journal of an editing session that ended without a save.
pub struct Crashed {
    journals: Journals,
    /// The folder of the only journal, and what was in its only file.
    folder: PathBuf,
    /// The name that the file had when it was left behind last.
    number: u64,
    pub bytes: Vec<u8>,
    /// The text at the start, and after each change.
    texts: Vec<String>,
}

impl Crashed {
    /// Does what `actions` say, two bytes for each, in an empty state folder.
    pub fn new(state: &Path, actions: &[u8]) -> Self {
        let journals = Journals::new(state).unwrap();
        let mut buffer = Buffer::new("fn main() {\r\n\t\"é\"\n}").unwrap();
        let mut texts = vec![buffer.text()];
        let mut journal = journals.create(&document(buffer.text())).unwrap();
        for action in actions.as_chunks::<2>().0 {
            if let Some(change) = act(&mut buffer, action[0], action[1]) {
                journal.append(&change).unwrap();
                texts.push(buffer.text());
            }
        }
        drop(journal);
        let folder = fs::read_dir(state.join("journals")).unwrap().next().unwrap().unwrap().path();
        Self { journals, bytes: fs::read(folder.join("0")).unwrap(), folder, number: 0, texts }
    }

    /// The only file. Recovery gives it another name each time.
    fn file(&self) -> PathBuf {
        let names = fs::read_dir(&self.folder).unwrap().map(|entry| entry.unwrap().file_name());
        let files: Vec<_> = names.filter(|name| name != "lock").collect();
        assert_eq!(files.len(), 1);
        self.folder.join(&files[0])
    }

    /// Replaces the file by one with these bytes.
    fn leave_behind(&mut self, bytes: &[u8]) {
        for number in self.number..self.number + 10 {
            let _ = fs::remove_file(self.folder.join(number.to_string()));
        }
        // Higher than any number that recovery chose: the sync thread may still be about to delete lower ones.
        self.number += 10;
        fs::write(self.folder.join(self.number.to_string()), bytes).unwrap();
    }

    /// Keeps only the start of the file. Recovery must give the text of the last complete line, and go on from there.
    pub fn check_cut(&mut self, length: usize) {
        let bytes = self.bytes[..length].to_vec();
        self.leave_behind(&bytes);
        let Recovery { mut documents, damaged } = self.recover();
        assert!(damaged.is_empty(), "nothing was lost");
        let Some(changes) = complete_lines(&self.bytes[..length]).checked_sub(1) else {
            assert!(documents.is_empty());
            return;
        };
        let (recovered, mut journal) = documents.pop().expect("a document");
        assert_eq!(recovered, document(self.texts[changes].clone()));

        let mut buffer = Buffer::new(&recovered.text).unwrap();
        journal.append(&act(&mut buffer, 0, 1).unwrap()).unwrap();
        drop(journal);
        assert_eq!(self.recover().documents[0].0, document(buffer.text()));
    }

    /// Overwrites part of the file. Whatever recovery makes of that, it must not lose anything silently.
    pub fn check_overwritten(&mut self, start: usize, garbage: &[u8]) {
        let mut bytes = self.bytes.clone();
        for (byte, wrong) in bytes[start..].iter_mut().zip(garbage) {
            *byte = *wrong;
        }
        self.leave_behind(&bytes);
        let Recovery { documents, damaged } = self.recover();
        for kept in &damaged {
            assert_eq!(fs::read(kept).unwrap(), bytes);
            fs::remove_file(kept).unwrap();
        }
        let recovered: Vec<Document<u64>> = documents.into_iter().map(|(document, _)| document).collect();
        if recovered.is_empty() && damaged.is_empty() {
            // The damage changed the name of the folder, so this is now the journal of another one, or it took the only line ending.
            assert_eq!(fs::read(self.file()).unwrap(), bytes);
        }
        let lines_before = complete_lines(&self.bytes[..start]);
        if lines_before > 0 {
            assert_eq!(recovered.len(), 1);
            assert!(complete_lines(&fs::read(self.file()).unwrap()) >= lines_before, "good changes must be used");
        }

        // What is left is a sound journal of the same document.
        let again = self.recover();
        assert!(again.damaged.is_empty());
        assert_eq!(again.documents.into_iter().map(|(document, _)| document).collect::<Vec<_>>(), recovered);
    }

    fn recover(&self) -> Recovery<u64> {
        self.journals.recover("/project").unwrap()
    }
}

fn complete_lines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|byte| **byte == b'\n').count()
}
