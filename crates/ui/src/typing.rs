//! What the editor does by itself while the user writes code: it closes brackets and quotes, goes a level deeper after a bracket,
//! comes back at the closing one, and shows which brackets belong together.
//!
//! The `text` crate makes the edits, in `typing.rs` and `lines.rs`. This file decides where they are wanted, because that needs the
//! language and the tree of the code. A bracket in a string or a comment is no bracket.
//!
//! The tree can be older than the text for a moment, since another thread reads the code. It was moved along with each edit, so it
//! only does not know what was typed in that moment. Before the first reading there is no tree, and then everything counts as code.

use crate::editor::{Burst, Editor, range_of};
use crate::highlight::{Highlighter, Language};
use gpui::{Context, Window};
use std::ops::Range;
use text::{Buffer, Companion, LineBreak};
use tree_sitter::{Node, Tree};

/// The brackets that belong together.
const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// What can stand behind a sign that gets closed, besides blanks. In front of anything else, the user most likely puts the sign around it.
/// A tag can begin or end there.
const ENDS: &str = ")]}<>,;:";

/// How many characters are searched for an opening bracket. If there is none, a large document would take too long.
const SEARCHED: usize = 1_000_000;

/// How many parts of a piece of code are searched for a bracket. Behind a mistake, all of a document can be one piece.
const PARTS: usize = 1000;

