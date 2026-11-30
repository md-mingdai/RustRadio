//! CPU glyph rasterization for the 3D lyric stage.
//!
//! Ports the Canvas2D text helpers of
//! `public/js/modules/02-visual/05-lyrics-fonts-texture.js` and
//! `07-lyrics-palette-text-utils.js`: text is laid out character by character
//! with manual letter spacing (`measureTextWithLetterSpacing` /
//! `drawTextWithLetterSpacing`) and no shaping, so CJK and Latin both flow by
//! simple horizontal advances. The single embedded font replaces the original
//! font-stack selection; weight is approximated by stamping the glyph outline
//! a couple of sub-pixel offsets apart (the original default weight is 750).
//!
//! `ab_glyph` parses the embedded CFF-flavoured OpenType font through
//! `ttf-parser` and yields per-pixel coverage, which we composite into
//! [`AlphaCanvas`] masks consumed by `lyrics.rs`.

use ab_glyph::{point, Font as _, FontRef, Glyph, PxScale, ScaleFont as _};

/// The embedded CJK lyric font (`assets/fonts/NotoSansCJKsc-Regular.otf`).
pub static FONT_OTF: &[u8] =
    include_bytes!("../../../assets/fonts/NotoSansCJKsc-Regular.otf");

/// A single-channel coverage canvas (0.0 = empty, 1.0 = fully inked).
///
/// This is the CPU equivalent of the 2D canvas the original builds per lyric
/// row; the final mask is uploaded as an `R8Unorm` texture.
pub struct AlphaCanvas {
    pub width: u32,
    pub height: u32,
    pub data: Vec<f32>,
}

impl AlphaCanvas {
    /// Creates an empty (fully transparent) canvas.
    pub fn new(width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            width,
            height,
            data: vec![0.0; (width * height) as usize],
        }
    }

    /// Max-composites one coverage sample. Max blending keeps overlapping
    /// bold stamps from clipping past full coverage at the glyph centre while
    /// still unioning their anti-aliased edges.
    pub fn add_pixel(&mut self, x: i32, y: i32, coverage: f32) {
        if coverage <= 0.0 {
            return;
        }
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let idx = y as usize * self.width as usize + x as usize;
        if coverage > self.data[idx] {
            self.data[idx] = coverage.min(1.0);
        }
    }

    /// Multiplies the whole canvas by `factor` (used for per-row alphas).
    pub fn scale(&mut self, factor: f32) {
        let factor = factor.clamp(0.0, 1.0);
        if factor >= 0.999 {
            return;
        }
        for value in &mut self.data {
            *value *= factor;
        }
    }

    /// Converts the coverage buffer to 8-bit values for texture upload.
    pub fn to_u8(&self) -> Vec<u8> {
        self.data
            .iter()
            .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect()
    }
}

/// Glyph rasterizer backed by the embedded Noto Sans CJK SC font.
pub struct TextRaster {
    font: FontRef<'static>,
}

impl TextRaster {
    /// Parses the embedded font once. Panics only if the compiled-in asset is
    /// not a valid OpenType font, which the build pins.
    pub fn new() -> Self {
        let font = FontRef::try_from_slice(FONT_OTF)
            .expect("embedded NotoSansCJKsc-Regular.otf is not a valid OpenType font");
        Self { font }
    }

    /// `measureText` equivalent: the summed horizontal advance of every
    /// character plus `letter_spacing` between adjacent characters.
    pub fn measure(&self, text: &str, font_px: f32, letter_spacing: f32) -> f32 {
        self.measure_chars(text, usize::MAX, font_px, letter_spacing)
    }

    /// Measures the advance of the first `count` characters (used for the
    /// native karaoke word ranges: prefix widths / full width).
    pub fn measure_chars(
        &self,
        text: &str,
        count: usize,
        font_px: f32,
        letter_spacing: f32,
    ) -> f32 {
        let scaled = self.font.as_scaled(font_px.max(1.0));
        let mut width = 0.0f32;
        let mut used = 0usize;
        for ch in text.chars().take(count) {
            let glyph_id = scaled.glyph_id(ch);
            width += scaled.h_advance(glyph_id);
            used += 1;
        }
        if used > 1 {
            width += letter_spacing * (used as f32 - 1.0);
        }
        width
    }

