//! A short fingerprint of a file's content, and of its place if a link leads there, used to notice that a file is no longer what
//! we last saw.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Where a file really is, with every link on the way to it followed. Whoever reads or writes a file finds this once, works
/// there and makes the stamp from it. So a stamp never names another file than the one that was read or written, even if a link
/// turns in that moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RealPlace {
    /// The file without links. Read and write here.
    pub path: PathBuf,
    is_behind_link: bool,
}

impl RealPlace {
    /// Finds the real place of `path`. A new file cannot be looked up, but its folder can. A link to a missing file is an error.
    pub fn of(path: &Path) -> io::Result<Self> {
        let real = match path.canonicalize() {
            Err(error) if error.kind() == ErrorKind::NotFound && !path.is_symlink() => {
                let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Err(error) };
                folder.canonicalize()?.join(name)
            }
            found => found?,
        };
        // This looks at the path once more, but only for whether a link is there: where it leads is settled. If a link came or
        // went in between, the stamp fits no later one, or it is the stamp of a plain file that holds the same.
        Ok(Self { path: real, is_behind_link: path.ancestors().any(Path::is_symlink) })
    }
}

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

    /// Makes the stamp of the file in this place, which holds `bytes`. If no link leads to the file, that is the stamp of the
    /// bytes. If the file is a link, or a folder on the way to it is one, the stamp is also made of the place where the bytes
    /// really are. So a file that became a link to another one has changed, even if both hold the same, and a save through it is
    /// refused.
    pub fn of_file(place: &RealPlace, bytes: &[u8]) -> Self {
        let content = Self::of(bytes);
        if place.is_behind_link { content.with(place.path.as_os_str().as_encoded_bytes()) } else { content }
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
