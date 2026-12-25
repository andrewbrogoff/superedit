//! What the editor does by itself while the user writes code: it closes brackets and quotes, goes a level deeper after a bracket,
//! comes back at the closing one, and shows which brackets belong together.
//!
//! The `text` crate makes the edits, in `typing.rs` and `lines.rs`. This file decides where they are wanted, because that needs the
//! language and the tree of the code. A bracket in a string or a comment is no bracket.
//!
//! Two rules matter most. Whoever types without looking at the screen must get what they typed. So nothing is closed where that is
//! doubtful: a missing sign is better than a wrong one. And there is no memory of what the editor has closed. Everything follows from
//! the text and its tree, which is read again first, see [`Highlighter::read`]. In a huge document there is no time for that. Then the
//! tree from before is used, which was moved along with each edit. If there is none at all, everything counts as code.

use crate::editor::{Burst, Editor, range_of};
use crate::highlight::{Highlighter, Language, MOMENT};
use gpui::{Context, Window};
use std::ops::Range;
use text::{Buffer, Change, Companion, Group, LineBreak, Typed};
use tree_sitter::{Node, Tree, TreeCursor};

/// The brackets that belong together.
const BRACKETS: [&str; 3] = ["()", "[]", "{}"];

/// What can stand behind a sign that gets closed, besides blanks. In front of anything else, the user most likely puts the sign around it.
/// A tag can begin or end there.
const ENDS: &str = ")]}<>,;:";

