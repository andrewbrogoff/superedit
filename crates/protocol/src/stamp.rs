//! A short fingerprint of a file's content, and of its place if a link leads there, used to notice that a file is no longer what
//! we last saw.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;

/// A fingerprint of some bytes: equal content gives equal stamps.
///
/// It is made to notice change, not to stop someone who builds two files with the same stamp on purpose.
/// The method is FNV-1a, which is short and gives the same answer in every release, unlike the standard library's hasher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp(u64);

impl Stamp {
    /// Makes the stamp of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        // Both numbers are fixed by the FNV-1a definition for 64 bits.
        Self(0xcbf2_9ce4_8422_2325).with(bytes)
    }

    /// Makes the stamp of the file at `path`, which holds `bytes`. If no link leads to the file, that is the stamp of the bytes.
    /// If the file is a link, or a folder on the way to it is one, the stamp is also made of the place where the bytes really are.
    /// So a file that became a link to another one has changed, even if both hold the same, and a save through it is refused.
    pub fn of_file(path: &Path, bytes: &[u8]) -> Self {
        let content = Self::of(bytes);
        if !path.ancestors().any(Path::is_symlink) {
            return content;
        }
        // A link that leads nowhere by now has no such place. Its own name still gives another stamp than without a link.
        content.with(path.canonicalize().unwrap_or_else(|_| path.into()).as_os_str().as_encoded_bytes())
    }

    fn with(self, bytes: &[u8]) -> Self {
        let mut hash = self.0;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        Self(hash)
    }
}

/// For the name of a file or folder.
impl fmt::LowerHex for Stamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, formatter)
    }
}
