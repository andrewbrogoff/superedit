//! What the editor does by itself while the user writes code: it closes brackets and quotes, goes a level deeper after a bracket,
//! comes back at the closing one, and shows which brackets belong together.
//!
//! The `text` crate makes the edits, in `typing.rs` and `lines.rs`. This file decides where they are wanted, because that needs the
//! language and the tree of the code. A bracket in a string or a comment is no bracket.
//!
//! Two rules matter most. Whoever types without looking at the screen must get what they typed. So nothing is closed where that is
//! doubtful: a missing sign is better than a wrong one. And there is no memory of what the editor has closed. Everything follows from
//! the text and its tree, which is read again first, see [`Highlighter::read`]. In a huge document there is no time for that. Then the
//! tree from before is used, which was moved along with each edit. Once more than words has changed since then, nothing is closed any
//! more until another thread has read the document. If there is no tree at all, everything counts as code.

use crate::editor::{Burst, Editor, range_of};
use crate::highlight::{Highlighter, Language, MOMENT};
use gpui::{Context, Window};
use std::{cell::Cell, ops::Range};
use text::{Buffer, Change, Companion, Group, LineBreak, Typed};
use tree_sitter::{Node, TreeCursor};

/// The brackets that belong together.
const BRACKETS: [&str; 3] = ["()", "[]", "{}"];

/// What can stand behind a sign that gets closed, besides blanks. In front of anything else, the user most likely puts the sign around it.
/// A tag can begin or end there.
const ENDS: &str = ")]}<>,;:";

/// How many characters are searched for one key, by all carets together. Farther away, nobody would see a bracket.
const SEARCHED: usize = 40_000;

