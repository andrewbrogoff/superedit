//! All colours of the window: three themes, each dark and light.
//!
//! The user chooses one, and whether it is dark, light, or what the system wants. Whatever is drawn asks [`theme`] for its colours each
//! time and keeps none, so a change is seen at once. Colours are written as `0xRRGGBB`.
//!
//! [`cell_colours`] is for the terminal: a program there asks for colours by their number and does not know the theme.

use crate::highlight::Syntax;
use crate::terminal::Colours;
use gpui::{App, Global, Rgba, WindowAppearance, rgb};
use protocol::Severity;
use serde::{Deserialize, Serialize};
use std::array::from_fn;

/// How the tab in front differs from the others.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum TabInFront {
    /// It has a rounded shape behind it.
    #[default]
    Rounded,
    /// It has a thin line under it and a bold title. The line must be enough: on Linux, GPUI 0.3.0 shows bold only if the font
    /// `IBM Plex Sans` is installed.
    Underlined,
    /// It has the colour of the document and touches it.
    Joined,
}

pub(crate) struct Theme {
    pub tab_in_front: TabInFront,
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
    /// For what is new, changed or gone since the last commit.
    pub added: u32,
    pub modified: u32,
    pub removed: u32,
    /// Behind a new line and behind one that is gone, and there behind the words that differ.
    pub added_line: u32,
    pub added_word: u32,
    pub removed_line: u32,
    pub removed_word: u32,
    pub text: u32,
    /// For what matters less.
    pub faint_text: u32,
    /// Behind the line that has the caret.
    pub caret_line: u32,
    /// Behind the line at which the debugged program is paused.
    pub paused_line: u32,
    pub line_number: u32,
    pub caret: u32,
    /// Behind selected text.
    pub selection: u32,
    /// Behind each place with the text that the user looks for.
    pub found: u32,
    comment: u32,
    function: u32,
    keyword: u32,
    number: u32,
    string: u32,
    types: u32,
    /// Only in the terminal. Its other colours are among those above.
    cyan: u32,
    magenta: u32,
}

/// Slate: cool grey with an indigo accent.
const SLATE_DARK: Theme = Theme {
    tab_in_front: TabInFront::Rounded,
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
    added: 0x7ccf98,
    modified: 0x86b0f7,
    removed: 0xf58a93,
    added_line: 0x232a2b,
    added_word: 0x2a3833,
    removed_line: 0x2c252a,
    removed_word: 0x433036,
    text: 0xe4e5eb,
    faint_text: 0x9da0ae,
    caret_line: 0x212228,
    paused_line: 0x363318,
    line_number: 0x8b8e9c,
    caret: 0xffffff,
    selection: 0x2e3354,
    found: 0x47321f,
    comment: 0x9b9ead,
    function: 0x86c8f4,
    keyword: 0xa3adff,
    number: 0xf2b37e,
    string: 0x8fd3b6,
    types: 0xeeaccb,
    cyan: 0x64d0d2,
    magenta: 0xeeaccb,
};

const SLATE_LIGHT: Theme = Theme {
    tab_in_front: TabInFront::Rounded,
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
    added: 0x1c7440,
    modified: 0x2f62c4,
    removed: 0xb92f45,
    added_line: 0xedf4f0,
    added_word: 0xd4e5db,
    removed_line: 0xf9eef0,
    removed_word: 0xf3dbde,
    text: 0x1d1e24,
    faint_text: 0x60626e,
    caret_line: 0xf6f7fb,
    paused_line: 0xfbe9a8,
    line_number: 0x686b77,
    caret: 0x000000,
    selection: 0xdddffa,
    found: 0xffe0bd,
    comment: 0x5b5e6a,
    function: 0x0b6496,
    keyword: 0x4a54d4,
    number: 0xa0480a,
    string: 0x11704c,
    types: 0xa3306b,
    cyan: 0x006970,
    magenta: 0xa3306b,
};

