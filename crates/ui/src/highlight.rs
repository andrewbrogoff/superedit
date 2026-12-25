//! Finds what kind of code each piece of a document is, which decides its colour.
//!
//! The tree-sitter library reads code and builds a tree of its parts, such as functions and strings. A language's *query* then
//! gives names to the parts that deserve a colour, such as `function.method`. Both the grammars and the queries come from tree-sitter's own projects.
//!
//! Reading a large document takes longer than a frame, so [`Editor`](crate::Editor) does it on another thread. Until the new
//! tree is ready, [`Highlighter::follow`] moves the old one along with each edit, so that the colours stay on their words.

use crate::editor::clip;
use std::{cmp::Reverse, iter, ops::Range, path::Path, sync::OnceLock};
use text::{Buffer, Change, CommentSigns};
use tree_sitter::{InputEdit, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

/// A language that the editor can colour.
#[expect(missing_docs, reason = "the names say it all")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Python,
    JavaScript,
    Html,
    Css,
    Rust,
    C,
    Cpp,
    Zig,
}

/// What is needed to read and colour one language.
struct Grammar {
    language: tree_sitter::Language,
    query: Query,
    /// What each name in the query means, in the query's own numbering.
    meanings: Vec<Option<Syntax>>,
}

/// A kind of code. Each has its own colour, which `theme.rs` knows. `Number` also stands for other fixed values, such as constants.
#[expect(missing_docs, reason = "the names say it all")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Plain,
    Comment,
    Function,
    Keyword,
    Number,
    String,
    Type,
}

/// What the names in the queries mean. A name that is not here means the same as its first part.
///
/// Some code has two names, one around or on top of the other. A name that is missing here altogether, such as `spell`,
/// leaves the other one's meaning alone. Names that must take that meaning away are listed as plain.
const NAMES: &[(&str, Syntax)] = &[
    ("attribute", Syntax::Function),
    ("boolean", Syntax::Number),
    ("character", Syntax::String),
    ("comment", Syntax::Comment),
    ("constant", Syntax::Number),
    ("constructor", Syntax::Type),
    ("embedded", Syntax::Plain),
    ("escape", Syntax::Number),
    ("function", Syntax::Function),
    ("keyword", Syntax::Keyword),
    ("label", Syntax::Type),
    ("module", Syntax::Type),
    ("number", Syntax::Number),
    ("property", Syntax::Plain),
    ("string", Syntax::String),
    ("string.escape", Syntax::Number),
    ("tag", Syntax::Keyword),
    ("type", Syntax::Type),
    ("variable", Syntax::Plain),
    ("variable.builtin", Syntax::Keyword),
];

/// Returns what a name from a query means, or `None` if it says nothing about the colour.
fn meaning(mut name: &str) -> Option<Syntax> {
    loop {
        if let Some((_, syntax)) = NAMES.iter().find(|(known, _)| *known == name) {
            return Some(*syntax);
        }
        (name, _) = name.rsplit_once('.')?;
    }
}

impl Language {
    /// Tells the language of a file by the ending of its name.
    pub(crate) fn of(path: &str) -> Option<Self> {
        Some(match Path::new(path).extension()?.to_str()? {
            "py" | "pyi" => Self::Python,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "html" | "htm" => Self::Html,
            "css" => Self::Css,
            "rs" => Self::Rust,
            "c" | "h" => Self::C,
            "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Self::Cpp,
            "zig" => Self::Zig,
            _ => return None,
        })
    }

    /// Builds the tree of a document. With the moved tree of an older text, it only reads again what changed.
    ///
    /// This can take a second for a large document, so it must not run on the interface's thread.
    pub(crate) fn parse(self, text: &str, old: Option<&Tree>) -> Tree {
        let mut parser = Parser::new();
        parser.set_language(&self.grammar().language).expect("the grammars fit this version of tree-sitter");
        parser.parse(text, old).expect("only a parser without a language, or one that is cancelled, gives no tree")
    }

