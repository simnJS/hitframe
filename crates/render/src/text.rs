//! Text: skin bitmap fonts (score / combo / hit circle numbers) and TrueType
//! text (Exo 2) rasterised once into the atlas at the sizes the HUD uses.

use std::collections::HashMap;

use glam::Vec2;
use image::{Rgba, RgbaImage};
use osu_skin::Skin;

use crate::atlas::{AtlasBuilder, Tex};
use crate::frame::FrameBuilder;

/// A skin bitmap font (`<prefix>-0` … `<prefix>-9`, comma, dot, percent, x).
#[derive(Debug, Clone, Default)]
pub struct SkinFont {
    pub glyphs: HashMap<char, Tex>,
    /// Overlap between glyphs, @1x px (skin.ini `…Overlap`).
    pub overlap: f32,
}

impl SkinFont {
    pub fn load(skin: &Skin, atlas: &mut AtlasBuilder, prefix: &str, overlap: i32) -> SkinFont {
        let prefix = prefix.replace('\\', "/").to_ascii_lowercase();
        let mut glyphs = HashMap::new();
        let names: [(char, &str); 14] = [
            ('0', "0"),
            ('1', "1"),
            ('2', "2"),
            ('3', "3"),
            ('4', "4"),
            ('5', "5"),
            ('6', "6"),
            ('7', "7"),
            ('8', "8"),
            ('9', "9"),
            (',', "comma"),
            ('.', "dot"),
            ('%', "percent"),
            ('x', "x"),
        ];
        for (c, suffix) in names {
            let name = format!("{prefix}-{suffix}");
            if let Some(t) = skin
                .texture(&name)
                .and_then(|t| atlas.add_shared(&t.image, t.scale))
            {
                glyphs.insert(c, t);
            }
        }
        SkinFont {
            glyphs,
            overlap: overlap as f32,
        }
    }

    /// Whether every character of `chars` has a glyph.
    pub fn covers(&self, chars: &str) -> bool {
        chars.chars().all(|c| self.glyphs.contains_key(&c))
    }

    /// Size of `text` in @1x px.
    pub fn measure(&self, text: &str) -> Vec2 {
        let mut w = 0.0f32;
        let mut h = 0.0f32;
        let mut n = 0;
        for c in text.chars() {
            if let Some(g) = self.glyphs.get(&c) {
                w += g.size.x;
                h = h.max(g.size.y);
                n += 1;
            }
        }
        if n > 1 {
            w -= self.overlap * (n - 1) as f32;
        }
        Vec2::new(w, h)
    }

