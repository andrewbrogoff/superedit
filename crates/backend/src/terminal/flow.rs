//! Counts the output that was sent to the window and that the window has not worked through yet. When it is behind, the worker stops reading,
//! the system's buffer fills up and the program waits. So nothing is lost and memory stays small.

use std::collections::VecDeque;

/// Bytes in one message, bytes on their way and messages on their way.
pub const MOST_IN_PIECE: usize = 32 << 10;
const MOST_BYTES: u64 = 256 << 10;
const MOST_PIECES: usize = 16;

/// All positions count the bytes from the start of the terminal.
#[derive(Default)]
pub struct Flow {
    sent: u64,
    confirmed: u64,
    /// Where each piece ends that is still on its way.
    ends: VecDeque<u64>,
}

impl Flow {
    /// How long the next piece may be. At zero, reading has to pause.
    pub fn room(&self) -> usize {
        if self.ends.len() == MOST_PIECES {
            return 0;
        }
        MOST_IN_PIECE.min((MOST_BYTES - (self.sent - self.confirmed)) as usize)
    }

    /// Notes a piece that is not longer than there is room for.
    pub fn sent(&mut self, bytes: usize) {
        self.sent += bytes as u64;
        self.ends.push_back(self.sent);
    }

    /// Returns false for a position that the window cannot mean.
    #[must_use]
    pub fn confirm(&mut self, through: u64) -> bool {
        if !(self.confirmed..=self.sent).contains(&through) {
            return false;
        }
        self.confirmed = through;
        while self.ends.front().is_some_and(|end| *end <= through) {
            self.ends.pop_front();
        }
        true
    }
}
