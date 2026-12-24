//! Reads the painted characters back from a window.
//!
//! GPUI hands its painting to a renderer, which normally turns it into pixels. This one writes down what it was asked to paint.

use crate::screen::{COLUMN, LINE, document};
use gpui::{
    AnyWindowHandle, AtlasKey, AtlasTextureId, AtlasTile, Bounds, DevicePixels, Focusable, Font, FontFeatures, FontId,
    FontMetrics, FontRun, GlyphId, HeadlessAppContext, Hsla, LineLayout, NoopTextSystem, Pixels, PlatformAtlas,
    PlatformHeadlessRenderer, PlatformTextSystem, RenderGlyphParams, Result, Scene, ShapedGlyph, ShapedRun, Size,
    TextRenderingMode, TileId, px, size,
};
use image::RgbaImage;
use std::{borrow::Cow, cell::RefCell, rc::Rc, sync::Arc};
use text::Buffer;
use ui::{Editor, Language};

/// One character on the screen, in lines and columns from the upper left corner of the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Painted {
    pub line: usize,
    pub column: usize,
    pub character: char,
    /// `None` for an emoji, which has its own colours.
    pub colour: Option<Hsla>,
}

/// Shows a document in a window of ten lines, and returns every character that was painted, line by line.
pub fn paint(text: &str, language: Option<Language>, width: f32) -> Vec<Painted> {
    let painted = Rc::new(RefCell::new(Vec::new()));
    let recorder = painted.clone();
    let mut cx = HeadlessAppContext::with_platform(Arc::new(Letters), Arc::new(()), move || {
        Ok(Some(Box::new(Recorder(recorder.clone()))))
    });
    let buffer = Buffer::new(text).unwrap();
    let size = size(px(width), px(10.0 * LINE));
    let window = cx.open_window(size, |window, cx| {
        let editor = gpui::AppContext::new(cx, |cx| Editor::new(document(buffer), language, cx));
        window.focus(&editor.focus_handle(cx), cx);
        editor
    });
    let window: AnyWindowHandle = window.unwrap().into();
    cx.run_until_parked();
    cx.capture_screenshot(window).unwrap();
    let mut painted = painted.take();
    painted.sort_by_key(|painted: &Painted| (painted.line, painted.column));
    painted
}

/// What a user reads, with a space where nothing was painted.
pub fn rows(painted: &[Painted]) -> Vec<String> {
    let mut rows = vec![String::new(); painted.iter().map(|painted| painted.line + 1).max().unwrap_or(0)];
    for Painted { line, column, character, .. } in painted {
        let gap = column - rows[*line].chars().count().min(*column);
        rows[*line].extend(std::iter::repeat_n(' ', gap));
        rows[*line].push(*character);
    }
    rows
}

struct Recorder(Rc<RefCell<Vec<Painted>>>);

impl PlatformHeadlessRenderer for Recorder {
    fn render_scene_to_image(&mut self, scene: &Scene, _: Size<DevicePixels>) -> Result<RgbaImage> {
        let mut painted = self.0.borrow_mut();
        let mut write_down = |tile: &AtlasTile, bounds: &Bounds<gpui::ScaledPixels>, colour| {
            // The test window has two pixels for each of ours.
            let (x, y) = (bounds.origin.x.as_f32() / 2.0, bounds.origin.y.as_f32() / 2.0);
            painted.push(Painted {
                line: (y / LINE) as usize,
                column: (x / COLUMN).round() as usize,
                character: char::from_u32(tile.tile_id.0).unwrap(),
                colour,
            });
        };
        for sprite in &scene.monochrome_sprites {
            write_down(&sprite.tile, &sprite.bounds, Some(sprite.color));
        }
        for sprite in &scene.polychrome_sprites {
            write_down(&sprite.tile, &sprite.bounds, None);
        }
        Ok(RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, _: &Scene, _: Size<DevicePixels>) -> Result<()> {
        Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(Letters)
    }
}

/// GPUI's font for tests, except that the number of each glyph is its character.
struct Letters;

const ONE_PIXEL: Bounds<DevicePixels> = Bounds {
    origin: gpui::Point { x: DevicePixels(0), y: DevicePixels(0) },
    size: Size { width: DevicePixels(1), height: DevicePixels(1) },
};

impl PlatformTextSystem for Letters {
    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let mut layout = NoopTextSystem.layout_line(text, font_size, runs);
        for run in &mut layout.runs {
            let letter = |glyph: &ShapedGlyph| GlyphId(text[glyph.index..].chars().next().unwrap() as u32);
            let glyphs = run.glyphs.iter().map(|glyph| ShapedGlyph { id: letter(glyph), ..glyph.clone() }).collect();
            *run = ShapedRun { font_id: run.font_id, glyphs };
        }
        layout
    }

    fn glyph_raster_bounds(&self, _: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        Ok(ONE_PIXEL)
    }

    fn rasterize_glyph(
        &self,
        _: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        Ok((bounds.size, vec![0; 4]))
    }

    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        NoopTextSystem.add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        vec!["Arial".into(), "DejaVu Sans Mono".into(), "Ubuntu Mono".into()]
    }

    /// Fails for other fonts than the one the editor should pick.
    fn font_id(&self, font: &Font) -> Result<FontId> {
        assert_eq!(*font, Font { features: FontFeatures::disable_ligatures(), ..gpui::font("DejaVu Sans Mono") });
        NoopTextSystem.font_id(font)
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
        let AtlasKey::Glyph(glyph) = key else { panic!("the editor paints only text") };
        Ok(Some(AtlasTile { texture_id, tile_id: TileId(glyph.glyph_id.0), padding: 0, bounds: ONE_PIXEL }))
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