/// How many characters are searched for brackets, before and behind all carets together. Farther away, nobody would see them.
const SEARCHED: usize = 50_000;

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
        let near = SEARCHED / selections.len();
        let typed = |known: &Highlighter| {
            selections.iter().map(|one| known.typed(&self.document, sign, &range_of(one), near)).collect::<Vec<_>>()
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
        if let Some(highlighter) = &mut self.highlighter {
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
        let mut cursor = self.tree.as_ref()?.walk();
        while cursor.goto_first_child_for_byte(place).is_some() {}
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
    /// What `sign` does when it replaces `place`. Only `near` characters before and behind it are searched for brackets.
    fn typed(&self, buffer: &Buffer, sign: char, place: &Range<usize>, near: usize) -> Typed {
        let bracket = pair_with(sign);
        let is_closing_bracket = bracket.is_some_and(|pair| pair.ends_with(sign));
        let closing = bracket.map_or(self.language.quote(sign), |pair| pair.strip_prefix(sign));
        let caret = place.is_empty().then_some(place.start);

        let companion = if caret.is_some_and(|caret| self.is_there(buffer, sign, caret, near)) {
            Companion::Itself
        } else if let Some(caret) = caret.filter(|_| closing.is_some()) {
            self.closing_at(buffer, sign, caret, near).map_or(Companion::Nothing, Companion::Closing)
        } else {
            closing.map_or(Companion::Nothing, Companion::Closing)
        };
        // In Python, the indentation says where a block ends.
        let moves = is_closing_bracket
            && self.language != Language::Python
            && buffer.characters_before(place.start).find(|before| !is_blank(*before)).is_none_or(is_line_break)
            && !self.is_in_text(buffer, place.start, near);
        let indentation_of = moves.then(|| self.line_of_opening(buffer, sign, place.start, near)).flatten();
        Typed { companion, indentation_of }
    }

    /// Whether `sign` stands behind the caret already and closes something, so that no other one is needed.
    fn is_there(&self, buffer: &Buffer, sign: char, caret: usize, near: usize) -> bool {
        if buffer.characters_after(caret).next() != Some(sign) {
            return false;
        }
        if let Some(pair) = pair_with(sign) {
            return pair.ends_with(sign) && self.is_code(caret) && !self.lacks_closing(buffer, pair, caret, near);
        }
        let ends = |text: Node| {
            let is_quoted = ["string", "char", "quoted"].iter().any(|kind| text.kind().contains(kind));
            is_quoted && buffer.characters_after(caret).take(text.end_byte() - caret).all(|next| next == sign)
        };
        self.text_around(caret.saturating_sub(1)..caret + 1).is_some_and(ends) || self.closing_behind(buffer, caret) > 0
    }

    /// Whether more brackets of this kind were opened around the caret than are closed behind it, as in `foo(bar(1|);`.
    ///
    /// Only what lies between the next brackets of another kind matters: `{ foo(|) }` is fine, however many braces are missing.
    fn lacks_closing(&self, buffer: &Buffer, pair: &str, caret: usize, near: usize) -> bool {
        let mut is_code = self.code();
        let (mut opened, mut depth, mut at) = (0, 0, caret);
        for (sign, signs) in buffer.characters_before(caret).take(near).map(|sign| (sign, pair_with(sign))) {
            at -= sign.len_utf8();
            match signs.filter(|_| is_code(at)) {
                Some(signs) if signs.ends_with(sign) => depth += 1,
                Some(_) if depth > 0 => depth -= 1,
                Some(signs) if signs == pair => opened += 1,
                Some(_) => break,
                None => {}
            }
        }
        (depth, at) = (0, caret);
        for (sign, signs) in buffer.characters_after(caret).take(near).map(|sign| (sign, pair_with(sign))) {
            match signs.filter(|_| is_code(at)) {
                Some(signs) if signs.starts_with(sign) => depth += 1,
                Some(_) if depth > 0 => depth -= 1,
                Some(signs) if signs == pair && opened > 1 => opened -= 1,
                Some(signs) => return signs != pair || opened == 0,
                None => {}
            }
            at += sign.len_utf8();
        }
        // It could be farther away.
        at == buffer.len()
    }

    /// What closes `sign` if it is typed at a caret, unless it should stay alone.
    fn closing_at(&self, buffer: &Buffer, sign: char, caret: usize, near: usize) -> Option<&'static str> {
        let ends = |next: char| next.is_whitespace() || ENDS.contains(next);
        let before = buffer.characters_before(caret).next();
        // Behind these it stands for itself, as in `\(` and `'('`.
        let is_alone = before == Some('\\') || before == Some('\'') && self.language == Language::Rust;
        if is_alone || !buffer.characters_after(caret).next().is_none_or(ends) {
            return None;
        }
        if self.language == Language::Html {
            // Everything else is text for people, or a script or style whose code is not known here.
            let is_value = caret > 0 && self.leaf(caret - 1).is_some_and(|leaf| leaf.kind() == "=");
            return self.language.quote(sign).filter(|_| is_value);
        }
        if self.is_in_text(buffer, caret, near) {
            return (sign == '{' && self.is_between_tags(caret)).then_some("}");
        }
        let Some(quote) = self.language.quote(sign) else { return pair_with(sign)?.strip_prefix(sign) };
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
        let Some(text) = self.text_around(caret - 1..caret + 1) else {
            // Such as `''` in C, which is no character yet. Between `'a'` and `'b'` the one before ends a text.
            return usize::from(self.is_loose(buffer, before, caret - 1));
        };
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
    fn line_of_opening(&self, buffer: &Buffer, sign: char, from: usize, near: usize) -> Option<usize> {
        let pair = pair_with(sign)?;
        let mut is_code = self.code();
        let mut depth = 0;
        let mut at = from;
        for character in buffer.characters_before(from).take(near) {
            at -= character.len_utf8();
            if pair.contains(character) && is_code(at) {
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
        self.code()(at)
    }

    /// Answers that for many bytes, and faster if they are close to each other.
    fn code(&self) -> impl FnMut(usize) -> bool {
        let mut texts = self.tree.as_ref().map(Texts::of);
        move |at| texts.as_mut().is_none_or(|texts| texts.around(at..at).is_none())
    }

    /// Whether a caret is in a string, a comment or other text, also in one that has no end yet.
    fn is_in_text(&self, buffer: &Buffer, caret: usize, near: usize) -> bool {
        if caret == 0 {
            return false;
        }
        let goes_on = |node: Node| {
            // Some comments hold the line break too.
            let is_open = goes_to_end_of_line(buffer, &node)
                && buffer.characters_before(caret).next().is_some_and(|before| !is_line_break(before));
            is_open || ["content", "fragment", "pattern"].iter().any(|kind| node.kind().contains(kind))
        };
        self.text_around(caret - 1..caret + 1).is_some()
            || self.text_around(caret - 1..caret).is_some_and(goes_on)
            || self.is_in_macro(buffer, caret, near)
            || self.is_behind_loose_quote(buffer, caret, near)
    }

    /// Whether a line is for the preprocessor of C. What it means depends on where it gets used, so the tree says nothing about it.
    fn is_in_macro(&self, buffer: &Buffer, caret: usize, near: usize) -> bool {
        let mut first = None;
        let mut before = buffer.characters_before(caret).take(near).peekable();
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
        matches!(self.language, Language::C | Language::Cpp) && first == Some('#')
    }

    /// Whether a string begins before the caret in its line and has no end.
    fn is_behind_loose_quote(&self, buffer: &Buffer, caret: usize, near: usize) -> bool {
        let mut at = caret;
        let mut open = String::new();
        for sign in buffer.characters_before(caret).take_while(|before| !is_line_break(*before)).take(near) {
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
        self.tree.as_ref().and_then(|tree| Texts::of(tree).around(part))
    }

    /// The smallest part of the code at a byte.
    fn leaf(&self, at: usize) -> Option<Node<'_>> {
        self.tree.as_ref().map(Tree::root_node)?.descendant_for_byte_range(at, at + 1)
    }
}

/// Goes down the tree to a place, and from there to the next one. For places close to each other, that is much faster than starting at
/// the top each time.
struct Texts<'tree> {
    cursor: TreeCursor<'tree>,
    /// For each node above the cursor, the text that it is or lies in.
    above: Vec<Option<Node<'tree>>>,
}

impl<'tree> Texts<'tree> {
    fn of(tree: &'tree Tree) -> Self {
        Self { cursor: tree.walk(), above: Vec::new() }
    }

    /// As [`Highlighter::text_around`].
    fn around(&mut self, part: Range<usize>) -> Option<Node<'tree>> {
        let holds =
            |node: Node| node.start_byte() <= part.start && part.start < node.end_byte() && part.end <= node.end_byte();
        while !holds(self.cursor.node()) && self.cursor.goto_parent() {}
        self.above.truncate(self.cursor.depth() as usize);
        let mut text = self.above.last().copied().flatten();
        loop {
            text = text_at(self.cursor.node(), text);
            if self.cursor.goto_first_child_for_byte(part.start).is_none() {
                return text;
            }
            self.above.push(text);
            let child = self.cursor.node();
            if part.start < child.start_byte() || child.end_byte() < part.end {
                return text;
            }
        }
    }
}

/// The text that a node is or lies in. `around` is that of the node above it.
fn text_at<'tree>(node: Node<'tree>, around: Option<Node<'tree>>) -> Option<Node<'tree>> {
    let kind = node.kind();
    let has = |kinds: &[&str]| kinds.iter().any(|part| kind.contains(part));
    if ["string_start", "string_end", "concatenated_string"].contains(&kind) {
        return around; // Only quotes, or several strings with blanks between them.
    }
    if has(&["string", "comment", "char", "regex", "attribute_value"])
        || ["text", "jsx_text", "jsx_element", "preproc_arg"].contains(&kind)
    {
        // One without an end consists of a loose quote and what follows it.
        let is_whole =
            node.child_count() == 0 || !node.child(node.child_count() - 1).is_some_and(|last| last.is_missing());
        return if is_whole { Some(node) } else { around };
    }
    around.filter(|_| !has(&["interpolation", "substitution", "jsx_"]))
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
