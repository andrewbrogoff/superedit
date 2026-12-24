//! The colours of the whole window: one dark theme.
//!
//! A tree-sitter query gives each piece of code a dotted name, such as `function.method`. [`syntax`] turns that name into a colour.

use gpui::{Hsla, rgb, rgba};

/// Behind the document, and behind the tab that belongs to it.
pub(crate) const BACKGROUND: u32 = 0x1e1e1e;
/// Behind everything around the document.
pub(crate) const PANEL: u32 = 0x282828;
/// Between two parts of the window.
pub(crate) const BORDER: u32 = 0x3c3c3c;
/// Behind what the mouse points at.
pub(crate) const HOVER: u32 = 0x353535;
/// Behind the chosen line of the tree.
pub(crate) const CHOSEN: u32 = 0x3a4a5c;
pub(crate) const BUTTON: u32 = 0x454545;
/// Around the button that the keyboard would press.
pub(crate) const FOCUS: u32 = 0x79b8ff;
/// Behind what the user has to know.
pub(crate) const WARNING: u32 = 0x4a3c1e;
pub(crate) const TEXT: u32 = 0xd4d4d4;
/// For what matters less.
pub(crate) const FAINT_TEXT: u32 = 0xa8a8a8;

/// The colour for each name. A name that is not here gets the colour of its first part.
///
/// Some code has two names, one around or on top of the other. A name that is missing here altogether, such as `spell`,
/// leaves the other one's colour alone. Names that must take that colour away are listed with the colour of plain text.
const SYNTAX: &[(&str, u32)] = &[
    ("attribute", 0x9cdcfe),
    ("boolean", 0x79b8ff),
    ("character", 0xe0a080),
    ("comment", 0x8fb879),
    ("constant", 0x79b8ff),
    ("constructor", 0x4ec9b0),
    ("embedded", TEXT),
    ("escape", 0xe3c078),
    ("function", 0xdcdcaa),
    ("keyword", 0xd29bd0),
    ("label", 0xe3c078),
    ("module", 0x4ec9b0),
    ("number", 0xb5cea8),
    ("property", 0x9cdcfe),
    ("string", 0xe0a080),
    ("string.escape", 0xe3c078),
    ("tag", 0x79b8ff),
    ("type", 0x4ec9b0),
    ("variable", TEXT),
    ("variable.builtin", 0x79b8ff),
    ("variable.member", 0x9cdcfe),
];

pub(crate) fn text() -> Hsla {
    rgb(TEXT).into()
}

pub(crate) fn line_number() -> Hsla {
    rgb(0x8c8c8c).into()
}

/// For the line that has the caret.
pub(crate) fn current_line_number() -> Hsla {
    rgb(0xc6c6c6).into()
}

pub(crate) fn caret() -> Hsla {
    rgb(0xffffff).into()
}

pub(crate) fn selection() -> Hsla {
    rgba(0x4a90e044).into()
}

/// Returns the colour for a name from a query, or `None` if the name says nothing about colour.
pub(crate) fn syntax(mut name: &str) -> Option<Hsla> {
    loop {
        if let Some((_, colour)) = SYNTAX.iter().find(|(known, _)| *known == name) {
            return Some(rgb(*colour).into());
        }
        (name, _) = name.rsplit_once('.')?;
    }
}
