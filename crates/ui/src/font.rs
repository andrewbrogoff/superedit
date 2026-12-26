//! The fonts that are part of the program.
//!
//! Code is shown in Geist Mono by Vercel, so it looks the same on every system. Its bold face is for the terminal, which comes next. Both
//! files are unchanged from the tag <https://github.com/vercel/geist-font/tree/v1.10.0>; the archive of that release has others. Characters
//! that they lack, such as most of Greek, come from a font of the system.
//!
//! On Linux, emoji and signs such as `⚠` do not. There GPUI takes them from the system's font for coloured emoji, and on some systems, such
//! as Fedora, it cannot draw that one and leaves a gap. So they come from `signs.ttf`, a copy of Noto Emoji, in one colour. `signs.py` makes it.
//! It lacks the newest emoji, so [`is_blank`] finds the gaps that are left.
//!
//! Their licence and copyright are in `fonts/OFL.txt`.

use gpui::{
    App, Font, FontFallbacks, FontFeatures, FontId, Global, GlyphId, HighlightStyle, Pixels, PlatformTextSystem,
    RenderGlyphParams, ShapedGlyph, StyledText, Window, font,
};
use std::{cell::RefCell, collections::HashMap, sync::Arc};

/// The font for emoji and signs, where the system's own will not do.
pub(crate) const SIGNS: Option<&str> = if cfg!(target_os = "linux") { Some("superedit signs") } else { None };

/// Knows which emoji cannot be drawn.
struct Drawable {
    fonts: Arc<dyn PlatformTextSystem>,
    /// Asking takes as long as drawing, so each is asked for once.
    is_blank: RefCell<HashMap<(FontId, GlyphId), bool>>,
}

impl Global for Drawable {}

/// Makes the fonts known to the text system. Call this once, when the program starts, with the `fonts` that GPUI was started with.
pub fn load_fonts(fonts: Arc<dyn PlatformTextSystem>, cx: &mut App) {
    let files = [
        include_bytes!("../fonts/GeistMono-Regular.ttf").as_slice(),
        include_bytes!("../fonts/GeistMono-Bold.ttf"),
        #[cfg(target_os = "linux")]
        include_bytes!("../fonts/signs.ttf"),
    ];
    cx.text_system().add_fonts(files.map(Into::into).into()).expect("the fonts are part of the program");
    cx.set_global(Drawable { fonts, is_blank: RefCell::default() });
}

/// Whether GPUI leaves a gap for a sign, because the font for emoji has it in a format that GPUI cannot draw.
///
/// If no font has a sign, GPUI shows a box from the font for code.
pub(crate) fn is_blank(font_id: FontId, sign: &ShapedGlyph, font_size: Pixels, window: &Window, cx: &App) -> bool {
    let Some(drawable) = sign.is_emoji.then(|| cx.try_global::<Drawable>()).flatten() else { return false };
    *drawable.is_blank.borrow_mut().entry((font_id, sign.id)).or_insert_with(|| {
        // GPUI asks for the same when it paints an emoji.
        let sign = RenderGlyphParams {
            font_id,
            glyph_id: sign.id,
            font_size,
            subpixel_variant: Default::default(),
            scale_factor: window.scale_factor(),
            is_emoji: true,
            subpixel_rendering: false,
            dilation: 0,
        };
        drawable.fonts.glyph_raster_bounds(&sign).ok().is_none_or(|bounds| bounds.is_empty())
    })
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

/// The name of a file or folder, to be shown outside of the text of an editor.
///
/// GPUI looks for a font that has the first character of a sign, and every font has digits. So keycaps ask for the font for signs.
pub(crate) fn with_keycaps(text: String) -> StyledText {
    let keycap = |(start, _)| Some(start..text.len() - after_keycap(&text[start..])?.len());
    let keycaps: Vec<_> = text.char_indices().filter_map(keycap).collect();
    let fonts: Vec<_> =
        SIGNS.iter().flat_map(|&signs| keycaps.iter().map(move |range| (range.clone(), signs.into()))).collect();
    // A font is only taken for a whole stretch of text that looks the same, so each keycap is made one.
    let stretches = keycaps.into_iter().map(|range| (range, HighlightStyle::default()));
    StyledText::new(text).with_highlights(stretches).with_font_family_overrides(fonts)
}

/// What follows if a text starts with a keycap, such as `1\u{fe0f}\u{20e3}`.
pub(crate) fn after_keycap(text: &str) -> Option<&str> {
    let marks = text.strip_prefix(|key| "0123456789#*".contains(key))?;
    marks.strip_prefix('\u{fe0f}').unwrap_or(marks).strip_prefix('\u{20e3}')
}