    /// Draws one line of text centred on `center_x`, with the alphabetic
    /// baseline at `baseline_y` (y grows downwards, matching canvas 2D).
    ///
    /// `fit_scale_x` reproduces the original `ctx.scale(fitScaleX, 1)` squeeze
    /// applied to over-wide lines; `weight` (500..900) thickens the outline by
    /// stamping it at small sub-pixel offsets.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered(
        &self,
        canvas: &mut AlphaCanvas,
        text: &str,
        font_px: f32,
        letter_spacing: f32,
        center_x: f32,
        baseline_y: f32,
        fit_scale_x: f32,
        weight: f32,
    ) {
        if text.is_empty() {
            return;
        }
        let font_px = font_px.max(1.0);
        let fit = fit_scale_x.clamp(0.05, 1.0);
        let scale = PxScale {
            x: font_px * fit,
            y: font_px,
        };
        let scaled = self.font.as_scaled(scale);

        // Total width with the horizontal squeeze already applied, so the
        // centred start reproduces canvas `textAlign = 'center'`.
        let mut width = 0.0f32;
        let mut count = 0usize;
        for ch in text.chars() {
            width += scaled.h_advance(scaled.glyph_id(ch));
            count += 1;
        }
        if count > 1 {
            width += letter_spacing * (count as f32 - 1.0);
        }

        // Bold approximation: stamp the glyph 1-3 times. The canvas default
        // weight is 750, i.e. roughly two passes of the regular outline.
        let boldness = ((weight.clamp(500.0, 900.0) - 500.0) / 400.0).clamp(0.0, 1.0);
        let stamp_count = 1 + (boldness * 2.0).round() as usize;
        let stamp = font_px * 0.010;
        let stamps = [(0.0f32, 0.0f32), (stamp, 0.0), (-stamp * 0.5, stamp * 0.35)];

        let mut pen_x = center_x - width * 0.5;
        for ch in text.chars() {
            let glyph_id = scaled.glyph_id(ch);
            let advance = scaled.h_advance(glyph_id);
            for &(dx, dy) in stamps.iter().take(stamp_count) {
                let glyph: Glyph =
                    glyph_id.with_scale_and_position(scale, point(pen_x + dx, baseline_y + dy));
                if let Some(outlined) = self.font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    let origin_x = bounds.min.x.floor() as i32;
                    let origin_y = bounds.min.y.floor() as i32;
                    // `draw` yields bounds-local, y-down pixel coordinates.
                    outlined.draw(|x, y, coverage| {
                        canvas.add_pixel(
                            origin_x + x as i32,
                            origin_y + y as i32,
                            coverage,
                        );
                    });
                }
            }
            pen_x += advance + letter_spacing;
        }
    }
}

impl Default for TextRaster {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_font_parses_and_measures() {
        let raster = TextRaster::new();
        let two = raster.measure("穿过", 64.0, 0.0);
        let seven = raster.measure("穿过城市的灯火", 64.0, 0.0);
        assert!(two > 0.0, "CJK glyphs should have positive advances");
        assert!(seven > two * 2.0, "a longer line must measure wider");
        let latin = raster.measure("Hello world", 64.0, 0.0);
        assert!(latin > 0.0);
    }

    #[test]
    fn letter_spacing_counts_gaps_only() {
        let raster = TextRaster::new();
        let plain = raster.measure("ab", 64.0, 0.0);
        let spaced = raster.measure("ab", 64.0, 10.0);
        assert!((spaced - plain - 10.0).abs() < 1e-3);
    }

    #[test]
    fn rasterizes_cjk_into_canvas() {
        let raster = TextRaster::new();
        let mut canvas = AlphaCanvas::new(256, 128);
        raster.draw_centered(&mut canvas, "灯火", 64.0, 0.0, 128.0, 96.0, 1.0, 750.0);
        let inked = canvas.data.iter().filter(|v| **v > 0.25).count();
        assert!(inked > 200, "expected the CJK glyphs to be rasterized");
    }
}
