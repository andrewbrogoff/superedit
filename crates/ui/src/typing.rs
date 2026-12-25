//! What the editor does by itself while the user writes code: it closes brackets and quotes, goes a level deeper after a bracket,
//! comes back at the closing one, and shows which brackets belong together.
//!
//! The `text` crate makes the edits, in `typing.rs` and `lines.rs`. This file decides where they are wanted, because that needs the
//! language and the tree of the code. A bracket in a string or a comment is no bracket.
//!
//! Two rules matter most. Whoever types without looking at the screen must get what they typed. So nothing is closed where that is
//! doubtful: a missing sign is better than a wrong one. And there is no memory of what the editor has closed. Everything follows from
//! the text and its tree, which is read again first, see [`Highlighter::read`]. In a huge document there is no time for that. Then only
//! the line of the caret is read, see [`Highlighter::in_line`]. If there is no tree at all, everything counts as code.

use crate::editor::{Burst, Editor, range_of};
use crate::highlight::{Highlighter, Language, MOMENT};
use gpui::{Context, Window};
use std::ops::Range;
use text::{Buffer, Change, Companion, Group, LineBreak, Selection, Typed};
use tree_sitter::{Node, TreeCursor};

/// What can stand behind a sign that gets closed, besides blanks. In front of anything else, the user most likely puts the sign around it.
/// A tag can begin or end there.
const ENDS: &str = ")]}<>,;:";

/// How many characters before and as many behind the carets are searched for one key. Farther away, nobody would see a bracket.
const SEARCHED: usize = 20_000;

/// How many parts of a piece of code are searched for a bracket. Behind a mistake, all of a document can be one piece.
const PARTS: usize = 1000;

/// Where a bracket's other one is.
#[derive(PartialEq)]
enum Partner {
    There,
    Missing,
    /// Too far away to tell. Then an opening bracket gets one, and a closing one that is there is believed.
    Unknown,
}

impl Editor {
    /// Types what the system sent for a key. A bracket or a quote can change more than its own place.
    pub(crate) fn type_sign(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sign = text.chars().next().filter(|sign| text.len() == sign.len_utf8());
        let is_special = |known: &Highlighter, sign| pair_with(sign).or(known.language.quote(sign)).is_some();
        let Some(sign) = sign.filter(|sign| self.highlighter.as_ref().is_some_and(|known| is_special(known, *sign)))
        else {
            return self.type_text(text, window, cx);
        };
        self.read_code();
        let selections = self.document.selections();
        let typed = |known: &Highlighter| {
            selections.iter().map(|one| known.typed(&self.document, sign, &range_of(one))).collect::<Vec<_>>()
        };
        let typed = self.highlighter.as_ref().map(typed).unwrap_or_default();
        let group = self.group(Burst::Typing, cx);
        let change = self.document.edit(|buffer| buffer.type_sign(sign, &typed, group).ok());
        self.finish_edit(change, window, cx);
    }

    pub(crate) fn backspace(&mut self, group: Group) -> Option<Change> {
        let unit = self.indent_unit();
        let is_between_signs = |one: &Selection| {
            self.highlighter.as_ref().is_some_and(|known| known.is_between_signs(&self.document, one.head))
        };
        if self.document.selections().iter().any(is_between_signs) {
            self.read_code();
        }
        let known = self.highlighter.as_ref();
        let closing_behind = |buffer: &Buffer, caret| match known {
            Some(known) if known.is_between_signs(buffer, caret) => {
                known.in_line(buffer, caret, Highlighter::closing_behind)
            }
            _ => 0,
        };
        self.document.edit(|buffer| Some(buffer.backspace(&unit, closing_behind, group)))
    }

    /// Lets the tree of the code fit the text, if that takes no longer than a moment.
    pub(crate) fn read_code(&mut self) {
        if let Some(highlighter) = self.highlighter.as_mut().filter(|known| !known.is_slow) {
            highlighter.read(&self.document, MOMENT);
        }
    }
}

