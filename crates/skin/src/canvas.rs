//! Procedural 2D drawing and font rasterization helpers for the built-in skin.

use ab_glyph::{Font, FontRef, GlyphId, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

/// Linear RGBA colour with components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb_u8(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }

    pub const fn rgba_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    pub fn to_rgba8(self) -> Rgba<u8> {
        Rgba([
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.a.clamp(0.0, 1.0) * 255.0).round() as u8,
        ])
    }

    pub fn from_rgba8(px: Rgba<u8>) -> Self {
        Self {
            r: px[0] as f32 / 255.0,
            g: px[1] as f32 / 255.0,
            b: px[2] as f32 / 255.0,
            a: px[3] as f32 / 255.0,
        }
    }
}

pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Convert a signed distance (negative inside, positive outside) into smooth
/// anti-aliased coverage in `[0, 1]`.
pub fn sdf_cov(d: f32) -> f32 {
    smoothstep(0.65, -0.65, d)
}

/// Exact SDF of a rounded box centered at origin with half-extents `(hx, hy)` and corner radius `r`.
pub fn sdf_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = px.abs() - (hx - r);
    let qy = py.abs() - (hy - r);
    let out_dist = qx.max(0.0).hypot(qy.max(0.0));
    let in_dist = qx.max(qy).min(0.0);
    out_dist + in_dist - r
}

/// Distance from point `(px, py)` to line segment `(ax, ay)-(bx, by)`.
pub fn sdf_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 1e-8 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pax - bax * h).hypot(pay - bay * h)
}

/// Exact SDF of a flat-top regular hexagon with circumradius `r`.
pub fn sdf_hexagon(px: f32, py: f32, r: f32) -> f32 {
    // Inigo Quilez exact hexagon SDF (flat-top orientation)
    const KX: f32 = -0.866_025_4;
    const KY: f32 = 0.5;
    const KZ: f32 = 0.577_350_26;
    let mut x = px.abs();
    let mut y = py.abs();
    let dot = 2.0 * (KX * x + KY * y).min(0.0);
    x -= dot * KX;
    y -= dot * KY;
    x -= x.clamp(-KZ * r, KZ * r);
    y -= r;
    let d = x.hypot(y);
    d * y.signum()
}

/// Porter-Duff source-over compositing on a single pixel.
pub fn blend_over(img: &mut RgbaImage, x: u32, y: u32, src: Color) {
    if src.a <= 0.0 || x >= img.width() || y >= img.height() {
        return;
    }
    let dst = Color::from_rgba8(*img.get_pixel(x, y));
    let out_a = src.a + dst.a * (1.0 - src.a);
    if out_a <= 1e-6 {
        return;
    }
    let inv = 1.0 / out_a;
    let out = Color {
        r: (src.r * src.a + dst.r * dst.a * (1.0 - src.a)) * inv,
        g: (src.g * src.a + dst.g * dst.a * (1.0 - src.a)) * inv,
        b: (src.b * src.a + dst.b * dst.a * (1.0 - src.a)) * inv,
        a: out_a,
    };
    img.put_pixel(x, y, out.to_rgba8());
}

/// Evaluate a per-pixel shader `(x + 0.5, y + 0.5) -> Color` over an image.
pub fn fill_pixels(w: u32, h: u32, f: impl Fn(f32, f32) -> Color) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        let fy = y as f32 + 0.5;
        for x in 0..w {
            let fx = x as f32 + 0.5;
            img.put_pixel(x, y, f(fx, fy).to_rgba8());
        }
    }
    img
}

/// Separable Gaussian blur on a 2D float alpha mask.
pub fn blur_mask(mask: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.25 {
        return mask.to_vec();
    }
    let radius = (sigma * 2.5).ceil() as isize;
    let mut kernel = Vec::with_capacity((2 * radius + 1) as usize);
    let mut sum = 0.0f32;
    for k in -radius..=radius {
        let v = (-(k as f32 * k as f32) / (2.0 * sigma * sigma)).exp();
        kernel.push(v);
        sum += v;
    }
    for v in &mut kernel {
        *v /= sum;
    }

    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sx = x as isize + (ki as isize - radius);
                if sx >= 0 && sx < w as isize {
                    acc += mask[row + sx as usize] * kv;
                }
            }
            tmp[row + x] = acc;
        }
    }

    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sy = y as isize + (ki as isize - radius);
                if sy >= 0 && sy < h as isize {
                    acc += tmp[sy as usize * w + x] * kv;
                }
            }
            out[y * w + x] = acc;
        }
    }
    out
}

