//! Takes the diff of one file apart into hunks, cuts these into single edits, and builds a smaller diff from the lines the user chose.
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

use std::collections::BTreeSet;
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
    /// Git makes one hunk of edits that have fewer than seven unchanged lines between them. Those lines go to the upper piece.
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

/// A line of a hunk, without its sign.
#[derive(Clone, Copy)]
struct Line<'a> {
    sign: u8,
    text: &'a [u8],
    /// Whether it has a line ending. Git says so in a line of its own, which is counted nowhere.
    ends: bool,
    is_chosen: bool,
}

/// Writes the hunks for Git with only the chosen lines, which `removed` and `added` name by their numbers in the old and in the new
/// file, from zero. Hunks without a chosen line are left out.
///
/// The result reads like the hunk from top to bottom: a removed line that was not chosen is still there, and an added one is not.
/// If an edit has as many removed lines as added ones, each takes the place of its counterpart. Otherwise one kind is above the
/// other, and `added_first` says which.
///
/// Git puts a hunk at its new start line. That number counts on everything above it being applied. If two added lines are
/// left out, everything below them lands two lines higher. In a file with repeated lines, Git would otherwise
/// find the wrong copy without noticing.
pub fn select_lines(
    hunks: &[RawHunk<'_>],
    removed: &BTreeSet<u32>,
    added: &BTreeSet<u32>,
    added_first: bool,
) -> Vec<u8> {
    let mut patch = Vec::new();
    // How many lines the hunks so far have taken out and put in.
    let (mut taken_out, mut put_in) = (0, 0);
    for hunk in hunks {
        let lines = hunk.choose(removed, added, added_first);
        if lines.iter().all(|line| line.sign == b' ') {
            continue;
        }
        let count_without = |sign| lines.iter().filter(|line| line.sign != sign).count() as u32;
        let (old, new) = (count_without(b'+'), count_without(b'-'));
        let lines_above = hunk.old.lines_above().saturating_add(put_in).saturating_sub(taken_out);
        patch.extend(format!("@@ -{} +{}", hunk.old, Span::below(lines_above, new)).bytes());
        patch.extend(hunk.title);
        // From the whole hunk, because the only line that has one may not be chosen.
        let ending: &[u8] = if hunk.lines.iter().any(|line| line.ends_with(b"\r\n")) { b"\r\n" } else { b"\n" };
        write_lines(&lines, ending, &mut patch);
        (taken_out, put_in) = (taken_out + old, put_in + new);
    }
    patch
}

impl<'a> RawHunk<'a> {
    /// The lines of the hunk in which only the chosen ones change something.
    fn choose(&self, removed: &BTreeSet<u32>, added: &BTreeSet<u32>, added_first: bool) -> Vec<Line<'a>> {
        let mut lines: Vec<Line<'a>> = Vec::new();
        let (mut old, mut new) = (self.old.lines_above(), self.new.lines_above());
        for line in &self.lines {
            let (sign, text) = (line[0], &line[1..]);
            if sign == b'\\' {
                lines.last_mut().into_iter().for_each(|above| above.ends = false);
                continue;
            }
            let is_chosen = if sign == b'-' { removed.contains(&old) } else { added.contains(&new) };
            lines.push(Line { sign, text, ends: true, is_chosen });
            old = old.saturating_add(u32::from(sign != b'+'));
            new = new.saturating_add(u32::from(sign != b'-'));
        }
        let mut chosen = Vec::new();
        for edit in lines.chunk_by(|above, below| above.sign != b' ' && below.sign != b' ') {
            let (first, second): (Vec<Line<'_>>, Vec<_>) =
                edit.iter().copied().partition(|line| (line.sign == b'+') == added_first);
            if first.len() == second.len() {
                chosen.extend(first.into_iter().zip(second).flat_map(|(one, other)| [one, other]));
            } else {
                chosen.extend(first.into_iter().chain(second));
            }
        }
        chosen.retain(|line| line.is_chosen || line.sign != b'+');
        chosen.iter_mut().filter(|line| !line.is_chosen).for_each(|line| line.sign = b' ');
        chosen
    }
}

/// Writes the lines of one hunk. What was the last line of the file, without a line ending, can have others below it now. Then it
/// gets this one, or it would become one line with the next.
fn write_lines(lines: &[Line<'_>], ending: &[u8], patch: &mut Vec<u8>) {
    let last = lines.iter().rposition(|line| line.sign != b'-');
    for (index, line) in lines.iter().enumerate() {
        let needs_ending = !line.ends && line.sign != b'-' && Some(index) != last;
        if !needs_ending || line.sign == b' ' {
            patch.push(if needs_ending { b'-' } else { line.sign });
            patch.extend(line.text);
            if !line.ends {
                patch.extend(b"\\ No newline at end of file\n");
            }
        }
        if needs_ending {
            patch.push(b'+');
            patch.extend(without_ending(line.text));
            patch.extend(ending);
        }
    }
}

pub(crate) fn without_ending(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}
