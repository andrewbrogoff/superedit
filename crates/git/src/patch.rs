//! Takes the diff of one file apart into hunks, cuts these into single edits, and builds a smaller diff from the ones the user chose.
//!
//! This is what lets the user stage part of a file. Nothing here runs Git or touches files.
//! Everything is raw bytes, because a file under Git may hold any bytes, not only valid Unicode.
//!
//! ```text
//! diff --git a/poem b/poem        <- the header: everything before the first hunk
//! --- a/poem
//! +++ b/poem
//! @@ -1,2 +1,3 @@ title           <- a hunk: 2 lines from line 1 of the old file became 3 lines from line 1
//!  roses                          <- in both files
//! -violets                        <- only in the old file
//! +tulips                         <- only in the new file
//! +daisies
//! ```

use std::fmt;

/// The diff of one file. Its parts are slices of what Git printed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Patch<'a> {
    /// The lines before the first hunk, with their line ends.
    pub header: Vec<&'a [u8]>,
    /// The changed parts, from top to bottom.
    pub hunks: Vec<RawHunk<'a>>,
}

/// One changed part of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawHunk<'a> {
    /// The lines it covers in the old file.
    pub old: Span,
    /// The lines it covers in the new file.
    pub new: Span,
    /// The rest of its first line, starting at the closing ` @@`.
    pub title: &'a [u8],
    /// Its lines, with their first character and line ends.
    pub lines: Vec<&'a [u8]>,
}

/// Some lines of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// The first line. Git counts from 1, and uses 0 for a file without lines.
    pub start: u32,
    /// How many lines.
    pub count: u32,
}

impl<'a> Patch<'a> {
    /// Reads what `git diff` printed for one file.
    ///
    /// Returns `None` if it is not one plain list of hunks. Git prints other forms for a file with merge conflicts,
    /// and for a file that became a link: that is shown as one file deleted and another added.
    pub fn parse(diff: &'a [u8]) -> Option<Self> {
        let mut patch = Self::default();
        for line in diff.split_inclusive(|byte| *byte == b'\n') {
            match (line[0], patch.hunks.last_mut()) {
                (b'@', _) => patch.hunks.push(RawHunk::parse_first_line(line)?),
                (b'*', None) => return None, // `* Unmerged path`: a conflict of which Git has only our version.
                (_, None) => patch.header.push(line),
                (b' ' | b'+' | b'-' | b'\\', Some(hunk)) => hunk.lines.push(line),
                _ => return None,
            }
        }
        let files = patch.header.iter().filter(|line| line.starts_with(b"diff ")).count();
        (files <= 1).then_some(patch)
    }

    /// Writes the diff the way Git does.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = self.header.concat();
        for hunk in &self.hunks {
            bytes.extend(format!("@@ -{} +{}", hunk.old, hunk.new).bytes());
            bytes.extend(hunk.title);
            bytes.extend(hunk.lines.concat());
        }
        bytes
    }
}

impl<'a> RawHunk<'a> {
    fn parse_first_line(line: &'a [u8]) -> Option<Self> {
        let title_start = line.windows(3).position(|part| part == b" @@")?;
        let (spans, title) = line.split_at(title_start);
        let (old, new) = str::from_utf8(spans).ok()?.strip_prefix("@@ -")?.split_once(" +")?;
        Some(Self { old: Span::parse(old)?, new: Span::parse(new)?, title, lines: Vec::new() })
    }

    /// Cuts a hunk between its edits, so that the user can stage each of them alone. An edit is a run of lines that were removed or added.
    ///
    /// Git makes one hunk of edits that have fewer than seven unchanged lines between them. Those lines go to the upper piece, because
    /// Git takes a hunk that ends with its edit for the end of the file.
    pub fn cut(&self) -> Vec<Self> {
        let is_edit = |line: &[u8]| matches!(line[0], b'+' | b'-');
        let mut edited = false;
        let pieces = self.lines.chunk_by(|above, below| {
            edited |= is_edit(above);
            !(edited && above[0] == b' ' && is_edit(below))
        });
        let (mut old, mut new) = (self.old.lines_above(), self.new.lines_above());
        let piece = |lines: &[&'a [u8]]| {
            let count = |sign| lines.iter().filter(|line| [b' ', sign].contains(&line[0])).count() as u32;
            let piece = Self {
                old: Span::below(old, count(b'-')),
                new: Span::below(new, count(b'+')),
                title: self.title,
                lines: lines.into(),
            };
            old = old.saturating_add(piece.old.count);
            new = new.saturating_add(piece.new.count);
            piece
        };
        pieces.map(piece).collect()
    }
}

impl Span {
    /// Reads `5,3`, or `5` for a single line. Only Git's own spelling is accepted, so not `5,1` or `05`.
    fn parse(text: &str) -> Option<Self> {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        let span = Self { start: start.parse().ok()?, count: count.parse().ok()? };
        (span.to_string() == text).then_some(span)
    }

    /// Git counts from 1, but if there are no lines, it names the line above.
    fn below(lines_above: u32, count: u32) -> Self {
        Self { start: lines_above.saturating_add(u32::from(count > 0)), count }
    }

    /// How many lines the file has above these. That is also the number of the first of these, if one counts from 0.
    pub fn lines_above(self) -> u32 {
        self.start.saturating_sub(u32::from(self.count > 0))
    }
}

impl fmt::Display for Span {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.count {
            1 => write!(out, "{}", self.start),
            count => write!(out, "{},{count}", self.start),
        }
    }
}

/// Keeps the hunks at the `chosen` positions and corrects where they start in the new file.
///
/// Git puts a hunk at its new start line. That number counts on every hunk above it being applied. If one that adds two
/// lines is left out, everything below it lands two lines higher. In a file with repeated lines, Git would otherwise
/// find the wrong copy without noticing.
pub fn select_hunks<'a>(hunks: &[RawHunk<'a>], chosen: &[usize]) -> Vec<RawHunk<'a>> {
    let mut kept = Vec::new();
    // How many lines the hunks left out so far would have removed and added.
    let (mut removed, mut added) = (0, 0);
    for (position, hunk) in hunks.iter().enumerate() {
        if chosen.contains(&position) {
            let mut hunk = hunk.clone();
            hunk.new.start = hunk.new.start + removed - added;
            kept.push(hunk);
        } else {
            removed += hunk.old.count;
            added += hunk.new.count;
        }
    }
    kept
}
