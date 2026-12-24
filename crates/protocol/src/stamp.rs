//! A short fingerprint of a file's content, used to notice that a file is no longer what we last saw.

use serde::{Deserialize, Serialize};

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
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        Self(hash)
    }
}
