//! Commands that work on whole lines, and what the lines and words around a caret say.
//!
//! The interface offers these on keys. They only need the text, so they are here and not there. Each command makes one list of
//! edits and gives it to [`Buffer::edit`], so it is one step to undo, whatever the number of carets.
//!
//! The *chosen* lines are those that a caret is in or a selection reaches. A selection that ends at the start of a line does not
//! reach that line. Chosen lines next to each other are one block, so two carets in one line do the job once.

use crate::buffer::check_size;
use crate::motion::{line_end, word};
use crate::{Buffer, Change, Edit, EditError, Group, Selection};
use std::{collections::BTreeMap, ops::Range};

/// How many lines above and below a caret decide what one level of indentation is.
const AROUND: usize = 1000;

/// What a line can be indented with.
const BLANK: [char; 2] = [' ', '\t'];

/// Commands on the chosen lines. The only possible error is [`EditError::TooLarge`].
impl Buffer {
    /// Puts a copy above each block of chosen lines, so that the carets are in the lower one.
    pub fn duplicate_lines(&mut self) -> Result<Change, EditError> {
        let mut edits = Vec::new();
        for block in self.blocks() {
            let place = self.start(block.start);
            let mut copy = self.text.byte_slice(place..self.start(block.end)).to_string();
            if block.end == self.line_count() {
                copy += &self.break_before(block.end - 1); // The last line has no ending of its own.
            }
            edits.push(insertion(place, copy));
        }
        self.edit(edits, Group::New)
    }

    /// Deletes the chosen lines.
    pub fn delete_lines(&mut self) -> Result<Change, EditError> {
        let place = |block: Range<usize>| match block.start.checked_sub(1) {
            // The last line has no ending of its own, so the one before it goes.
            Some(before) if block.end == self.line_count() => line_end(&self.text, before)..self.len(),
            _ => self.start(block.start)..self.start(block.end),
        };
        let edits = self.blocks().into_iter().map(|block| deletion(place(block))).collect();
        self.edit(edits, Group::New)
    }

    /// Moves the chosen lines past the line below or above them. If one of the blocks cannot move, none does, so that they stay
    /// as far apart as they are and can be moved back.
    pub fn move_lines(&mut self, down: bool) -> Result<Change, EditError> {
        // Nothing can move past the empty line after a final line ending. The document would no longer end with a line ending.
        let all = self.line_count();
        let ends_open = self.start(all - 1) < self.len();
        let count = if ends_open { all } else { all - 1 };
        let clipped = self.blocks().into_iter().map(|block| block.start..block.end.min(count));
        let blocks: Vec<_> = clipped.filter(|block| !block.is_empty()).collect();
        if blocks.iter().any(|block| if down { block.end == count } else { block.start == 0 }) {
            return self.edit(Vec::new(), Group::New);
        }

        // It is the line beside a block that really moves, to the other side of it.
        let mut edits = Vec::new();
        let mut selections = self.selections().to_vec();
        for block in blocks {
            let passed = if down { block.end } else { block.start - 1 };
            let (mut from, to) =
                (self.start(passed)..self.start(passed + 1), if down { block.start } else { block.end });
            let mut line = self.text.byte_slice(from.clone()).to_string();
            if ends_open && block.end.max(passed + 1) == all {
                // One of them is the last line, which has no ending. So the line takes the line break to its other side.
                if down {
                    let line_break = self.break_before(passed);
                    from.start -= line_break.len();
                    line += &line_break;
                } else {
                    let line_break = line.split_off(line_end(&self.text, passed) - from.start);
                    line.insert_str(0, &line_break);
                }
            }
            let first_from =
                |line| self.selections().partition_point(|one| self.text.byte_to_line(one.range().start) < line);
            let moved = |place| if down { self.len().min(place + line.len()) } else { place - line.len() };
            for selection in &mut selections[first_from(block.start)..first_from(block.end)] {
                *selection = Selection { anchor: moved(selection.anchor), head: moved(selection.head) };
            }
            edits.push(deletion(from));
            edits.push(insertion(self.start(to), line));
        }
        self.edit_and_select(edits, selections)
    }

    /// Puts `unit` in front of the chosen lines, except for empty ones.
    pub fn indent_lines(&mut self, unit: &str) -> Result<Change, EditError> {
        let chosen = self.blocks().into_iter().flatten();
        let filled = chosen.filter(|line| self.start(*line) < line_end(&self.text, *line));
        let edits = filled.map(|line| insertion(self.start(line), unit.into())).collect();
        self.edit(edits, Group::New)
    }