/// How deep the line is that Enter starts when it replaces `place`.
pub(crate) fn line_break(known: Option<&Highlighter>, buffer: &Buffer, place: Range<usize>) -> LineBreak {
    let Some(known) = known else { return LineBreak::Level };
    let last = known.in_line(buffer, place.start, |known, buffer, caret| {
        let before = known.end_of_code(buffer, caret);
        let last = buffer.characters_before(before).next()?;
        known.is_code(before - last.len_utf8()).then_some(last)
    });
    let Some(last) = last else { return LineBreak::Level };
    let mut behind = buffer.characters_after(place.end).skip_while(|next| is_blank(*next));
    let next = behind.next();
    // Between the tags of an element, such as `<div>|</div>`.
    let has_tags = matches!(known.language, Language::Html | Language::JavaScript);
    if has_tags && last == '>' && next == Some('<') && behind.next() == Some('/') {
        return LineBreak::Between;
    }
    match pair_with(last).filter(|pair| pair.starts_with(last)) {
        Some(pair) if next.is_some_and(|next| pair.ends_with(next)) => LineBreak::Between,
        Some(_) => LineBreak::Deeper,
        None if last == ':' && known.language == Language::Python => LineBreak::Deeper,
        None => LineBreak::Level,
    }
}

/// The matching bracket.
impl Highlighter {
    /// The bracket beside a caret and the one that belongs to it, from left to right. The one behind the caret goes first.
    pub(crate) fn brackets_at(&self, buffer: &Buffer, caret: usize) -> Option<[usize; 2]> {
        let behind = buffer.characters_after(caret).next().map(|sign| (sign, caret));
        let before = buffer.characters_before(caret).next().map(|sign| (sign, caret - 1));
        [behind, before].into_iter().flatten().find_map(|(sign, place)| {
            let signs = pair_with(sign)?;
            let [opening, closing] = self.pair_around(place, signs)?;
            // The reader of the code makes up a bracket that is missing, and the text can be newer than the tree.
            let places = [opening.start_byte(), closing.start_byte()];
            let is_real = places
                .into_iter()
                .zip(signs.chars())
                .all(|(place, sign)| buffer.characters_after(place).next() == Some(sign));
            is_real.then_some(places)
        })
    }

    /// Finds two brackets that belong together, if one of them is at `place`. They are parts of the same piece of code.
    fn pair_around(&self, place: usize, signs: &str) -> Option<[Node<'_>; 2]> {
        let (opening, closing) = signs.split_at(1);
        let mut cursor = self.cursor_at(place)?;
        cursor.goto_parent();
        let code = cursor.node();
        let is = |node: &Node, sign: &str| node.kind() == sign;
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
}

/// Typed signs.
impl Highlighter {
    /// Answers a question about a caret. If the tree is older than the text, only the line is read, unless it begins in a text.
    fn in_line<Answer>(
        &self,
        buffer: &Buffer,
        caret: usize,
        answer: impl FnOnce(&Self, &Buffer, usize) -> Answer,
    ) -> Answer {
        let size = |signs: &mut dyn Iterator<Item = char>| {
            signs.take(PARTS).take_while(|sign| !is_line_break(*sign)).map(char::len_utf8).sum::<usize>()
        };
        let start = caret - size(&mut buffer.characters_before(caret));
        if self.is_read || self.is_in_text(buffer, start) {
            return answer(self, buffer, caret);
        }
        let end = caret + size(&mut buffer.characters_after(caret));
        let line = buffer.slice(start..end).and_then(|line| Buffer::new(&line).ok()).expect("a part of the document");
        let mut known = Self::new(self.language);
        known.read(&line, MOMENT);
        answer(&known, &line, caret - start)
    }

