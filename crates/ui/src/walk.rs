//! Tells which places of a document are code, and which are in a string, a comment or other text.
//!
//! `typing.rs` asks this for every bracket near the caret. The answer is on the way from the top of the tree down to the place. In nested
//! code that is long, but from one bracket to the next it is short. So a [`Walk`] goes on from where it was.

use crate::highlight::Highlighter;
use std::ops::Range;
use tree_sitter::{Node, Tree, TreeCursor};

/// A way through the code of a document, from one place to the next.
pub(crate) struct Walk<'tree> {
    known: &'tree Highlighter,
    now: Option<(&'tree Tree, TreeCursor<'tree>)>,
    /// For each node from the top down to the current one, the text that it is or is in.
    texts: Vec<Option<Node<'tree>>>,
}

impl<'tree> Walk<'tree> {
    pub fn new(known: &'tree Highlighter) -> Self {
        Self { known, now: None, texts: Vec::new() }
    }

    /// Whether a byte is neither in a string nor in a comment.
    pub fn is_code(&mut self, at: usize) -> bool {
        self.text_around(at..at).is_none()
    }

    /// The string, comment or other text for people that all of `part` is in, unless code is embedded in it there.
    pub fn text_around(&mut self, part: Range<usize>) -> Option<Node<'tree>> {
        self.go(part);
        *self.texts.last()?
    }

    /// The same, but with the code that is embedded in it, and that is in embedded code itself.
    pub fn outer_text_around(&mut self, part: Range<usize>) -> Option<Node<'tree>> {
        self.go(part);
        *self.texts.iter().find(|text| text.is_some())?
    }

    /// The smallest part of the code that a byte is in.
    pub fn leaf(&mut self, at: usize) -> Option<Node<'tree>> {
        self.go(at..at);
        Some(self.now.as_ref()?.1.node())
    }

    /// Goes to the smallest node that all of `part` is in.
    fn go(&mut self, part: Range<usize>) {
        let Some(tree) = self.known.tree_at(part.start) else {
            (self.now, self.texts) = (None, Vec::new());
            return;
        };
        if self.now.as_ref().is_none_or(|(before, _)| !std::ptr::eq(*before, tree)) {
            let cursor = tree.walk();
            self.texts = vec![text_of(cursor.node(), None)];
            self.now = Some((tree, cursor));
        }
        let Some((_, cursor)) = &mut self.now else { return };
        let holds = |node: Node| node.start_byte() <= part.start && part.end.max(part.start + 1) <= node.end_byte();
        while !holds(cursor.node()) && cursor.goto_parent() {
            self.texts.pop();
        }
        while cursor.goto_first_child_for_byte(part.start).is_some() {
            if !holds(cursor.node()) {
                cursor.goto_parent();
                break;
            }
            self.texts.push(text_of(cursor.node(), self.texts.last().copied().flatten()));
        }
    }
}

/// The text that a node is, or else the one around it, unless the node is code in there.
fn text_of<'tree>(node: Node<'tree>, around: Option<Node<'tree>>) -> Option<Node<'tree>> {
    let kind = node.kind();
    let has = |kinds: &[&str]| kinds.iter().any(|part| kind.contains(part));
    if ["string_start", "string_end", "concatenated_string"].contains(&kind) {
        around // Only quotes, or several strings with blanks between them.
    } else if has(&["string", "comment", "char", "regex", "attribute_value", "template_literal"])
        || ["text", "jsx_text", "jsx_element", "preproc_arg", "heredoc_redirect", "heredoc_start", "quoted_key"]
            .contains(&kind)
    {
        // One without an end consists of a loose quote and what follows it.
        let mut parts = node.walk();
        let is_whole = !parts.goto_last_child() || !parts.node().is_missing();
        if is_whole { Some(node) } else { around }
    } else if has(&["interpolation", "substitution", "template_type", "jsx_"]) {
        None
    } else {
        around
    }
}
