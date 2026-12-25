//! The fonts that are part of the program.
//!
//! Code is shown in Geist Mono by Vercel, so it looks the same on every system. The file comes unchanged from
//! <https://github.com/vercel/geist-font>. Characters that it lacks, such as most of Greek, come from a font of the system.
//!
//! On Linux, emoji and signs such as `⚠` do not. There GPUI takes them from the system's font for coloured emoji, and on some systems, such
//! as Fedora, it cannot draw that one and leaves a gap. So they come from `signs.ttf`, a copy of Noto Emoji, in one colour. `signs.py` makes it.
//!
//! Their licence and copyright are in `fonts/OFL.txt`.

use gpui::{App, Font, FontFallbacks, FontFeatures, font};
use std::sync::Arc;

/// Makes the fonts known to the text system. Call this once, when the program starts.
pub fn load_fonts(cx: &App) {
    let files = [
        include_bytes!("../fonts/GeistMono-Regular.ttf").as_slice(),
        #[cfg(target_os = "linux")]
        include_bytes!("../fonts/signs.ttf"),
    ];
    cx.text_system().add_fonts(files.map(Into::into).into()).expect("the fonts are part of the program");
}

/// The font for everything but code: the one that the system uses for its own windows. GPUI draws tooltips and questions outside of what the
/// window draws, so each of these has to ask for it.
pub(crate) fn window_font() -> Font {
    with_signs(font(".SystemUIFont"))
}

pub(crate) fn code_font() -> Font {
    let mut font = font("Geist Mono");
    // A ligature draws several characters as one sign, and then the caret has no place between them. This font has them under `liga`,
    // which GPUI's own `disable_ligatures` leaves on.
    font.features = FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]));
    with_signs(font)
}

fn with_signs(mut font: Font) -> Font {
    if cfg!(target_os = "linux") {
        font.fallbacks = Some(FontFallbacks::from_fonts(vec!["superedit signs".into()]));
    }
    font
}
