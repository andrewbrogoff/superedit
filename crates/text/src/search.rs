//! Finding text and replacing it.
//!
//! The user writes a [`Query`], and a [`Pattern`] is what the `regex` crate makes of it. It looks at each line by itself, so a match never
//! reaches into the next one, whatever the expression says. The lines end where those of a [`Buffer`](crate::Buffer) do.
//!
//! None of this is quick enough for the interface to wait for: a large text can hold millions of matches.

use crate::{Buffer, Edit, Point};
use regex::{Captures, Error, Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, ops::Range};

/// More matches than this are replaced several at a time, or so many edits would take gigabytes and many seconds.
const MOST_EDITS: usize = 10_000;

/// A list shows at most this many characters of a line, and this many of them before the match.
const MOST_SHOWN: usize = 250;
const SHOWN_BEFORE: usize = 50;

/// What the user looks for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    /// The words, or the regular expression.
    pub text: String,
    /// Whether `a` and `A` differ.
    pub case: bool,
    /// Whether a match must not begin or end inside a word.
    pub words: bool,
    /// Whether `text` is a regular expression.
    pub regex: bool,
}

impl Query {
    /// Looks for exactly this text from now on, and keeps the rest as it is.
    pub fn look_for(&mut self, text: &str) {
        self.text = if self.regex { regex::escape(text) } else { text.into() };
    }
}

/// A line in which something was found, for a list of such lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Match {
    /// Where the first match in the line starts.
    pub start: Point,
    /// Where it ends.
    pub end: Point,
    /// The line without its ending. Of a long one, it is the part around the start of the match.
    pub text: String,
    /// How many UTF-16 units of the line are left out before `text`.
    pub cut: u32,
}

impl Match {
    /// What was `found` in this line, which has no ending.
    pub fn new(number: u32, line: &str, found: Range<usize>) -> Self {
        let units = |part: &str| part.encode_utf16().count() as u32;
        let is_long = line.char_indices().nth(MOST_SHOWN).is_some();
        let before = line[..found.start].char_indices().rev().nth(SHOWN_BEFORE - 1).filter(|_| is_long);
        let from = before.map_or(0, |(place, _)| place);
        let shown = line[from..].char_indices().nth(MOST_SHOWN).map_or(line.len(), |(length, _)| from + length);
        let column = units(&line[..found.start]);
        Self {
            start: Point { line: number, utf16: column },
            end: Point { line: number, utf16: column + units(&line[found]) },
            text: line[from..shown].into(),
            cut: units(&line[..from]),
        }
    }

    /// Where the match is in a text that may be another one by now: at its old column, in the line that is the same as this one was. If
    /// the `twins` do not tell which of several lines that is, it is the nearest to the old number, and of two as near the upper one.
    pub fn place_in(&self, buffer: &Buffer, twins: Twins) -> Option<usize> {
        let goes_on = self.text.chars().nth(MOST_SHOWN - 1).is_some();
        let is_same = |line: &str| {
            let mut passed = 0;
            let first = line.find(|character: char| {
                let is_first = passed == self.cut;
                passed += character.len_utf16() as u32;
                is_first
            });
            let shown = first.map_or("", |first| line[first..].trim_end_matches(['\r', '\n']));
            shown == self.text || goes_on && shown.starts_with(&self.text)
        };
        let same = buffer.text.lines().zip(0..).filter(|(line, _)| {
            line.len_bytes() >= self.text.len() && is_same(&Cow::from(*line)) // The length comes first, because it is quick.
        });
        let same: Vec<u32> = same.map(|(_, number)| number).collect();
        let Twins { above, below, went_above, went_below, are_all } = twins;
        // The end of a line can be like the end of others, in which the match is there and not further left.
        let are_all = are_all && self.cut == 0;
        let from_below = same.len().saturating_sub(below + 1);
        let can_be = match (went_above, went_below) {
            _ if !are_all && (same.len() > above + 1 + below || same.contains(&self.start.line)) => 0..same.len(),
            (true, false) => from_below..from_below + 1,
            (false, true) => above..above + 1,
            _ => above.min(from_below)..above.max(from_below) + 1,
        };
        let nearest = |lines: &[u32]| lines.iter().copied().min_by_key(|line| line.abs_diff(self.start.line));
        let line = same.get(can_be).and_then(nearest).or_else(|| nearest(&same))?;
        buffer.offset(Point { line, utf16: self.start.utf16 })
    }
}