/// Circular morphological dilation of an alpha mask by `radius` pixels (smooth AA).
pub fn dilate_mask(mask: &[f32], w: usize, h: usize, radius: f32) -> Vec<f32> {
    if radius <= 0.0 {
        return mask.to_vec();
    }
    let ir = radius.ceil() as isize;
    let mut offsets = Vec::new();
    for dy in -ir..=ir {
        for dx in -ir..=ir {
            let dist = ((dx * dx + dy * dy) as f32).sqrt();
            if dist <= radius + 0.65 {
                let weight = smoothstep(radius + 0.65, radius - 0.65, dist);
                if weight > 0.0 {
                    offsets.push((dx, dy, weight));
                }
            }
        }
    }

    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut best = mask[y * w + x];
            if best >= 1.0 {
                out[y * w + x] = 1.0;
                continue;
            }
            for &(dx, dy, weight) in &offsets {
                let sx = x as isize + dx;
                let sy = y as isize + dy;
                if sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize {
                    let v = mask[sy as usize * w + sx as usize] * weight;
                    if v > best {
                        best = v;
                    }
                }
            }
            out[y * w + x] = best;
        }
    }
    out
}

/// Styling options for styled text rendering (digits, judgments, grades, badges).
pub struct TextStyle {
    pub scale: f32,
    pub top_color: Color,
    pub bottom_color: Color,
    pub stroke_width: f32,
    pub stroke_color: Color,
    pub glow_sigma: f32,
    pub glow_color: Color,
    pub shadow_offset: (f32, f32),
    pub shadow_sigma: f32,
    pub shadow_color: Color,
    /// Optional fixed baseline Y. When `None`, text is vertically centered by ink bounds.
    pub fixed_baseline_y: Option<f32>,
    /// Extra tracking (letter spacing) in pixels.
    pub letter_spacing: f32,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            scale: 72.0,
            top_color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            bottom_color: Color::rgba(0.88, 0.94, 1.0, 1.0),
            stroke_width: 0.0,
            stroke_color: Color::rgba(0.05, 0.07, 0.12, 0.9),
            glow_sigma: 0.0,
            glow_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
            shadow_offset: (0.0, 0.0),
            shadow_sigma: 0.0,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
            fixed_baseline_y: None,
            letter_spacing: 0.0,
        }
    }
}