    /// What `sign` does when it replaces `place`.
    fn typed(&self, buffer: &Buffer, sign: char, place: &Range<usize>) -> Typed {
        let closing = self.language.closing(sign);
        let starts_line = pair_with(sign).is_some_and(|pair| pair.ends_with(sign))
            && buffer.characters_before(place.start).find(|before| !is_blank(*before)).is_none_or(is_line_break);

        let at_caret = |known: &Self, buffer: &Buffer, caret| {
            let blanks = buffer.characters_after(caret).take_while(|next| starts_line && is_blank(*next)).count();
            if known.is_there(buffer, sign, caret + blanks) {
                return Companion::Itself;
            }
            let closing = closing.and_then(|_| known.closing_at(buffer, sign, caret));
            closing.map_or(Companion::Nothing, Companion::Closing)
        };
        let companion = if place.is_empty() {
            self.in_line(buffer, place.start, at_caret)
        } else {
            closing.map_or(Companion::Nothing, Companion::Closing)
        };
        // In Python, the indentation says where a block ends.
        let moves = starts_line && self.language != Language::Python && !self.is_in_text(buffer, place.start);
        let indentation_of = moves.then(|| self.line_of_opening(buffer, sign, place.start)).flatten();
        Typed { companion, indentation_of }
    }

    /// Whether `sign` stands behind the caret already and closes something, so that no other one is needed.
    fn is_there(&self, buffer: &Buffer, sign: char, caret: usize) -> bool {
        if buffer.characters_after(caret).next() != Some(sign) {
            return false;
        }
        if let Some(pair) = pair_with(sign) {
            return pair.ends_with(sign)
                && self.is_code(caret)
                && !self.is_alone(buffer, sign, caret)
                && !self.is_in_unfinished_text(buffer, caret)
                && self.partner(buffer, pair, caret, 0) != Partner::Missing;
        }
        let is_quoted = |text: Node| ["string", "char", "quoted"].iter().any(|kind| text.kind().contains(kind));
        self.quotes_behind(buffer, caret).is_some_and(|(text, _)| is_quoted(text))
            // Such as `''` in C, which is no character yet.
            || self.is_between_signs(buffer, caret) && self.is_loose(buffer, sign, caret)
    }

    /// Whether all brackets of this kind that are opened around the caret are closed behind it, unlike in `foo(bar(1|);`. `typed` of
    /// them are about to be opened there.
    ///
    /// Only what lies between the next brackets of another kind matters: `{ foo(|) }` is fine, however many braces are missing.
    fn partner(&self, buffer: &Buffer, pair: &str, caret: usize, typed: usize) -> Partner {
        let (closing, has_end) = self.unpaired(buffer, pair, caret, true);
        let (mut opened, has_start) = self.unpaired(buffer, pair, caret, false);
        // One that is missing in a line above does not matter here.
        let line_of = |place| buffer.point(place).map(|point| point.line);
        let in_line = opened.iter().filter(|place| line_of(**place) == line_of(caret)).count();
        if typed == 0 && in_line > 0 {
            opened.truncate(in_line);
        }
        if opened.len() + typed <= closing.len() {
            return if has_start { Partner::There } else { Partner::Unknown };
        }
        // Too far away to be searched for, but the tree can know it.
        let is_closed =
            |opening: &usize| self.pair_around(*opening, pair).is_some_and(|[_, closing]| !closing.is_missing());
        if !has_end && opened.get(closing.len()).is_some_and(is_closed) { Partner::Unknown } else { Partner::Missing }
    }

