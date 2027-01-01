//! Reads back from a window what was painted: each character, and what is behind it.
//!
//! GPUI hands its painting to a renderer, which normally turns it into pixels. This one writes down what it was asked to paint.

use gpui::{
    AnyWindowHandle, AtlasKey, AtlasTextureId, AtlasTile, Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun,
    FontWeight, GlyphId, HeadlessAppContext, Hsla, LineLayout, NoopTextSystem, PathCurve, Pixels, PlatformAtlas,
    PlatformHeadlessRenderer, PlatformTextSystem, Point, Quad, RenderGlyphParams, Result, Rgba, ScaledPixels, Scene,
    ShapedGlyph, ShapedRun, Size, TextRenderingMode, TextStyle, TileId, point, px, rgba,
};
#[cfg(target_os = "linux")]
use gpui::{App, Window};
use image::RgbaImage;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{borrow::Cow, cell::RefCell, rc::Rc, sync::Arc};
use ui::{Choice, Mode, ThemeName};

/// The test window has this many real pixels for each of ours.
const SCALE: f32 = 2.0;

/// Stands for an icon in a list of characters.
pub const ICON: char = '\u{fffc}';

/// One character on the screen, or an [`ICON`].
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub character: char,
    /// Its upper left corner, or the middle of an icon.
    pub place: Point<Pixels>,
    /// `None` for an emoji, which has its own colours.
    pub colour: Option<Hsla>,
    /// The colour of everything below it.
    pub behind: Rgba,
    pub is_bold: bool,
    /// Whether it is in the font of the code.
    #[allow(dead_code, reason = "only the tests of the workspace need it")]
    pub is_code: bool,
}

/// These mark the number of a glyph. The numbers themselves are below them.
const BOLD: u32 = 1 << 24;
const CODE: u32 = 1 << 25;

/// A program whose windows can be asked for a [`Picture`].
pub struct Studio {
    pub cx: HeadlessAppContext,
    picture: Rc<RefCell<Picture>>,
}

/// What a window shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub glyphs: Vec<Glyph>,
    /// The colours of each box and of its border, from the lowest to the highest. An invisible one is left out.
    pub boxes: Vec<Hsla>,
    /// Where each filled box can be seen, and its colour. A frame is four of them.
    #[allow(dead_code, reason = "only the tests of the workspace need it")]
    pub places: Vec<(Bounds<Pixels>, Hsla)>,
    /// Where the lines around each icon begin and end.
    #[allow(dead_code, reason = "only the tests of the workspace need it")]
    pub corners: Vec<Point<Pixels>>,
}

impl Studio {
    pub fn new() -> Self {
        Self::with_fonts(Arc::new(Letters(None)))
    }

    /// How often the editor asks the font to measure a matching piece of text.
    #[allow(dead_code, reason = "only the editor tests count measurements")]
    pub fn counting(wanted: fn(&str) -> bool) -> (Self, impl Fn() -> usize) {
        let counter = Arc::new(Measurements { wanted, count: AtomicUsize::new(0) });
        let fonts = Arc::new(Letters(Some(counter.clone())));
        (Self::with_fonts(fonts), move || counter.count.load(Ordering::Relaxed))
    }

    /// With the fonts that a user sees. Then the character of a glyph is only its number in its font.
    #[cfg(target_os = "linux")]
    pub fn with_real_fonts() -> Self {
        Self::with_fonts(REAL_FONTS.with(Arc::clone))
    }

    /// The glyph of an emoji or a sign in our own font for them.
    #[cfg(target_os = "linux")]
    pub fn sign(&mut self, text: &str, window: AnyWindowHandle) -> char {
        let mut run = TextStyle::default().to_run(text.len());
        run.font = gpui::font("superedit signs");
        let shape = |_, window: &mut Window, _: &mut App| {
            assert!(window.text_system().all_font_names().contains(&run.font.family.to_string()));
            window.text_system().shape_line(text.to_owned().into(), px(13.0), &[run], None)
        };
        let line = self.cx.update_window(window, shape).unwrap();
        char::from_u32(line.runs[0].glyphs[0].id.0).unwrap()
    }

    fn with_fonts(fonts: Arc<dyn PlatformTextSystem>) -> Self {
        let picture = Rc::new(RefCell::new(Picture::default()));
        let recorder = picture.clone();
        let mut cx = HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), move || {
            Ok(Some(Box::new(Recorder(recorder.clone()))))
        });
        cx.update(|cx| ui::load_fonts(fonts, cx));
        Self { cx, picture }
    }

    /// Draws a window, and returns what was painted.
    pub fn take_picture(&mut self, window: AnyWindowHandle) -> Picture {
        self.cx.run_until_parked();
        self.cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        self.cx.capture_screenshot(window).unwrap();
        self.picture.take()
    }
}

