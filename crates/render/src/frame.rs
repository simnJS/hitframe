//! Per-frame draw list: sprite instances, slider body segments and the
//! ordered operations that draw them in one render pass.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::Vec2;

use crate::atlas::Tex;

/// Sprite kinds (fragment shader modes).
pub const KIND_TEXTURE: u32 = 0;
/// Rounded rectangle, `params.x` = corner radius (px).
pub const KIND_RECT: u32 = 1;
/// Disc / ring / pie: `params.x` = filled fraction (clockwise from 12
/// o'clock), `params.y` = inner radius (px, 0 = full disc).
pub const KIND_PIE: u32 = 2;
/// Full-screen flashlight mask: `params.xy` = centre (px), `params.z` =
/// radius (px), `params.w` = soft edge width (px).
pub const KIND_FLASHLIGHT: u32 = 3;
/// Soft radial glow filling the quad's inscribed circle (alpha falls off
/// quadratically to 0 at the edge).
pub const KIND_GLOW: u32 = 4;

pub const FLAG_ADDITIVE: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SpriteInstance {
    /// Centre, screen px.
    pub center: [f32; 2],
    /// Half size, screen px (negative x flips horizontally).
    pub half: [f32; 2],
    pub uv: [f32; 4],
    /// Straight-alpha tint.
    pub color: [f32; 4],
    pub params: [f32; 4],
    /// Clockwise, radians.
    pub rotation: f32,
    pub layer: u32,
    pub kind: u32,
    pub flags: u32,
}

/// One segment of a slider body (a "tent" from `p0` to `p1` plus a cone at
/// `p0`), screen px.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct BodySegment {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    /// radius (px), depth at the centre line, depth range to the edge, alpha.
    pub misc: [f32; 4],
    pub border: [f32; 4],
    /// Track colour at the edge (rgb) and track alpha.
    pub outer: [f32; 4],
    /// Track colour at the centre.
    pub inner: [f32; 4],
}

/// Colours and opacity of one slider body.
#[derive(Debug, Clone, Copy)]
pub struct BodyStyle {
    pub radius: f32,
    pub alpha: f32,
    pub border: [f32; 3],
    pub track: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawOp {
    /// Instanced sprites; `background` selects the background texture instead
    /// of the atlas.
    Sprites { range: Range<u32>, background: bool },
    /// Slider body: depth prepass then single-write colour pass.
    Body { range: Range<u32>, stencil: u32 },
    /// Reset depth and stencil (after `MAX_BODIES` bodies).
    ResetDepth,
}

/// Bodies drawn between two depth resets; each gets its own depth slice.
pub const MAX_BODIES: u32 = 64;

#[derive(Default)]
pub struct FrameBuilder {
    pub sprites: Vec<SpriteInstance>,
    pub segments: Vec<BodySegment>,
    pub ops: Vec<DrawOp>,
    run_start: u32,
    run_background: bool,
    bodies: u32,
}

impl FrameBuilder {
    pub fn clear(&mut self) {
        self.sprites.clear();
        self.segments.clear();
        self.ops.clear();
        self.run_start = 0;
        self.run_background = false;
        self.bodies = 0;
    }

    fn flush(&mut self) {
        let end = self.sprites.len() as u32;
        if end > self.run_start {
            self.ops.push(DrawOp::Sprites {
                range: self.run_start..end,
                background: self.run_background,
            });
        }
        self.run_start = end;
    }

    /// Draw the background texture covering `[min, max]` (screen px) with a
    /// grey level (1 = undimmed).
    pub fn background(&mut self, min: Vec2, max: Vec2, brightness: f32) {
        self.flush();
        self.run_background = true;
        let c = (min + max) / 2.0;
        let h = (max - min) / 2.0;
        self.sprites.push(SpriteInstance {
            center: c.into(),
            half: h.into(),
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [brightness, brightness, brightness, 1.0],
            params: [0.0; 4],
            rotation: 0.0,
            layer: 0,
            kind: KIND_TEXTURE,
            flags: 0,
        });
        self.flush();
        self.run_background = false;
    }

    pub fn push(&mut self, s: SpriteInstance) {
        self.sprites.push(s);
    }