    /// The places of the brackets of this kind before or behind the caret that have no other one there, up to the first such bracket of
    /// another kind. Also whether these are all.
    fn unpaired(&self, buffer: &Buffer, pair: &str, caret: usize, is_behind: bool) -> (Vec<usize>, bool) {
        let (mut places, mut depth, mut at) = (Vec::new(), 0, caret);
        let signs: &mut dyn Iterator<Item = char> =
            if is_behind { &mut buffer.characters_after(caret) } else { &mut buffer.characters_before(caret) };
        for sign in signs.take(near(buffer)) {
            at -= if is_behind { 0 } else { sign.len_utf8() };
            match pair_with(sign).filter(|_| self.is_code(at)) {
                Some(signs) if signs.starts_with(sign) == is_behind => depth += 1,
                Some(_) if depth > 0 => depth -= 1,
                Some(signs) if signs == pair => places.push(at),
                Some(_) => return (places, true),
                None => {}
            }
            at += if is_behind { sign.len_utf8() } else { 0 };
        }
        (places, at == if is_behind { buffer.len() } else { 0 })
    }

    /// Whether a sign that is typed at a caret stands for itself there, as in `\(`, `'('` and `r#"`.
    fn is_alone(&self, buffer: &Buffer, sign: char, caret: usize) -> bool {
        let is_rust = self.language == Language::Rust;
        buffer.characters_before(caret).next().is_some_and(|before| {
            before == '\\' || is_rust && (before == '\'' && self.is_code(caret - 1) || before == '#' && sign == '"')
        })
    }

    /// What closes `sign` if it is typed at a caret, unless it should stay alone.
    fn closing_at(&self, buffer: &Buffer, sign: char, caret: usize) -> Option<&'static str> {
        let ends = |next: char| next.is_whitespace() || ENDS.contains(next);
        if self.is_alone(buffer, sign, caret) || !buffer.characters_after(caret).next().is_none_or(ends) {
            return None;
        }
        if self.language == Language::Html {
            // Everything else is text for people, or a script or style whose code is not known here.
            let is_value = caret > 0 && self.leaf(caret - 1).is_some_and(|leaf| leaf.kind() == "=");
            return self.language.quote(sign).filter(|_| is_value);
        }
        if self.is_in_text(buffer, caret) {
            return (sign == '{' && self.is_between_tags(caret)).then_some("}");
        }
        let Some(quote) = self.language.quote(sign) else {
            // It can be there already, as when the `{` of `if a {` is typed again.
            let pair = pair_with(sign).filter(|pair| self.partner(buffer, pair, caret, 1) != Partner::There)?;
            return pair.strip_prefix(sign);
        };
        let quotes = buffer.characters_before(caret).take_while(|before| *before == sign).count();
        if quotes == 2 && self.language == Language::Python {
            return Some(if sign == '"' { "\"\"\"" } else { "'''" });
        }
        // Behind a word it closes a text or is an apostrophe, unless the word is a sign for a special string.
        let is_letter = |character: &char| character.is_alphanumeric() || *character == '_';
        let word: Vec<_> = buffer.characters_before(caret).take_while(is_letter).take(4).collect();
        let word: String = word.into_iter().rev().collect();
        let is_first = word.is_empty() || self.language.string_prefixes().contains(&word.as_str()) || sign == '`';
        (quotes == 0 && is_first).then_some(quote)
    }

    /// Whether a caret is between two signs that can be a pair, as in `(|)`.
    fn is_between_signs(&self, buffer: &Buffer, caret: usize) -> bool {
        let closing = buffer.characters_before(caret).next().and_then(|before| self.language.closing(before));
        closing.is_some_and(|closing| {
            buffer.characters_after(caret).next().is_some_and(|after| closing.starts_with(after))
        })
    }

    /// How much closes the sign before a caret that is between two signs, and nothing else.
    fn closing_behind(&self, buffer: &Buffer, caret: usize) -> usize {
        let Some(sign) = buffer.characters_after(caret).next() else { return 0 };
        if self.is_code(caret) {
            return usize::from(pair_with(sign).is_some() || self.is_loose(buffer, sign, caret));
        }
        // The same number of quotes on both sides, and before them only what says which kind of string it is, as in `f""`.
        let Some((text, behind)) = self.quotes_behind(buffer, caret) else { return 0 };
        let mut head = buffer.characters_before(caret).take(caret - text.start_byte());
        let is_empty = head.by_ref().take(behind).filter(|before| *before == sign).count() == behind
            && head.all(char::is_alphanumeric);
        if is_empty { behind } else { 0 }
    }