/// The lines in the list that have the same words as a [`Match`] and are in the same file. They tell which of several lines it is, even
/// if the user has added or deleted some of them on the way through the list.
#[derive(Clone, Copy, Debug)]
pub struct Twins {
    /// How many are above it.
    pub above: usize,
    /// How many are below it.
    pub below: usize,
    /// Whether the user has been to one of those above. Where they have not been, all is as it was, so it is counted from there.
    pub went_above: bool,
    /// The same for those below.
    pub went_below: bool,
    /// Whether the list had each line with these words. Otherwise the text can have others, and then counting does not help.
    pub are_all: bool,
}

/// A [`Query`] that is ready to be used.
pub struct Pattern {
    regex: Regex,
    /// Whether `$1` in a replacement stands for a group.
    has_groups: bool,
}

impl Pattern {
    /// Fails if this is no regular expression, or a far too large one. The reason is for the user.
    pub fn new(query: &Query) -> Result<Self, String> {
        let wanted = if query.regex { query.text.clone() } else { regex::escape(&query.text) };
        let build = |text: &str| RegexBuilder::new(text).case_insensitive(!query.case).build();
        // By itself first, because `a)|(b` is a mistake, but would be none with the rest around it.
        let mut regex = build(&wanted);
        if query.words && regex.is_ok() {
            regex = build(&format!(r"\b{{start-half}}(?:{wanted})\b{{end-half}}"));
        }
        let regex = regex.map_err(|error| match error {
            // It says a lot more, but only the end of it is for people.
            Error::Syntax(text) => {
                format!("This is not a valid regular expression: {}", text.rsplit("error: ").next().unwrap_or_default())
            }
            _ => "This is too large to search for".into(),
        })?;
        Ok(Self { regex, has_groups: query.regex })
    }

    /// The places of all matches, from top to bottom. Empty ones, such as those of `x*` between two letters, are left out.
    ///
    /// It asks before each line and after each match whether it `is_wanted`, and ends early if not.
    pub fn find(&self, text: &str, is_wanted: &impl Fn() -> bool) -> impl Iterator<Item = Range<usize>> {
        let in_line = |(start, line)| self.regex.find_iter(line).map(move |found| moved(found.range(), start));
        let lines = lines(text).take_while(|_| is_wanted()).map(after_mark);
        lines.flat_map(in_line).take_while(|_| is_wanted()).filter(|found| !found.is_empty())
    }

    /// The lines with a match, from top to bottom, each with its first match. It ends early like [`Self::find`].
    pub fn lines(&self, text: &str, is_wanted: &impl Fn() -> bool) -> impl Iterator<Item = Match> {
        let mut number = 0;
        lines(text).take_while(|_| is_wanted()).filter_map(move |(start, line)| {
            let (after, rest) = after_mark((start, line));
            let found = self.regex.find_iter(rest).take_while(|_| is_wanted()).find(|found| !found.is_empty());
            // The empty line between CR and LF is none.
            let own = number;
            number += u32::from(!(line.is_empty() && text[..start].ends_with('\r') && text[start..].starts_with('\n')));
            Some(Match::new(own, line, moved(found?.range(), after - start)))
        })
    }

