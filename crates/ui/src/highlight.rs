//! Finds what kind of code each piece of a document is, which decides its colour.
//!
//! The tree-sitter library reads code and builds a tree of its parts, such as functions and strings. A language's *query* then
//! gives names to the parts that deserve a colour, such as `function.method`. Both the grammars and the queries come from tree-sitter's own projects.
//!
//! Reading a large document takes longer than a frame, so [`Editor`](crate::Editor) does it on another thread. Until the new
//! tree is ready, [`Highlighter::follow`] moves the old one along with each edit, so that the colours stay on their words.
//! What must know the code as it is now, such as a typed bracket, calls [`Highlighter::read_near_carets`] first.

use crate::editor::{clip, range_of};
use crate::embedded::{Embedded, language_of_tag, read_embedded};
use crate::first_line::program;
use crate::walk::Walk;
use crate::yaml_depth::is_too_deep;
use protocol::Dialect;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::{cmp::Reverse, iter, path::Path, thread};
use text::{Buffer, Change, CommentSigns};
use tree_sitter::{InputEdit, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

/// A language that the editor can colour.
#[expect(missing_docs, reason = "the names say it all")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Html,
    Css,
    Rust,
    C,
    Cpp,
    Zig,
    Json,
    Toml,
    Yaml,
    Markdown,
    Shell,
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
    ("string.special.key", Syntax::Plain),
    ("tag", Syntax::Keyword),
    ("text.literal", Syntax::String),
    ("text.title", Syntax::Type),
    ("text.uri", Syntax::Function),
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
    /// Tells the language of a file by the ending of its name, or by the whole name if that is a well known one.
    pub(crate) fn of(path: &str) -> Option<Self> {
        let path = Path::new(path);
        let Some(ending) = path.extension() else {
            return Some(match path.file_name()?.to_str()? {
                ".bashrc" | ".bash_profile" | ".bash_login" | ".bash_logout" | ".profile" | ".zshrc" | ".zshenv"
                | ".zprofile" => Self::Shell,
                ".clang-format" | ".clang-tidy" => Self::Yaml,
                "Pipfile" => Self::Toml,
                _ => return None,
            });
        };
        // Such as `README.MD`.
        let ending = ending.to_str()?.to_ascii_lowercase();
        Some(match ending.as_str() {
            "py" | "pyi" => Self::Python,
            "html" | "htm" => Self::Html,
            "css" => Self::Css,
            "rs" => Self::Rust,
            "c" | "h" => Self::C,
            "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Self::Cpp,
            "zig" => Self::Zig,
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            "lock" if ["Cargo.lock", "uv.lock", "poetry.lock"].iter().any(|name| path.ends_with(name)) => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "md" | "markdown" => Self::Markdown,
            "sh" | "bash" | "zsh" => Self::Shell,
            _ => match Dialect::of(&path.to_string_lossy().to_ascii_lowercase())? {
                Dialect::JavaScript | Dialect::Jsx => Self::JavaScript,
                Dialect::TypeScript => Self::TypeScript,
                Dialect::Tsx => Self::Tsx,
            },
        })
    }

    /// Tells the language of a file whose name has no ending by its first line, such as `#!/usr/bin/env python3`.
    pub(crate) fn of_first_line(path: Option<&str>, buffer: &Buffer) -> Option<Self> {
        if Path::new(path?).extension().is_some() {
            return None;
        }
        let line: String = buffer.characters_after(0).take(LINE).take_while(|sign| *sign != '\n').collect();
        Some(match program(&line)? {
            "sh" | "bash" | "zsh" | "dash" | "ksh" => Self::Shell,
            "python" => Self::Python,
            "node" => Self::JavaScript,
            _ => return None,
        })
    }

    /// Tells the language by what people call it, such as `rust`, or by the ending of its files. Capitals do not matter.
    pub(crate) fn named(name: &str) -> Option<Self> {
        let name = name.trim_start_matches('.').to_ascii_lowercase();
        let ending = match name.as_str() {
            "python" => "py",
            "rust" => "rs",
            "javascript" => "js",
            "typescript" => "ts",
            "shell" => "sh",
            "c++" => "cpp",
            _ => &name,
        };
        Self::of(&format!("a.{ending}"))
    }

    /// Whether programs are written in it. The others are for data and text.
    pub(crate) fn is_code(self) -> bool {
        !matches!(self, Self::Json | Self::Toml | Self::Yaml | Self::Markdown)
    }

    /// Whether it is JavaScript, with or without types and tags such as `<p>`.
    pub(crate) fn is_javascript(self) -> bool {
        matches!(self, Self::JavaScript | Self::TypeScript | Self::Tsx)
    }

    fn parser(self) -> Parser {
        let mut parser = Parser::new();
        parser.set_language(&self.grammar().language).expect("the grammars fit this version of tree-sitter");
        parser
    }

    /// Builds the tree of a document. With the moved tree of an older text, it only reads again what changed. `text_from` gives the
    /// text from an offset on, or a first piece of it. This can take a second for a large document.
    pub(crate) fn parse<'text>(self, text_from: impl Fn(usize) -> &'text [u8], old: Option<&Tree>) -> Option<Tree> {
        let mut next = 0;
        let pieces = iter::from_fn(|| {
            let piece = text_from(next);
            next += piece.len();
            (!piece.is_empty()).then_some(piece)
        });
        if self == Self::Yaml && is_too_deep(pieces.flatten().copied()) {
            return self.parser().parse("", None); // It has no colours.
        }
        // That empty tree must not be taken for what the text was.
        let old = old.filter(|old| old.root_node().child(0).is_some());
        self.parser().parse_with_options(&mut |offset, _| text_from(offset), old, None)
    }

    /// Reads a document, and the code of other languages in it.
    pub(crate) fn read(self, text: &str, old: Option<Trees>) -> Option<Trees> {
        let (old_tree, old_embedded) = old.unzip();
        let tree = self.parse(|offset| text.as_bytes().get(offset..).unwrap_or_default(), old_tree.as_ref())?;
        let embedded = read_embedded(self, &tree, text, &old_embedded.unwrap_or_default());
        Some((tree, embedded))
    }

    /// Making sense of a query takes many milliseconds, so it is done once per language, by the first `parse`.
    fn grammar(self) -> &'static Grammar {
        static GRAMMARS: [OnceLock<Grammar>; 15] = [const { OnceLock::new() }; 15];
        GRAMMARS[self as usize].get_or_init(|| {
            let (language, query) = self.source();
            Grammar::new(language, &query)
        })
    }

    fn source(self) -> (tree_sitter::Language, String) {
        match self {
            Self::Python => (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY.into()),
            Self::JavaScript => (
                tree_sitter_javascript::LANGUAGE.into(),
                [tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY].join("\n"),
            ),
            Self::TypeScript => (tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), typescript_rules(&[])),
            Self::Tsx => (
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                typescript_rules(&[tree_sitter_javascript::JSX_HIGHLIGHT_QUERY]),
            ),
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
            // A key is a string too, and the last rule wins. Keys are plain in all three, so that the values stand out.
            Self::Json => (
                tree_sitter_json::LANGUAGE.into(),
                [tree_sitter_json::HIGHLIGHTS_QUERY, "(pair key: (_) @property)"].join("\n"),
            ),
            // Its query gives every key the colour of a type. Here only the names of tables have it.
            Self::Toml => (
                tree_sitter_toml_ng::LANGUAGE.into(),
                tree_sitter_toml_ng::HIGHLIGHTS_QUERY
                    .replace("(bare_key) @type", "")
                    .replace("(quoted_key) @string", "")
                    + TOML_KEYS,
            ),
            Self::Yaml => (tree_sitter_yaml::LANGUAGE.into(), tree_sitter_yaml::HIGHLIGHTS_QUERY.into()),
            Self::Markdown => (tree_sitter_md::LANGUAGE.into(), markdown_rules()),
            // Its query has a colour for `export`, but not for its relatives.
            Self::Shell => (
                tree_sitter_bash::LANGUAGE.into(),
                [tree_sitter_bash::HIGHLIGHT_QUERY, r#"["declare" "local" "readonly" "typeset"] @keyword"#].join("\n"),
            ),
        }
    }
}

