//! What the editor does by itself while the user writes code: it closes brackets and quotes, goes a level deeper after a bracket,
//! comes back at the closing one, and shows which brackets belong together.
//!
//! The `text` crate makes the edits, in `typing.rs` and `lines.rs`. This file decides where they are wanted, because that needs the
//! language and the tree of the code. A bracket in a string or a comment is no bracket.
//!
//! Two rules matter most. Whoever types without looking at the screen must get what they typed. So nothing is closed where that is
//! doubtful: a missing sign is better than a wrong one. And there is no memory of what the editor has closed. Everything follows from
//! the text and its tree, which is read again first, see [`Highlighter::read_near_carets`]. If there is no tree at all, everything counts as code.

use crate::editor::{Burst, Editor, range_of};
use crate::highlight::{Highlighter, Language, NEAR};
use crate::walk::Walk;
use gpui::{Context, Window};
use std::ops::Range;
use text::{Buffer, Change, Companion, Group, LineBreak, Selection, Typed};
use tree_sitter::Node;

/// What can stand behind a sign that gets closed, besides blanks. In front of anything else, the user most likely puts the sign around it.
/// A tag can begin or end there.
const ENDS: &str = ")]}<>,;:";

/// So many parts of a piece of code are searched for the box around a bracket. Behind a mistake, all of a document can be one piece.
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
        let Some(sign) = sign.filter(|sign| code_in(&self.highlighter).is_some_and(|known| is_special(known, *sign)))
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
        let mut unit = self.indent_unit();
        // In a project with tabs, a line can still have spaces. Then it loses as many as Shift+Tab takes.
        if self.indentation.tabs == Some(true) {
            unit = " ".repeat(self.tab_columns().into());
        }
        let is_between_signs = |one: &Selection| {
            code_in(&self.highlighter).is_some_and(|known| known.is_between_signs(&self.document, one.head))
        };
        if self.document.selections().iter().any(is_between_signs) {
            self.read_code();
        }
        let known = code_in(&self.highlighter);
        let closing_behind = |buffer: &Buffer, caret| match known {
            Some(known) if known.is_between_signs(buffer, caret) => known.closing_behind(buffer, caret),
            _ => 0,
        };
        self.document.edit(|buffer| Some(buffer.backspace(&unit, closing_behind, group)))
    }

    /// Finds out what is code around the carets as the text is now.
    pub(crate) fn read_code(&mut self) {
        if code_in(&self.highlighter).is_some()
            && let Some(highlighter) = &mut self.highlighter
        {
            highlighter.read_near_carets(&self.document);
        }
    }
}

/// What knows the code of a document. In Markdown and YAML, text needs no quotes, so nobody can tell whether a typed sign is code. Nothing is
/// closed there, and Enter goes no level deeper.
pub(crate) fn code_in(highlighter: &Option<Highlighter>) -> Option<&Highlighter> {
    highlighter.as_ref().filter(|known| !matches!(known.language, Language::Markdown | Language::Yaml))
}