    /// Takes one tab, or as many spaces as `unit` is wide, from the start of the chosen lines. A line with fewer loses those.
    pub fn unindent_lines(&mut self, unit: &str) -> Result<Change, EditError> {
        let width = if unit == "\t" { 4 } else { unit.len() };
        let mut edits = Vec::new();
        for line in self.blocks().into_iter().flatten() {
            let mut blanks = self.text.line(line).chars();
            let spaces = blanks.clone().take(width).take_while(|character| *character == ' ').count();
            let length = if blanks.next() == Some('\t') { 1 } else { spaces };
            edits.push(deletion(self.start(line)..self.start(line) + length));
        }
        self.edit(edits, Group::New)
    }

    /// Turns the chosen lines into comments. If all of them are comments already, it takes the signs away. Blank lines do not count.
    ///
    /// `signs` are the ways to start a comment. The first one is written, and all are understood, such as `///` in Rust.
    /// `end` is what a comment must end with, or empty if that is the end of the line. If it is not empty and the lines hold a sign
    /// already, nothing happens: such comments cannot be inside each other.
    pub fn toggle_comments(&mut self, signs: &[&str], end: &str) -> Result<Change, EditError> {
        let mut lines = Vec::new();
        for line in self.blocks().into_iter().flatten() {
            let text = self.text.byte_slice(self.start(line)..line_end(&self.text, line)).to_string();
            let indentation = text.len() - text.trim_start_matches(BLANK).len();
            let words = text.trim_matches(BLANK);
            if !words.is_empty() {
                lines.push((self.start(line), indentation, words.to_owned()));
            }
        }
        let comments: Option<Vec<_>> = lines.iter().map(|(.., words)| inside_comment(words, signs, end)).collect();
        let mut edits = Vec::new();
        if let Some(comments) = comments {
            for ((start, indentation, words), inside) in lines.iter().zip(comments) {
                let start = start + indentation;
                edits.push(deletion(start..start + inside.start));
                edits.push(deletion(start + inside.end..start + words.len()));
            }
        } else if end.is_empty() || !lines.iter().any(|(.., words)| words.contains(signs[0]) || words.contains(end)) {
            // All signs are in one column, so that the lines keep their shape.
            let column = lines.iter().map(|(_, indentation, _)| *indentation).min().unwrap_or(0);
            for (start, indentation, words) in &lines {
                edits.push(insertion(start + column, format!("{} ", signs[0])));
                if !end.is_empty() {
                    edits.push(insertion(start + indentation + words.len(), format!(" {end}")));
                }
            }
        }
        self.edit(edits, Group::New)
    }

    /// Presses Enter: each selection is replaced by a line break and the indentation of its line, as far as that is before the caret.
    pub fn insert_line_break(&mut self, group: Group) -> Result<Change, EditError> {
        let edits = self.line_breaks(self.selections().iter().map(Selection::range).collect())?;
        let edits = self.check_edits(edits)?;
        Ok(self.type_over(edits, group))
    }

    /// Starts a new line below each line with a caret, with the same indentation, and moves the caret there.
    pub fn start_line_below(&mut self) -> Result<Change, EditError> {
        let mut ends: Vec<_> = self.selections().iter().map(|one| self.end_of_line_at(one.head)).collect();
        ends.dedup();
        let edits = self.line_breaks(ends.into_iter().map(|end| end..end).collect())?;
        self.replace(edits, Group::New)
    }

    /// Replaces each of these places with a line break and the indentation before it.
    fn line_breaks(&self, places: Vec<Range<usize>>) -> Result<Vec<Edit>, EditError> {
        let line_break = self.with_line_endings("\n");
        let blanks_of = |line: usize| {
            let blanks = self.text.line(line).chars().take_while(|character| BLANK.contains(character)).count();
            self.start(line)..self.start(line) + blanks
        };
        // Looked up once per line, because a single line can have many carets and an indentation of megabytes.
        let mut blanks = blanks_of(0);
        let mut indentations = Vec::with_capacity(places.len());
        for place in &places {
            let line = self.text.byte_to_line(place.start);
            if blanks.start != self.start(line) {
                blanks = blanks_of(line);
            }
            indentations.push(blanks.start..blanks.end.min(place.start));
        }
        // Checked before they are copied: many carets in a line that is mostly indentation could need more memory than there is.
        check_size(indentations.iter().map(Range::len).sum())?;
        let copies = indentations.into_iter().map(|blanks| format!("{line_break}{}", self.text.byte_slice(blanks)));
        Ok(places.into_iter().zip(copies).map(|(range, insert)| Edit { range, insert }).collect())
    }

