//! Finding text and replacing it.
//!
//! The user writes a [`Query`], and a [`Pattern`] is what the `regex` crate makes of it. It looks at each line by itself, so a match never
//! reaches into the next one, whatever the expression says. The lines end where those of a [`Buffer`](crate::Buffer) do.
//!
//! None of this is quick enough for the interface to wait for: a large text can hold millions of matches.

use crate::Edit;
use regex::{Captures, Error, Regex, RegexBuilder};
use std::ops::Range;

/// More matches than this are replaced several at a time, or so many edits would take gigabytes and many seconds.
const MOST_EDITS: usize = 10_000;

/// What the user looks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    pub fn find(&self, text: &str) -> impl Iterator<Item = Range<usize>> {
        let in_line = |(start, line)| self.regex.find_iter(line).map(move |found| moved(found.range(), start));
        lines(text).flat_map(in_line).filter(|found| !found.is_empty())
    }

    /// The edits that replace all matches, or `only` the one at this place, and how many matches that are.
    ///
    /// In a regular expression, `$1` in `with` stands for what the first group has matched, and `$0` for the whole match. Any other
    /// `$` is just that sign.
    ///
    /// Returns `None` if the text would then have more than `most` bytes. That is known before there is any text of that size.
    pub fn replacements(
        &self,
        text: &str,
        only: Option<&Range<usize>>,
        with: &str,
        most: usize,
    ) -> Option<(Vec<Edit>, usize)> {
        let pieces = self.pieces(with);
        let is_many = only.is_none() && self.find(text).nth(MOST_EDITS).is_some();
        let least = if is_many { text.len() / MOST_EDITS } else { 0 };
        let mut edits: Vec<Edit> = Vec::new();
        let (mut count, mut inserted, mut removed) = (0, 0, 0);
        let in_line = |(start, line)| self.regex.captures_iter(line).map(move |found| (start, found));
        for (start, groups) in lines(text).flat_map(in_line) {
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
                Some(last) if found.start - last.range.start < least => {
                    last.insert.push_str(&text[last.range.end..found.start]);
                    last.insert.extend(filled());
                    last.range.end = found.end;
                }
                _ => edits.push(Edit { range: found, insert: filled().collect() }),
            }
        }
        (text.len() - removed + inserted <= most).then_some((edits, count))
    }

    fn pieces<'text>(&self, with: &'text str) -> Vec<Piece<'text>> {
        if !self.has_groups {
            return vec![Piece::Text(with)];
        }
        let mut parts = with.split('$');
        let mut pieces = vec![Piece::Text(parts.next().unwrap_or_default())];
        for part in parts {
            // The longest number that a group has: with one group, `$12` is that group and then a 2.
            let (mut number, mut group) = (0, None);
            for (index, digit) in part.bytes().take_while(u8::is_ascii_digit).enumerate() {
                number = number * 10 + usize::from(digit - b'0');
                if number >= self.regex.captures_len() {
                    break;
                }
                group = Some((number, index + 1));
            }
            let (first, length) =
                group.map_or((Piece::Text("$"), 0), |(number, length)| (Piece::Group(number), length));
            pieces.extend([first, Piece::Text(&part[length..])]);
        }
        pieces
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

fn moved(range: Range<usize>, by: usize) -> Range<usize> {
    range.start + by..range.end + by
}