    /// Making sense of a query takes many milliseconds, so it is done once per language, by the first `parse`.
    fn grammar(self) -> &'static Grammar {
        static GRAMMARS: [OnceLock<Grammar>; 8] = [const { OnceLock::new() }; 8];
        GRAMMARS[self as usize].get_or_init(|| {
            let (language, query) = self.source();
            let query = Query::new(&language, &query).expect("each query belongs to its grammar");
            let meanings = query.capture_names().iter().map(|name| meaning(name)).collect();
            Grammar { language, query, meanings }
        })
    }

    fn source(self) -> (tree_sitter::Language, String) {
        match self {
            Self::Python => (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY.into()),
            Self::JavaScript => {
                (tree_sitter_javascript::LANGUAGE.into(), tree_sitter_javascript::HIGHLIGHT_QUERY.into())
            }
            Self::Html => (tree_sitter_html::LANGUAGE.into(), tree_sitter_html::HIGHLIGHTS_QUERY.into()),
            Self::Css => (tree_sitter_css::LANGUAGE.into(), tree_sitter_css::HIGHLIGHTS_QUERY.into()),
            Self::Rust => (tree_sitter_rust::LANGUAGE.into(), tree_sitter_rust::HIGHLIGHTS_QUERY.into()),
            Self::C => (tree_sitter_c::LANGUAGE.into(), tree_sitter_c::HIGHLIGHT_QUERY.into()),
            // C++ only lists what it adds to C.
            Self::Cpp => (
                tree_sitter_cpp::LANGUAGE.into(),
                [tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY].join("\n"),
            ),
            // The Zig query is written for Lua patterns. The few it has mean the same as regular expressions.
            Self::Zig => {
                (tree_sitter_zig::LANGUAGE.into(), tree_sitter_zig::HIGHLIGHTS_QUERY.replace("#lua-match?", "#match?"))
            }
        }
    }
}

/// What gives one document its colours.
pub(crate) struct Highlighter {
    pub language: Language,
    /// `None` until the document has been read for the first time.
    pub tree: Option<Tree>,
    /// How many edits the tree was moved along with since it was made.
    edits: usize,
}

/// From this many edits on, a tree is of no use for reading the text again.
const MANY_EDITS: usize = 1000;

impl Highlighter {
    pub fn new(language: Language) -> Self {
        Self { language, tree: None, edits: 0 }
    }

    /// Moves the tree along with an edit. It is only roughly right until the document has been read again.
    pub fn follow(&mut self, change: &Change) {
        let Some(tree) = &mut self.tree else { return };
        self.edits += change.edits.len();
        // Rows and columns are for grammars where indentation is counted by tree-sitter itself. None of ours needs them.
        let unused = Point::new(0, 0);
        // From the last to the first, so that the offsets of the edits still to do stay right.
        for edit in change.edits.iter().rev() {
            tree.edit(&InputEdit {
                start_byte: edit.range.start,
                old_end_byte: edit.range.end,
                new_end_byte: edit.range.start + edit.insert.len(),
                start_position: unused,
                old_end_position: unused,
                new_end_position: unused,
            });
        }
    }

    /// The tree to read the next text with, if that is faster than to read all of it. After a command on thousands of lines it is not:
    /// tree-sitter then needs a time that grows with the square of their number.
    pub fn old_tree(&self) -> Option<&Tree> {
        self.tree.as_ref().filter(|_| self.edits < MANY_EDITS)
    }

    /// Takes in the tree of the text as it is now, and returns the old one.
    pub fn renew(&mut self, tree: Tree) -> Option<Tree> {
        self.edits = 0;
        self.tree.replace(tree)
    }

    /// How the chosen lines are made comments, or `None` if they cannot be: they need different signs, or one of them is inside a
    /// comment over several lines whose end sign would then come too early.
    ///
    /// `is_read` says whether the tree fits the text.
    pub fn comment_signs(&self, buffer: &Buffer, is_read: bool) -> Option<CommentSigns> {
        let usual = self.language.comment_signs();
        if usual.end.is_empty() {
            return Some(usual);
        }
        let text = buffer.text();
        let lines: Vec<_> = buffer.chosen_words().collect();
        let embedded =
            if self.language == Language::Html { self.embedded_code(&text, &lines, is_read) } else { vec![] };

        let mut agreed = None;
        let mut looked_until = 0;
        let mut is_inside = false;
        for line in lines {
            // The line with the end tag counts too: the tag ends a script even inside a comment of the page.
            let next = embedded.partition_point(|(code, _)| code.end < line.start);
            let around = embedded.get(next).filter(|(code, _)| code.start < line.start);
            let signs = around.map_or(usual, |(_, language)| language.comment_signs());
            if agreed.is_some_and(|agreed| agreed != signs) {
                return None;
            }
            agreed = Some(signs);
            if signs.end.is_empty() {
                continue;
            }
            let start = around.map_or(0, |(code, _)| code.start);
            if looked_until < start {
                (looked_until, is_inside) = (start, false); // Another style.
            }
            // The last sign before a line says whether a comment is open there, also if its end is not typed yet. A sign in a string
            // counts too. Then nothing happens, which does no harm.
            let before = &text[looked_until..line.start];
            is_inside = match before.rfind(signs.start) {
                // Behind the sign, because `/*/` opens a comment and does not close it.
                Some(last) => !before[last + signs.start.len()..].contains(signs.end),
                None => is_inside && !before.contains(signs.end),
            };
            looked_until = line.start;
            // Such as the end of a style in the same line as its last rule. The end sign would be outside.
            let reaches_out = around.is_some_and(|(code, _)| code.end < line.end);
            if is_inside || reaches_out {
                return None;
            }
        }
        Some(agreed.unwrap_or(usual))
    }

