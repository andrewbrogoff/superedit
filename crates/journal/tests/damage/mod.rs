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
    /// The only file of the only journal, and what was in it.
    file: PathBuf,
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
        let journal = fs::read_dir(state.join("journals")).unwrap().next().unwrap().unwrap().path();
        let file = journal.join("0");
        Self { journals, bytes: fs::read(&file).unwrap(), file, texts }
    }

    /// Keeps only the start of the file. Recovery must give the text of the last complete line, and go on from there.
    pub fn check_cut(&self, length: usize) {
        fs::write(&self.file, &self.bytes[..length]).unwrap();
        let Recovery { mut documents, damaged } = self.recover();
        let Some(changes) = complete_lines(&self.bytes[..length]).checked_sub(1) else {
            assert!(documents.is_empty());
            assert_eq!(fs::read(&damaged[0]).unwrap(), self.bytes[..length], "a damaged file must be kept");
            fs::remove_file(&damaged[0]).unwrap();
            return;
        };
        assert!(damaged.is_empty());
        let (recovered, mut journal) = documents.pop().expect("a document");
        assert_eq!(recovered, document(self.texts[changes].clone()));

        let mut buffer = Buffer::new(&recovered.text).unwrap();
        journal.append(&act(&mut buffer, 0, 1).unwrap()).unwrap();
        drop(journal);
        assert_eq!(self.recover().documents[0].0, document(buffer.text()));
    }

    /// Overwrites part of the file. Whatever recovery makes of that, it must not lose anything silently.
    pub fn check_overwritten(&self, start: usize, garbage: &[u8]) {
        let mut bytes = self.bytes.clone();
        for (byte, wrong) in bytes[start..].iter_mut().zip(garbage) {
            *byte = *wrong;
        }
        fs::write(&self.file, &bytes).unwrap();
        let Recovery { documents, damaged } = self.recover();
        for kept in &damaged {
            assert_eq!(fs::read(kept).unwrap(), bytes);
            fs::remove_file(kept).unwrap();
        }
        let recovered: Vec<Document<u64>> = documents.into_iter().map(|(document, _)| document).collect();
        if recovered.is_empty() && damaged.is_empty() {
            // The damage changed the name of the folder, so this is now the journal of another one.
            assert_eq!(fs::read(&self.file).unwrap(), bytes);
        }
        let lines_before = complete_lines(&self.bytes[..start]);
        if lines_before > 0 {
            assert_eq!(recovered.len(), 1);
            assert!(complete_lines(&fs::read(&self.file).unwrap()) >= lines_before, "good changes must be used");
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