impl Editor {
    /// Types what the system sent for a key. A bracket or a quote can change more than its own place.
    pub(crate) fn type_sign(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sign = text.chars().next().filter(|sign| text.len() == sign.len_utf8());
        let is_special = |known: &&Highlighter, sign| opening(sign).is_some() || known.language.closing(sign).is_some();
        let Some((sign, known)) = sign.zip(self.highlighter.as_ref()).filter(|(sign, known)| is_special(known, *sign))
        else {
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
    /// The bracket beside a caret and the one that belongs to it, from left to right. The one behind the caret goes first.
    pub(crate) fn brackets_at(&self, buffer: &Buffer, caret: usize) -> Option<[usize; 2]> {
        let behind = buffer.characters_after(caret).next().map(|sign| (sign, caret));
        let before = buffer.characters_before(caret).next().map(|sign| (sign, caret - 1));
        [behind, before].into_iter().flatten().find_map(|(sign, place)| {
            let signs = BRACKETS.into_iter().find(|(open, close)| [*open, *close].contains(&sign))?;
            let [opening, closing] = self.pair_around(place, signs)?;
            // The reader of the code makes up a bracket that is missing, and the text can be newer than the tree.
            let has = |sign: char, place: usize| buffer.characters_after(place).next() == Some(sign);
            let is_real = has(signs.0, opening.start_byte()) && has(signs.1, closing.start_byte());
            is_real.then(|| [opening.start_byte(), closing.start_byte()])
        })
    }

    /// Finds two brackets that belong together, if one of them is at `place`. They are parts of the same piece of code.
    fn pair_around(&self, place: usize, (opening, closing): (char, char)) -> Option<[Node<'_>; 2]> {
        let mut cursor = self.tree.as_ref()?.walk();
        while cursor.goto_first_child_for_byte(place).is_some() {}
        cursor.goto_parent();
        let code = cursor.node();
        let is = |node: &Node, sign: char| node.kind().chars().eq([sign]);
        let is_here = |pair: &[Node; 2]| pair.iter().any(|bracket| bracket.start_byte() == place);

        // Most often they are its first and its last part, and there can be thousands between them.
        if !code.is_error() {
            let ends = [code.child(0)?, code.child(code.child_count() - 1)?];
            if is(&ends[0], opening) && is(&ends[1], closing) && is_here(&ends) {
                return Some(ends);
            }
        }
        let mut open = Vec::new();
        for part in code.children(&mut cursor).take(PARTS) {
            if is(&part, opening) {
                open.push(part);
            } else if is(&part, closing)
                && let Some(pair) = open.pop().map(|before| [before, part]).filter(is_here)
            {
                return Some(pair);
            }
        }
        None
    }

    /// What comes with `sign` when it replaces `place`.
    fn companion(&self, buffer: &Buffer, sign: char, place: &Range<usize>) -> Companion {
        if self.language.closing(sign).is_some() {
            let closing =
                if place.is_empty() { self.closing_at(buffer, sign, place.start) } else { self.language.closing(sign) };
            return closing.map_or(Companion::Nothing, Companion::Closing);
        }
        // In Python, the indentation says where a block ends.
        if self.language != Language::Python
            && self.text_at(buffer, place.start).is_none()
            && buffer.characters_before(place.start).find(|before| !is_blank(*before)).is_none_or(is_line_break)
            && let Some(line) = self.line_of_opening(buffer, sign, place.start)
        {
            return Companion::IndentationOf(line);
        }
        Companion::Nothing
    }

    /// What closes `sign` if it is typed at a caret, unless it should stay alone.
    fn closing_at(&self, buffer: &Buffer, sign: char, caret: usize) -> Option<&'static str> {
        let closing = self.language.closing(sign)?;
        let text = self.text_at(buffer, caret);
        let ends = |next: char| {
            let is_end_of_text = text.is_some() && ['"', '\'', '`'].contains(&next);
            next.is_whitespace() || ENDS.contains(next) || is_end_of_text
        };
        if !buffer.characters_after(caret).next().is_none_or(ends) {
            return None;
        }
        if let Some(text) = text {
            // A brace is for a value, as in `f"{a}"`, `` `${a}` `` and `"{}"`. The others are part of the text.
            return (sign == '{' && !text.kind().contains("comment")).then_some(closing);
        }
        if sign == '(' || sign == '[' || sign == '{' {
            return Some(closing);
        }
        let quotes = buffer.characters_before(caret).take_while(|before| *before == sign).count();
        if quotes == 2 && self.language == Language::Python {
            return Some(if sign == '"' { "\"\"\"" } else { "'''" });
        }
        // Behind a word it closes a text or is an apostrophe, unless the word is a sign for a special string.
        let is_letter = |character: &char| character.is_alphanumeric() || *character == '_';
        let word: String = buffer.characters_before(caret).take_while(is_letter).take(3).collect();
        let is_prefix = word.len() <= 2 && word.chars().all(|letter| self.language.string_prefixes().contains(letter));
        (quotes == 0 && (is_prefix || sign == '`')).then_some(closing)
    }

    /// Whether the caret is between two signs with nothing in them, such as `()` or `""`.
    pub(crate) fn is_empty_pair(&self, buffer: &Buffer, caret: usize) -> bool {
        let beside = buffer.characters_before(caret).next().zip(buffer.characters_after(caret).next());
        let Some((before, after)) = beside else { return false };
        if !self.language.closing(before).is_some_and(|closing| closing.starts_with(after)) {
            return false;
        }
        if before != after {
            return self.is_code(caret - 1) && self.is_code(caret);
        }
        // One text, and not the end of one and the start of another, as in `"a""b"`.
        let both = caret - 1..caret + 1;
        let root = self.tree.as_ref().map(Tree::root_node);
        let text = root.and_then(|root| root.descendant_for_byte_range(both.start, both.end));
        text.is_some_and(|text| text.byte_range() == both)
    }

    /// The line of the bracket that `sign` closes if it is typed at `from`.
    fn line_of_opening(&self, buffer: &Buffer, sign: char, from: usize) -> Option<usize> {
        let opening = opening(sign)?;
        let mut depth = 0;
        let mut at = from;
        for character in buffer.characters_before(from).take(SEARCHED) {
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

    /// The string, comment or other text that a caret is in.
    fn text_at(&self, buffer: &Buffer, caret: usize) -> Option<Node<'_>> {
        if caret == 0 {
            return None;
        }
        // At the end of its line, a comment goes on, unless it has an end of its own. Some comments hold the line break too.
        let before = self.text_around(caret - 1..caret).filter(|node| {
            let start = buffer.slice(node.start_byte()..node.start_byte() + 2);
            let is_line = node.kind().contains("comment") && !matches!(start.as_deref(), Some("/*" | "<!"));
            is_line && buffer.characters_before(caret).next().is_some_and(|before| !is_line_break(before))
        });
        before.or_else(|| self.text_around(caret - 1..caret + 1).filter(|_| caret < buffer.len()))
    }

    /// The string, comment or other text for people that all of `part` is in, unless code is embedded in it there.
    fn text_around(&self, part: Range<usize>) -> Option<Node<'_>> {
        // One way down. Asking each node for its parent would start at the top every time.
        let mut cursor = self.tree.as_ref()?.walk();
        let mut text = None;
        loop {
            let node = cursor.node();
            let has = |kinds: &[&str]| kinds.iter().any(|kind| node.kind().contains(kind));
            if has(&["string", "comment", "char", "regex", "attribute_value"])
                || ["text", "jsx_text"].contains(&node.kind())
            {
                text = Some(node);
            } else if has(&["interpolation", "substitution"]) {
                text = None;
            }
            let found = cursor.goto_first_child_for_byte(part.start).map(|_| cursor.node().byte_range());
            if !found.is_some_and(|child| child.start <= part.start && part.end <= child.end) {
                return text;
            }
        }
    }
}

impl Language {
    /// What closes a bracket or a quote in this language.
    fn closing(self, opening: char) -> Option<&'static str> {
        Some(match opening {
            '(' => ")",
            '[' => "]",
            '{' => "}",
            '"' => "\"",
            // In Rust it is most often the start of a lifetime.
            '\'' if self != Self::Rust => "'",
            '`' if self == Self::JavaScript => "`",
            _ => return None,
        })
    }

    /// The letters that can stand in front of a string and belong to it, as in `f"{a}"`.
    fn string_prefixes(self) -> &'static str {
        match self {
            Self::Python => "bfrtuBFRTU",
            Self::Rust => "bcr",
            Self::C | Self::Cpp => "LRUu8",
            _ => "",
        }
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
