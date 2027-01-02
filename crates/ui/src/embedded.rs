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
    let (kind, language_of): (_, fn(Node, &str) -> Option<Language>) = match around {
        Language::Html => ("raw_text", |code, page| language_of_tag(code.prev_sibling()?, page)),
        Language::Markdown => ("code_fence_content", language_of_block),
        _ => return Vec::new(),
    };
    outermost(tree, 0..text.len(), &[kind])
        .into_iter()
        .filter_map(|code| Embedded::read(code.byte_range(), language_of(code, text)?, text, old))
        .take(MOST)
        .collect()
}

/// The language behind the start tag of a script or a style. `None` if it holds neither code nor data that we know, such as a template.
pub(crate) fn language_of_tag(tag: Node, page: &str) -> Option<Language> {
    let text_of = |node: Node| &page[node.byte_range()];
    let value_of = |wanted: &str| {
        let is_wanted = |part: &Node| part.child(0).is_some_and(|name| text_of(name).eq_ignore_ascii_case(wanted));
        let attribute = tag.children(&mut tag.walk()).find(|part| part.kind() == "attribute" && is_wanted(part))?;
        let value = attribute.child(2).map_or("", text_of);
        Some(value.trim_matches(['"', '\'']).trim().to_ascii_lowercase())
    };
    let value = value_of("type").unwrap_or_default();
    let kind = ["text/", "application/"].iter().find_map(|start| value.strip_prefix(start)).unwrap_or(&value);
    if tag.named_child(0).is_some_and(|name| text_of(name).eq_ignore_ascii_case("style")) {
        return ["", "css"].contains(&kind).then_some(Language::Css);
    }
    match kind.strip_prefix("x-").unwrap_or(kind) {
        "" | "module" | "javascript" | "ecmascript" | "jscript" | "babel" | "jsx" => {
            let named = value_of("lang").and_then(|name| Language::named(&name));
            Some(named.filter(|language| language.is_javascript()).unwrap_or(Language::JavaScript))
        }
        "typescript" => Some(Language::TypeScript),
        "importmap" | "speculationrules" => Some(Language::Json),
        other => other.ends_with("json").then_some(Language::Json),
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
