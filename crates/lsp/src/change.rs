//! Where a place in an older text of a document is now.
//!
//! Some problems are about the saved text, because the tool that found them reads the disk, such as rustc for rust-analyzer. The user
//! has often typed on by then. Only the two texts are compared, and not what happened in between. So it does not matter in how many
//! places at once or in which steps the text changed, or whether Undo led back.
//!
//! Lines are compared first, and then the words in the lines that changed. A line that was moved is found if there is only one like it.
//!
//! Known limit: if the only word of a problem is replaced, the problem goes away until the tool looks again. That is after the next save.
//! The same happens if that word is only changed and lines are added or taken out right beside it.

use protocol::Diagnostic;
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};
use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};
use text::Buffer;

/// How long to look for what is the same in two large texts. After that, the rest counts as changed.
const PATIENCE: Duration = Duration::from_millis(100);

/// Moves what was found in one text to where it is in another. What was replaced there is left out.
pub(crate) fn follow(problems: Vec<Diagnostic>, old: &str, new: &str) -> Vec<Diagnostic> {
    if old == new {
        return problems;
    }
    let (Ok(old_buffer), Ok(new_buffer)) = (Buffer::new(old), Buffer::new(new)) else { return problems };
    let moved_lines = MovedLines { old, old_lines: only_once(old), new_lines: only_once(new), new };
    let changes = changes(old, new);
    let follow = |problem: Diagnostic| {
        let (start, end) = (old_buffer.offset(problem.start), old_buffer.offset(problem.end));
        // The server can name any place, also one that no text has.
        let (Some(start), Some(end)) = (start, end) else { return Some(problem) };
        let range = start..end;
        let place = moved_lines.follow(&range).or_else(|| follow_changes(&changes, &range, old, new));
        let place = place.or_else(|| follow_sign(&changes, &range, old, new))?;
        Some(Diagnostic { start: new_buffer.point(place.start)?, end: new_buffer.point(place.end)?, ..problem })
    };
    problems.into_iter().filter_map(follow).collect()
}

/// Follows a place in the old text by the line it is in.
struct MovedLines<'a> {
    old: &'a str,
    old_lines: HashMap<&'a str, Option<usize>>,
    new_lines: HashMap<&'a str, Option<usize>>,
    new: &'a str,
}

/// Where each line starts, or `None` for one that the text has several times.
fn only_once(text: &str) -> HashMap<&str, Option<usize>> {
    let mut starts = HashMap::new();
    for (start, line) in lines(text) {
        starts.entry(without_end(line)).and_modify(|start| *start = None).or_insert(Some(start));
    }
    starts
}

/// The last line of a text has no end, but it can get one when it is moved.
fn without_end(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

impl MovedLines<'_> {
    /// Returns `None` if the first or the last line of the range is gone, or if there are several like it.
    fn follow(&self, range: &Range<usize>) -> Option<Range<usize>> {
        // A whole line ends where the next one starts, and that one may be elsewhere now.
        let text = self.old.get(range.clone())?;
        let inside = without_end(text);
        let follow = |place: usize| {
            let start = self.old[..place].rfind('\n').map_or(0, |end| end + 1);
            let line = without_end(self.old[start..].split('\n').next()?);
            self.old_lines[line]?;
            Some((*self.new_lines.get(line)?)? + place - start)
        };
        let (start, end) = (follow(range.start)?, follow(range.start + inside.len())?);
        if start > end {
            return None;
        }
        if inside == text {
            return Some(start..end);
        }
        let behind = self.new.get(end..)?;
        let line_end = ["\r\n", "\n"].into_iter().find(|line_end| behind.starts_with(line_end));
        Some(start..end + line_end.map_or(0, str::len))
    }
}

/// What was in `old` of the one text is now what is in `new` of the other.
struct Change {
    old: Range<usize>,
    new: Range<usize>,
}

/// Everything that changed, from the first place to the last.
fn changes(old: &str, new: &str) -> Vec<Change> {
    let until = Instant::now() + PATIENCE;
    let everything = Change { old: 0..old.len(), new: 0..new.len() };
    let in_lines = everything.split(old, new, lines, until);
    let in_words = in_lines.iter().flat_map(|change| change.split(old, new, words, until));
    in_words.map(|change| change.narrow(old, new)).collect()
}

/// A part of a text, with where it starts.
type Piece<'a> = (usize, &'a str);

