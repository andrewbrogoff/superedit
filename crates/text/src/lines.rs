//! Commands that work on whole lines, and what the lines and words around a caret say.
//!
//! The interface offers these on keys. They only need the text, so they are here and not there. Each command makes one list of
//! edits and gives it to [`Buffer::edit`], so it is one step to undo, whatever the number of carets.
//!
//! The *chosen* lines are those that a caret is in or a selection reaches. A selection that ends at the start of a line does not
//! reach that line. Chosen lines next to each other are one block, so two carets in one line do the job once.
//!
//! Two known limits, both without any loss. If a command puts an LF behind a CR that was a line ending by itself, the two become one
//! line ending. And if the document does not end with a line ending, an empty line that has moved to its end does not move back.

use crate::buffer::check_size;
use crate::motion::{BLANK, column, destination, end_of_blanks, is_whole_word, line_end, word};
use crate::selection::{follow, normalize};
use crate::{Buffer, Change, Edit, EditError, Group, Motion, Selection};
use std::{collections::BTreeMap, ops::Range};

/// How many lines above and below a caret decide what one level of indentation is.
const AROUND: usize = 1000;

/// How a language writes comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommentSigns {
    /// What a comment starts with.
    pub start: &'static str,
    /// What it ends with, or empty if that is the end of the line.
    pub end: &'static str,
    /// Signs that begin with `start` but are more than a comment, such as `///` in Rust. A line with one of them counts as code.
    pub code: &'static [&'static str],
}

/// How deep the line is that a line break starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineBreak {
    /// As deep as the line before it.
    Level,
    /// One unit deeper.
    Deeper,
    /// One unit deeper, and what stands behind the caret goes to one more line, which is not deeper. For Enter between two brackets.
    Between,
}

/// Commands on the chosen lines. The only possible error is [`EditError::TooLarge`].
impl Buffer {
    /// Puts a copy of each selected text behind it, and selects the copy. If nothing is selected, it puts a copy above each block of
    /// chosen lines, so that the carets are in the lower one.
    pub fn duplicate(&mut self) -> Result<Change, EditError> {
        let mut edits = Vec::new();
        let mut selections = self.selections().to_vec();
        let is_text = self.has_selected_text();
        if is_text {
            let mut added = 0;
            for selection in &mut selections {
                let range = selection.range();
                added += range.len();
                edits.push(insertion(range.end, self.text.byte_slice(range).to_string()));
                *selection = Selection { anchor: selection.anchor + added, head: selection.head + added };
            }
        } else {
            for block in self.chosen_lines() {
                let place = self.start(block.start);
                let mut copy = self.text.byte_slice(place..self.start(block.end)).to_string();
                if block.end == self.line_count() {
                    copy += &self.break_before(block.end - 1); // The last line has no ending of its own.
                }
                edits.push(insertion(place, copy));
            }
        }
        // Then a CR and an LF would meet and become one line ending, which belongs to the text and to its copy.
        if edits.iter().any(|copy| copy.insert.starts_with('\n') && copy.insert.ends_with('\r')) {
            return self.edit(Vec::new(), Group::New);
        }
        if is_text { self.edit_and_select(edits, selections, Group::New) } else { self.edit(edits, Group::New) }
    }

    /// Deletes the chosen lines.
    pub fn delete_lines(&mut self) -> Result<Change, EditError> {
        let place = |block: Range<usize>| match block.start.checked_sub(1) {
            // The last line has no ending of its own, so the one before it goes.
            Some(before) if block.end == self.line_count() => line_end(&self.text, before)..self.len(),
            _ => self.start(block.start)..self.start(block.end),
        };
        let edits = self.chosen_lines().into_iter().map(|block| deletion(place(block))).collect();
        self.edit(edits, Group::New)
    }

    /// Moves the chosen lines past the line below or above them. If one of the blocks cannot move, none does, so that they stay
    /// as far apart as they are and can be moved back.
    pub fn move_lines(&mut self, down: bool) -> Result<Change, EditError> {
        // Nothing can move past the empty line after a final line ending. The document would no longer end with a line ending.
        let all = self.line_count();
        let ends_open = self.start(all - 1) < self.len();
        let count = if ends_open { all } else { all - 1 };
        let clipped = self.chosen_lines().into_iter().map(|block| block.start..block.end.min(count));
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
        self.edit_and_select(edits, selections, Group::New)
    }