/// How many parts of a piece of code are searched for a bracket. Behind a mistake, all of a document can be one piece.
const PARTS: usize = 1000;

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
            let mut all_left = SEARCHED;
            let each = selections.iter().enumerate().map(|(number, one)| {
                // What a caret does not need is for those behind it.
                let share = all_left / (selections.len() - number);
                let left = Cell::new(share);
                let typed = known.typed(&self.document, sign, &range_of(one), &left);
                all_left -= share - left.get();
                typed
            });
            each.collect::<Vec<_>>()
        };
        let typed = self.highlighter.as_ref().map(typed).unwrap_or_default();
        let group = self.group(Burst::Typing, cx);
        let change = self.document.edit(|buffer| buffer.type_sign(sign, &typed, group).ok());
        self.finish_edit(change, window, cx);
    }

    pub(crate) fn backspace(&mut self, group: Group) -> Option<Change> {
        let unit = self.indent_unit();
        let is_in_pair = |caret| {
            let beside =
                self.document.characters_before(caret).next().zip(self.document.characters_after(caret).next());
            beside.is_some_and(|(before, after)| {
                before == after || pair_with(before).is_some_and(|pair| pair.ends_with(after))
            })
        };
        if self.document.selections().iter().any(|one| is_in_pair(one.head)) {
            self.read_code();
        }
        let known = self.highlighter.as_ref();
        let closing_behind = |buffer: &Buffer, caret| known.map_or(0, |known| known.closing_behind(buffer, caret));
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
    /// What `sign` does when it replaces `place`. `left` says how many characters may still be searched for this caret.
    fn typed(&self, buffer: &Buffer, sign: char, place: &Range<usize>, left: &Cell<usize>) -> Typed {
        let bracket = pair_with(sign);
        let closing = bracket.map_or(self.language.quote(sign), |pair| pair.strip_prefix(sign));
        let starts_line = bracket.is_some_and(|pair| pair.ends_with(sign))
            && buffer.characters_before(place.start).find(|before| !is_blank(*before)).is_none_or(is_line_break);

        let is_there = || {
            let blanks = buffer.characters_after(place.start).take_while(|next| starts_line && is_blank(*next)).count();
            self.is_there(buffer, sign, place.start + blanks, left)
        };
        let companion = if !place.is_empty() {
            closing.map_or(Companion::Nothing, Companion::Closing)
        } else if is_there() {
            Companion::Itself
        } else {
            let closing = closing.and_then(|_| self.closing_at(buffer, sign, place.start, left));
            closing.map_or(Companion::Nothing, Companion::Closing)
        };
        // In Python, the indentation says where a block ends.
        let moves = starts_line && self.language != Language::Python && !self.is_in_text(buffer, place.start);
        let indentation_of = moves.then(|| self.line_of_opening(buffer, sign, place.start, left)).flatten();
        Typed { companion, indentation_of }
    }

    /// Whether `sign` stands behind the caret already and closes something, so that no other one is needed.
    fn is_there(&self, buffer: &Buffer, sign: char, caret: usize, left: &Cell<usize>) -> bool {
        let pair = pair_with(sign);
        if buffer.characters_after(caret).next() != Some(sign) || pair.is_some_and(|pair| pair.starts_with(sign)) {
            return false;
        }
        if !self.is_close {
            return true; // Nothing is closed at the moment, so it was most likely put there when the opening one was typed.
        }
        if let Some(pair) = pair {
            return self.is_code(caret) && !self.lacks_closing(buffer, pair, caret, 0, left);
        }
        let ends = |text: Node| {
            let is_quoted = ["string", "char", "quoted"].iter().any(|kind| text.kind().contains(kind));
            is_quoted && buffer.characters_after(caret).take(text.end_byte() - caret).all(|next| next == sign)
        };
        !self.is_inside(caret) && self.text_around(caret.saturating_sub(1)..caret + 1).is_some_and(ends)
            || self.closing_behind(buffer, caret) > 0
    }

    /// Whether more brackets of this kind are opened around the caret than are closed behind it, as in `foo(bar(1|);`. `typed` of them
    /// are about to be opened there.
    ///
    /// Only what lies between the next brackets of another kind matters: `{ foo(|) }` is fine, however many braces are missing.
    /// If that is not clear, a bracket that is typed gets a closing one, and one that is there is enough.
    fn lacks_closing(&self, buffer: &Buffer, pair: &str, caret: usize, typed: usize, left: &Cell<usize>) -> bool {
        let mut at = caret;
        let behind = buffer.characters_after(caret).map(|sign| {
            at += sign.len_utf8();
            (at - sign.len_utf8(), sign)
        });
        let (closing, is_all) = self.unpaired(behind, pair, 0, left);
        if closing.len() < typed {
            return true;
        }
        let mut at = caret;
        let before = buffer.characters_before(caret).map(|sign| {
            at -= sign.len_utf8();
            (at, sign)
        });
        let (opened, is_all_before) = self.unpaired(before, pair, 1, left);
        if opened.len() + typed <= closing.len() {
            return if is_all_before { opened.len() + typed == 0 } else { typed > 0 };
        }
        // Too far away to be searched for, but the tree can know it.
        let is_closed = |opening| self.pair_around(opening, pair).is_some_and(|[_, closing]| !closing.is_missing());
        is_all || typed > 0 || !is_closed(opened[closing.len()])
    }

    /// The places of the brackets of this kind that have no other one among `signs`, up to the first such bracket of another kind.
    /// Also whether these are all. Brackets with the number `inner` in their pair begin another pair in this direction.
    fn unpaired(
        &self,
        mut signs: impl Iterator<Item = (usize, char)>,
        pair: &str,
        inner: usize,
        left: &Cell<usize>,
    ) -> (Vec<usize>, bool) {
        let (mut places, mut depth) = (Vec::new(), 0);
        // Not all of what is left, because there is another direction.
        for _ in 0..left.get() / 2 {
            left.update(|left| left - 1);
            let Some((at, sign)) = signs.next() else { return (places, true) };
            match pair_with(sign).filter(|_| self.is_code(at)) {
                Some(signs) if signs.find(sign) == Some(inner) => depth += 1,
                Some(_) if depth > 0 => depth -= 1,
                Some(signs) if signs == pair => places.push(at),
                Some(_) => return (places, true),
                None => {}
            }
        }
        (places, false)
    }

    /// What closes `sign` if it is typed at a caret, unless it should stay alone.
    fn closing_at(&self, buffer: &Buffer, sign: char, caret: usize, left: &Cell<usize>) -> Option<&'static str> {
        let ends = |next: char| next.is_whitespace() || ENDS.contains(next);
        let before = buffer.characters_before(caret).next();
        // Behind these it stands for itself, as in `\(`, `'('` and `r#"`.
        let is_alone = before == Some('\\')
            || self.language == Language::Rust && before.is_some_and(|before| "'#".contains(before));
        if !self.is_close || is_alone || !buffer.characters_after(caret).next().is_none_or(ends) {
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
            let pair = pair_with(sign).filter(|pair| self.lacks_closing(buffer, pair, caret, 1, left))?;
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

    /// If there is nothing between the sign before the caret and what closes it, this is the length of the latter.
    fn closing_behind(&self, buffer: &Buffer, caret: usize) -> usize {
        let beside = buffer.characters_before(caret).next().zip(buffer.characters_after(caret).next());
        let Some((before, after)) = beside else { return 0 };
        if let Some(pair) = pair_with(before) {
            return usize::from(pair.starts_with(before) && pair.ends_with(after) && self.is_code(caret));
        }
        if before != after || self.language.quote(before).is_none() {
            return 0;
        }
        let Some(text) = self.text_around(caret..caret) else {
            // Such as `''` in C, which is no character yet.
            return usize::from(self.is_loose(buffer, after, caret));
        };
        if self.is_inside(caret) {
            return 0;
        }
        // The same number of quotes on both sides, and before them only what says which kind of string it is, as in `f""`.
        let behind = text.end_byte() - caret;
        let is_quote = |sign: &char| *sign == before;
        let mut head = buffer.characters_before(caret).take(caret - text.start_byte());
        let is_empty = buffer.characters_after(caret).take(behind).all(|sign| is_quote(&sign))
            && head.by_ref().take(behind).filter(is_quote).count() == behind
            && head.all(char::is_alphanumeric);
        if is_empty { behind } else { 0 }
    }

    /// The line of the bracket that `sign` closes if it is typed at `from`.
    fn line_of_opening(&self, buffer: &Buffer, sign: char, from: usize, left: &Cell<usize>) -> Option<usize> {
        let pair = pair_with(sign)?;
        let mut depth = 0;
        let mut at = from;
        for character in buffer.characters_before(from).take(left.get()) {
            left.update(|left| left - 1);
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
            is_open || is_content(&node)
        };
        self.text_around(caret - 1..caret + 1).is_some()
            || self.text_around(caret - 1..caret).is_some_and(goes_on)
            || self.is_in_macro(buffer, caret)
            || self.is_behind_loose_quote(buffer, caret)
            || self.is_behind_loose_start(buffer, caret)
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
        let mut before = near(buffer, caret).peekable();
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
        let before: String = near(buffer, caret).collect();
        // From the caret to the left, so each start is written the other way round. What is right behind it says whether it has an end.
        let is_loose = |(behind, _): (usize, &str)| self.is_code(caret - behind);
        let has_comments = !matches!(self.language, Language::Python | Language::Html | Language::Zig);
        let is_string = |start: usize| before[start + 1..].trim_start_matches('#').starts_with('r');
        has_comments && before.match_indices("*/").any(is_loose)
            || self.language == Language::Rust
                && before.match_indices("\"#").any(|found| is_string(found.0) && is_loose(found))
    }

    /// Whether a string begins before the caret in its line and has no end.
    fn is_behind_loose_quote(&self, buffer: &Buffer, caret: usize) -> bool {
        let mut at = caret;
        let mut open = String::new();
        for sign in near(buffer, caret).take_while(|before| !is_line_break(*before)) {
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
            Self::Rust => &["b", "c", "r", "br", "cr"],
            Self::C => &["L", "U", "u", "u8"],
            Self::Cpp => &["L", "U", "u", "u8", "R", "LR", "UR", "uR", "u8R"],
            _ => &[],
        }
    }
}

/// The two brackets of which this is one.
fn pair_with(bracket: char) -> Option<&'static str> {
    BRACKETS.into_iter().find(|pair| pair.contains(bracket))
}

/// Whether this is what a text says, without the signs around it.
fn is_content(node: &Node) -> bool {
    ["content", "fragment"].iter().any(|kind| node.kind().contains(kind))
}

/// The characters before a caret, from right to left. All carets together get no more than [`SEARCHED`].
fn near(buffer: &Buffer, caret: usize) -> impl Iterator<Item = char> {
    buffer.characters_before(caret).take(SEARCHED / buffer.selections().len())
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