    /// Textured sprite centred at `center`, `scale` screen px per @1x px.
    pub fn sprite(&mut self, tex: &Tex, center: Vec2, scale: Vec2, rotation: f32, color: [f32; 4]) {
        if color[3] <= 0.0 {
            return;
        }
        self.sprites.push(SpriteInstance {
            center: center.into(),
            half: (tex.size * scale / 2.0).into(),
            uv: tex.uv,
            color,
            params: [0.0; 4],
            rotation,
            layer: tex.layer,
            kind: KIND_TEXTURE,
            flags: 0,
        });
    }

    /// Textured sprite whose point `origin` (0..1 of its size, (0, 0) = top
    /// left) is at `pos`.
    pub fn sprite_at(
        &mut self,
        tex: &Tex,
        pos: Vec2,
        origin: Vec2,
        scale: Vec2,
        rotation: f32,
        color: [f32; 4],
    ) {
        let size = tex.size * scale;
        let off = (Vec2::splat(0.5) - origin) * size;
        let (s, c) = rotation.sin_cos();
        let center = pos + Vec2::new(off.x * c - off.y * s, off.x * s + off.y * c);
        self.sprite(tex, center, scale, rotation, color);
    }

    /// Mark the last pushed sprite additive.
    pub fn additive(&mut self) {
        if let Some(s) = self.sprites.last_mut() {
            s.flags |= FLAG_ADDITIVE;
        }
    }

    /// Solid rectangle (screen px) with rounded corners.
    pub fn rect(&mut self, min: Vec2, max: Vec2, radius: f32, color: [f32; 4]) {
        if color[3] <= 0.0 {
            return;
        }
        self.sprites.push(SpriteInstance {
            center: ((min + max) / 2.0).into(),
            half: ((max - min) / 2.0).into(),
            uv: [0.0; 4],
            color,
            params: [radius, 0.0, 0.0, 0.0],
            rotation: 0.0,
            layer: 0,
            kind: KIND_RECT,
            flags: 0,
        });
    }

    /// Disc of radius `r` (screen px): `fraction` of it filled clockwise
    /// from the top, hollow inside `inner`.
    pub fn pie(&mut self, center: Vec2, r: f32, inner: f32, fraction: f32, color: [f32; 4]) {
        if color[3] <= 0.0 || fraction <= 0.0 {
            return;
        }
        let half = r + 1.0;
        self.sprites.push(SpriteInstance {
            center: center.into(),
            half: [half, half],
            uv: [0.0; 4],
            color,
            params: [fraction, inner, r, 0.0],
            rotation: 0.0,
            layer: 0,
            kind: KIND_PIE,
            flags: 0,
        });
    }

    /// Rectangle of half size `half` centred at `center`, turned clockwise by
    /// `rotation` radians.
    pub fn rotated_rect(
        &mut self,
        center: Vec2,
        half: Vec2,
        rotation: f32,
        radius: f32,
        color: [f32; 4],
    ) {
        if color[3] <= 0.0 {
            return;
        }
        self.sprites.push(SpriteInstance {
            center: center.into(),
            half: half.into(),
            uv: [0.0; 4],
            color,
            params: [radius, 0.0, 0.0, 0.0],
            rotation,
            layer: 0,
            kind: KIND_RECT,
            flags: 0,
        });
    }

    /// Soft glow disc of radius `r` (screen px).
    pub fn glow(&mut self, center: Vec2, r: f32, color: [f32; 4]) {
        if color[3] <= 0.0 || r <= 0.0 {
            return;
        }
        self.sprites.push(SpriteInstance {
            center: center.into(),
            half: [r, r],
            uv: [0.0; 4],
            color,
            params: [0.0; 4],
            rotation: 0.0,
            layer: 0,
            kind: KIND_GLOW,
            flags: 0,
        });
    }

    /// Darken everything outside a soft circle (flashlight).
    pub fn flashlight(&mut self, screen: Vec2, center: Vec2, radius: f32, soft: f32, alpha: f32) {
        self.sprites.push(SpriteInstance {
            center: (screen / 2.0).into(),
            half: (screen / 2.0).into(),
            uv: [0.0; 4],
            color: [0.0, 0.0, 0.0, alpha],
            params: [center.x, center.y, radius, soft],
            rotation: 0.0,
            layer: 0,
            kind: KIND_FLASHLIGHT,
            flags: 0,
        });
    }

