//! Read complete records from a growing test report. The fuzz target uses the same reader with a queue of bytes.

use protocol::{TestNews, TestResult};
use std::io::{BufRead, Read};
use std::mem;

/// How many results are sent together.
const MOST_AT_ONCE: usize = 500;
/// After so many bytes no more is added, because the window refuses a message that is far longer.
const ENOUGH_AT_ONCE: usize = 1 << 20;

/// What a test takes besides its names.
const EACH: usize = 100;

const NO_ROOM: &str = "Too many tests have a message. The output of all tests has this one too.";

pub(super) struct Reader<R> {
    /// `None` after something that the plugin does not write, or too much. Then the end is never told, so nobody takes the rest for
    /// all of it.
    pub(super) results: Option<R>,
    longest_line: usize,
    /// The start of a line that was not written to its end yet.
    line: Vec<u8>,
    /// How many more bytes are passed on.
    room_for_names: usize,
    room_for_messages: usize,
}

impl<R: BufRead> Reader<R> {
    pub(super) fn new(results: R, longest_line: usize, room_for_names: usize, room_for_messages: usize) -> Self {
        Self { results: Some(results), line: Vec::new(), longest_line, room_for_names, room_for_messages }
    }

    /// Some of what was written since the last time. It is empty if there is nothing more yet.
    pub(super) fn news(&mut self) -> Vec<TestNews> {
        let mut news = Vec::new();
        let mut room = ENOUGH_AT_ONCE;
        while news.len() < MOST_AT_ONCE && room > 0 && self.reads_line() {
            room = room.saturating_sub(self.line.len());
            let one = serde_json::from_slice(&mem::take(&mut self.line)).ok();
            let one = one.map(|one| self.within_limits(one).unwrap_or(TestNews::NoRoom));
            if matches!(one, None | Some(TestNews::NoRoom)) {
                self.results = None;
            }
            news.extend(one);
        }
        news
    }

    /// Whether there is a whole line now.
    fn reads_line(&mut self) -> bool {
        let Some(results) = &mut self.results else { return false };
        let room = self.longest_line.saturating_sub(self.line.len());
        // What cannot be read counts as not written, and then the end is missing.
        let _ = results.take(room as u64).read_until(b'\n', &mut self.line);
        self.line.ends_with(b"\n")
    }

    fn within_limits(&mut self, mut news: TestNews) -> Option<TestNews> {
        if let TestNews::Result(TestResult { group, name, around, message, place, .. }) = &mut news {
            let place = place.as_ref().map_or(0, |(path, _)| path.len());
            self.room_for_names = self.room_for_names.checked_sub(
                [EACH, group.len(), name.len(), mem::size_of_val(around.as_slice()), place].iter().sum(),
            )?;
            match self.room_for_messages.checked_sub(message.len()) {
                Some(room) => self.room_for_messages = room,
                None => *message = NO_ROOM.into(),
            }
        }
        Some(news)
    }
}
