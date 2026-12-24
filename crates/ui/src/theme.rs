//! All colours of the window: a dark theme and a light one.
//!
//! The system says which of the two it wants, also while the program runs. Whatever is drawn asks [`theme`] for its colours each time
//! and keeps none, so a change is seen at once. Colours are written as `0xRRGGBB`.

use crate::highlight::Syntax;
use gpui::{App, Global, WindowAppearance};
use protocol::Severity;

pub(crate) struct Theme {
    /// Behind the document.
    pub background: u32,
    /// Behind everything around the document.
    pub panel: u32,
    /// Between two parts of the window.
    pub border: u32,
    /// Behind what the mouse points at.
    pub hover: u32,
    /// Behind what is chosen, such as a line of the tree or the tab in front.
    pub chosen: u32,
    pub button: u32,
    /// Around the button that the keyboard would press.
    pub accent: u32,
    /// Behind what the user has to know.
    pub notice: u32,
    /// For a problem in the code that is surely one, and for one that may be.
    pub error: u32,
    pub warning: u32,
    pub text: u32,
    /// For what matters less.
    pub faint_text: u32,
    /// Behind the line that has the caret.
    pub caret_line: u32,
    pub line_number: u32,
    pub caret: u32,
    /// Behind selected text.
    pub selection: u32,
    comment: u32,
    function: u32,
    keyword: u32,
    number: u32,
    string: u32,
    types: u32,
}

/// Slate: cool grey with an indigo accent.
const SLATE_DARK: Theme = Theme {
    background: 0x1b1c21,
    panel: 0x16171b,
    border: 0x2a2c34,
    hover: 0x212329,
    chosen: 0x292c3f,
    button: 0x2e313b,
    accent: 0xa3adff,
    notice: 0x3d3520,
    error: 0xff8b8b,
    warning: 0xf2b37e,
    text: 0xe4e5eb,
    faint_text: 0x9da0ae,
    caret_line: 0x212228,
    line_number: 0x8b8e9c,
    caret: 0xffffff,
    selection: 0x2e3354,
    comment: 0x9b9ead,
    function: 0x86c8f4,
    keyword: 0xa3adff,
    number: 0xf2b37e,
    string: 0x8fd3b6,
    types: 0xeeaccb,
};

const SLATE_LIGHT: Theme = Theme {
    background: 0xffffff,
    panel: 0xf7f7f9,
    border: 0xe4e5ea,
    hover: 0xeeeff3,
    chosen: 0xe8eafc,
    button: 0xe4e6ec,
    accent: 0x4a54d4,
    notice: 0xfdf1d0,
    error: 0xc02832,
    warning: 0xa0480a,
    text: 0x1d1e24,
    faint_text: 0x60626e,
    caret_line: 0xf6f7fb,
    line_number: 0x686b77,
    caret: 0x000000,
    selection: 0xdddffa,
    comment: 0x5b5e6a,
    function: 0x0b6496,
    keyword: 0x4a54d4,
    number: 0xa0480a,
    string: 0x11704c,
    types: 0xa3306b,
};

impl Theme {
    pub fn severity(&self, severity: Severity) -> u32 {
        match severity {
            Severity::Error => self.error,
            Severity::Warning => self.warning,
            Severity::Info | Severity::Hint => self.faint_text,
        }
    }

    pub fn code(&self, syntax: Syntax) -> u32 {
        match syntax {
            Syntax::Plain => self.text,
            Syntax::Comment => self.comment,
            Syntax::Function => self.function,
            Syntax::Keyword => self.keyword,
            Syntax::Number => self.number,
            Syntax::String => self.string,
            Syntax::Type => self.types,
        }
    }
}

struct Current(&'static Theme);

impl Global for Current {}

/// The theme to draw with. It is light until the system says something else.
pub(crate) fn theme(cx: &App) -> &'static Theme {
    cx.try_global().map_or(&SLATE_LIGHT, |Current(theme)| theme)
}

/// Draws all windows with the theme that fits what the system wants.
pub fn set_appearance(appearance: WindowAppearance, cx: &mut App) {
    cx.set_global(Current(match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => &SLATE_DARK,
        WindowAppearance::Light | WindowAppearance::VibrantLight => &SLATE_LIGHT,
    }));
    cx.refresh_windows();
}