    /// If the caret is right before the end of a text, this is the text and the length of its quotes there.
    fn quotes_behind(&self, buffer: &Buffer, caret: usize) -> Option<(Node<'_>, usize)> {
        let quote = buffer.characters_after(caret).next()?;
        let text = self.text_around(caret..caret).filter(|_| !self.is_inside(caret))?;
        let behind = text.end_byte() - caret;
        let is_end = buffer.characters_after(caret).take(behind).all(|sign| sign == quote);
        // Not in `b|""`, where the text begins behind the caret.
        let is_begun = buffer.characters_before(caret).take(caret - text.start_byte()).any(|sign| sign == quote);
        (is_end && is_begun).then_some((text, behind))
    }

    /// The line of the bracket that `sign` closes if it is typed at `from`.
    fn line_of_opening(&self, buffer: &Buffer, sign: char, from: usize) -> Option<usize> {
        let pair = pair_with(sign)?;
        let mut depth = 0;
        let mut at = from;
        for character in buffer.characters_before(from).take(near(buffer)) {
            at -= character.len_utf8();
            if pair.contains(character) && self.is_code(at) {
                if character == sign {
                    depth += 1;
                } else if depth > 0 {
                    depth -= 1;
                } else {
                    return buffer.point(at).map(|point| point.line as usize);
                }
            } else if self.is_loose(buffer, character, at) {
                return None; // Everything since then is part of a text that has no end yet.
            }
        }
        None
    }
}

/// Where code ends, and where texts begin.
impl Highlighter {
    /// Goes back from a place over blanks and comments, but not to another line.
    fn end_of_code(&self, buffer: &Buffer, from: usize) -> usize {
        let mut end = from;
        loop {
            end -= buffer.characters_before(end).take_while(|character| is_blank(*character)).count();
            let around = end.checked_sub(1).and_then(|last| self.text_around(last..end));
            let comment = around.filter(|node| {
                node.kind().contains("comment") && (node.end_byte() == end || goes_to_end_of_line(buffer, node))
            });
            let line_of = |place| buffer.point(place).map(|point| point.line);
            match comment.map(|comment| comment.start_byte()).filter(|start| line_of(*start) == line_of(end)) {
                Some(start) => end = start,
                None => return end,
            }
        }
    }

    /// Whether a byte is neither in a string nor in a comment.
    fn is_code(&self, at: usize) -> bool {
        self.text_around(at..at).is_none()
    }

    /// Whether a caret is in a string, a comment or other text, also in one that has no end yet.
    fn is_in_text(&self, buffer: &Buffer, caret: usize) -> bool {
        if caret == 0 {
            return false;
        }
        let goes_on = |node: Node| {
            // Some comments hold the line break too.
            let is_open = goes_to_end_of_line(buffer, &node)
                && buffer.characters_before(caret).next().is_some_and(|before| !is_line_break(before));
            // The text between tags can have no end tag yet.
            is_open || is_content(&node) || node.kind() == "jsx_text"
        };
        let ends_tag =
            |leaf: Node| leaf.kind() == ">" && leaf.parent().is_some_and(|tag| tag.kind().starts_with("jsx"));
        self.text_around(caret - 1..caret + 1).is_some()
            || self.text_around(caret - 1..caret).is_some_and(goes_on)
            || self.leaf(caret - 1).is_some_and(ends_tag)
            || self.is_in_macro(buffer, caret)
            || self.is_in_unfinished_text(buffer, caret)
    }

    fn is_in_unfinished_text(&self, buffer: &Buffer, caret: usize) -> bool {
        self.is_behind_loose_quote(buffer, caret) || self.is_behind_loose_start(buffer, caret)
    }