/// How deep the line is that Enter starts when it replaces `place`.
pub(crate) fn line_break(known: Option<&Highlighter>, buffer: &Buffer, place: Range<usize>) -> LineBreak {
    let Some(known) = known else { return LineBreak::Level };
    let before = known.end_of_code(buffer, place.start);
    let last = buffer.characters_before(before).next().filter(|last| known.is_code(before - last.len_utf8()));
    let Some(last) = last else { return LineBreak::Level };
    let mut behind = buffer.characters_after(place.end).skip_while(|next| is_blank(*next));
    let next = behind.next();
    // Between the tags of an element, such as `<div>|</div>`.
    let has_tags = known.language == Language::Html || known.language.is_javascript();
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
        // Not the tree near the caret, which ends too soon. But there can be no other one.
        let embedded = self.embedded_in(place..place).next();
        let root = match embedded {
            Some(code) => code.root(),
            None => self.tree.as_ref().or(self.tree_at(place))?.root_node(),
        };
        let mut cursor = root.walk();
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
    /// What `sign` does when it replaces `place`.
    fn typed(&self, buffer: &Buffer, sign: char, place: &Range<usize>) -> Typed {
        let closing = self.language.closing(sign);
        let starts_line = pair_with(sign).is_some_and(|pair| pair.ends_with(sign))
            && buffer.characters_before(place.start).find(|before| !is_blank(*before)).is_none_or(is_line_break);

        let blanks = buffer.characters_after(place.start).take_while(|next| starts_line && is_blank(*next)).count();
        let companion = if place.is_empty() && self.is_there(buffer, sign, place.start + blanks) {
            Companion::Itself
        } else {
            let wanted =
                |closing| if place.is_empty() { self.closing_at(buffer, sign, place.start) } else { Some(closing) };
            closing.and_then(wanted).map_or(Companion::Nothing, Companion::Closing)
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
        let is_quoted = |text: Node| {
            ["string", "char", "quoted", "heredoc_start", "template"].iter().any(|kind| text.kind().contains(kind))
        };
        self.quotes_behind(buffer, caret).is_some_and(|(text, _)| is_quoted(text))
            // Such as `''` in C, which is no character yet.
            || self.is_between_signs(buffer, caret) && self.is_loose(&mut Walk::new(self), buffer, sign, caret)
    }

    /// Whether all brackets of this kind that are opened around the caret are closed behind it, unlike in `foo(bar(1|);`. `typed` of
    /// them are about to be opened there.
    ///
    /// Only what lies between the next brackets of another kind matters: `{ foo(|) }` is fine, however many braces are missing.
    fn partner(&self, buffer: &Buffer, pair: &str, caret: usize, typed: usize) -> Partner {
        let near = near(buffer, caret);
        let (closing, has_end) = unpaired(self.signs(buffer, caret..near.end), pair, true);
        if closing.len() < typed {
            return Partner::Missing; // Most often. The rest is only read if it matters.
        }
        let before: Vec<_> = self.signs(buffer, near.start..caret).collect();
        let (mut opened, has_start) = unpaired(before.into_iter().rev(), pair, false);
        // One that is missing in a line above does not matter here.
        let line_of = |place| buffer.point(place).map(|point| point.line);
        let in_line = opened.iter().filter(|place| line_of(**place) == line_of(caret)).count();
        if typed == 0 && in_line > 0 {
            opened.truncate(in_line);
        }
        let needed = opened.len() + typed;
        if needed <= closing.len() {
            if typed == 0 {
                return Partner::There; // Whose it is does not matter for a step over it.
            }
            // What is too far away to be searched for, the tree can know, if there is one.
            let is_free =
                |place: &&usize| self.pair_around(**place, pair).is_none_or(|[one, _]| one.start_byte() >= near.start);
            let is_there = has_start
                || near.start == 0
                || self.tree.is_some() && closing.iter().filter(is_free).take(needed).count() == needed;
            return if is_there { Partner::There } else { Partner::Unknown };
        }
        let is_closed =
            |opening: &usize| self.pair_around(*opening, pair).is_some_and(|[_, closing]| !closing.is_missing());
        if !has_end && opened.get(closing.len()).is_some_and(is_closed) { Partner::Unknown } else { Partner::Missing }
    }

    /// The signs in a part of the text that matter to the code around it, with their places: its brackets, and each quote or other sign
    /// that begins a text without an end.
    fn signs(&self, buffer: &Buffer, part: Range<usize>) -> impl Iterator<Item = (usize, char)> {
        let mut walk = Walk::new(self);
        let mut next = part.start;
        let signs = buffer.characters_after(part.start).map(move |sign| {
            next += sign.len_utf8();
            (next - sign.len_utf8(), sign)
        });
        signs.take_while(move |(at, _)| *at < part.end).filter(move |(at, sign)| {
            pair_with(*sign).is_some() && walk.is_code(*at) || self.is_loose(&mut walk, buffer, *sign, *at)
        })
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
            return usize::from(pair_with(sign).is_some() || self.is_loose(&mut Walk::new(self), buffer, sign, caret));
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
        let before: Vec<_> = self.signs(buffer, near(buffer, from).start..from).collect();
        for (at, other) in before.into_iter().rev() {
            if pair_with(other).is_none() {
                return None; // Everything since then is part of a text that has no end yet.
            } else if other == sign {
                depth += 1;
            } else if pair.contains(other) && depth > 0 {
                depth -= 1;
            } else if pair.contains(other) {
                return buffer.point(at).map(|point| point.line as usize);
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
    pub(crate) fn is_in_text(&self, buffer: &Buffer, caret: usize) -> bool {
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
        let mut before = buffer.characters_before(caret).take(share(buffer)).peekable();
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

    /// Whether a comment such as `/* a`, a string such as `r#"a` or a here-document begins before the caret and has no end in the document.
    /// Then there is nothing like it in the tree, and its start counts as code.
    fn is_behind_loose_start(&self, buffer: &Buffer, caret: usize) -> bool {
        let starts: &[&str] = match self.language {
            Language::Python | Language::Html | Language::Zig | Language::Toml => return false,
            Language::Shell => &["<<"],
            Language::Rust => &["/*", "r\"", "#\""],
            _ => &["/*"],
        };
        // If it is missing, the tree can have an empty one instead, or the rest of the text. The name can stand in quotes.
        let has_end = |document: Node| {
            let mut parts = document.walk();
            let text_of = |kind: &str| {
                let part = document.children(&mut parts).find(|part| part.kind() == kind)?;
                buffer.slice(part.byte_range())
            };
            let [name, end] = ["heredoc_start", "heredoc_end"].map(text_of).map(Option::unwrap_or_default);
            !end.is_empty() && end.trim() == name.replace(['\'', '"', '\\'], "")
        };
        let start = near(buffer, caret).start;
        let before = buffer.slice(start..caret).unwrap_or_default();
        let mut walk = Walk::new(self);
        let mut begins_text = |at: usize| match self.language {
            // A here-document, which begins in the next line. In `$((1 << 2))`, the sign is a part of something whole.
            Language::Shell if before[at..].contains('\n') => {
                // Not with the `Walk`. Right after a change, that stops above a here-document without an end.
                let sign = self
                    .tree_at(start + at)
                    .and_then(|tree| tree.root_node().descendant_for_byte_range(start + at, start + at + 1));
                sign.and_then(|sign| sign.parent())
                    .is_some_and(|code| code.is_error() || code.kind() == "heredoc_redirect" && !has_end(code))
            }
            Language::Shell => false,
            _ => walk.is_code(start + at),
        };
        starts.iter().any(|sign| before.match_indices(sign).any(|(at, _)| begins_text(at)))
    }

    /// Whether a string begins before the caret in its line and has no end.
    fn is_behind_loose_quote(&self, buffer: &Buffer, caret: usize) -> bool {
        let start = buffer.characters_before(caret).take(share(buffer));
        let start = caret - start.take_while(|before| !is_line_break(*before)).map(char::len_utf8).sum::<usize>();
        let mut open = String::new();
        for (_, sign) in self.signs(buffer, start..caret).filter(|(_, sign)| pair_with(*sign).is_none()) {
            // Two of them can be a pair that is no string yet, such as `''` in C.
            match open.find(sign) {
                Some(other) => drop(open.remove(other)),
                None => open.push(sign),
            }
        }
        !open.is_empty()
    }

    /// Whether the sign at a place begins or ends a string or a regular expression whose other end is missing.
    fn is_loose(&self, walk: &mut Walk, buffer: &Buffer, sign: char, at: usize) -> bool {
        let is_kind = |leaf: Node| leaf.kind().ends_with(sign) || leaf.kind() == "string_start";
        let divides = |leaf: Node| sign == '/' && leaf.parent().is_some_and(|code| code.kind() == "binary_expression");
        let may_begin = self.language.quote(sign).is_some()
            || sign == '/' && self.language.is_javascript() && begins_expression(buffer, at);
        may_begin && walk.is_code(at) && walk.leaf(at).is_some_and(|leaf| is_kind(leaf) && !divides(leaf))
    }

    fn is_between_tags(&self, caret: usize) -> bool {
        self.text_around(caret - 1..caret + 1).is_some_and(|text| text.kind().starts_with("jsx"))
    }

    fn text_around(&self, part: Range<usize>) -> Option<Node<'_>> {
        Walk::new(self).text_around(part)
    }

    fn leaf(&self, at: usize) -> Option<Node<'_>> {
        Walk::new(self).leaf(at)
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
            // In Rust it is most often the start of a lifetime. JSON has no such quotes.
            '\'' if !matches!(self, Self::Rust | Self::Json) => "'",
            '`' if self.is_javascript() => "`",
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

/// How many characters are searched for one key on each side of a caret. All carets have equal shares.
fn share(buffer: &Buffer) -> usize {
    NEAR / buffer.selections().len()
}

/// The part of the text that is searched for one key at this caret.
fn near(buffer: &Buffer, caret: usize) -> Range<usize> {
    let size = |signs: &mut dyn Iterator<Item = char>| signs.take(share(buffer)).map(char::len_utf8).sum::<usize>();
    caret - size(&mut buffer.characters_before(caret))..caret + size(&mut buffer.characters_after(caret))
}

/// The places of the brackets of this kind that have no other one among these signs, up to the first such bracket of another kind. Also
/// whether there is one of another kind. The signs begin at a caret and go away from it.
fn unpaired(signs: impl Iterator<Item = (usize, char)>, pair: &str, is_behind: bool) -> (Vec<usize>, bool) {
    let (mut places, mut depth) = (Vec::new(), 0);
    for (at, sign) in signs {
        match pair_with(sign) {
            Some(signs) if signs.starts_with(sign) == is_behind => depth += 1,
            Some(_) if depth > 0 => depth -= 1,
            Some(signs) if signs == pair => places.push(at),
            Some(_) => return (places, true),
            None => {}
        }
    }
    (places, false)
}

/// Whether a comment or a string ends with its line and not with a sign.
fn goes_to_end_of_line(buffer: &Buffer, node: &Node) -> bool {
    let start = buffer.slice(node.start_byte()..node.start_byte() + 2);
    node.kind() == "multiline_string"
        || node.kind().contains("comment") && !matches!(start.as_deref(), Some("/*" | "<!"))
}

/// Whether a `/` looks like the start of a regular expression rather than like a division, as in `a / b`.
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
