//! The font for code: Geist Mono by Vercel, which is part of the program. So code looks the same on every system.
//!
//! The file comes unchanged from <https://github.com/vercel/geist-font>. Its licence is beside it, in `fonts/OFL.txt`. Characters that it
//! lacks, such as most of Greek, come from a font of the system.

use gpui::{App, Font, FontFeatures, font};
use std::sync::Arc;

/// Makes the font known to the text system. Call this once, when the program starts.
pub fn load_font(cx: &App) {
    let file = include_bytes!("../fonts/GeistMono-Regular.ttf");
    cx.text_system().add_fonts(vec![file.into()]).expect("the font is part of the program");
}

pub(crate) fn code_font() -> Font {
    let mut font = font("Geist Mono");
    // A ligature draws several characters as one sign, and then the caret has no place between them. This font has them under `liga`,
    // which GPUI's own `disable_ligatures` leaves on.
    font.features = FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]));
    font
}