    /// Puts `unit` in front of the chosen lines, except for empty ones.
    pub fn indent_lines(&mut self, unit: &str) -> Result<Change, EditError> {
        let chosen = self.chosen_lines().into_iter().flatten();
        let filled = chosen.filter(|line| self.start(*line) < line_end(&self.text, *line));
        let edits = filled.map(|line| insertion(self.start(line), unit.into())).collect();
        self.edit(edits, Group::New)
    }

    /// Takes one tab, or as many spaces as `unit` is wide, from the start of the chosen lines. A line with fewer loses those.
    pub fn unindent_lines(&mut self, unit: &str) -> Result<Change, EditError> {
        let width = if unit == "\t" { 4 } else { unit.len() };
        let mut edits = Vec::new();
        for line in self.chosen_lines().into_iter().flatten() {
            let mut blanks = self.text.line(line).chars();
            let spaces = blanks.clone().take(width).take_while(|character| *character == ' ').count();
            let length = if blanks.next() == Some('\t') { 1 } else { spaces };
            edits.push(deletion(self.start(line)..self.start(line) + length));
        }
        self.edit(edits, Group::New)
    }

    /// Turns the chosen lines into comments. If all of them are comments already, it takes the signs away. Blank lines do not count.
    ///
    /// If nothing is selected, each caret then goes one line down, so that doing it again takes the next line.
    ///
    /// If comments have a sign at their end too, and the lines hold a sign already, nothing happens: such comments cannot be inside
    /// each other.
    pub fn toggle_comments(&mut self, signs: CommentSigns) -> Result<Change, EditError> {
        let CommentSigns { start: sign, end, .. } = signs;
        let lines: Vec<_> =
            self.chosen_words().map(|place| (self.text.byte_slice(place.clone()).to_string(), place)).collect();
        let comments: Option<Vec<_>> = lines.iter().map(|(words, _)| inside_comment(words, signs)).collect();
        let mut edits = Vec::new();
        if let Some(comments) = comments {
            for ((_, place), inside) in lines.iter().zip(comments) {
                edits.push(deletion(place.start..place.start + inside.start));
                edits.push(deletion(place.start + inside.end..place.end));
            }
        } else if !end.is_empty() && lines.iter().any(|(words, _)| words.contains(sign) || words.contains(end)) {
            return self.edit(edits, Group::New);
        } else {
            // All signs are in one column, so that the lines keep their shape.
            let start_of = |place: &Range<usize>| self.start(self.text.byte_to_line(place.start));
            let column = lines.iter().map(|(_, place)| place.start - start_of(place)).min().unwrap_or(0);
            for (_, place) in &lines {
                edits.push(insertion(start_of(place) + column, format!("{sign} ")));
                if !end.is_empty() {
                    edits.push(insertion(place.end, format!(" {end}")));
                }
            }
        }
        let edits = self.check_edits(edits)?;
        let selections = if self.has_selected_text() { self.selections().to_vec() } else { self.one_line_down() };
        if lines.is_empty() {
            self.set_selections(selections)?;
            return self.edit(Vec::new(), Group::New);
        }
        // The sign at the end belongs to the line that is selected.
        let selections = follow(&selections, &edits, true);
        self.edit_and_select(edits, selections, Group::New)
    }

    /// The carets, each one line further down. In the last line they stay.
    fn one_line_down(&self) -> Vec<Selection> {
        let last = self.start(self.line_count() - 1);
        let carets = self.selections().iter().map(|caret| match caret.head {
            head if head < last => destination(&self.text, head, Motion::Down, column(&self.text, head)),
            head => head,
        });
        // One that arrives in the last line can be behind one that stays there.
        normalize(carets.map(|place| Selection { anchor: place, head: place }).collect())
    }

    /// Presses Enter: each selection is replaced by a line break and the indentation of its line, as far as that is before the caret.
    /// If there is nothing else before the caret, the line break goes in front of the indentation, so that no line of blanks is left.
    ///
    /// `kind` says for each selection whether its new line goes one `unit` deeper.
    pub fn insert_line_break(
        &mut self,
        unit: &str,
        kind: impl Fn(&Self, Range<usize>) -> LineBreak,
        group: Group,
    ) -> Result<Change, EditError> {
        let (edits, carets) = self.line_breaks(self.selections().iter().map(Selection::range).collect(), unit, kind)?;
        self.type_and_select(edits, carets, group)
    }