fn lines(text: &str) -> Vec<Piece<'_>> {
    let mut lines = vec![];
    let mut start = 0;
    for line in text.split('\n') {
        lines.push((start, line));
        start += line.len() + 1;
    }
    lines
}

fn is_in_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn words(text: &str) -> Vec<Piece<'_>> {
    let is_between = |character: char| !is_in_word(character);
    let mut words = vec![];
    let mut start = 0;
    for piece in text.split_inclusive(is_between) {
        let word = piece.trim_end_matches(is_between);
        if !word.is_empty() {
            words.push((start, word));
        }
        start += piece.len();
    }
    words
}

impl Change {
    /// Compares the pieces of both texts. What lies between those that are still the same are smaller changes.
    fn split(&self, old: &str, new: &str, pieces: fn(&str) -> Vec<Piece<'_>>, until: Instant) -> Vec<Self> {
        let (old, new) = (&old[self.old.clone()], &new[self.new.clone()]);
        let (old_pieces, new_pieces) = (pieces(old), pieces(new));
        let [old_texts, new_texts] =
            [&old_pieces, &new_pieces].map(|pieces| pieces.iter().map(|(_, text)| *text).collect::<Vec<_>>());
        let steps = capture_diff_slices_deadline(Algorithm::Myers, &old_texts, &new_texts, Some(until));
        let same = steps.iter().filter(|step| step.tag() == DiffTag::Equal);
        let same = same.flat_map(|step| step.old_range().zip(step.new_range()));
        let same = same.map(|(in_old, in_new)| (old_pieces[in_old], new_pieces[in_new]));

        let mut changes = vec![];
        let (mut old_end, mut new_end) = (0, 0);
        for ((old_start, piece), (new_start, _)) in same.chain([((old.len(), ""), (new.len(), ""))]) {
            if old[old_end..old_start] != new[new_end..new_start] {
                changes.push(Self {
                    old: self.old.start + old_end..self.old.start + old_start,
                    new: self.new.start + new_end..self.new.start + new_start,
                });
            }
            (old_end, new_end) = (old_start + piece.len(), new_start + piece.len());
        }
        changes
    }

    /// Takes off what is the same at the start and at the end.
    fn narrow(self, old: &str, new: &str) -> Self {
        let (old, new) = (&old[self.old.clone()], &new[self.new.clone()]);
        let same = |(a, b): &(char, char)| a == b;
        let start: usize =
            old.chars().zip(new.chars()).take_while(same).map(|(character, _)| character.len_utf8()).sum();
        let behind = old[start..].chars().rev().zip(new[start..].chars().rev());
        let behind: usize = behind.take_while(same).map(|(character, _)| character.len_utf8()).sum();
        Self { old: self.old.start + start..self.old.end - behind, new: self.new.start + start..self.new.end - behind }
    }
}

/// Returns `None` if everything in the range was replaced. What was typed at its edges does not belong to it.
fn follow_changes(changes: &[Change], range: &Range<usize>, old: &str, new: &str) -> Option<Range<usize>> {
    if changes.iter().any(|Change { old, .. }| old.start <= range.start && range.end <= old.end) {
        return None;
    }
    let before_start = changes.iter().rfind(|change| change.old.start <= range.start);
    let start = before_start.map_or(range.start, |change| change.new.end + range.start.saturating_sub(change.old.end));
    let behind_end = changes.iter().find(|change| range.end <= change.old.end);
    let (old_start, new_start) =
        behind_end.map_or((old.len(), new.len()), |change| (change.old.start, change.new.start));
    let end = new_start - old_start.saturating_sub(range.end);
    Some(start..end)
}

/// Follows a sign that is only once in the replaced part and in the new one, such as the `+` in `a + b` after both names were changed.
/// Not a word: the `x` in `next` is not the old `x`.
fn follow_sign(changes: &[Change], range: &Range<usize>, old: &str, new: &str) -> Option<Range<usize>> {
    let text = old.get(range.clone()).filter(|text| !text.contains(is_in_word))?;
    let change = changes.iter().find(|change| range.end <= change.old.end)?;
    let place_in = |part: &str| part.find(text).filter(|_| part.matches(text).nth(1).is_none());
    place_in(&old[change.old.clone()])?;
    let start = change.new.start + place_in(&new[change.new.clone()])?;
    Some(start..start + text.len())
}
