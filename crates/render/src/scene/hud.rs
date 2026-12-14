//! HUD in the 768-unit-high skin space (taller or shorter with the HUD size
//! setting): HP bar, score, accuracy, progress pie, combo, key overlay, hit
//! error meter and unstable rate, pp, judgment counts, mods, play info,
//! strain graph and aim error meter.

use std::f32::consts::FRAC_PI_2;

use glam::Vec2;

use super::{Scene, WHITE, clamp01, ease_out, rgb, rgba};
use crate::assets::{TEXT_LARGE, TEXT_MEDIUM, TEXT_SMALL};
use crate::frame::FrameBuilder;

pub(super) const COLOR_300: [f32; 3] = [50.0 / 255.0, 188.0 / 255.0, 231.0 / 255.0];
pub(super) const COLOR_100: [f32; 3] = [87.0 / 255.0, 227.0 / 255.0, 19.0 / 255.0];
pub(super) const COLOR_50: [f32; 3] = [218.0 / 255.0, 174.0 / 255.0, 70.0 / 255.0];
pub(super) const COLOR_MISS: [f32; 3] = [1.0, 0.25, 0.25];
const KEY_COLOR: [f32; 3] = [1.0, 222.0 / 255.0, 0.0];
const MOUSE_COLOR: [f32; 3] = [248.0 / 255.0, 0.0, 158.0 / 255.0];
/// How long hit error ticks stay visible (ms).
const TICK_LIFETIME: f64 = 4000.0;
/// Hit error meter: HUD units per ms of error.
const HIT_ERROR_UNIT: f32 = 0.8;