const TOML_KEYS: &str = "(table [(bare_key) (quoted_key) (dotted_key)] @type) \
    (table_array_element [(bare_key) (quoted_key) (dotted_key)] @type)";

/// TypeScript's own rules list only what it adds to JavaScript, and leave out some of that. They come first, because one of them takes
/// constants such as `LIMIT` for types.
fn typescript_rules(more: &[&str]) -> String {
    let own = [tree_sitter_typescript::HIGHLIGHTS_QUERY, tree_sitter_javascript::HIGHLIGHT_QUERY, TYPESCRIPT_EXTRAS];
    [&own, more].concat().join("\n")
}

/// Functions without a body, which fill a `.d.ts` file, calls such as `await load<User>()`, decorators, strings with parts as types, and the missing words.
const TYPESCRIPT_EXTRAS: &str = r#"
    (function_signature name: (identifier) @function)
    [(method_signature name: (property_identifier) @function.method)
     (abstract_method_signature name: (property_identifier) @function.method)]
    (public_field_definition name: (property_identifier) @function.method value: [(function_expression) (arrow_function)])
    (decorator (identifier) @function)
    (call_expression function: (await_expression
        [(identifier) @function (member_expression property: (property_identifier) @function.method)]))
    (predefined_type) @type
    (template_literal_type) @string
    (template_type) @embedded
    ["accessor" "asserts" "global" "infer" "is" "module" "unique symbol" "using"] @keyword