/// Paper: black, white and thin lines. Only code has colours, and quiet ones.
const PAPER_DARK: Theme = Theme {
    tab_in_front: TabInFront::Underlined,
    background: 0x151515,
    panel: 0x151515,
    border: 0x2b2b2b,
    hover: 0x222222,
    chosen: 0x262626,
    button: 0x303030,
    accent: 0xededed,
    notice: 0x3b3421,
    error: 0xf08a80,
    warning: 0xdca78f,
    added: 0x9cc78c,
    modified: 0x93b4de,
    removed: 0xe69289,
    added_line: 0x20231f,
    added_word: 0x2d342a,
    removed_line: 0x261f1e,
    removed_word: 0x3f2e2c,
    text: 0xededed,
    faint_text: 0x9c9c9c,
    caret_line: 0x1c1c1c,
    paused_line: 0x36311d,
    line_number: 0x8a8a8a,
    caret: 0xffffff,
    selection: 0x323232,
    found: 0x432e1f,
    comment: 0x9a9a9a,
    function: 0xffffff,
    keyword: 0x9fbbe0,
    number: 0xdca78f,
    string: 0xa9c99b,
    types: 0xd9c99f,
    cyan: 0x93c9c7,
    magenta: 0xd9aed2,
};

const PAPER_LIGHT: Theme = Theme {
    tab_in_front: TabInFront::Underlined,
    background: 0xffffff,
    panel: 0xffffff,
    border: 0xe5e5e5,
    hover: 0xf4f4f4,
    chosen: 0xefefef,
    button: 0xe8e8e8,
    accent: 0x171717,
    notice: 0xfdf3d6,
    error: 0xc03028,
    warning: 0x98452a,
    added: 0x3b6b2b,
    modified: 0x2f5c99,
    removed: 0xb0382f,
    added_line: 0xeff3ee,
    added_word: 0xd2ddce,
    removed_line: 0xf9efee,
    removed_word: 0xeed4d2,
    text: 0x171717,
    faint_text: 0x636363,
    caret_line: 0xf7f7f7,
    paused_line: 0xfbe9a8,
    line_number: 0x6b6b6b,
    caret: 0x000000,
    selection: 0xdcdcdc,
    found: 0xfadcbc,
    comment: 0x5f5f5f,
    function: 0x000000,
    keyword: 0x355c91,
    number: 0x98452a,
    string: 0x44682f,
    types: 0x77590f,
    cyan: 0x226568,
    magenta: 0x8a3a80,
};

/// Dusk: blue with a coral accent.
const DUSK_DARK: Theme = Theme {
    tab_in_front: TabInFront::Joined,
    background: 0x1c2231,
    panel: 0x141925,
    border: 0x2a3346,
    hover: 0x1d2434,
    chosen: 0x283149,
    button: 0x2b3550,
    accent: 0xffa488,
    notice: 0x43372a,
    error: 0xff8f8f,
    warning: 0xffcf8a,
    added: 0x83d8a8,
    modified: 0x82bdf5,
    removed: 0xff9a9a,
    added_line: 0x24313b,
    added_word: 0x2b3d43,
    removed_line: 0x2e2c39,
    removed_word: 0x443743,
    text: 0xdee4f1,
    faint_text: 0x97a3bb,
    caret_line: 0x222a3b,
    paused_line: 0x3a3725,
    line_number: 0x8c99b3,
    caret: 0xffffff,
    selection: 0x2e3a54,
    found: 0x463634,
    comment: 0x99a6bc,
    function: 0x90ccff,
    keyword: 0xff9fb3,
    number: 0xffcf8a,
    string: 0x90dfc8,
    types: 0xc9b8ff,
    cyan: 0x74d9e5,
    magenta: 0xc9b8ff,
};