    /// Starts a new line below each line with a caret, and moves the caret there. It is as deep as the one that Enter would start at
    /// the end of the line.
    pub fn start_line_below(
        &mut self,
        unit: &str,
        kind: impl Fn(&Self, Range<usize>) -> LineBreak,
    ) -> Result<Change, EditError> {
        let mut ends: Vec<_> = self.selections().iter().map(|one| self.end_of_line_at(one.head)).collect();
        ends.dedup();
        let (edits, carets) = self.line_breaks(ends.into_iter().map(|end| end..end).collect(), unit, kind)?;
        self.edit_and_select(edits, carets, Group::New)
    }

    /// Replaces each of these places as [`Buffer::insert_line_break`] says, and returns where the carets are then.
    fn line_breaks(
        &self,
        places: Vec<Range<usize>>,
        unit: &str,
        kind: impl Fn(&Self, Range<usize>) -> LineBreak,
    ) -> Result<(Vec<Edit>, Vec<Selection>), EditError> {
        let line_break = self.with_line_endings("\n");
        // Looked up once per line, because a single line can have many carets and an indentation of megabytes.
        let mut blanks = self.indentation(0);
        let mut found = Vec::with_capacity(places.len());
        let mut end_before = 0;
        for mut place in places {
            let kind = kind(self, place.clone());
            let line = self.text.byte_to_line(place.start);
            if blanks.start != self.start(line) {
                blanks = self.indentation(line);
            }
            let indentation = blanks.start..blanks.end.min(place.start);
            if place.start <= blanks.end {
                place.start = blanks.start;
            }
            if kind == LineBreak::Between {
                place.end += self.characters_after(place.end).take_while(|next| BLANK.contains(next)).count();
            }
            // Another caret can be in the same blanks.
            place.start = place.start.max(end_before);
            place.end = place.end.max(place.start);
            end_before = place.end;
            found.push((place, indentation, kind));
        }
        // Checked before they are copied: many carets in a line that is mostly indentation could need more memory than there is.
        check_size(found.iter().map(|(_, indentation, _)| indentation.len()).sum())?;

        let (mut edits, mut carets) = (Vec::with_capacity(found.len()), Vec::with_capacity(found.len()));
        let (mut added, mut removed) = (0, 0);
        for (range, indentation, kind) in found {
            let outer = format!("{line_break}{}", self.text.byte_slice(indentation));
            let (deeper, behind) = match kind {
                LineBreak::Level => ("", ""),
                LineBreak::Deeper => (unit, ""),
                LineBreak::Between => (unit, outer.as_str()),
            };
            let insert = [&outer, deeper, behind].concat();
            let caret = range.start + added - removed + insert.len() - behind.len();
            carets.push(Selection { anchor: caret, head: caret });
            added += insert.len();
            removed += range.len();
            edits.push(Edit { range, insert });
        }
        Ok((edits, carets))
    }

    /// The places of the chosen lines without the blanks around them. Blank lines are left out.
    pub fn chosen_words(&self) -> impl Iterator<Item = Range<usize>> {
        self.chosen_lines().into_iter().flatten().filter_map(|line| {
            let (start, end) = (self.start(line), line_end(&self.text, line));
            let text = self.text.byte_slice(start..end).to_string();
            let words = text.trim_start_matches(BLANK);
            let start = end - words.len();
            Some(start..start + words.trim_end_matches(BLANK).len()).filter(|words| !words.is_empty())
        })
    }