"#;

/// In Markdown's rules, the signs of titles and lists have a name that other languages use for signs without a colour, and there is none
/// for comments, which are those of HTML.
fn markdown_rules() -> String {
    tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.replace("@punctuation.special", "@keyword")
        + r#"((html_block) @comment (#match? @comment "^ *<!--"))"#
}

impl Grammar {
    fn new(language: tree_sitter::Language, query: &str) -> Self {
        let query = Query::new(&language, query).expect("each query belongs to its grammar");
        let meanings = query.capture_names().iter().map(|name| meaning(name)).collect();
        Self { language, query, meanings }
    }
}

/// Markdown has a second grammar for what is inside a paragraph or a title, such as code and links.
fn markdown_inline() -> &'static Grammar {
    static GRAMMAR: OnceLock<Grammar> = OnceLock::new();
    let comments = r#"((html_tag) @comment (#match? @comment "^<!--"))"#;
    let rules = || [tree_sitter_md::HIGHLIGHT_QUERY_INLINE, comments].join("\n");
    GRAMMAR.get_or_init(|| Grammar::new(tree_sitter_md::INLINE_LANGUAGE.into(), &rules()))
}

/// A longer paragraph of Markdown stays plain inside, and so does one with more signs such as `*`. Reading it would take longer than a frame:
/// each sign that begins something without an end is compared with all others.
const LONG_PARAGRAPH: usize = 10_000;
const MANY_SIGNS: usize = 500;

/// So many paragraphs are remembered, which is far more than fit into a window.
const MANY_PARAGRAPHS: usize = 1000;

/// Reads a paragraph, a title or a cell of a table with Markdown's second grammar. What that says nothing about is plain.
fn read_paragraph(text: &str) -> Vec<Syntax> {
    let mut syntax = vec![Syntax::Plain; text.len()];
    if text.bytes().filter(|byte| b"*_~[".contains(byte)).count() > MANY_SIGNS {
        return syntax;
    }
    let grammar = markdown_inline();
    let mut parser = Parser::new();
    parser.set_language(&grammar.language).expect("the grammars fit this version of tree-sitter");
    if let (Some(tree), Ok(buffer)) = (parser.parse(text, None), Buffer::new(text)) {
        paint(&mut syntax, grammar, tree.root_node(), &buffer, &(0..text.len()));
    }
    syntax
}