const DUSK_LIGHT: Theme = Theme {
    tab_in_front: TabInFront::Joined,
    background: 0xffffff,
    panel: 0xedf0f6,
    border: 0xd5dbe7,
    hover: 0xe3e8f2,
    chosen: 0xdce3f1,
    button: 0xd8dfec,
    accent: 0xaa3517,
    notice: 0xfdeed3,
    error: 0xb82727,
    warning: 0x965000,
    added: 0x0b6b41,
    modified: 0x1f5fb4,
    removed: 0xad2b38,
    added_line: 0xebf3f0,
    added_word: 0xd1e3db,
    removed_line: 0xf8eeef,
    removed_word: 0xf1dadc,
    text: 0x1a2233,
    faint_text: 0x55607a,
    caret_line: 0xf5f7fb,
    paused_line: 0xfde7a4,
    line_number: 0x5f6a82,
    caret: 0x000000,
    selection: 0xd7dff3,
    found: 0xffdfc6,
    comment: 0x545e77,
    function: 0x1a5dac,
    keyword: 0xb0255a,
    number: 0x965000,
    string: 0x0a6c58,
    types: 0x6540b4,
    cyan: 0x036375,
    magenta: 0x6540b4,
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

    /// One of the 256 colours that programs in a terminal know by number. From 16 on, all terminals have the same.
    fn numbered(&self, number: u8) -> u32 {
        let first = [
            mix(self.faint_text, self.caret, 4), // where others have black, which cannot be read on a dark background
            self.error,
            self.added,
            self.warning,
            self.modified,
            self.magenta,
            self.cyan,
            self.text,
        ];
        let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
        match number {
            0..8 => first[usize::from(number)],
            8 => self.faint_text, // for what matters less, such as what a shell suggests
            9..16 => mix(first[usize::from(number) - 8], self.caret, 4),
            16..232 => {
                let place = number - 16;
                u32::from_be_bytes([0, level(place / 36), level(place / 6 % 6), level(place % 6)])
            }
            232.. => (8 + 10 * u32::from(number - 232)) * 0x01_01_01,
        }
    }
}

/// A colour that a program in the terminal asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellColour {
    /// It asks for none.
    Default,
    /// One of 256. The theme has its own for the first 16.
    Numbered(u8),
    /// Exactly this one, as `0xRRGGBB`.
    Exact(u32),
}

/// The colours to draw a character of the terminal with, and what is behind it. Bold letters have the same as others.
///
/// A program that asks for one of the first 16 does not know how it looks here. If the letters would be hard to read on the other colour,
/// they get another one. If a program says exactly what it wants, it gets that, and so does a shape such as `█`: it is not read, and must
/// have the same colour as the background of its neighbour.
pub fn cell_colours(
    letters: CellColour,
    behind: CellColour,
    dim: bool,
    reverse: bool,
    is_shape: bool,
    cx: &App,
) -> (u32, u32) {
    let theme = theme(cx);
    let colour = |wanted, default| match wanted {
        CellColour::Default => default,
        CellColour::Numbered(number) => theme.numbered(number),
        CellColour::Exact(colour) => colour,
    };
    let is_exact = |wanted| matches!(wanted, CellColour::Numbered(16..) | CellColour::Exact(_));
    // On its own background, the theme lets a program have its way. Reversed, that background becomes the letters.
    let is_ours = !is_shape
        && (!is_exact(letters)
            || matches!(behind, CellColour::Numbered(..16))
            || reverse && behind == CellColour::Default);

    // On black, programs want to show all their colours. On the grey that letters in black get, none of them could be read.
    let area = |wanted, default| if wanted == CellColour::Numbered(0) { theme.panel } else { colour(wanted, default) };
    let mut behind = area(behind, theme.background);
    let mut letters = if is_shape { area(letters, theme.text) } else { colour(letters, theme.text) };
    if reverse {
        (letters, behind) = (behind, letters);
    }
    let is_readable = |letters| contrast(letters, behind) >= READABLE;
    if is_ours && !is_readable(letters) {
        let (one, other) = (theme.background, theme.caret);
        letters = if contrast(one, behind) >= contrast(other, behind) { one } else { other };
    }
    if dim {
        let mut fainter = (0..=5).rev().map(|sixteenths| mix(letters, behind, sixteenths));
        letters = fainter.find(|&letters| !is_ours || is_readable(letters)).unwrap_or(letters);
    }
    (letters, behind)
}

/// All colours that programs in the terminal can ask for.
pub fn terminal_colours(cx: &App) -> Colours {
    let theme = theme(cx);
    from_fn(|number| match number {
        0..256 => theme.numbered(number as u8),
        256 => theme.text,
        257 => theme.background,
        _ => theme.caret,
    })
}