impl Scene {
    /// HUD units -> screen px.
    fn hud(&self, x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y) * self.layout.hud_scale
    }

    /// Value that eases from the previous stats entry to the current one.
    fn smoothed_stat(&self, t: f64, ms: f64, f: impl Fn(&osu_sim::Stats) -> f64) -> f64 {
        let stats = &self.sim.stats;
        let i = stats.partition_point(|(time, _)| *time <= t);
        let start = osu_sim::Stats {
            accuracy: 1.0,
            hp: 1.0,
            ..Default::default()
        };
        let cur = if i == 0 {
            f(&start)
        } else {
            f(&stats[i - 1].1)
        };
        if i == 0 {
            return cur;
        }
        let prev = if i >= 2 {
            f(&stats[i - 2].1)
        } else {
            f(&start)
        };
        let k = ease_out(clamp01((t - stats[i - 1].0) / ms)) as f64;
        prev + (cur - prev) * k
    }

    fn combo_at(&self, t: f64) -> (u32, f64) {
        let i = self.combo_changes.partition_point(|c| c.0 <= t);
        if i == 0 {
            (0, f64::NEG_INFINITY)
        } else {
            let (time, combo) = self.combo_changes[i - 1];
            (combo, time)
        }
    }

    pub(super) fn draw_hud(&self, t: f64, fb: &mut FrameBuilder) {
        let hud = &self.settings.hud;
        if hud.strain_graph {
            self.draw_strain_graph(t, fb, hud.progress);
        }
        if hud.hp_bar {
            self.draw_hp_bar(t, fb);
        }
        let mut right_y = 0.0;
        if hud.score {
            right_y = self.draw_score(t, fb);
        }
        if hud.accuracy || hud.progress {
            right_y = self.draw_accuracy(t, fb, right_y, hud.accuracy, hud.progress);
        }
        if hud.mods {
            right_y = self.draw_mods(fb, right_y + 6.0);
        }
        if hud.pp_counter {
            let pp = self.sim.pp_at(t);
            let f = &self.assets.text.bold_large;
            let pos = self.hud(self.layout.hud_width - 12.0, right_y + 4.0);
            f.draw(
                fb,
                &format!("{pp:.0}pp"),
                pos,
                Vec2::new(1.0, 0.0),
                TEXT_LARGE * self.layout.hud_scale,
                rgba(WHITE, 0.95),
                true,
            );
        }
        if hud.play_info {
            self.draw_play_info(fb);
        }
        if hud.combo {
            self.draw_combo(t, fb);
        }
        let mut keys_bottom = 384.0;
        if hud.key_overlay {
            keys_bottom = self.draw_key_overlay(t, fb);
        }
        if hud.judgment_counter {
            self.draw_judgment_counter(t, fb, keys_bottom + 16.0);
        }
        if hud.hit_error_meter {
            self.draw_hit_error_meter(t, fb);
        }
        if hud.unstable_rate {
            self.draw_unstable_rate(t, fb);
        }
        if hud.aim_error_meter {
            self.draw_aim_error_meter(t, fb);
        }
    }

    /// Opacity of the meters at the bottom: in while objects come, out after
    /// the last one.
    fn meter_alpha(&self, t: f64) -> f32 {
        let d = &self.sim.difficulty;
        let first = self.sim.first_object_time();
        let last = self.sim.last_object_time();
        clamp01((t - (first - d.preempt)) / 500.0) * (1.0 - clamp01((t - last - 1500.0) / 500.0))
    }

    /// Unstable rate so far, right of the hit error meter.
    fn draw_unstable_rate(&self, t: f64, fb: &mut FrameBuilder) {
        let alpha = self.meter_alpha(t);
        if alpha <= 0.0 {
            return;
        }
        let n = self.hit_ticks.partition_point(|h| h.time <= t);
        let ur = if n == 0 {
            0.0
        } else {
            self.unstable_rate[n - 1]
        };
        let d = &self.sim.difficulty;
        let x = self.layout.hud_width / 2.0 + d.window_50 as f32 * HIT_ERROR_UNIT + 12.0;
        let y = self.layout.hud_height - 14.0;
        let f = &self.assets.text.bold_small;
        f.draw(
            fb,
            &format!("{ur:.2} UR"),
            self.hud(x, y),
            Vec2::new(0.0, 0.5),
            TEXT_SMALL * self.layout.hud_scale,
            rgba(WHITE, 0.95 * alpha),
            true,
        );
    }

    /// Filled strain graph along the bottom edge, brighter where the play
    /// has been, with a thin progress bar on top when `progress`.
    fn draw_strain_graph(&self, t: f64, fb: &mut FrameBuilder, progress: bool) {
        let cols = &self.strain_columns;
        if cols.is_empty() {
            return;
        }
        let first = self.sim.first_object_time();
        let last = self.sim.last_object_time();
        let k = clamp01((t - first) / (last - first).max(1.0));
        let (w, bottom) = (self.layout.hud_width, self.layout.hud_height);
        let height = 46.0;
        let step = w / cols.len() as f32;
        let played = k * w;
        for (i, c) in cols.iter().enumerate() {
            let (x0, x1) = (i as f32 * step, (i + 1) as f32 * step);
            let top = bottom - height * c.max(0.02);
            if x1 <= played {
                fb.rect(
                    self.hud(x0, top),
                    self.hud(x1, bottom),
                    0.0,
                    rgba(WHITE, 0.3),
                );
            } else if x0 >= played {
                fb.rect(
                    self.hud(x0, top),
                    self.hud(x1, bottom),
                    0.0,
                    rgba(WHITE, 0.12),
                );
            } else {
                fb.rect(
                    self.hud(x0, top),
                    self.hud(played, bottom),
                    0.0,
                    rgba(WHITE, 0.3),
                );
                fb.rect(
                    self.hud(played, top),
                    self.hud(x1, bottom),
                    0.0,
                    rgba(WHITE, 0.12),
                );
            }
        }
        if progress {
            fb.rect(
                self.hud(0.0, bottom - 3.0),
                self.hud(played, bottom),
                0.0,
                rgba(WHITE, 0.85),
            );
        }
    }

    /// Where recent hits landed relative to the circle centres: dots in a
    /// circle of one radius, bottom right.
    fn draw_aim_error_meter(&self, t: f64, fb: &mut FrameBuilder) {
        let alpha = self.meter_alpha(t);
        if alpha <= 0.0 {
            return;
        }
        let hs = self.layout.hud_scale;
        let r = 44.0;
        let c = self.hud(
            self.layout.hud_width - r - 16.0,
            self.layout.hud_height - r - 40.0,
        );
        fb.pie(c, (r + 6.0) * hs, 0.0, 1.0, [0.0, 0.0, 0.0, 0.45 * alpha]);
        fb.pie(c, r * hs, (r - 1.5) * hs, 1.0, rgba(WHITE, 0.6 * alpha));
        fb.pie(
            c,
            r * 0.5 * hs,
            (r * 0.5 - 1.0) * hs,
            1.0,
            rgba(WHITE, 0.3 * alpha),
        );
        fb.rect(
            c - Vec2::new(r, 0.5) * hs,
            c + Vec2::new(r, 0.5) * hs,
            0.0,
            rgba(WHITE, 0.3 * alpha),
        );
        fb.rect(
            c - Vec2::new(0.5, r) * hs,
            c + Vec2::new(0.5, r) * hs,
            0.0,
            rgba(WHITE, 0.3 * alpha),
        );
        let lo = self
            .aim_hits
            .partition_point(|h| h.time < t - TICK_LIFETIME);
        let hi = self.aim_hits.partition_point(|h| h.time <= t);
        let mut sum = Vec2::ZERO;
        for h in &self.aim_hits[lo..hi] {
            let age = t - h.time;
            let a = (1.0 - clamp01(age / TICK_LIFETIME)) * 0.9 * alpha;
            let color = match h.judgment {
                osu_sim::Judgment::Great => COLOR_300,
                osu_sim::Judgment::Ok => COLOR_100,
                osu_sim::Judgment::Meh => COLOR_50,
                osu_sim::Judgment::Miss => COLOR_MISS,
            };
            let p = c + h.offset.clamp_length_max(1.15) * r * hs;
            fb.pie(p, 2.2 * hs, 0.0, 1.0, rgba(color, a));
            sum += h.offset;
        }
        let n = hi - lo;
        if n > 0 {
            // Average of the recent hits: a small white cross.
            let p = c + (sum / n as f32).clamp_length_max(1.15) * r * hs;
            let (l, w) = (5.0 * hs, 0.9 * hs);
            fb.rect(
                p - Vec2::new(l, w),
                p + Vec2::new(l, w),
                0.0,
                rgba(WHITE, alpha),
            );
            fb.rect(
                p - Vec2::new(w, l),
                p + Vec2::new(w, l),
                0.0,
                rgba(WHITE, alpha),
            );
        }
    }

    fn draw_hp_bar(&self, t: f64, fb: &mut FrameBuilder) {
        let a = &self.assets;
        let hs = self.layout.hud_scale;
        let hp = self.smoothed_stat(t, 200.0, |s| s.hp).clamp(0.0, 1.0) as f32;
        let s = Vec2::splat(hs);
        if let Some(bg) = a.scorebar_bg {
            fb.sprite_at(&bg, Vec2::ZERO, Vec2::ZERO, s, 0.0, rgba(WHITE, 1.0));
        }
        let new_style = a.scorebar_marker.is_some();
        let fill_pos = if new_style {
            Vec2::new(7.5, 7.8) * 1.6
        } else {
            Vec2::new(3.0, 10.0) * 1.6
        };
        let Some(colour) = a.scorebar_colour.frame(t, 1000.0 / 60.0, true).copied() else {
            // No skin bar: a plain one.
            let w = 400.0;
            fb.rect(
                self.hud(10.0, 10.0),
                self.hud(10.0 + w, 22.0),
                4.0 * hs,
                [0.0, 0.0, 0.0, 0.5],
            );
            fb.rect(
                self.hud(10.0, 10.0),
                self.hud(10.0 + w * hp, 22.0),
                4.0 * hs,
                rgba(WHITE, 0.9),
            );
            return;
        };
        if hp > 0.0 {
            let crop = colour.crop(0.0, 0.0, hp, 1.0);
            fb.sprite_at(&crop, fill_pos * hs, Vec2::ZERO, s, 0.0, rgba(WHITE, 1.0));
        }
        let end = (fill_pos + Vec2::new(colour.size.x * hp, colour.size.y / 2.0)) * hs;
        if new_style {
            if let Some(m) = a.scorebar_marker {
                fb.sprite(&m, end, s, 0.0, rgba(WHITE, 1.0));
                fb.additive();
            }
        } else {
            let ki = if hp < 0.2 {
                a.scorebar_kidanger2.or(a.scorebar_ki)
            } else if hp < 0.5 {
                a.scorebar_kidanger.or(a.scorebar_ki)
            } else {
                a.scorebar_ki
            };
            if let Some(k) = ki {
                fb.sprite(&k, end, s, 0.0, rgba(WHITE, 1.0));
            }
        }
    }

    /// Returns the bottom of the score (HUD units).
    fn draw_score(&self, t: f64, fb: &mut FrameBuilder) -> f32 {
        let hs = self.layout.hud_scale;
        let score = self
            .smoothed_stat(t, 300.0, |s| s.score as f64)
            .round()
            .max(0.0) as u64;
        let text = format!("{score:08}");
        let font = &self.assets.score_font;
        let pos = self.hud(self.layout.hud_width - 4.0, 0.0);
        if font.covers(&text) {
            let scale = 0.96;
            font.draw(
                fb,
                &text,
                pos,
                Vec2::new(1.0, 0.0),
                scale * hs,
                rgba(WHITE, 1.0),
            );
            font.measure(&text).y * scale
        } else {
            let f = &self.assets.text.bold_large;
            let size = 48.0;
            f.draw(
                fb,
                &text,
                pos,
                Vec2::new(1.0, 0.0),
                size * hs,
                rgba(WHITE, 1.0),
                true,
            );
            f.line_height(size * hs) / hs
        }
    }

    /// Accuracy and the progress pie left of it; returns their bottom.
    fn draw_accuracy(
        &self,
        t: f64,
        fb: &mut FrameBuilder,
        top: f32,
        accuracy: bool,
        progress: bool,
    ) -> f32 {
        let hs = self.layout.hud_scale;
        let acc = self.smoothed_stat(t, 200.0, |s| s.accuracy) * 100.0;
        let text = format!("{acc:.2}%");
        let font = &self.assets.score_font;
        let y = top + 4.0;
        let right = self.layout.hud_width - 4.0;
        let (w, h) = if font.covers(&text) {
            let scale = 0.6 * 0.96;
            let size = font.measure(&text) * scale;
            if accuracy {
                font.draw(
                    fb,
                    &text,
                    self.hud(right, y),
                    Vec2::new(1.0, 0.0),
                    scale * hs,
                    rgba(WHITE, 1.0),
                );
            }
            (size.x, size.y)
        } else {
            let f = &self.assets.text.bold_medium;
            if accuracy {
                f.draw(
                    fb,
                    &text,
                    self.hud(right, y),
                    Vec2::new(1.0, 0.0),
                    TEXT_MEDIUM * hs,
                    rgba(WHITE, 1.0),
                    true,
                );
            }
            (
                f.width(&text, TEXT_MEDIUM * hs) / hs,
                f.line_height(TEXT_MEDIUM * hs) / hs,
            )
        };
        if progress {
            let first = self.sim.first_object_time();
            let last = self.sim.last_object_time();
            let r = 13.0;
            let x = if accuracy {
                right - w - 10.0 - r
            } else {
                right - r
            };
            let center = self.hud(x, y + h / 2.0);
            fb.pie(center, (r + 1.5) * hs, 0.0, 1.0, [0.0, 0.0, 0.0, 0.35]);
            if t < first {
                // Lead-in: green, filling up to the first object.
                let start = (first - 5000.0).min(0.0);
                let k = clamp01((t - start) / (first - start).max(1.0));
                fb.pie(center, r * hs, 0.0, k, [0.6, 0.8, 0.2, 0.8]);
            } else {
                let k = clamp01((t - first) / (last - first).max(1.0));
                fb.pie(center, r * hs, 0.0, k, [0.85, 0.85, 0.85, 0.8]);
            }
            fb.pie(
                center,
                (r + 1.5) * hs,
                (r - 0.5) * hs,
                1.0,
                rgba(WHITE, 0.9),
            );
        }
        y + h
    }

    fn draw_mods(&self, fb: &mut FrameBuilder, top: f32) -> f32 {
        if self.mods.is_empty() {
            return top;
        }
        let hs = self.layout.hud_scale;
        let mut right = self.layout.hud_width - 8.0;
        let mut bottom = top;
        let f = &self.assets.text.bold_small;
        for m in self.mods.iter().rev() {
            match self.assets.mod_icons.get(m.as_str()) {
                Some(icon) => {
                    let s = 0.6;
                    fb.sprite_at(
                        icon,
                        self.hud(right, top),
                        Vec2::new(1.0, 0.0),
                        Vec2::splat(s * hs),
                        0.0,
                        rgba(WHITE, 1.0),
                    );
                    right -= icon.size.x * s * 0.75;
                    bottom = bottom.max(top + icon.size.y * s);
                }
                None => {
                    let w = f.width(m, TEXT_SMALL * hs) / hs + 12.0;
                    let h = 22.0;
                    fb.rect(
                        self.hud(right - w, top),
                        self.hud(right, top + h),
                        5.0 * hs,
                        [0.15, 0.15, 0.2, 0.85],
                    );
                    f.draw(
                        fb,
                        m,
                        self.hud(right - w / 2.0, top + h / 2.0),
                        Vec2::splat(0.5),
                        TEXT_SMALL * hs,
                        rgba(WHITE, 1.0),
                        false,
                    );
                    right -= w + 4.0;
                    bottom = bottom.max(top + h);
                }
            }
        }
        bottom
    }

    fn draw_play_info(&self, fb: &mut FrameBuilder) {
        let hs = self.layout.hud_scale;
        let top = self
            .assets
            .scorebar_bg
            .map(|b| b.size.y)
            .unwrap_or(30.0)
            .min(90.0)
            + 6.0;
        let [player, song] = &self.play_info;
        let mut y = top;
        if !player.is_empty() {
            let f = &self.assets.text.bold_medium;
            f.draw(
                fb,
                player,
                self.hud(12.0, y),
                Vec2::ZERO,
                TEXT_MEDIUM * hs,
                rgba(WHITE, 0.95),
                true,
            );
            y += f.line_height(TEXT_MEDIUM * hs) / hs;
        }
        let f = &self.assets.text.small;
        f.draw(
            fb,
            song,
            self.hud(12.0, y),
            Vec2::ZERO,
            TEXT_SMALL * hs,
            rgba(WHITE, 0.85),
            true,
        );
    }

    fn draw_combo(&self, t: f64, fb: &mut FrameBuilder) {
        let hs = self.layout.hud_scale;
        let (combo, changed) = self.combo_at(t);
        // The main counter catches up when the pop-out finishes (300 ms).
        let (shown, shown_changed) = {
            let (c, at) = self.combo_at(t - 300.0);
            if combo < c {
                (combo, changed)
            } else {
                (c, at + 300.0)
            }
        };
        let font = &self.assets.combo_font;
        let pos = self.hud(6.0, self.layout.hud_height - 4.0);
        let base = 1.28;
        let text = format!("{shown}x");
        let small_pop = 1.0 + 0.1 * (1.0 - clamp01((t - shown_changed) / 100.0));
        if font.covers(&text) {
            font.draw(
                fb,
                &text,
                pos,
                Vec2::new(0.0, 1.0),
                base * small_pop * hs,
                rgba(WHITE, 1.0),
            );
        } else {
            let f = &self.assets.text.bold_large;
            f.draw(
                fb,
                &text,
                pos,
                Vec2::new(0.0, 1.0),
                52.0 * small_pop * hs,
                rgba(WHITE, 1.0),
                true,
            );
        }
        // Pop-out of the new value.
        let k = clamp01((t - changed) / 300.0);
        if combo > 0 && k < 1.0 && combo > shown {
            let text = format!("{combo}x");
            let s = 1.56 - 0.56 * k;
            let alpha = 0.6 * (1.0 - k);
            if font.covers(&text) {
                font.draw(
                    fb,
                    &text,
                    pos,
                    Vec2::new(0.0, 1.0),
                    base * s * hs,
                    rgba(WHITE, alpha),
                );
            } else {
                let f = &self.assets.text.bold_large;
                f.draw(
                    fb,
                    &text,
                    pos,
                    Vec2::new(0.0, 1.0),
                    52.0 * s * hs,
                    rgba(WHITE, alpha),
                    false,
                );
            }
        }
    }

    /// Returns the bottom of the overlay (HUD units).
    fn draw_key_overlay(&self, t: f64, fb: &mut FrameBuilder) -> f32 {
        let a = &self.assets;
        let hs = self.layout.hud_scale;
        let right = self.layout.hud_width;
        // Background: a horizontal bar turned 90 degrees, along the right edge.
        let (len, thick) = a
            .input_background
            .map(|b| (b.size.x * 1.05, b.size.y))
            .unwrap_or((200.0, 48.0));
        let top = self.layout.hud_height * 0.5 - len / 2.0 - 20.0;
        let x = right - thick / 2.0;
        if let Some(bg) = a.input_background {
            fb.sprite(
                &bg,
                self.hud(x, top + len / 2.0),
                Vec2::new(1.05 * hs, hs),
                FRAC_PI_2,
                rgba(WHITE, 1.0),
            );
        }
        let labels = ["K1", "K2", "M1", "M2"];
        let margin = len * 0.07;
        let step = (len - 2.0 * margin) / 4.0;
        let text_color = rgb(a.ini.input_overlay_text);
        for (k, label) in labels.iter().enumerate() {
            let center = Vec2::new(x, top + margin + step * (k as f32 + 0.5));
            let track = &self.keys[k];
            let (pressed, since) = track.state(t);
            let anim = ease_out(clamp01(since / 50.0));
            let scale = if pressed {
                1.0 - 0.2 * anim
            } else {
                0.8 + 0.2 * anim
            };
            let color = if pressed {
                if k < 2 { KEY_COLOR } else { MOUSE_COLOR }
            } else {
                WHITE
            };
            let key_size = match a.input_key {
                Some(key) => {
                    fb.sprite(
                        &key,
                        self.hud(center.x, center.y),
                        Vec2::splat(scale * hs),
                        0.0,
                        rgba(color, 1.0),
                    );
                    key.size.y
                }
                None => {
                    let h = step * 0.85 * scale / 2.0;
                    fb.rect(
                        self.hud(center.x - h, center.y - h),
                        self.hud(center.x + h, center.y + h),
                        6.0 * hs,
                        rgba(color, 0.85),
                    );
                    step * 0.85
                }
            };
            let count = track.count(t);
            let text = if count == 0 {
                label.to_string()
            } else {
                count.to_string()
            };
            let f = &a.text.bold_small;
            let size = (TEXT_SMALL * scale).min(key_size * 0.45) * hs;
            let tc = if a.input_key.is_some() {
                text_color
            } else {
                [0.0, 0.0, 0.0]
            };
            f.draw(
                fb,
                &text,
                self.hud(center.x, center.y),
                Vec2::splat(0.5),
                size,
                rgba(tc, 1.0),
                false,
            );
        }
        top + len
    }

    fn draw_judgment_counter(&self, t: f64, fb: &mut FrameBuilder, top: f32) {
        let hs = self.layout.hud_scale;
        let s = self.sim.stats_at(t);
        let rows = [
            ("300", s.n300, COLOR_300),
            ("100", s.n100, COLOR_100),
            ("50", s.n50, COLOR_50),
            ("X", s.nmiss, COLOR_MISS),
        ];
        let w = 76.0;
        let h = 24.0;
        let right = self.layout.hud_width - 6.0;
        let f = &self.assets.text.bold_small;
        for (k, (label, n, color)) in rows.iter().enumerate() {
            let y = top + k as f32 * (h + 4.0);
            fb.rect(
                self.hud(right - w, y),
                self.hud(right, y + h),
                5.0 * hs,
                [0.0, 0.0, 0.0, 0.45],
            );
            fb.rect(
                self.hud(right - w, y),
                self.hud(right - w + 4.0, y + h),
                2.0 * hs,
                rgba(*color, 1.0),
            );
            f.draw(
                fb,
                label,
                self.hud(right - w + 10.0, y + h / 2.0),
                Vec2::new(0.0, 0.5),
                TEXT_SMALL * hs,
                rgba(*color, 1.0),
                false,
            );
            f.draw(
                fb,
                &n.to_string(),
                self.hud(right - 8.0, y + h / 2.0),
                Vec2::new(1.0, 0.5),
                TEXT_SMALL * hs,
                rgba(WHITE, 1.0),
                false,
            );
        }
    }

    fn draw_hit_error_meter(&self, t: f64, fb: &mut FrameBuilder) {
        let d = &self.sim.difficulty;
        let alpha = self.meter_alpha(t);
        if alpha <= 0.0 {
            return;
        }
        let hs = self.layout.hud_scale;
        let unit = HIT_ERROR_UNIT;
        let cx = self.layout.hud_width / 2.0;
        let cy = self.layout.hud_height - 14.0;
        let bar = |fb: &mut FrameBuilder, window: f64, color: [f32; 3], h: f32| {
            let half = window as f32 * unit;
            fb.rect(
                self.hud(cx - half, cy - h / 2.0),
                self.hud(cx + half, cy + h / 2.0),
                0.0,
                rgba(color, 0.8 * alpha),
            );
        };
        bar(fb, d.window_50, COLOR_50, 5.0);
        bar(fb, d.window_100, COLOR_100, 5.0);
        bar(fb, d.window_300, COLOR_300, 5.0);
        // Ticks of recent hits, fading.
        let lo = self
            .hit_ticks
            .partition_point(|h| h.time < t - TICK_LIFETIME);
        let hi = self.hit_ticks.partition_point(|h| h.time <= t);
        let mut sum = 0.0;
        let mut n = 0;
        for h in &self.hit_ticks[lo..hi] {
            let age = t - h.time;
            let a = (1.0 - clamp01(age / TICK_LIFETIME)) * 0.8 * alpha;
            let e = h.error.abs();
            let color = if e <= d.window_300 {
                COLOR_300
            } else if e <= d.window_100 {
                COLOR_100
            } else {
                COLOR_50
            };
            let x = cx + (h.error.clamp(-d.window_50, d.window_50) as f32) * unit;
            fb.rect(
                self.hud(x - 1.0, cy - 10.0),
                self.hud(x + 1.0, cy + 10.0),
                0.0,
                rgba(color, a),
            );
            sum += h.error;
            n += 1;
        }
        // Centre line, and the average of recent hits.
        fb.rect(
            self.hud(cx - 1.5, cy - 12.0),
            self.hud(cx + 1.5, cy + 12.0),
            0.0,
            rgba(WHITE, alpha),
        );
        if n > 0 {
            let avg = (sum / n as f64).clamp(-d.window_50, d.window_50) as f32;
            let x = cx + avg * unit;
            let c = self.hud(x, cy - 17.0);
            let r = 4.0 * hs;
            fb.push(crate::frame::SpriteInstance {
                center: c.into(),
                half: [r, r],
                uv: [0.0; 4],
                color: rgba(WHITE, alpha),
                params: [1.0 * hs, 0.0, 0.0, 0.0],
                rotation: std::f32::consts::FRAC_PI_4,
                layer: 0,
                kind: crate::frame::KIND_RECT,
                flags: 0,
            });
        }
    }
}
