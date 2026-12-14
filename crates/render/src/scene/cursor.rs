//! Cursor, cursor trail and click ripples.

use std::f32::consts::TAU;

use glam::Vec2;

use super::{Scene, WHITE, clamp01, ease_out, hue, rgba};
use crate::frame::FrameBuilder;

/// How long trail sprites last (ms) at trail length 1.
const TRAIL_MS: f64 = 150.0;
/// Most sprites in a continuous trail at trail length 1.
const TRAIL_SPRITES: usize = 400;
/// Click ripple lifetime.
const RIPPLE_MS: f64 = 600.0;
/// Rainbow cursor: one turn of the colour wheel per this many ms.
const RAINBOW_MS: f64 = 2000.0;

impl Scene {
    /// Cursor tint at map time `t` (rainbow, else white).
    fn cursor_color(&self, t: f64) -> [f32; 3] {
        if self.settings.cursor_rainbow {
            hue(t / RAINBOW_MS)
        } else {
            WHITE
        }
    }

    pub(super) fn draw_cursor(&mut self, t: f64, fb: &mut FrameBuilder) {
        let Some(cursor) = self.assets.cursor else {
            return;
        };
        if self.sim.frames.is_empty() {
            return;
        }
        let scale = self.layout.skin_scale * self.settings.cursor_size * self.cursor_cs_scale;
        let state = self.sim.cursor_at(t);
        let pos = self.layout.osu_to_screen(state.pos);
        if self.settings.cursor_ripples {
            self.draw_ripples(t, cursor.size.x * scale, fb);
        }
        if self.settings.cursor_trail {
            self.draw_trail(t, scale, fb);
        }
        let ini = self.assets.cursor_ini;
        let origin = if ini.centre {
            Vec2::splat(0.5)
        } else {
            Vec2::ZERO
        };

        let mut expand = 1.0;
        if ini.expand {
            let (pressed, since) = self.press.state(t);
            let k = ease_out(clamp01(since / 100.0));
            expand = if pressed {
                1.0 + 0.2 * k
            } else {
                1.2 - 0.2 * k
            };
        }
        let rotation = if ini.rotate {
            ((t / 10000.0).rem_euclid(1.0) as f32) * TAU
        } else {
            0.0
        };
        let color = self.cursor_color(t);
        fb.sprite_at(
            &cursor,
            pos,
            origin,
            Vec2::splat(scale * expand),
            rotation,
            rgba(color, 1.0),
        );
        if let Some(middle) = self.assets.cursor_middle {
            fb.sprite_at(
                &middle,
                pos,
                origin,
                Vec2::splat(scale),
                0.0,
                rgba(color, 1.0),
            );
        }
    }

    /// Expanding rings where the cursor was at each key press.
    fn draw_ripples(&self, t: f64, cursor_px: f32, fb: &mut FrameBuilder) {
        let lo = self.presses.partition_point(|p| p.0 < t - RIPPLE_MS);
        let hi = self.presses.partition_point(|p| p.0 <= t);
        let base = (cursor_px * 0.5).max(4.0);
        for &(time, at) in &self.presses[lo..hi] {
            let k = clamp01((t - time) / RIPPLE_MS);
            let r = base * (1.0 + 2.5 * ease_out(k));
            let width = (base * 0.22).max(2.0) * (1.0 - 0.5 * k);
            let color = self.cursor_color(time);
            fb.pie(
                self.layout.osu_to_screen(at),
                r,
                (r - width).max(0.0),
                1.0,
                rgba(color, 0.7 * (1.0 - k)),
            );
        }
    }

    fn draw_trail(&mut self, t: f64, scale: f32, fb: &mut FrameBuilder) {
        let Some(tex) = self.assets.cursor_trail else {
            return;
        };
        let ini = self.assets.cursor_ini;
        let origin = if ini.centre {
            Vec2::splat(0.5)
        } else {
            Vec2::ZERO
        };
        let rotation = if ini.trail_rotate {
            ((t / 10000.0).rem_euclid(1.0) as f32) * TAU
        } else {
            0.0
        };
        let length = self.settings.cursor_trail_length as f64;
        let trail_ms = TRAIL_MS * length;
        let glow = self.settings.cursor_trail_glow;
        // Glow discs around the trail sprites' centres.
        let glow_r = tex.size.x.max(tex.size.y) * scale * 0.9;
        let glow_offset = (Vec2::splat(0.5) - origin) * tex.size * scale;
        let frames = &self.sim.frames;
        let from = t - trail_ms;
        let lo = frames.partition_point(|f| f.time < from);
        let hi = frames.partition_point(|f| f.time <= t);
        self.trail.clear();
        if self.assets.cursor_middle.is_some() {
            // Continuous trail: sprites every few px along the recent path,
            // additive, fading with age.
            let path = &mut self.trail_path;
            path.clear();
            path.push((self.sim.cursor_at(t).pos, t));
            for f in frames[lo..hi].iter().rev() {
                path.push((Vec2::new(f.x, f.y), f.time));
            }
            path.push((self.sim.cursor_at(from).pos, from));
            let spacing = (tex.size.x * scale / 2.5).max(1.0) / self.layout.playfield_scale;
            let cap = (TRAIL_SPRITES as f64 * length) as usize;
            let mut carry = 0.0f32;
            'path: for w in path.windows(2) {
                let ((a, ta), (b, tb)) = (w[0], w[1]);
                let len = a.distance(b);
                let mut d = carry;
                while d < len {
                    let k = d / len;
                    let p = a.lerp(b, k);
                    let age = t - (ta + (tb - ta) * k as f64);
                    self.trail.push((p, 1.0 - clamp01(age / trail_ms)));
                    d += spacing;
                    if self.trail.len() > cap {
                        break 'path;
                    }
                }
                carry = d - len;
            }
            let n = self.trail.len();
            for (i, &(p, a)) in self.trail.iter().rev().enumerate() {
                if a <= 0.0 {
                    continue;
                }
                let pos = self.layout.osu_to_screen(p);
                // Sprite time, for the rainbow: newest last.
                let when = t - (1.0 - a as f64) * trail_ms;
                let color = if self.settings.cursor_rainbow {
                    hue(when / RAINBOW_MS)
                } else {
                    WHITE
                };
                if glow && (n - i).is_multiple_of(3) {
                    fb.glow(pos + glow_offset, glow_r, rgba(color, 0.22 * a));
                    fb.additive();
                }
                fb.sprite_at(
                    &tex,
                    pos,
                    origin,
                    Vec2::splat(scale),
                    rotation,
                    rgba(color, a),
                );
                fb.additive();
            }
        } else {
            // Disjoint trail: one sprite per ~16 ms of cursor history.
            let mut last = f64::NEG_INFINITY;
            for f in &frames[lo..hi] {
                if f.time - last < 16.0 {
                    continue;
                }
                last = f.time;
                let a = 1.0 - clamp01((t - f.time) / trail_ms);
                if a > 0.0 {
                    let pos = self.layout.osu_to_screen(Vec2::new(f.x, f.y));
                    let color = if self.settings.cursor_rainbow {
                        hue(f.time / RAINBOW_MS)
                    } else {
                        WHITE
                    };
                    if glow {
                        fb.glow(pos + glow_offset, glow_r, rgba(color, 0.3 * a));
                        fb.additive();
                    }
                    fb.sprite_at(
                        &tex,
                        pos,
                        origin,
                        Vec2::splat(scale),
                        rotation,
                        rgba(color, a),
                    );
                }
            }
        }
    }
}