/// The least contrast that the accessibility guidelines (WCAG 2, level AA) ask for.
const READABLE: f32 = 4.5;

/// How well one colour can be read on another, as those guidelines compute it.
fn contrast(one: u32, other: u32) -> f32 {
    let brightness = |colour| {
        let linear = |part: f32| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) };
        let Rgba { r, g, b, .. } = rgb(colour);
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b) + 0.05
    };
    let (one, other) = (brightness(one), brightness(other));
    one.max(other) / one.min(other)
}

/// The colour that is so many sixteenths of the way from one to another.
fn mix(from: u32, to: u32, sixteenths: u32) -> u32 {
    let (from, to) = (from.to_be_bytes(), to.to_be_bytes());
    u32::from_be_bytes(from_fn(|part| {
        let [from, to] = [from[part], to[part]].map(u32::from);
        ((from * (16 - sixteenths) + to * sixteenths + 8) / 16) as u8
    }))
}

/// The themes to choose from. The user reads these names, and those of [`Mode`], on the buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ThemeName {
    /// Cool grey with an indigo accent.
    #[default]
    Slate,
    /// Black, white and thin lines.
    Paper,
    /// Blue with a coral accent.
    Dusk,
}

/// Whether a theme is dark or light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    /// As the system wants it, also when it changes its mind.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

/// What the user chose. A small file in the state folder keeps it, such as `{"theme":"Paper","mode":"Dark"}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    /// Its colours and the shape of its tabs.
    pub theme: ThemeName,
    /// Dark or light.
    pub mode: Mode,
}

impl Choice {
    pub(crate) fn with_next_theme(self) -> Self {
        let theme = match self.theme {
            ThemeName::Slate => ThemeName::Paper,
            ThemeName::Paper => ThemeName::Dusk,
            ThemeName::Dusk => ThemeName::Slate,
        };
        Self { theme, ..self }
    }

    pub(crate) fn with_next_mode(self) -> Self {
        let mode = match self.mode {
            Mode::System => Mode::Light,
            Mode::Light => Mode::Dark,
            Mode::Dark => Mode::System,
        };
        Self { mode, ..self }
    }
}

/// The name of that file.
pub(crate) const FILE: &str = "theme.json";

#[derive(Clone, Copy, Default)]
pub(crate) struct Current {
    choice: Choice,
    system_is_dark: bool,
}

impl Global for Current {}

fn current(cx: &App) -> Current {
    cx.try_global().copied().unwrap_or_default()
}

pub(crate) fn choice(cx: &App) -> Choice {
    current(cx).choice
}

/// The theme to draw with.
pub(crate) fn theme(cx: &App) -> &'static Theme {
    let Current { choice, system_is_dark } = current(cx);
    let is_dark = match choice.mode {
        Mode::System => system_is_dark,
        Mode::Light => false,
        Mode::Dark => true,
    };
    match (choice.theme, is_dark) {
        (ThemeName::Slate, true) => &SLATE_DARK,
        (ThemeName::Slate, false) => &SLATE_LIGHT,
        (ThemeName::Paper, true) => &PAPER_DARK,
        (ThemeName::Paper, false) => &PAPER_LIGHT,
        (ThemeName::Dusk, true) => &DUSK_DARK,
        (ThemeName::Dusk, false) => &DUSK_LIGHT,
    }
}

/// Draws all windows as the user wants them.
pub fn choose(choice: Choice, cx: &mut App) {
    cx.default_global::<Current>().choice = choice;
    // This is for the title bar on a Mac. Other systems have nothing like it. While it is set, a Mac window reports this instead of what
    // the system wants. `None` makes it report the system again.
    cx.set_window_appearance(match choice.mode {
        Mode::System => None,
        Mode::Light => Some(WindowAppearance::Light),
        Mode::Dark => Some(WindowAppearance::Dark),
    });
    cx.refresh_windows();
}

/// Takes note of what the system wants. It is light until the system says something else.
pub fn set_appearance(appearance: WindowAppearance, cx: &mut App) {
    cx.default_global::<Current>().system_is_dark =
        matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark);
    cx.refresh_windows();
}