    /// The scripts and styles of a page that these lines reach into. One whose start tag is in the lines too is a part of the page like
    /// any other.
    ///
    /// If the tree does not fit the text, the page is read right here. After an edit that takes a moment.
    fn embedded_code(&self, text: &str, lines: &[Range<usize>], is_read: bool) -> Vec<(Range<usize>, Language)> {
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else { return vec![] };
        let read_now = (!is_read).then(|| self.language.parse(text, self.old_tree()));
        let Some(tree) = read_now.as_ref().or(self.tree.as_ref()) else { return vec![] };
        let mut embedded = Vec::new();
        for code in outermost(tree, first.start..last.end, "raw_text") {
            // Not from the element around both, because there is none before the end tag is typed.
            let Some(tag) = code.prev_sibling() else { continue };
            let next = lines.partition_point(|line| line.end <= tag.start_byte());
            if lines.get(next).is_some_and(|line| line.start <= tag.start_byte()) {
                continue;
            }
            let is_style = tag.named_child(0).is_some_and(|name| text[name.byte_range()].eq_ignore_ascii_case("style"));
            embedded.push((code.byte_range(), if is_style { Language::Css } else { Language::JavaScript }));
        }
        embedded
    }

    /// Returns what each byte in a part of the document is.
    pub fn syntax(&self, buffer: &Buffer, part: Range<usize>) -> Vec<Syntax> {
        let mut syntax = vec![Syntax::Plain; part.len()];
        let Some(tree) = &self.tree else { return syntax };
        let grammar = self.language.grammar();

        let mut found = Vec::new();
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(part.clone());
        let text_of = |node: Node| iter::once(start_of(buffer, node.byte_range()));
        let mut captures = cursor.captures(&grammar.query, tree.root_node(), text_of);
        while let Some((matched, index)) = captures.next() {
            let capture = matched.captures()[*index];
            if let Some(meaning) = grammar.meanings[capture.index as usize] {
                found.push((capture.node.byte_range(), matched.pattern_index, meaning));
            }
        }

        // The last one wins. That must be the inner part, or for the same part, the later rule in the query.
        found.sort_by_key(|(range, pattern, _)| (range.start, Reverse(range.end), *pattern));
        for (range, _, meaning) in found {
            syntax[clip(&range, part.clone())].fill(meaning);
        }
        syntax
    }
}

/// Finds the nodes of a kind that reach into a part of the document or up to it, without those inside of others, from top to bottom.
fn outermost<'tree>(tree: &'tree Tree, part: Range<usize>, kind: &str) -> Vec<Node<'tree>> {
    let mut found = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if node.end_byte() >= part.start {
            if node.kind() == kind {
                found.push(node);
            } else if cursor.goto_first_child() {
                continue;
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
        if cursor.node().start_byte() >= part.end {
            return found;
        }
    }
}

/// Returns the text of a node, for the rules that look at it, such as "a name in capitals is a constant".
///
/// A node can be as long as the document. A thousand bytes are enough for every rule, and copying more would slow down drawing.
fn start_of(buffer: &Buffer, node: Range<usize>) -> String {
    let end = node.end.min(node.start.saturating_add(1000));
    // If that is inside a character, the text is left out: the node is far too long for a rule, or about to be read again.
    buffer.slice(node.start..end).unwrap_or_default()
}