/// The thread that reads one document for its colours, and takes its old trees apart. When no `Reader` is left, it ends.
///
/// A tree can take 100 MB. What a thread has freed is kept for the same thread, until that ends. So if the threads for all kinds of work
/// took turns, each of them would soon keep that much.
///
/// Nothing that this thread has allocated may be freed by one that lives long, such as the window's. That one would keep it, and a few bytes
/// behind a tree are enough that the system does not get the tree's memory back. So this is not a `DedicatedExecutor` of GPUI: whoever gives
/// that one more work frees a note that it wrote while it waited.
#[derive(Clone)]
pub(crate) struct Reader(Sender<Box<dyn FnOnce() + Send>>);

impl Reader {
    fn new() -> Self {
        let (sender, work) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        thread::spawn(move || work.into_iter().for_each(|work| work()));
        Self(sender)
    }

    /// Does some work after all that came before.
    pub fn run(&self, work: impl FnOnce() + Send + 'static) {
        self.0.send(Box::new(work)).expect("the thread lives as long as this");
    }
}

/// The tree of a document, and the code of other languages in it.
pub(crate) type Trees = (Tree, Vec<Embedded>);

/// What gives one document its colours.
pub(crate) struct Highlighter {
    pub language: Language,
    /// `None` until the document has been read for the first time, and after a change with [`MANY_EDITS`] until it is read again.
    pub tree: Option<Tree>,
    /// Code of other languages, from top to bottom. It is read and moved along together with the tree.
    pub embedded: Vec<Embedded>,
    pub rust_tests: std::cell::OnceCell<Vec<crate::test_signs::LikelyTest>>,
    /// Up to where the tree belongs to the text as it is now, or `usize::MAX` if all of it does.
    read_until: usize,
    /// What was read around the carets since then, from top to bottom. Each piece has a tree of its own.
    near: Vec<(Range<usize>, Tree)>,
    /// The changes since the other thread began to read. Its tree is moved along with them.
    pub newer: Vec<Change>,
    /// Trees that the reader must take apart. This can take longer than a frame.
    pub unneeded: Vec<Trees>,
    /// `None` until the document is read for the first time.
    pub reader: Option<Reader>,
    /// The paragraphs of Markdown that were drawn, by their text. Reading all in view again for each key would take too long.
    paragraphs: RefCell<FxHashMap<String, Vec<Syntax>>>,
}

/// When the document is closed or gets another language, its reader takes the last trees apart too.
impl Drop for Highlighter {
    fn drop(&mut self) {
        if let Some(Reader(work)) = self.reader.take() {
            let trees = (self.tree.take(), std::mem::take(&mut self.embedded), std::mem::take(&mut self.unneeded));
            // This only fails if the reader has crashed. Then a second panic here would end the program at once.
            let _ = work.send(Box::new(|| drop(trees)));
        }
    }
}

/// How many characters before and as many behind the carets are looked at for one key. Farther away, nobody would see a bracket.
pub(crate) const NEAR: usize = 20_000;

/// So much of a line is read on each side of a caret. A line can be as long as the document.
const LINE: usize = 1000;

/// Rows and columns are for grammars where indentation is counted by tree-sitter itself. None of ours needs them.
const UNUSED: Point = Point::new(0, 0);

/// So many edits at once are too slow for a tree. Each can take it as long as there are lines, also when the text is read again with it.
const MANY_EDITS: usize = 1000;

impl Highlighter {
    pub fn new(language: Language) -> Self {
        Self {
            language,
            tree: None,
            embedded: Vec::new(),
            rust_tests: Default::default(),
            read_until: 0,
            near: Vec::new(),
            newer: Vec::new(),
            unneeded: Vec::new(),
            reader: None,
            paragraphs: RefCell::default(),
        }
    }