    /// A slider body along `points` (screen px).
    pub fn body(&mut self, points: &[Vec2], style: &BodyStyle) {
        if points.is_empty() || style.alpha <= 0.0 {
            return;
        }
        self.flush();
        if self.bodies == MAX_BODIES {
            self.ops.push(DrawOp::ResetDepth);
            self.bodies = 0;
        }
        let slot = 1.0 / MAX_BODIES as f32;
        // Later bodies get nearer (smaller) depth slices so their prepass
        // always wins over earlier bodies.
        let base = 1.0 - slot * (self.bodies + 1) as f32 + slot * 0.05;
        let range = slot * 0.9;
        let stencil = self.bodies + 1;
        self.bodies += 1;
        let outer = darken(style.track, 0.1);
        let inner = lighten(style.track, 0.5);
        let seg = |p0: Vec2, p1: Vec2| BodySegment {
            p0: p0.into(),
            p1: p1.into(),
            misc: [style.radius, base, range, style.alpha],
            border: [style.border[0], style.border[1], style.border[2], 1.0],
            outer: [outer[0], outer[1], outer[2], 0.7],
            inner: [inner[0], inner[1], inner[2], 0.7],
        };
        let start = self.segments.len() as u32;
        for w in points.windows(2) {
            self.segments.push(seg(w[0], w[1]));
        }
        let last = *points.last().unwrap();
        self.segments.push(seg(last, last));
        let end = self.segments.len() as u32;
        self.ops.push(DrawOp::Body {
            range: start..end,
            stencil,
        });
    }

    /// Close the frame.
    pub fn finish(&mut self) {
        self.flush();
    }
}

/// osu!'s `Darken`: divide by (1 + amount).
fn darken(c: [f32; 3], amount: f32) -> [f32; 3] {
    let k = 1.0 + amount;
    [c[0] / k, c[1] / k, c[2] / k]
}

/// Lightening friendly to dark and saturated colours (as osu!'s legacy
/// slider body does).
fn lighten(c: [f32; 3], amount: f32) -> [f32; 3] {
    let a = amount * 0.5;
    c.map(|v| (v * (1.0 + 0.5 * a) + a).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_keep_order() {
        let mut f = FrameBuilder::default();
        f.background(Vec2::ZERO, Vec2::ONE, 0.2);
        f.rect(Vec2::ZERO, Vec2::ONE, 0.0, [1.0; 4]);
        f.rect(Vec2::ZERO, Vec2::ONE, 0.0, [1.0; 4]);
        let style = BodyStyle {
            radius: 10.0,
            alpha: 1.0,
            border: [1.0; 3],
            track: [0.5; 3],
        };
        f.body(&[Vec2::ZERO, Vec2::X, Vec2::ONE], &style);
        f.rect(Vec2::ZERO, Vec2::ONE, 0.0, [1.0; 4]);
        f.finish();
        assert_eq!(
            f.ops,
            vec![
                DrawOp::Sprites {
                    range: 0..1,
                    background: true
                },
                DrawOp::Sprites {
                    range: 1..3,
                    background: false
                },
                DrawOp::Body {
                    range: 0..3,
                    stencil: 1
                },
                DrawOp::Sprites {
                    range: 3..4,
                    background: false
                },
            ]
        );
    }

    #[test]
    fn many_bodies_reset_depth() {
        let mut f = FrameBuilder::default();
        let style = BodyStyle {
            radius: 10.0,
            alpha: 1.0,
            border: [1.0; 3],
            track: [0.5; 3],
        };
        for _ in 0..MAX_BODIES + 1 {
            f.body(&[Vec2::ZERO, Vec2::X], &style);
        }
        f.finish();
        assert_eq!(
            f.ops.iter().filter(|o| **o == DrawOp::ResetDepth).count(),
            1
        );
        let depths: Vec<f32> = f.segments.iter().map(|s| s.misc[1]).collect();
        assert!(depths[0] > depths[2]);
        assert!(depths.iter().all(|d| *d > 0.0 && *d < 1.0));
    }
}
