//! What the editor does by itself while the user writes code: it goes a level deeper after a bracket, and back at the closing one.
//!
//! The `text` crate makes the edits, in `typing.rs` and `lines.rs`. This file decides where they are wanted, because that needs the
//! language and the tree of the code. A bracket in a string or a comment is no bracket.
//!
//! The tree can be older than the text for a moment, since another thread reads the code. It was moved along with each edit, so it
//! only does not know what was typed in that moment. Before the first reading there is no tree, and then everything counts as code.

use crate::editor::{Burst, Editor, range_of};
use crate::highlight::{Highlighter, Language};
use gpui::{Context, Window};
use std::{iter, ops::Range};
use text::{Buffer, Companion, LineBreak};
use tree_sitter::Node;

/// The brackets that belong together.
const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

impl Editor {
    /// Types what the system sent for a key. A bracket can change more than its own place.
    pub(crate) fn type_sign(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sign = text.chars().next().filter(|sign| text.len() == sign.len_utf8());
        let Some((sign, known)) = sign.filter(|sign| opening(*sign).is_some()).zip(self.highlighter.as_ref()) else {
            return self.type_text(text, window, cx);
        };
        let places = self.document.selections().iter().map(range_of);
        let companions: Vec<_> = places.map(|place| known.companion(&self.document, sign, &place)).collect();
        let group = self.group(Burst::Typing, cx);
        let change = self.document.edit(|buffer| buffer.type_sign(sign, &companions, group).ok());
        self.finish_edit(change, window, cx);
    }
}

/// How deep the line is that Enter starts when it replaces `place`.
pub(crate) fn line_break(known: Option<&Highlighter>, buffer: &Buffer, place: Range<usize>) -> LineBreak {
    let Some(known) = known else { return LineBreak::Level };
    let before = known.end_of_code(buffer, place.start);
    let Some(last) = buffer.characters_before(before).next() else { return LineBreak::Level };
    if !known.is_code(before - last.len_utf8()) {
        return LineBreak::Level;
    }
    let mut behind = buffer.characters_after(place.end).skip_while(|next| is_blank(*next));
    let next = behind.next();
    // Between the tags of an element, such as `<div>|</div>`.
    let has_tags = matches!(known.language, Language::Html | Language::JavaScript);
    if has_tags && last == '>' && next == Some('<') && behind.next() == Some('/') {
        return LineBreak::Between;
    }
    match closing(last) {
        Some(closing) if next == Some(closing) => LineBreak::Between,
        Some(_) => LineBreak::Deeper,
        None if last == ':' && known.language == Language::Python => LineBreak::Deeper,
        None => LineBreak::Level,
    }
}

impl Highlighter {
    /// What comes with `sign` when it replaces `place`.
    fn companion(&self, buffer: &Buffer, sign: char, place: &Range<usize>) -> Companion {
        // In Python, the indentation says where a block ends.
        if self.language != Language::Python
            && buffer.characters_before(place.start).find(|before| !is_blank(*before)).is_none_or(is_line_break)
            && let Some(line) = self.line_of_opening(buffer, sign, place.start)
        {
            return Companion::IndentationOf(line);
        }
        Companion::Nothing
    }

    /// The line of the bracket that `sign` closes if it is typed at `from`.
    fn line_of_opening(&self, buffer: &Buffer, sign: char, from: usize) -> Option<usize> {
        let opening = opening(sign)?;
        let mut depth = 0;
        let mut at = from;
        for character in buffer.characters_before(from) {
            at -= character.len_utf8();
            if (character == opening || character == sign) && self.is_code(at) {
                if character == sign {
                    depth += 1;
                } else if depth > 0 {
                    depth -= 1;
                } else {
                    return buffer.point(at).map(|point| point.line as usize);
                }
            }
        }
        None
    }

    /// Goes back from a place over blanks and comments, but not to another line.
    fn end_of_code(&self, buffer: &Buffer, from: usize) -> usize {
        let mut end = from;
        loop {
            end -= buffer.characters_before(end).take_while(|character| is_blank(*character)).count();
            let around = end.checked_sub(1).and_then(|last| self.text_around(last..end));
            let comment = around.filter(|node| node.kind().contains("comment") && node.end_byte() == end);
            let line_of = |place| buffer.point(place).map(|point| point.line);
            match comment.map(|comment| comment.start_byte()).filter(|start| line_of(*start) == line_of(end)) {
                Some(start) => end = start,
                None => return end,
            }
        }
    }

    /// Whether a byte is neither in a string nor in a comment.
    fn is_code(&self, at: usize) -> bool {
        self.text_around(at..at + 1).is_none()
    }

    /// The string, comment or other text for people that all of `part` is in, unless code is embedded in it there.
    fn text_around(&self, part: Range<usize>) -> Option<Node<'_>> {
        let smallest = self.tree.as_ref()?.root_node().descendant_for_byte_range(part.start, part.end)?;
        let has = |node: &Node, kinds: &[&str]| kinds.iter().any(|kind| node.kind().contains(kind));
        iter::successors(Some(smallest), Node::parent)
            .find(|node| has(node, &["string", "comment", "char", "regex", "interpolation", "substitution"]))
            .filter(|node| !has(node, &["interpolation", "substitution"]))
    }
}

/// The bracket that closes this one.
fn closing(opening: char) -> Option<char> {
    BRACKETS.iter().find(|(open, _)| *open == opening).map(|(_, close)| *close)
}

/// The bracket that this one closes.
fn opening(closing: char) -> Option<char> {
    BRACKETS.iter().find(|(_, close)| *close == closing).map(|(open, _)| *open)
}

fn is_blank(character: char) -> bool {
    character == ' ' || character == '\t'
}

fn is_line_break(character: char) -> bool {
    character == '\r' || character == '\n'
}