    /// The reader, or a new one if there is none.
    pub fn some_reader(&mut self) -> &Reader {
        self.reader.get_or_insert_with(Reader::new)
    }

    /// Whether the tree belongs to the text as it is now.
    pub fn is_read(&self) -> bool {
        self.read_until == usize::MAX
    }

    /// Reads the code near each caret, so that one key knows it as it is now. Another thread reads the rest, which can take long.
    pub fn read_near_carets(&mut self, buffer: &Buffer) {
        if self.is_read() {
            return;
        }
        self.near.clear(); // The carets can be elsewhere since.
        let mut parser = self.language.parser();
        let mut near: Vec<(Range<usize>, Tree)> = Vec::new();
        for selection in buffer.selections() {
            let caret = range_of(selection).start;
            // What was typed at the first caret can begin above its line. For the others that is not known.
            let is_changed = near.is_empty() && caret.saturating_sub(self.read_until) <= NEAR;
            let from = if is_changed { self.read_until.min(caret) } else { caret };
            if near.last().is_some_and(|(piece, _)| piece.contains(&caret)) {
                continue;
            }
            near.extend(self.piece_around(buffer, from..caret).and_then(|piece| {
                let whole = tree_sitter::Range {
                    start_byte: piece.start,
                    end_byte: piece.end,
                    start_point: UNUSED,
                    end_point: UNUSED,
                };
                parser.set_included_ranges(&[whole]).ok()?;
                let tree = parser.parse_with_options(&mut |offset, _| buffer.piece_at(offset), None, None)?;
                Some((piece, tree))
            }));
        }
        self.near = near;
    }

    /// The part of the text that must be read to know what is code in the lines of `part`: these lines, and if one end of them is in a
    /// string or a comment, or between tags, all of those too. If that is too long, it is left out as far as `part` ends in code. `None` if
    /// `part` ends in such a long text itself, so that the old tree must do.
    fn piece_around(&self, buffer: &Buffer, part: Range<usize>) -> Option<Range<usize>> {
        let is_line_break = |sign: &char| *sign == '\n';
        let before = buffer.characters_before(part.start).take(LINE).take_while(|sign| !is_line_break(sign));
        let start = part.start - before.map(char::len_utf8).sum::<usize>();
        let mut end = part.end;
        for sign in buffer.characters_after(part.end).take(LINE) {
            end += sign.len_utf8();
            if is_line_break(&sign) {
                break;
            }
        }
        let mut walk = Walk::new(self);
        let mut text_around = |place: usize| {
            let text = walk.outer_text_around(place.checked_sub(1)?..place)?;
            // A here-document of a shell script is only read as one behind its command.
            let whole = if text.kind() == "heredoc_redirect" { text.parent()? } else { text };
            Some(whole.byte_range())
        };
        let (before, behind) = (text_around(start), text_around(end));
        let whole = before.as_ref().map_or(start, |text| text.start)..behind.as_ref().map_or(end, |text| text.end);
        if whole.len() <= NEAR {
            return Some(whole);
        }
        let caret = part.end;
        (!self.is_in_text(buffer, caret)).then(|| {
            // A text that ends before the caret is known already, and one that begins behind it does not matter.
            let start = before.filter(|text| text.end <= caret).map_or(start, |text| text.end);
            start..behind.filter(|text| text.start >= caret).map_or(end, |text| text.start)
        })
    }

    /// The tree that knows what is at a place.
    pub fn tree_at(&self, at: usize) -> Option<&Tree> {
        let next = self.near.partition_point(|(piece, _)| piece.end <= at);
        let near = self.near.get(next).filter(|(piece, _)| piece.contains(&at));
        near.map(|(_, tree)| tree).or(self.tree.as_ref())
    }

    /// The pieces of other languages that reach into a part of the document or begin right behind it.
    pub fn embedded_in(&self, part: Range<usize>) -> impl Iterator<Item = &Embedded> {
        let next = self.embedded.partition_point(|code| code.place.end <= part.start);
        self.embedded[next..].iter().take_while(move |code| code.place.start <= part.end)
    }