    /// The numbers of the chosen lines, sorted and never touching each other.
    fn blocks(&self) -> Vec<Range<usize>> {
        let mut blocks: Vec<Range<usize>> = Vec::new();
        for selection in self.selections() {
            let range = selection.range();
            let (first, last) = (self.text.byte_to_line(range.start), self.text.byte_to_line(range.end));
            let ends_before_last = first < last && range.end == self.start(last);
            let end = if ends_before_last { last } else { last + 1 };
            match blocks.last_mut() {
                Some(block) if first <= block.end => block.end = block.end.max(end),
                _ => blocks.push(first..end),
            }
        }
        blocks
    }

    /// Where a line starts. The line after the last one starts at the end of the text.
    fn start(&self, line: usize) -> usize {
        self.text.line_to_byte(line)
    }

    fn end_of_line_at(&self, offset: usize) -> usize {
        line_end(&self.text, self.text.byte_to_line(offset))
    }

    /// The line ending in front of a line, or LF for the first line.
    fn break_before(&self, line: usize) -> String {
        let before = line.checked_sub(1).map(|before| line_end(&self.text, before)..self.start(line));
        before.map_or("\n".into(), |place| self.text.byte_slice(place).to_string())
    }
}

/// What the text says about itself.
impl Buffer {
    /// What one level of indentation is in the lines around this one: a tab, or some spaces. It is `usual` if they do not say.
    ///
    /// Each line that is further in than the line before it is a vote for the difference.
    pub fn indent_unit(&self, line: usize, usual: &str) -> String {
        let mut votes: BTreeMap<String, usize> = BTreeMap::new();
        let mut outer = String::new();
        for line in line.saturating_sub(AROUND)..self.line_count().min(line.saturating_add(AROUND)) {
            let mut rest = self.text.line(line).chars().peekable();
            let mut blanks = String::new();
            while let Some(blank) = rest.next_if(|character| BLANK.contains(character)) {
                blanks.push(blank);
            }
            if rest.peek().is_none_or(|character| ['\r', '\n'].contains(character)) {
                continue;
            }
            match blanks.strip_prefix(&outer) {
                Some(added) if added.starts_with('\t') => *votes.entry("\t".into()).or_default() += 1,
                // One space is most often a comment in several lines, and many are a line that goes on below a bracket.
                Some(added) if (2..=8).contains(&added.len()) && !added.contains('\t') => {
                    *votes.entry(added.into()).or_default() += 1;
                }
                _ => {}
            }
            outer = blanks;
        }
        // Of several with as many votes, this takes the smallest.
        votes.into_iter().rev().max_by_key(|(_, count)| *count).map_or(usual.into(), |(unit, _)| unit)
    }

    /// The word that a range is in, or that a caret touches: letters, digits and `_`. `None` if there is more in the range.
    pub fn word(&self, range: Range<usize>) -> Option<Range<usize>> {
        let word = word(&self.text, range.start);
        (!word.is_empty() && range.end <= word.end).then_some(word)
    }

    /// The next place with the same text as `selection`, going around at the end. `None` if there is no other.
    ///
    /// If `selection` is a whole word, only whole words count. Places that overlap or touch a selection are passed, because the two
    /// would become one.
    pub fn next_occurrence(&self, selection: Selection) -> Option<Selection> {
        let known = selection.range();
        if known.is_empty() {
            return None;
        }
        let is_whole_word = |place: &Range<usize>| self.word(place.clone()).as_ref() == Some(place);
        let only_words = is_whole_word(&known);
        let is_free = |place: &Range<usize>| {
            let next = self.selections().partition_point(|one| one.range().end < place.start);
            self.selections().get(next).is_none_or(|one| place.end < one.range().start)
        };

        let text = self.text();
        let wanted = &text[known.clone()];
        let below = text[known.end..].match_indices(wanted).map(|(start, _)| known.end + start);
        let above = text[..known.start].match_indices(wanted).map(|(start, _)| start);
        let mut places = below.chain(above).map(|start| start..start + known.len());
        let found = places.find(|place| is_free(place) && (!only_words || is_whole_word(place)))?;
        Some(selection.with_range(found))
    }
}

/// Finds what a comment holds, or `None` if `words` are not one comment. The space beside each sign belongs to the sign.
fn inside_comment(words: &str, signs: &[&str], end: &str) -> Option<Range<usize>> {
    let sign = signs.iter().filter(|sign| words.starts_with(**sign)).max_by_key(|sign| sign.len())?;
    let rest = &words[sign.len()..];
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    let mut inside = rest.strip_suffix(end)?;
    if !end.is_empty() {
        inside = inside.strip_suffix(' ').unwrap_or(inside);
        if inside.contains(end) {
            return None; // These are two comments with something between them.
        }
    }
    let start = words.len() - rest.len();
    Some(start..start + inside.len())
}

fn insertion(place: usize, insert: String) -> Edit {
    Edit { range: place..place, insert }
}

fn deletion(range: Range<usize>) -> Edit {
    Edit { range, insert: String::new() }
}