/// Rasterize `text` into an alpha mask centered horizontally on `img` and
/// composite shadow, glow, stroke, and gradient fill.
pub fn draw_styled_text(img: &mut RgbaImage, font: &FontRef<'_>, text: &str, style: &TextStyle) {
    let w = img.width() as usize;
    let h = img.height() as usize;
    let scaled = font.as_scaled(PxScale::from(style.scale));

    // Lay out glyph positions relative to origin (0, 0) on baseline.
    let mut glyphs = Vec::new();
    let mut pen_x = 0.0f32;
    let mut prev_id: Option<GlyphId> = None;
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if let Some(prev) = prev_id {
            pen_x += scaled.kern(prev, id) + style.letter_spacing;
        }
        let g = id.with_scale_and_position(PxScale::from(style.scale), ab_glyph::point(pen_x, 0.0));
        if let Some(outlined) = font.outline_glyph(g.clone()) {
            let bb = outlined.px_bounds();
            min_x = min_x.min(bb.min.x);
            max_x = max_x.max(bb.max.x);
            min_y = min_y.min(bb.min.y);
            max_y = max_y.max(bb.max.y);
            glyphs.push(outlined);
        }
        pen_x += scaled.h_advance(id);
        prev_id = Some(id);
    }

    if glyphs.is_empty() || !min_x.is_finite() {
        return;
    }

    let ink_w = max_x - min_x;
    let ink_h = max_y - min_y;
    let offset_x = (w as f32 - ink_w) * 0.5 - min_x;
    let offset_y = match style.fixed_baseline_y {
        Some(baseline) => baseline,
        None => (h as f32 - ink_h) * 0.5 - min_y,
    };

    let grad_top = offset_y + min_y;
    let grad_bot = (offset_y + max_y).max(grad_top + 1.0);

    // Rasterize crisp glyph coverage mask.
    let mut mask = vec![0.0f32; w * h];
    for ch_glyph in glyphs {
        let bb = ch_glyph.px_bounds();
        let gx0 = bb.min.x + offset_x;
        let gy0 = bb.min.y + offset_y;
        ch_glyph.draw(|rx, ry, cov| {
            let px = (gx0 + rx as f32).round() as isize;
            let py = (gy0 + ry as f32).round() as isize;
            if px >= 0 && px < w as isize && py >= 0 && py < h as isize {
                let idx = py as usize * w + px as usize;
                mask[idx] = (mask[idx] + cov).min(1.0);
            }
        });
    }

    // 1. Drop shadow
    if style.shadow_color.a > 0.0 && (style.shadow_sigma > 0.0 || style.shadow_offset != (0.0, 0.0))
    {
        let base_for_shadow = if style.stroke_width > 0.0 {
            dilate_mask(&mask, w, h, style.stroke_width)
        } else {
            mask.clone()
        };
        let blurred = blur_mask(&base_for_shadow, w, h, style.shadow_sigma);
        let ox = style.shadow_offset.0.round() as isize;
        let oy = style.shadow_offset.1.round() as isize;
        for y in 0..h {
            for x in 0..w {
                let sx = x as isize - ox;
                let sy = y as isize - oy;
                if sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize {
                    let a = blurred[sy as usize * w + sx as usize] * style.shadow_color.a;
                    if a > 0.002 {
                        blend_over(img, x as u32, y as u32, style.shadow_color.with_alpha(a));
                    }
                }
            }
        }
    }

    // 2. Outer glow
    if style.glow_color.a > 0.0 && style.glow_sigma > 0.0 {
        let glow_mask = blur_mask(&mask, w, h, style.glow_sigma);
        for y in 0..h {
            for x in 0..w {
                let a = (glow_mask[y * w + x] * style.glow_color.a * 1.45).min(style.glow_color.a);
                if a > 0.002 {
                    blend_over(img, x as u32, y as u32, style.glow_color.with_alpha(a));
                }
            }
        }
    }

    // 3. Stroke / outline
    if style.stroke_width > 0.0 && style.stroke_color.a > 0.0 {
        let dilated = dilate_mask(&mask, w, h, style.stroke_width);
        for y in 0..h {
            for x in 0..w {
                let a = dilated[y * w + x] * style.stroke_color.a;
                if a > 0.002 {
                    blend_over(img, x as u32, y as u32, style.stroke_color.with_alpha(a));
                }
            }
        }
    }

    // 4. Vertical gradient fill
    for y in 0..h {
        let t = ((y as f32 - grad_top) / (grad_bot - grad_top)).clamp(0.0, 1.0);
        let fill = style.top_color.lerp(style.bottom_color, t);
        for x in 0..w {
            let cov = mask[y * w + x];
            if cov > 0.002 {
                blend_over(img, x as u32, y as u32, fill.with_alpha(fill.a * cov));
            }
        }
    }
}

/// Simple left-aligned crisp text helper (used by the contact sheet example and HUD plaques).
pub fn draw_text_left(
    img: &mut RgbaImage,
    font: &FontRef<'_>,
    text: &str,
    scale: f32,
    start_x: f32,
    baseline_y: f32,
    color: Color,
) {
    let w = img.width() as isize;
    let h = img.height() as isize;
    let scaled = font.as_scaled(PxScale::from(scale));
    let mut pen_x = start_x;
    let mut prev_id: Option<GlyphId> = None;

    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if let Some(prev) = prev_id {
            pen_x += scaled.kern(prev, id);
        }
        let g =
            id.with_scale_and_position(PxScale::from(scale), ab_glyph::point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(g) {
            let bb = outlined.px_bounds();
            outlined.draw(|rx, ry, cov| {
                let px = bb.min.x as isize + rx as isize;
                let py = bb.min.y as isize + ry as isize;
                if px >= 0 && px < w && py >= 0 && py < h && cov > 0.002 {
                    blend_over(img, px as u32, py as u32, color.with_alpha(color.a * cov));
                }
            });
        }
        pen_x += scaled.h_advance(id);
        prev_id = Some(id);
    }
}