    /// Takes the trees of the text as it was before the changes in `newer`.
    pub fn catch_up(&mut self, (tree, embedded): Trees) {
        (self.read_until, self.near) = (usize::MAX, Vec::new());
        self.rust_tests.take();
        let old = std::mem::replace(&mut self.embedded, embedded);
        self.unneeded.extend(self.tree.replace(tree).map(|tree| (tree, old)));
        let newer = std::mem::take(&mut self.newer);
        newer.iter().for_each(|change| self.follow(change));
    }

    /// Moves the tree along with a change. It is only roughly right until the document has been read again.
    pub fn follow(&mut self, change: &Change) {
        self.rust_tests.take();
        self.read_until = self.read_until.min(change.edits.first().map_or(usize::MAX, |edit| edit.range.start));
        self.near.clear();
        self.newer.push(change.clone());
        if let Some(tree) = self.tree.take_if(|_| change.edits.len() >= MANY_EDITS) {
            self.unneeded.push((tree, std::mem::take(&mut self.embedded)));
        }
        let Some(tree) = &mut self.tree else { return };
        // From the last to the first, so that the offsets of the edits still to do stay right.
        for edit in change.edits.iter().rev() {
            edit_tree(tree, edit.range.clone(), edit.insert.len());
            let next = self.embedded.partition_point(|code| code.place.end <= edit.range.start);
            self.embedded[next..].iter_mut().for_each(|code| code.follow(edit));
        }
    }

    /// How the chosen lines are made comments, or `None` if they cannot be: they need different signs, or one of them is inside a
    /// comment over several lines whose end sign would then come too early.
    pub fn comment_signs(&mut self, buffer: &Buffer) -> Option<CommentSigns> {
        let usual = self.language.comment_signs();
        if usual.end.is_empty() {
            return Some(usual);
        }
        let text = buffer.text();
        let lines: Vec<_> = buffer.chosen_words().collect();
        let mut embedded = vec![];
        if self.language == Language::Html
            && let Some(page) = self.language.parse(|offset| buffer.piece_at(offset), self.tree.as_ref())
        {
            embedded = embedded_code(&page, &text, &lines);
            self.unneeded.push((page, vec![]));
        }

        let mut agreed = None;
        // Where the last line's block begins, which is a style or the page, and how far it was looked at. No comment is open there.
        let (mut block, mut looked_until) = (0, 0);
        for line in lines {
            // The line with the end tag counts too: the tag ends a script even inside a comment of the page.
            let next = embedded.partition_point(|(code, _)| code.end < line.start);
            let around = embedded.get(next).filter(|(code, _)| (code.start..=code.end).contains(&line.start));
            let signs = around.map_or(usual, |(_, language)| language.comment_signs());
            if agreed.is_some_and(|agreed| agreed != signs) {
                return None;
            }
            agreed = Some(signs);
            if signs.end.is_empty() {
                continue;
            }
            let start = around.map_or(0, |(code, _)| code.start);
            if block != start {
                (block, looked_until) = (start, start);
            }
            // The last sign that opens a comment decides, also if its end is not typed yet. One in a string counts too. Then this may
            // see a comment where there is none, and nothing happens. The other way round, a sign would end a real comment too early.
            let before = &text[looked_until..line.start];
            // Behind the sign, because `/*/` opens a comment and does not close it.
            let is_inside = before.rsplit_once(signs.start).is_some_and(|(_, behind)| !behind.contains(signs.end));
            looked_until = line.start;
            // Such as the end of a style in the same line as its last rule. The end sign would be outside.
            let reaches_out = around.is_some_and(|(code, _)| code.end < line.end);
            if is_inside || reaches_out {
                return None;
            }
        }
        Some(agreed.unwrap_or(usual))
    }

