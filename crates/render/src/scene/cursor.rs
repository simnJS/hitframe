//! Cursor and cursor trail.

use std::f32::consts::TAU;

use glam::Vec2;

use super::{Scene, WHITE, clamp01, ease_out, rgba};
use crate::frame::FrameBuilder;

/// How long trail sprites last (ms).
const TRAIL_MS: f64 = 150.0;

impl Scene {
    pub(super) fn draw_cursor(&mut self, t: f64, fb: &mut FrameBuilder) {
        let Some(cursor) = self.assets.cursor else {
            return;
        };
        if self.sim.frames.is_empty() {
            return;
        }
        let scale = self.layout.hud_scale * self.settings.cursor_size.max(0.05);
        let state = self.sim.cursor_at(t);
        let pos = self.layout.osu_to_screen(state.pos);
        if self.settings.cursor_trail {
            self.draw_trail(t, scale, fb);
        }
        let ini = &self.assets.ini;
        let origin = if ini.cursor_centre {
            Vec2::splat(0.5)
        } else {
            Vec2::ZERO
        };

        let mut expand = 1.0;
        if ini.cursor_expand {
            let (pressed, since) = self.press.state(t);
            let k = ease_out(clamp01(since / 100.0));
            expand = if pressed {
                1.0 + 0.2 * k
            } else {
                1.2 - 0.2 * k
            };
        }
        let rotation = if ini.cursor_rotate {
            ((t / 10000.0).rem_euclid(1.0) as f32) * TAU
        } else {
            0.0
        };
        fb.sprite_at(
            &cursor,
            pos,
            origin,
            Vec2::splat(scale * expand),
            rotation,
            rgba(WHITE, 1.0),
        );
        if let Some(middle) = self.assets.cursor_middle {
            fb.sprite_at(
                &middle,
                pos,
                origin,
                Vec2::splat(scale),
                0.0,
                rgba(WHITE, 1.0),
            );
        }
    }

    fn draw_trail(&mut self, t: f64, scale: f32, fb: &mut FrameBuilder) {
        let Some(tex) = self.assets.cursor_trail else {
            return;
        };
        let ini = self.assets.ini.clone();
        let origin = if ini.cursor_centre {
            Vec2::splat(0.5)
        } else {
            Vec2::ZERO
        };
        let rotation = if ini.cursor_trail_rotate {
            ((t / 10000.0).rem_euclid(1.0) as f32) * TAU
        } else {
            0.0
        };
        let frames = &self.sim.frames;
        let from = t - TRAIL_MS;
        let lo = frames.partition_point(|f| f.time < from);
        let hi = frames.partition_point(|f| f.time <= t);
        self.trail.clear();
        if self.assets.cursor_middle.is_some() {
            // Continuous trail: sprites every few px along the recent path,
            // additive, fading with age.
            let mut path: Vec<(Vec2, f64)> = Vec::with_capacity(hi - lo + 2);
            path.push((self.sim.cursor_at(t).pos, t));
            for f in frames[lo..hi].iter().rev() {
                path.push((Vec2::new(f.x, f.y), f.time));
            }
            path.push((self.sim.cursor_at(from).pos, from));
            let spacing = (tex.size.x * scale / 2.5).max(1.0) / self.layout.playfield_scale;
            let mut carry = 0.0f32;
            for w in path.windows(2) {
                let ((a, ta), (b, tb)) = (w[0], w[1]);
                let len = a.distance(b);
                let mut d = carry;
                while d < len {
                    let k = d / len;
                    let p = a.lerp(b, k);
                    let age = t - (ta + (tb - ta) * k as f64);
                    self.trail.push((p, 1.0 - clamp01(age / TRAIL_MS)));
                    d += spacing;
                    if self.trail.len() > 400 {
                        break;
                    }
                }
                carry = d - len;
            }
            for &(p, a) in self.trail.iter().rev() {
                if a > 0.0 {
                    let pos = self.layout.osu_to_screen(p);
                    fb.sprite_at(
                        &tex,
                        pos,
                        origin,
                        Vec2::splat(scale),
                        rotation,
                        rgba(WHITE, a),
                    );
                    fb.additive();
                }
            }
        } else {
            // Disjoint trail: one sprite per ~16 ms of cursor history.
            let mut last = f64::NEG_INFINITY;
            for f in &frames[lo..hi] {
                if f.time - last < 16.0 {
                    continue;
                }
                last = f.time;
                let a = 1.0 - clamp01((t - f.time) / TRAIL_MS);
                if a > 0.0 {
                    let pos = self.layout.osu_to_screen(Vec2::new(f.x, f.y));
                    fb.sprite_at(
                        &tex,
                        pos,
                        origin,
                        Vec2::splat(scale),
                        rotation,
                        rgba(WHITE, a),
                    );
                }
            }
        }
    }
}