/// Each theme, dark and light.
pub fn all_themes() -> impl Iterator<Item = Choice> {
    let themes = [ThemeName::Slate, ThemeName::Paper, ThemeName::Dusk];
    themes.into_iter().flat_map(|theme| [Mode::Dark, Mode::Light].map(|mode| Choice { theme, mode }))
}

/// How well one colour can be read on another, as the accessibility guidelines compute it (WCAG 2). Level AA asks for 4.5.
pub fn contrast(one: impl Into<Rgba>, other: impl Into<Rgba>) -> f32 {
    let brightness = |Rgba { r, g, b, .. }| {
        let linear = |part: f32| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    };
    let (one, other) = (brightness(one.into()), brightness(other.into()));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

fn in_our_pixels(place: Point<ScaledPixels>) -> Point<Pixels> {
    point(px(place.x.as_f32() / SCALE), px(place.y.as_f32() / SCALE))
}

/// Whether the part of a box that is not cut off is at this place.
fn covers(quad: &Quad, place: Point<ScaledPixels>) -> bool {
    quad.bounds.intersect(&quad.content_mask.bounds).contains(&place)
}

#[cfg(target_os = "linux")]
thread_local! {
    pub static REAL_FONTS: Arc<dyn PlatformTextSystem> = gpui_platform::current_platform(true).text_system();
}

struct Recorder(Rc<RefCell<Picture>>);

impl PlatformHeadlessRenderer for Recorder {
    fn render_scene_to_image(&mut self, scene: &Scene, _: Size<DevicePixels>) -> Result<RgbaImage> {
        let mut glyphs = Vec::new();
        let mut write_down = |tile: &AtlasTile, bounds: &Bounds<ScaledPixels>, order, colour| {
            let below = scene.quads.iter().filter(|quad| quad.order <= order && covers(quad, bounds.center()));
            glyphs.push(Glyph {
                character: char::from_u32(tile.tile_id.0 % BOLD).unwrap(),
                is_bold: tile.tile_id.0 & BOLD > 0,
                is_code: tile.tile_id.0 & CODE > 0,
                place: in_our_pixels(bounds.origin),
                colour,
                behind: below.fold(rgba(0), |behind, quad| {
                    let box_colour = Rgba::from(quad.background.as_solid().unwrap());
                    if behind.a == 0.0 { box_colour } else { behind.blend(box_colour) }
                }),
            });
        };
        for sprite in &scene.monochrome_sprites {
            write_down(&sprite.tile, &sprite.bounds, sprite.order, Some(sprite.color));
        }
        for sprite in &scene.polychrome_sprites {
            write_down(&sprite.tile, &sprite.bounds, sprite.order, None);
        }
        let (mut icons, mut curves, mut tiles) = Default::default();
        for path in &scene.paths {
            path.append_to(&mut icons, &mut curves, &mut tiles);
        }
        for icon in &icons {
            // GPUI does not say what is above an icon. So this leaves out what is transparent, like the shade behind a question.
            let below = scene.quads.iter().filter(|quad| covers(quad, icon.bounds.center()));
            let mut opaque = below.filter_map(|quad| quad.background.as_solid()).filter(|colour| colour.a == 1.0);
            glyphs.push(Glyph {
                character: ICON,
                is_bold: false,
                is_code: false,
                place: in_our_pixels(icon.bounds.center()),
                colour: icon.color.as_solid(),
                behind: opaque.next_back().unwrap().into(),
            });
        }
        let corner = |place: Point<f32>| point(px(place.x / SCALE), px(place.y / SCALE));
        let corners = curves.iter().flat_map(|curve: &PathCurve| [curve.p0, curve.p1]).map(corner).collect();
        let (mut boxes, mut places) = (Vec::new(), Vec::new());
        for quad in &scene.quads {
            let has_border = quad.border_widths.any(|width| width.as_f32() > 0.0);
            let background = quad.background.as_solid().filter(|colour| colour.a > 0.0);
            boxes.extend(background);
            let seen = quad.bounds.intersect(&quad.content_mask.bounds);
            let corners = [seen.origin, seen.bottom_right()].map(in_our_pixels);
            places.extend(background.map(|colour| (Bounds::from_corners(corners[0], corners[1]), colour)));
            boxes.extend(Some(quad.border_color).filter(|colour| has_border && colour.a > 0.0));
        }
        *self.0.borrow_mut() = Picture { glyphs, boxes, places, corners };
        Ok(RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, _: &Scene, _: Size<DevicePixels>) -> Result<()> {
        Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(Letters(None))
    }
}

/// GPUI's font for tests, except that the number of each glyph is its character.
struct Letters(Option<Arc<Measurements>>);

struct Measurements {
    wanted: fn(&str) -> bool,
    count: AtomicUsize,
}

/// An emoji that [`Letters`] has, but cannot draw.
pub const UNDRAWABLE: char = '\u{1fae9}';

/// Each letter has this size and stands on its line, so that its middle is clearly inside of the box behind it.
const LETTER: Bounds<DevicePixels> = Bounds {
    origin: Point { x: DevicePixels(0), y: DevicePixels(-4) },
    size: Size { width: DevicePixels(4), height: DevicePixels(4) },
};

impl PlatformTextSystem for Letters {
    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        if let Some(counter) = &self.0
            && (counter.wanted)(text)
        {
            counter.count.fetch_add(1, Ordering::Relaxed);
        }
        let mut layout = NoopTextSystem.layout_line(text, font_size, runs);
        let mut shift = px(0.0);
        for run in &mut layout.runs {
            let letter = |glyph: &ShapedGlyph| GlyphId(text[glyph.index..].chars().next().unwrap() as u32);
            let mut place = |glyph: &ShapedGlyph| {
                let end = glyph.position.x + font_size * if glyph.is_emoji { 1.2 } else { 0.6 };
                // A line that starts with the Hebrew letter Alef begins at its right end.
                if text.starts_with('\u{5d0}') {
                    return point(layout.width - end, px(0.0));
                }
                // Only some system fonts pull a period closer to a Greek tau. Here it always moves a quarter column.
                let position = glyph.position - point(shift, px(0.0));
                if text[glyph.index..].starts_with("Τ.") {
                    shift += font_size * 0.15;
                }
                position
            };
            let glyphs = run
                .glyphs
                .iter()
                .map(|glyph| ShapedGlyph { id: letter(glyph), position: place(glyph), ..glyph.clone() })
                .collect();
            *run = ShapedRun { font_id: runs[0].font_id, glyphs }; // No line here has two fonts.
        }
        layout.width -= shift;
        layout
    }

    fn glyph_raster_bounds(&self, glyph: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let is_empty = glyph.glyph_id.0 == UNDRAWABLE as u32;
        Ok(if is_empty { Bounds::default() } else { LETTER })
    }

    fn rasterize_glyph(
        &self,
        _: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        Ok((bounds.size, vec![0; 16]))
    }

    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        NoopTextSystem.add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        NoopTextSystem.all_font_names()
    }

    /// Fails for other fonts than that of the window and the one for code.
    fn font_id(&self, font: &Font) -> Result<FontId> {
        assert!([TextStyle::default().font_family, "Geist Mono".into()].contains(&font.family), "{font:?}");
        Ok(FontId(usize::from(font.weight > FontWeight::NORMAL) + 2 * usize::from(font.family == "Geist Mono")))
    }

    fn font_metrics(&self, font: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(font)
    }

    fn typographic_bounds(&self, font: FontId, glyph: GlyphId) -> Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(font, glyph)
    }

    fn advance(&self, font: FontId, glyph: GlyphId) -> Result<Size<f32>> {
        NoopTextSystem.advance(font, glyph)
    }

    fn glyph_for_char(&self, font: FontId, character: char) -> Option<GlyphId> {
        NoopTextSystem.glyph_for_char(font, character)
    }

    fn recommended_rendering_mode(&self, font: FontId, size: Pixels) -> TextRenderingMode {
        NoopTextSystem.recommended_rendering_mode(font, size)
    }
}

impl PlatformAtlas for Letters {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        _: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        let texture_id = AtlasTextureId { index: 0, kind: key.texture_kind() };
        let AtlasKey::Glyph(glyph) = key else { panic!("only text is painted") };
        // As `font_id` numbers them.
        let marks = [0, BOLD, CODE, BOLD | CODE].get(glyph.font_id.0).copied().unwrap_or(0);
        let tile_id = TileId(glyph.glyph_id.0 + marks);
        Ok(Some(AtlasTile { texture_id, tile_id, padding: 0, bounds: LETTER }))
    }

    fn remove(&self, _: &AtlasKey) {}

    fn remove_where(&self, _: &mut dyn FnMut(&AtlasKey) -> bool) {}

    fn texture_bytes(&self, _: AtlasTextureId) -> usize {
        0
    }

    fn take_glyphs_invalidated(&self) -> bool {
        false
    }
}