    /// Whether the sign at a place belongs to what a text says, also if it looks like the end of the text: `"a|'"`, `"a\|""`.
    fn is_inside(&self, at: usize) -> bool {
        self.leaf(at).is_some_and(|leaf| is_content(&leaf) || leaf.kind().contains("escape"))
    }

    /// Whether a line is for the preprocessor of C. What it means depends on where it gets used, so the tree says nothing about it.
    fn is_in_macro(&self, buffer: &Buffer, caret: usize) -> bool {
        if !matches!(self.language, Language::C | Language::Cpp) {
            return false;
        }
        let mut first = None;
        let mut before = buffer.characters_before(caret).take(near(buffer)).peekable();
        while let Some(sign) = before.next() {
            if is_line_break(sign) {
                before.next_if_eq(&'\r');
                // Behind a `\`, the line goes on.
                if before.peek() != Some(&'\\') {
                    break;
                }
            } else if !is_blank(sign) {
                first = Some(sign);
            }
        }
        first == Some('#')
    }

    /// Whether a comment such as `/* a` or a string such as `r#"a` begins before the caret and has no end in the document. Then there is
    /// nothing like it in the tree.
    fn is_behind_loose_start(&self, buffer: &Buffer, caret: usize) -> bool {
        let before: String = buffer.characters_before(caret).take(near(buffer)).collect();
        // From the caret to the left, so each start is written the other way round. What is right behind it says whether it has an end.
        let is_loose = |(behind, _): (usize, &str)| self.is_code(caret - behind);
        let has_comments = !matches!(self.language, Language::Python | Language::Html | Language::Zig);
        has_comments && before.match_indices("*/").any(is_loose)
            || self.language == Language::Rust && before.match_indices("\"#").any(is_loose)
    }

    /// Whether a string begins before the caret in its line and has no end.
    fn is_behind_loose_quote(&self, buffer: &Buffer, caret: usize) -> bool {
        let mut at = caret;
        let mut open = String::new();
        for sign in buffer.characters_before(caret).take(near(buffer)).take_while(|before| !is_line_break(*before)) {
            at -= sign.len_utf8();
            if self.is_loose(buffer, sign, at) {
                // Two of them can be a pair that is no string yet, such as `''` in C.
                match open.find(sign) {
                    Some(other) => drop(open.remove(other)),
                    None => open.push(sign),
                }
            }
        }
        !open.is_empty()
    }

    /// Whether the sign at a place begins or ends a string or a regular expression whose other end is missing.
    fn is_loose(&self, buffer: &Buffer, sign: char, at: usize) -> bool {
        let is_kind = |leaf: Node| leaf.kind().ends_with(sign) || leaf.kind() == "string_start";
        let may_begin = self.language.quote(sign).is_some()
            || sign == '/' && self.language == Language::JavaScript && begins_expression(buffer, at);
        may_begin && self.is_code(at) && self.leaf(at).is_some_and(is_kind)
    }

    fn is_between_tags(&self, caret: usize) -> bool {
        self.text_around(caret - 1..caret + 1).is_some_and(|text| text.kind().starts_with("jsx"))
    }