    /// Returns what each byte in a part of the document is.
    pub fn syntax(&self, buffer: &Buffer, part: Range<usize>) -> Vec<Syntax> {
        let mut syntax = vec![Syntax::Plain; part.len()];
        let Some(tree) = &self.tree else { return syntax };
        paint(&mut syntax, self.language.grammar(), tree.root_node(), buffer, &part);
        if self.language == Language::Markdown {
            self.paint_inside_paragraphs(&mut syntax, tree, buffer, &part);
        }
        for code in self.embedded_in(part.clone()) {
            let seen = code.place.start.max(part.start)..code.place.end.min(part.end);
            let syntax = &mut syntax[clip(&seen, part.clone())];
            syntax.fill(Syntax::Plain);
            paint(syntax, code.language.grammar(), code.root(), buffer, &seen);
        }
        syntax
    }

    /// Markdown's second grammar reads only the paragraphs, titles and cells of tables in this part. Over a whole document it can take a minute.
    fn paint_inside_paragraphs(&self, syntax: &mut [Syntax], tree: &Tree, buffer: &Buffer, part: &Range<usize>) {
        let mut paragraphs = self.paragraphs.borrow_mut();
        for paragraph in outermost(tree, part.clone(), &["inline", "pipe_table_cell"]) {
            let place = paragraph.byte_range();
            if place.len() > LONG_PARAGRAPH {
                continue;
            }
            // Known limit: the signs of a quote at the start of its later lines are read as text. That changes none of the colours we show.
            let Some(text) = buffer.slice(place.clone()) else { continue };
            if paragraphs.len() >= MANY_PARAGRAPHS {
                paragraphs.clear();
            }
            let inside = paragraphs.entry(text).or_insert_with_key(|text| read_paragraph(text));
            let seen = clip(&place, part.clone());
            let inside = &inside[part.start.saturating_sub(place.start)..][..seen.len()];
            for (shown, found) in syntax[seen].iter_mut().zip(inside).filter(|(_, found)| **found != Syntax::Plain) {
                *shown = *found;
            }
        }
    }
}

/// The scripts and styles of a page that these lines reach into. One whose start tag is in the lines too is a part of the page like
/// any other. In one that holds neither code nor data, there is most often a template, so it has the comments of the page.
fn embedded_code(page: &Tree, text: &str, lines: &[Range<usize>]) -> Vec<(Range<usize>, Language)> {
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else { return vec![] };
    let mut embedded = Vec::new();
    for code in outermost(page, first.start..last.end, &["raw_text"]) {
        // Not from the element around both, because there is none before the end tag is typed.
        let Some(tag) = code.prev_sibling() else { continue };
        let next = lines.partition_point(|line| line.end <= tag.start_byte());
        if lines.get(next).is_none_or(|line| tag.start_byte() < line.start) {
            embedded.push((code.byte_range(), language_of_tag(tag, text).unwrap_or(Language::Html)));
        }
    }
    embedded
}

/// Tells a tree that some of its text was replaced by another one of a length.
pub(crate) fn edit_tree(tree: &mut Tree, removed: Range<usize>, added: usize) {
    tree.edit(&InputEdit {
        start_byte: removed.start,
        old_end_byte: removed.end,
        new_end_byte: removed.start + added,
        start_position: UNUSED,
        old_end_position: UNUSED,
        new_end_position: UNUSED,
    });
}

/// Gives each byte in a part of the document the meaning that the rules of a grammar find for it in the tree below `root`.
fn paint(syntax: &mut [Syntax], grammar: &Grammar, root: Node, buffer: &Buffer, part: &Range<usize>) {
    let mut found = Vec::new();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(part.clone());
    for (node, depth) in searched(root, part) {
        cursor.set_max_start_depth(depth);
        let text_of = |node: Node| iter::once(start_of(buffer, node.byte_range()));
        let mut captures = cursor.captures(&grammar.query, node, text_of);
        while let Some((matched, index)) = captures.next() {
            let capture = matched.captures()[*index];
            if let Some(meaning) = grammar.meanings[capture.index as usize] {
                found.push((capture.node.byte_range(), matched.pattern_index, meaning));
            }
        }
    }

    // The last one wins. That must be the inner part, or for the same part, the later rule in the query.
    found.sort_by_key(|(range, pattern, _)| (range.start, Reverse(range.end), *pattern));
    for (range, _, meaning) in found {
        syntax[clip(&range, part.clone())].fill(meaning);
    }
}

