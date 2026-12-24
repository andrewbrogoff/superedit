//! Finds what kind of code each piece of a document is, which decides its colour.
//!
//! The tree-sitter library reads code and builds a tree of its parts, such as functions and strings. A language's *query* then
//! gives names to the parts that deserve a colour, such as `function.method`. Both the grammars and the queries come from tree-sitter's own projects.
//!
//! Reading a large document takes longer than a frame, so [`Editor`](crate::Editor) does it on another thread. Until the new
//! tree is ready, [`Highlighter::follow`] moves the old one along with each edit, so that the colours stay on their words.

use crate::editor::clip;
use std::{cmp::Reverse, iter, ops::Range, path::Path, sync::OnceLock};
use text::{Buffer, Change};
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
}

impl Highlighter {
    /// Moves the tree along with an edit. It is only roughly right until the document has been read again.
    pub fn follow(&mut self, change: &Change) {
        let Some(tree) = &mut self.tree else { return };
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

    /// How the lines from this one on are made comments, or `None` if they cannot be.
    ///
    /// HTML can hold JavaScript and CSS, whose comments are different. A line inside a comment over several lines cannot be made one
    /// if comments have an end, because that would also end the comment around it.
    pub fn comment_signs(&self, buffer: &Buffer, line: u32) -> Option<(&'static [&'static str], &'static str)> {
        let words = buffer.line(line as usize)?;
        let start = buffer.offset(text::Point { line, utf16: 0 })? + words.len() - words.trim_start().len();
        let node = self.tree.as_ref().and_then(|tree| tree.root_node().descendant_for_byte_range(start, start));
        let around = node.and_then(|node| node.parent()).map(|parent| parent.kind());
        let (signs, end) = match (node.map(|node| node.kind()), around) {
            (Some("raw_text"), Some("script_element")) => Language::JavaScript.comment_signs(),
            (Some("raw_text"), Some("style_element")) => Language::Css.comment_signs(),
            _ => self.language.comment_signs(),
        };
        let is_inside = node.is_some_and(|node| node.kind() == "comment" && node.start_byte() < start);
        (end.is_empty() || !is_inside).then_some((signs, end))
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

/// Returns the text of a node, for the rules that look at it, such as "a name in capitals is a constant".
///
/// A node can be as long as the document. A thousand bytes are enough for every rule, and copying more would slow down drawing.
fn start_of(buffer: &Buffer, node: Range<usize>) -> String {
    let end = node.end.min(node.start.saturating_add(1000));
    // If that is inside a character, the text is left out: the node is far too long for a rule, or about to be read again.
    buffer.slice(node.start..end).unwrap_or_default()
}
