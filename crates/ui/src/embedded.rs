//! Finds code of other languages in a document: the scripts and styles of a page, and the blocks of Markdown that name their language.
//!
//! Each piece is read by itself, so that a mistake in one does not spoil what follows. Its tree counts from the start of the piece. So a
//! key above it only moves the piece as a whole, which takes next to no time, also if there are thousands of them.
//!
//! `highlight.rs` keeps the pieces beside the tree of the document, and reads them on the same thread.

use crate::editor::clip;
use crate::highlight::{Language, edit_tree, outermost};
use std::iter;
use std::ops::Range;
use std::sync::Arc;
use text::Edit;
use tree_sitter::{Node, Point, Tree};

/// So many pieces of a document are read. Each key moves all of them, and hands a copy of the list to the thread that reads.
const MOST: usize = 20_000;

/// A piece of code in a document of another language.
#[derive(Clone)]
pub(crate) struct Embedded {
    pub place: Range<usize>,
    pub language: Language,
    /// Shared with the thread that reads. To copy thousands of trees for each key would take milliseconds.
    tree: Arc<Tree>,
    /// Whether its text is another one than its tree was made from.
    is_changed: bool,
}

impl Embedded {
    /// The top of its tree, which then counts from the start of the document. `Node::parent` does not work below it, but a cursor does.
    pub fn root(&self) -> Node<'_> {
        self.tree.root_node_with_offset(self.place.start, Point::new(0, 0))
    }

    /// The smallest part of its code around a part of the document, then the part around that, and so on.
    pub fn parts_around(&self, part: &Range<usize>) -> impl Iterator<Item = Range<usize>> {
        let start = self.place.start;
        let smallest = self.tree.root_node().named_descendant_for_byte_range(part.start - start, part.end - start);
        iter::successors(smallest, |node| node.parent())
            .map(move |node| node.start_byte() + start..node.end_byte() + start)
    }

    /// Moves it along with an edit before its end. What is typed right at its start belongs to it, but not what replaces more than
    /// its own text.
    pub fn follow(&mut self, Edit { range, insert }: &Edit) {
        let Range { start, end } = self.place;
        let removed = clip(range, start..end);
        let added = if start <= range.start && range.end <= end { insert.len() } else { 0 };
        let length = end - start - removed.len() + added;
        let start = if range.start < start { start.max(range.end) + insert.len() - range.len() } else { start };
        self.place = start..start + length;
        if added != 0 || !removed.is_empty() {
            edit_tree(Arc::make_mut(&mut self.tree), removed, added);
            self.is_changed = true;
        }
    }

    /// Reads a piece of a document. Its `old` tree helps if the piece still begins at the same place.
    fn read(place: Range<usize>, language: Language, text: &str, old: &[Self]) -> Option<Self> {
        let same_start = old.binary_search_by_key(&place.start, |old| old.place.start).ok().map(|index| &old[index]);
        let mut old = same_start.filter(|old| old.language == language).cloned();
        if old.as_ref().is_some_and(|old| old.place.len() == place.len() && !old.is_changed) {
            return old;
        }
        if let Some(old) = &mut old {
            // Its end can be elsewhere, as when an end tag or something right before it is typed.
            let (before, now) = (old.place.len(), place.len());
            edit_tree(Arc::make_mut(&mut old.tree), before.min(now)..before, now.saturating_sub(before));
        }
        let code = &text.as_bytes()[place.clone()];
        let tree =
            language.parse(|offset| code.get(offset..).unwrap_or_default(), old.as_ref().map(|old| &*old.tree))?;
        Some(Self { place, language, tree: Arc::new(tree), is_changed: false })
    }
}

/// Reads the code of other languages in a document, from top to bottom. What did not change since it was read before is in `old`.
pub(crate) fn read_embedded(around: Language, tree: &Tree, text: &str, old: &[Embedded]) -> Vec<Embedded> {
    pieces(around, tree, text, 0..text.len())
        .filter_map(|(_, place, language)| Embedded::read(place, language?, text, old))
        .take(MOST)
        .collect()
}