/// A rule about a word can start a few nodes further out. We search this many around it even in a long chain of identical calls.
const AROUND: usize = 100;

/// Finds the nodes in which a part of the document must be searched for colours, and how far down in each a rule may begin to match.
///
/// A plain search goes through all children of a node, and through all nodes around the part. After a mistake, one node can have 100,000s
/// of children, or as many nodes can be inside of each other. So a node that is larger than the part is only looked at itself, and what is
/// inside of it is searched one by one, where it is in the part.
fn searched<'tree>(root: Node<'tree>, part: &Range<usize>) -> Vec<(Node<'tree>, Option<u32>)> {
    let mut found = Vec::new();
    // The larger nodes around the cursor, and whether they are near something in view.
    let mut around: Vec<(Node, bool)> = Vec::new();
    let mark =
        |around: &mut Vec<(Node, bool)>| around.iter_mut().rev().take(AROUND).for_each(|(_, is_near)| *is_near = true);
    // Farther out, a rule can still colour everything inside a node, as for a Rust attribute. Of nodes of the same kind covering
    // the same bytes in view, only the innermost one's colour can win.
    let mut seen = FxHashSet::default();
    let mut search = |(node, is_near): (Node<'tree>, bool)| {
        (is_near || seen.insert((node.kind_id(), clip(&node.byte_range(), part.clone())))).then_some((node, Some(0)))
    };
    let mut cursor = root.walk();
    'nodes: loop {
        let node = cursor.node();
        if part.start <= node.end_byte() && node.start_byte() <= part.end {
            // The quick way to the first child can fail. Then there is a plain search.
            if node.byte_range().len() > part.len() && cursor.goto_first_child_for_byte(part.start).is_some() {
                around.push((node, false));
                continue;
            }
            found.push((node, None));
            mark(&mut around);
        }
        while !cursor.goto_next_sibling() || part.end <= cursor.node().start_byte() {
            if !cursor.goto_parent() {
                break 'nodes;
            }
            // A later sibling starts at or after this node's end. The way up to the root can be long.
            if part.end <= cursor.node().end_byte() {
                mark(&mut around);
                break 'nodes;
            }
            found.extend(around.pop().and_then(&mut search));
        }
    }
    found.extend(around.into_iter().rev().filter_map(search));
    found
}

/// Finds the nodes of some kinds that reach into a part of the document or up to it, without those inside of others, from top to bottom.
pub(crate) fn outermost<'tree>(tree: &'tree Tree, part: Range<usize>, kinds: &[&str]) -> Vec<Node<'tree>> {
    let mut found = Vec::new();
    let mut cursor = tree.walk();
    while cursor.node().start_byte() < part.end {
        let node = cursor.node();
        if node.end_byte() >= part.start {
            if kinds.contains(&node.kind()) {
                found.push(node);
            // Above the part there can be 100,000 paragraphs, too many to look at one by one. This quick way down fails at a byte between
            // two of them, such as an empty line. Then it starts farther up, and at last from the top.
            } else if [1, 100, 10_000, part.start]
                .iter()
                .any(|above| cursor.goto_first_child_for_byte(part.start.saturating_sub(*above)).is_some())
            {
                continue;
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
    found
}

/// Returns the text of a node, for the rules that look at it, such as "a name in capitals is a constant".
///
/// A node can be as long as the document. A thousand bytes are enough for every rule, and copying more would slow down drawing.
pub(crate) fn start_of(buffer: &Buffer, node: Range<usize>) -> String {
    let end = node.end.min(node.start.saturating_add(1000));
    // If that is inside a character, the text is left out: the node is far too long for a rule, or about to be read again.
    buffer.slice(node.start..end).unwrap_or_default()
}