    /// Draw `text` with its box's point `origin` (0..1) at `pos`, `scale`
    /// screen px per @1x px.
    pub fn draw(
        &self,
        fb: &mut FrameBuilder,
        text: &str,
        pos: Vec2,
        origin: Vec2,
        scale: f32,
        color: [f32; 4],
    ) {
        if color[3] <= 0.0 {
            return;
        }
        let size = self.measure(text) * scale;
        let mut x = pos.x - size.x * origin.x;
        let top = pos.y - size.y * origin.y;
        for c in text.chars() {
            if let Some(g) = self.glyphs.get(&c) {
                // Glyphs are centred vertically on the line.
                let gh = g.size.y * scale;
                let p = Vec2::new(x, top + (size.y - gh) / 2.0);
                fb.sprite_at(g, p, Vec2::ZERO, Vec2::splat(scale), 0.0, color);
                x += (g.size.x - self.overlap) * scale;
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Glyph {
    tex: Option<Tex>,
    advance: f32,
    /// Top-left of the bitmap relative to the pen on the baseline (y down).
    offset: Vec2,
}

/// A TrueType font rasterised at one pixel size.
#[derive(Clone)]
pub struct TtfFont {
    font: std::sync::Arc<fontdue::Font>,
    px: f32,
    glyphs: HashMap<char, Glyph>,
    ascent: f32,
    descent: f32,
}

impl TtfFont {
    /// Rasterise printable ASCII plus the characters of `extra` at `px`.
    pub fn new(
        font: std::sync::Arc<fontdue::Font>,
        px: f32,
        extra: &str,
        atlas: &mut AtlasBuilder,
    ) -> TtfFont {
        let px = px.max(4.0).round();
        let (ascent, descent) = font
            .horizontal_line_metrics(px)
            .map(|m| (m.ascent, m.descent))
            .unwrap_or((px * 0.8, -px * 0.2));
        let mut glyphs = HashMap::new();
        let chars = (' '..='~').chain(extra.chars());
        for c in chars {
            if glyphs.contains_key(&c) {
                continue;
            }
            let (m, cov) = font.rasterize(c, px);
            let tex = if m.width > 0 && m.height > 0 {
                let mut img = RgbaImage::new(m.width as u32, m.height as u32);
                for (i, a) in cov.iter().enumerate() {
                    img.put_pixel(
                        (i % m.width) as u32,
                        (i / m.width) as u32,
                        Rgba([255, 255, 255, *a]),
                    );
                }
                atlas.add(&img, 1.0)
            } else {
                None
            };
            glyphs.insert(
                c,
                Glyph {
                    tex,
                    advance: m.advance_width,
                    offset: Vec2::new(m.xmin as f32, -(m.ymin as f32 + m.height as f32)),
                },
            );
        }
        TtfFont {
            font,
            px,
            glyphs,
            ascent,
            descent,
        }
    }

    fn kern(&self, a: char, b: char) -> f32 {
        self.font.horizontal_kern(a, b, self.px).unwrap_or(0.0)
    }

    /// Width of `text` at size `size` px.
    pub fn width(&self, text: &str, size: f32) -> f32 {
        let k = size / self.px;
        let mut w = 0.0;
        let mut prev = None;
        for c in text.chars() {
            if let Some(g) = self.glyphs.get(&c) {
                if let Some(p) = prev {
                    w += self.kern(p, c);
                }
                w += g.advance;
                prev = Some(c);
            }
        }
        w * k
    }

    /// Line height (ascent - descent) at size `size` px.
    pub fn line_height(&self, size: f32) -> f32 {
        (self.ascent - self.descent) * size / self.px
    }

    /// Draw `text` at `size` px, its line box's point `origin` (0..1) at
    /// `pos`. A soft shadow keeps it readable over the background.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        fb: &mut FrameBuilder,
        text: &str,
        pos: Vec2,
        origin: Vec2,
        size: f32,
        color: [f32; 4],
        shadow: bool,
    ) {
        if color[3] <= 0.0 {
            return;
        }
        let k = size / self.px;
        let w = self.width(text, size);
        let h = self.line_height(size);
        let left = pos.x - w * origin.x;
        let baseline = pos.y - h * origin.y + self.ascent * k;
        let passes: &[(Vec2, [f32; 4])] = if shadow {
            &[
                (
                    Vec2::splat(size * 0.06).max(Vec2::splat(1.0)),
                    [0.0, 0.0, 0.0, color[3] * 0.6],
                ),
                (Vec2::ZERO, color),
            ]
        } else {
            &[(Vec2::ZERO, color)]
        };
        for (off, col) in passes {
            let mut x = left;
            let mut prev = None;
            for c in text.chars() {
                let Some(g) = self.glyphs.get(&c) else {
                    continue;
                };
                if let Some(p) = prev {
                    x += self.kern(p, c) * k;
                }
                if let Some(t) = &g.tex {
                    let p = Vec2::new(x, baseline) + g.offset * k + *off;
                    fb.sprite_at(t, p, Vec2::ZERO, Vec2::splat(k), 0.0, *col);
                }
                x += g.advance * k;
                prev = Some(c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttf_measures_and_draws() {
        let font = std::sync::Arc::new(
            fontdue::Font::from_bytes(osu_skin::fonts::BOLD, fontdue::FontSettings::default())
                .unwrap(),
        );
        let mut atlas = AtlasBuilder::new();
        let f = TtfFont::new(font, 24.0, "é", &mut atlas);
        let w1 = f.width("123", 24.0);
        assert!(w1 > 20.0 && w1 < 60.0, "{w1}");
        assert!((f.width("123", 48.0) - 2.0 * w1).abs() < 1e-3);
        let mut fb = FrameBuilder::default();
        f.draw(
            &mut fb,
            "Hé 1",
            Vec2::ZERO,
            Vec2::ZERO,
            24.0,
            [1.0; 4],
            false,
        );
        // Three visible glyphs (the space has no bitmap).
        assert_eq!(fb.sprites.len(), 3);
    }

    #[test]
    fn skin_font_layout() {
        let mut skin = Skin::empty();
        for d in 0..10 {
            skin.insert_texture(
                &format!("score-{d}"),
                osu_skin::Texture::new(RgbaImage::from_pixel(40, 60, Rgba([255; 4])), 2.0),
            );
        }
        let mut atlas = AtlasBuilder::new();
        let f = SkinFont::load(&skin, &mut atlas, "score", 2);
        assert!(f.covers("0123"));
        assert!(!f.covers("1x"));
        // 3 glyphs of 20 @1x px, overlapping by 2.
        assert_eq!(f.measure("123"), Vec2::new(56.0, 30.0));
    }
}