/// The code in a page or in Markdown that these lines reach into, for their comments. Code whose start tag or opening signs are in the
/// lines too is a part of the document like any other. In a script that holds neither code nor data, there is most often a template,
/// so it has the comments of the page. The closing signs of such code have no language: a comment around them would leave it open.
pub(crate) fn code_around(
    around: Language,
    tree: &Tree,
    text: &str,
    lines: &[Range<usize>],
) -> Vec<(Range<usize>, Option<Language>)> {
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else { return vec![] };
    let is_cut = |opening: usize| {
        let next = lines.partition_point(|line| line.end <= opening);
        lines.get(next).is_none_or(|line| opening < line.start)
    };
    let part = first.start..last.end;
    let pieces = pieces(around, tree, text, part.clone()).filter(|(opening, ..)| is_cut(*opening));
    let mut found: Vec<_> = pieces
        .map(|(_, mut place, language)| {
            if around == Language::Markdown {
                // The line break at its end would lead to the line with the closing signs.
                place.end = place.start + text[place.clone()].trim_ascii_end().len();
            }
            (place, Some(language.unwrap_or(around)))
        })
        .collect();
    if around == Language::Markdown {
        let blocks =
            outermost(tree, part, &["fenced_code_block"]).into_iter().filter(|block| is_cut(block.start_byte()));
        let last = blocks.filter_map(|block| block.child(block.child_count().checked_sub(1)?));
        let closing = last.filter(|last| last.kind() == "fenced_code_block_delimiter");
        found.extend(closing.map(|signs| (signs.byte_range(), None)));
        found.sort_by_key(|(place, _)| place.start);
    }
    found
}

/// The places for code of other languages that reach into a part of a document, from top to bottom: where the start tag or the opening
/// signs of each begin, the code itself, and its language if we know it.
fn pieces(
    around: Language,
    tree: &Tree,
    text: &str,
    part: Range<usize>,
) -> impl Iterator<Item = (usize, Range<usize>, Option<Language>)> {
    let places = match around {
        Language::Html => outermost(tree, part, &["raw_text"]),
        Language::Markdown => outermost(tree, part, &["code_fence_content"]),
        _ => vec![],
    };
    places.into_iter().filter_map(move |code| {
        let place = code.byte_range();
        if around == Language::Markdown {
            return Some((code.parent()?.start_byte(), place, language_of_block(code, text)));
        }
        // Not from the element around both, because there is none before the end tag is typed.
        let tag = code.prev_sibling()?;
        Some((tag.start_byte(), place, language_of_tag(tag, text)))
    })
}

/// What browsers take for JavaScript, from the standard for MIME types. They also run a `module` and a script without a type.
const JAVASCRIPT: [&str; 18] = [
    "",
    "module",
    "application/ecmascript",
    "application/javascript",
    "application/x-ecmascript",
    "application/x-javascript",
    "text/ecmascript",
    "text/javascript",
    "text/javascript1.0",
    "text/javascript1.1",
    "text/javascript1.2",
    "text/javascript1.3",
    "text/javascript1.4",
    "text/javascript1.5",
    "text/jscript",
    "text/livescript",
    "text/x-ecmascript",
    "text/x-javascript",
];

/// The language behind the start tag of a script or a style. `None` if it holds neither code nor data that we know, such as a template.
fn language_of_tag(tag: Node, page: &str) -> Option<Language> {
    let text_of = |node: Node| &page[node.byte_range()];
    if tag.named_child(0).is_some_and(|name| text_of(name).eq_ignore_ascii_case("style")) {
        return Some(Language::Css); // Also with the type of another language, because all that people write there look like CSS.
    }
    let value_of = |wanted: &str| {
        let is_wanted = |part: &Node| part.child(0).is_some_and(|name| text_of(name).eq_ignore_ascii_case(wanted));
        let attribute = tag.children(&mut tag.walk()).find(|part| part.kind() == "attribute" && is_wanted(part))?;
        let value = attribute.child(2).map_or("", text_of);
        Some(value.trim_matches(['"', '\'']).trim().to_ascii_lowercase())
    };
    match value_of("type").unwrap_or_default().as_str() {
        script if JAVASCRIPT.contains(&script) => {
            let named = value_of("lang").and_then(|name| Language::named(&name));
            Some(named.filter(|language| language.is_javascript()).unwrap_or(Language::JavaScript))
        }
        "text/babel" | "text/jsx" => Some(Language::JavaScript),
        "text/typescript" | "application/typescript" | "application/x-typescript" => Some(Language::TypeScript),
        "text/tsx" => Some(Language::Tsx),
        // The language of shaders is made after C.
        "x-shader/x-vertex" | "x-shader/x-fragment" => Some(Language::C),
        "importmap" | "speculationrules" | "application/json" | "text/json" => Some(Language::Json),
        other => other.ends_with("+json").then_some(Language::Json),
    }
}

/// The language that a block of Markdown names behind its opening signs. `None` in a quote too, whose signs stand between the lines of the code.
fn language_of_block(code: Node, text: &str) -> Option<Language> {
    let is_sign = |part: Node| part.kind() == "block_continuation" && text[part.byte_range()].contains('>');
    if code.children(&mut code.walk()).any(is_sign) {
        return None;
    }
    let mut before = iter::successors(code.prev_sibling(), |part| part.prev_sibling());
    let name = before.find(|part| part.kind() == "info_string")?.named_child(0)?;
    Language::named(&text[name.byte_range()])
}