    /// The numbers of the chosen lines, as blocks that are sorted and never touch each other.
    fn chosen_lines(&self) -> Vec<Range<usize>> {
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

    fn has_selected_text(&self) -> bool {
        self.selections().iter().any(|one| one.anchor != one.head)
    }

    /// Where a line starts. The line after the last one starts at the end of the text.
    fn start(&self, line: usize) -> usize {
        self.text.line_to_byte(line)
    }

    /// The blanks that a line starts with.
    pub(crate) fn indentation(&self, line: usize) -> Range<usize> {
        self.start(line)..end_of_blanks(&self.text, line)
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
    /// The characters from an offset on. It must not be inside a character.
    pub fn characters_after(&self, offset: usize) -> impl Iterator<Item = char> {
        self.text.chars_at(self.text.byte_to_char(offset))
    }

    /// The characters before an offset, starting with the nearest one. It must not be inside a character.
    pub fn characters_before(&self, offset: usize) -> impl Iterator<Item = char> {
        self.text.chars_at(self.text.byte_to_char(offset)).reversed()
    }

    /// What one level of indentation is in the lines around this one: a tab, or some spaces. If they do not say, it is a tab if one of
    /// them starts with a tab, and otherwise `usual`.
    ///
    /// Each line that is further in than the line before it is a vote for the difference. But the user may just have moved the chosen
    /// lines, and moving them back must use the same width. So if only one of the two is chosen, there is no vote. If nothing is
    /// selected, there is none for two chosen lines either, because Tab moves only what is behind each caret.
    pub fn indent_unit(&self, line: usize, usual: &str) -> String {
        let mut votes: BTreeMap<String, usize> = BTreeMap::new();
        let mut before: Option<(String, bool)> = None;
        let mut starts_with_tab = false;
        let has_selected_text = self.has_selected_text();
        let mut chosen = self.chosen_lines().into_iter().peekable();
        for line in line.saturating_sub(AROUND)..self.line_count().min(line.saturating_add(AROUND)) {
            let mut rest = self.text.line(line).chars().peekable();
            let mut blanks = String::new();
            while let Some(blank) = rest.next_if(|character| BLANK.contains(character)) {
                blanks.push(blank);
            }
            if rest.peek().is_none_or(|character| ['\r', '\n'].contains(character)) {
                continue;
            }
            starts_with_tab |= blanks.starts_with('\t');
            while chosen.next_if(|block| block.end <= line).is_some() {}
            let is_chosen = chosen.peek().is_some_and(|block| block.start <= line);
            if is_chosen && !has_selected_text {
                before = None;
                continue;
            }
            let same = before.as_ref().filter(|(_, was_chosen)| *was_chosen == is_chosen);
            match same.and_then(|(outer, _)| blanks.strip_prefix(outer)) {
                Some(added) if added.starts_with('\t') => *votes.entry("\t".into()).or_default() += 1,
                // One space is most often a comment in several lines, and many are a line that goes on below a bracket.
                Some(added) if (2..=8).contains(&added.len()) && !added.contains('\t') => {
                    *votes.entry(added.into()).or_default() += 1;
                }
                _ => {}
            }
            before = Some((blanks, is_chosen));
        }
        // Of several with as many votes, this takes the smallest.
        let most = votes.into_iter().rev().max_by_key(|(_, count)| *count);
        most.map_or(if starts_with_tab { "\t" } else { usual }.into(), |(unit, _)| unit)
    }

    /// For each selection, the word that it is in, or that the caret touches: letters, digits and `_`. `None` if it reaches further.
    pub fn words(&self) -> Vec<Option<Range<usize>>> {
        let mut last = 0..0;
        let word_of = |selection: &Selection| {
            let range = selection.range();
            // One word can be megabytes long and hold many carets.
            let is_known = !last.is_empty() && (last.start..=last.end).contains(&range.start);
            if !is_known {
                last = word(&self.text, range.start);
            }
            Some(last.clone()).filter(|word| !word.is_empty() && range.end <= word.end)
        };
        self.selections().iter().map(word_of).collect()
    }

    /// The next place with the same text as `selection`, going around at the end. `None` if there is no other.
    ///
    /// If `selection` is a whole word, only whole words count. As in any search, a place begins where the one before it ends or later:
    /// `aa` is in `aaaa` twice. Places that overlap or touch a selection are passed, because the two would become one.
    pub fn next_occurrence(&self, selection: Selection) -> Option<Selection> {
        let known = selection.range();
        if known.is_empty() {
            return None;
        }
        let only_words = word(&self.text, known.start) == known;
        let is_free = |place: &Range<usize>| {
            let next = self.selections().partition_point(|one| one.range().end < place.start);
            self.selections().get(next).is_none_or(|one| place.end < one.range().start)
        };

        let text = self.text();
        let wanted = &text[known.clone()];
        let below = text[known.end..].match_indices(wanted).map(|(start, _)| known.end + start);
        let above = text[..known.start].match_indices(wanted).map(|(start, _)| start);
        let mut places = below.chain(above).map(|start| start..start + known.len());
        let found = places.find(|place| is_free(place) && (!only_words || is_whole_word(&self.text, place)))?;
        Some(selection.with_range(found))
    }
}

/// Finds what a comment holds, or `None` if `words` are not one comment. The space beside each sign belongs to the sign.
fn inside_comment(words: &str, signs: CommentSigns) -> Option<Range<usize>> {
    if signs.code.iter().any(|sign| words.starts_with(sign)) {
        return None;
    }
    let rest = words.strip_prefix(signs.start)?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    let mut inside = rest.strip_suffix(signs.end)?;
    if !signs.end.is_empty() {
        inside = inside.strip_suffix(' ').unwrap_or(inside);
        if inside.contains(signs.end) {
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