    /// The edits that replace all matches, or `only` the one at this place, and how many matches that are.
    ///
    /// In a regular expression, `$1` in `with` stands for what the first group has matched, and `$0` for the whole match. `\n` is a new
    /// line, `\t` a tab, `$$` one `$` and `\\` one `\`. Any other of these signs is just that sign.
    ///
    /// With very many matches, one edit replaces several of them and what is between them. But it never has one of the `kept` places
    /// behind its start, which are sorted: a caret there could not stay with its text.
    ///
    /// Returns `None` if the text would then have more than `most` bytes. That is known before there is any text of that size.
    pub fn replacements(
        &self,
        text: &str,
        only: Option<&Range<usize>>,
        with: &str,
        most: usize,
        kept: &[usize],
    ) -> Option<(Vec<Edit>, usize)> {
        let pieces = self.pieces(with, line_ending(text));
        let is_many = only.is_none() && self.find(text, &|| true).nth(MOST_EDITS).is_some();
        let least = if is_many { text.len() / MOST_EDITS } else { 0 };
        let has_kept =
            |from, to| kept.get(kept.partition_point(|place| *place <= from)).is_some_and(|place| *place <= to);
        let mut edits: Vec<Edit> = Vec::new();
        let (mut count, mut inserted, mut removed) = (0, 0, 0);
        let in_line = |(start, line)| self.regex.captures_iter(line).map(move |found| (start, found));
        for (start, groups) in lines(text).map(after_mark).flat_map(in_line) {
            let found = moved(groups.get_match().range(), start);
            if found.is_empty() || only.is_some_and(|only| *only != found) {
                continue;
            }
            let filled = || pieces.iter().map(|piece| piece.fill(&groups));
            count += 1;
            removed += found.len();
            inserted += filled().map(str::len).sum::<usize>();
            if inserted > most {
                return None;
            }
            match edits.last_mut() {
                Some(last) if found.start - last.range.start < least && !has_kept(last.range.start, found.end) => {
                    last.insert.push_str(&text[last.range.end..found.start]);
                    last.insert.extend(filled());
                    last.range.end = found.end;
                }
                _ => edits.push(Edit { range: found, insert: filled().collect() }),
            }
        }
        (text.len() - removed + inserted <= most).then_some((edits, count))
    }

    fn pieces<'text>(&self, with: &'text str, line_ending: &'text str) -> Vec<Piece<'text>> {
        if !self.has_groups {
            return vec![Piece::Text(with)];
        }
        let (mut pieces, mut rest) = (Vec::new(), with);
        while let Some(place) = rest.find(['$', '\\']) {
            let (before, sign) = rest.split_at(place);
            let (piece, length) = match sign.as_bytes() {
                [b'$', b'$', ..] => (Piece::Text("$"), 2),
                [b'\\', b'\\', ..] => (Piece::Text("\\"), 2),
                [b'\\', b'n', ..] => (Piece::Text(line_ending), 2),
                [b'\\', b't', ..] => (Piece::Text("\t"), 2),
                [b'$', digits @ ..] => self.group(digits).unwrap_or((Piece::Text("$"), 1)),
                _ => (Piece::Text("\\"), 1),
            };
            pieces.extend([Piece::Text(before), piece]);
            rest = &sign[length..];
        }
        pieces.push(Piece::Text(rest));
        pieces
    }

    /// The group whose number is behind a `$`, and the length of both. It is the longest number that a group has: with one group,
    /// `$12` is that group and then a 2.
    fn group(&self, digits: &[u8]) -> Option<(Piece<'static>, usize)> {
        let (mut number, mut group) = (0, None);
        for (index, digit) in digits.iter().take_while(|digit| digit.is_ascii_digit()).enumerate() {
            number = number * 10 + usize::from(digit - b'0');
            if number >= self.regex.captures_len() {
                break;
            }
            group = Some((Piece::Group(number), index + 2));
        }
        group
    }
}

/// A part of what takes the place of a match.
enum Piece<'text> {
    Text(&'text str),
    Group(usize),
}

impl<'text> Piece<'text> {
    /// A group that has matched nothing is empty.
    fn fill(&self, groups: &Captures<'text>) -> &'text str {
        match self {
            Self::Text(text) => text,
            Self::Group(number) => groups.get(*number).map_or("", |group| group.as_str()),
        }
    }
}

/// How the first line ends. That is how a [`Buffer`](crate::Buffer) ends new lines too.
fn line_ending(text: &str) -> &str {
    let Some(place) = text.find(['\n', '\r']) else { return "\n" };
    let length = if text[place..].starts_with("\r\n") { 2 } else { 1 };
    &text[place..place + length]
}

/// The lines without their endings, each with the place where it starts. Between CR and LF there is an empty one more, in which
/// nothing can be found.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut next = 0;
    text.split(['\n', '\r']).map(move |line| {
        let start = next;
        next += line.len() + 1;
        (start, line)
    })
}

/// A line from where it can be searched. The mark that some programs write at the start of a file in UTF-8 is no part of the
/// first line, so `^` fits behind it.
fn after_mark((start, line): (usize, &str)) -> (usize, &str) {
    let rest = line.strip_prefix('\u{feff}').filter(|_| start == 0).unwrap_or(line);
    (start + line.len() - rest.len(), rest)
}

fn moved(range: Range<usize>, by: usize) -> Range<usize> {
    range.start + by..range.end + by
}