    /// The string, comment or other text for people that all of `part` is in, unless code is embedded in it there.
    fn text_around(&self, part: Range<usize>) -> Option<Node<'_>> {
        // One way down. Asking each node for its parent would start at the top every time.
        let mut cursor = self.tree.as_ref()?.walk();
        let mut text = None;
        loop {
            let node = cursor.node();
            let kind = node.kind();
            let has = |kinds: &[&str]| kinds.iter().any(|part| kind.contains(part));
            if ["string_start", "string_end", "concatenated_string"].contains(&kind) {
                // Only quotes, or several strings with blanks between them.
            } else if has(&["string", "comment", "char", "regex", "attribute_value"])
                || ["text", "jsx_text", "jsx_element", "preproc_arg"].contains(&kind)
            {
                // One without an end consists of a loose quote and what follows it.
                let mut parts = node.walk();
                let is_whole = !parts.goto_last_child() || !parts.node().is_missing();
                text = if is_whole { Some(node) } else { text };
            } else if has(&["interpolation", "substitution", "jsx_"]) {
                text = None;
            }
            let found = cursor.goto_first_child_for_byte(part.start).map(|_| cursor.node().byte_range());
            if !found.is_some_and(|child| child.start <= part.start && part.end <= child.end) {
                return text;
            }
        }
    }

    /// The smallest part of the code at a byte.
    fn leaf(&self, at: usize) -> Option<Node<'_>> {
        self.cursor_at(at).map(|cursor| cursor.node())
    }

    fn cursor_at(&self, at: usize) -> Option<TreeCursor<'_>> {
        let mut cursor = self.tree.as_ref()?.walk();
        while cursor.goto_first_child_for_byte(at).is_some() {}
        Some(cursor)
    }
}

impl Language {
    /// What closes a text or a pair of brackets that begins with this sign.
    fn closing(self, sign: char) -> Option<&'static str> {
        pair_with(sign).map_or(self.quote(sign), |pair| pair.strip_prefix(sign))
    }

    /// The quote that this sign is in this language. It closes itself.
    fn quote(self, sign: char) -> Option<&'static str> {
        Some(match sign {
            '"' => "\"",
            // In Rust it is most often the start of a lifetime.
            '\'' if self != Self::Rust => "'",
            '`' if self == Self::JavaScript => "`",
            _ => return None,
        })
    }

    /// What can stand in front of a string and belong to it, as in `f"{a}"`.
    fn string_prefixes(self) -> &'static [&'static str] {
        match self {
            Self::Python => &[
                "b", "f", "r", "t", "u", "B", "F", "R", "T", "U", "br", "bR", "Br", "BR", "rb", "rB", "Rb", "RB", "fr",
                "fR", "Fr", "FR", "rf", "rF", "Rf", "RF", "tr", "rt",
            ],
            Self::Rust => &["b", "c", "r", "br"],
            Self::C => &["L", "U", "u", "u8"],
            Self::Cpp => &["L", "U", "u", "u8", "R", "LR", "UR", "uR", "u8R"],
            _ => &[],
        }
    }
}

/// The two brackets of which this is one.
fn pair_with(bracket: char) -> Option<&'static str> {
    Some(match bracket {
        '(' | ')' => "()",
        '[' | ']' => "[]",
        '{' | '}' => "{}",
        _ => return None,
    })
}

/// Whether this is what a text says, without the signs around it.
fn is_content(node: &Node) -> bool {
    ["content", "fragment"].iter().any(|kind| node.kind().contains(kind))
}

/// How many characters each caret may search before and behind it.
fn near(buffer: &Buffer) -> usize {
    SEARCHED / buffer.selections().len()
}

/// Whether a comment or a string ends with its line and not with a sign.
fn goes_to_end_of_line(buffer: &Buffer, node: &Node) -> bool {
    let start = buffer.slice(node.start_byte()..node.start_byte() + 2);
    node.kind() == "multiline_string"
        || node.kind().contains("comment") && !matches!(start.as_deref(), Some("/*" | "<!"))
}

/// Whether a `/` begins a regular expression rather than dividing something. In `a / b` there is a blank behind it.
fn begins_expression(buffer: &Buffer, slash: usize) -> bool {
    let is_end = |before: char| before.is_alphanumeric() || "_)]<".contains(before);
    let next = buffer.characters_after(slash + 1).next();
    !buffer.characters_before(slash).next().is_some_and(is_end) && next != Some(' ')
}

fn is_blank(character: char) -> bool {
    character == ' ' || character == '\t'
}

fn is_line_break(character: char) -> bool {
    character == '\r' || character == '\n'
}
