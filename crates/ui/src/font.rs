//! The fonts that are part of the program.
//!
//! Code is shown in Geist Mono by Vercel, so it looks the same on every system. Its bold face is for the terminal, which comes next. Both
//! files come unchanged from version 1.10.0 of <https://github.com/vercel/geist-font>. Characters that they lack, such as most of Greek,
//! come from a font of the system.
//!
//! On Linux, emoji and signs such as `⚠` do not. There GPUI takes them from the system's font for coloured emoji, and on some systems, such
//! as Fedora, it cannot draw that one and leaves a gap. So they come from `signs.ttf`, a copy of Noto Emoji, in one colour. `signs.py` makes it.
//!
//! Their licence and copyright are in `fonts/OFL.txt`.

use gpui::{App, Font, FontFallbacks, FontFeatures, font};
use std::sync::Arc;

/// The font for emoji and signs, where the system's own will not do.
pub(crate) const SIGNS: Option<&str> = if cfg!(target_os = "linux") { Some("superedit signs") } else { None };

/// Makes the fonts known to the text system. Call this once, when the program starts.
pub fn load_fonts(cx: &App) {
    let files = [
        include_bytes!("../fonts/GeistMono-Regular.ttf").as_slice(),
        include_bytes!("../fonts/GeistMono-Bold.ttf"),
        #[cfg(target_os = "linux")]
        include_bytes!("../fonts/signs.ttf"),
    ];
    cx.text_system().add_fonts(files.map(Into::into).into()).expect("the fonts are part of the program");
}

/// The font for everything but code: the one that GPUI takes for windows. It draws tooltips and questions outside of what the window
/// draws, so each of these has to ask for it.
pub(crate) fn window_font(cx: &App) -> Font {
    // If GPUI cannot find a font, it takes another one and forgets the signs. So this asks which one it takes.
    let (fonts, wanted) = (cx.text_system(), font(".SystemUIFont"));
    let found = fonts.get_font_for_id(fonts.resolve_font(&wanted)).unwrap_or(wanted);
    with_signs(font(found.family))
}

/// The font for code and the terminal. Add [`Font::bold`] for bold letters, which are just as wide.
pub fn code_font() -> Font {
    let mut font = font("Geist Mono");
    // A ligature draws several characters as one sign, and then the caret has no place between them. This font has them under `liga`,
    // which GPUI's own `disable_ligatures` leaves on.
    font.features = FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]));
    with_signs(font)
}

fn with_signs(mut font: Font) -> Font {
    font.fallbacks = SIGNS.map(|name| FontFallbacks::from_fonts(vec![name.into()]));
    font
}
