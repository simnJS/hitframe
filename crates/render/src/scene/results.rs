//! Results screen after the play: grade letter (skin `ranking-*`), score,
//! accuracy, max combo, judgment counts, pp, unstable rate, mods, player,
//! map and a hit error histogram, over the dimmed background.
//!
//! Its map-time range starts one second (video time) after the play ends;
//! the play fades to black over its first 300 ms (video time), then the
//! results fade in.

use std::ops::Range;

use glam::Vec2;
use osu_sim::{Grade, Simulation};

use super::hud::{COLOR_50, COLOR_100, COLOR_300, COLOR_MISS};
use super::{HitTick, Scene, WHITE, clamp01, rgba};
use crate::RenderSettings;
use crate::assets::{TEXT_MEDIUM, TEXT_SMALL};
use crate::frame::FrameBuilder;

/// Video ms between the end of the play and the results screen.
const DELAY_MS: f64 = 1000.0;
/// Video ms of the fade to black, then of the fade in.
const FADE_MS: f64 = 300.0;
/// Bins of the hit error histogram.
const BINS: usize = 41;

/// Everything the results screen shows, formatted once.
pub(super) struct Results {
    /// Map-time range, `None` without a results screen.
    pub range: Option<Range<f64>>,
    /// Map ms of each fade.
    pub fade_ms: f64,
    grade: usize,
    grade_text: &'static str,
    score: String,
    accuracy: String,
    combo: String,
    counts: [String; 4],
    pp: String,
    unstable_rate: String,
    error: String,
    title: String,
    player: String,
    /// Hits per bin over `-window_50..=window_50`, normalised to the fullest.
    histogram: [f32; BINS],
}

impl Results {
    pub fn new(
        sim: &Simulation,
        settings: &RenderSettings,
        play_info: &[String; 2],
        mods: &[String],
        hits: &[HitTick],
    ) -> Results {
        let clock = if sim.difficulty.clock_rate > 0.0 {
            sim.difficulty.clock_rate
        } else {
            1.0
        };
        let end = sim
            .results
            .iter()
            .map(|r| r.judged_at)
            .fold(sim.last_object_time(), f64::max);
        let start = end + DELAY_MS * clock;
        let range = (settings.results_screen_s > 0.0)
            .then_some(start..start + settings.results_screen_s as f64 * 1000.0 * clock);
        let f = &sim.final_stats;
        let grade = match sim.grade {
            Grade::SSH => 0,
            Grade::SS => 1,
            Grade::SH => 2,
            Grade::S => 3,
            Grade::A => 4,
            Grade::B => 5,
            Grade::C => 6,
            Grade::D => 7,
        };
        let grade_text = ["SS", "SS", "S", "S", "A", "B", "C", "D"][grade];
        let errors: Vec<f64> = hits.iter().map(|h| h.error / clock).collect();
        let ur = super::unstable_rates(errors.iter().copied(), 1.0)
            .last()
            .copied()
            .unwrap_or(0.0);
        let mean = |v: &mut dyn Iterator<Item = f64>| {
            let (s, n) = v.fold((0.0, 0), |(s, n), e| (s + e, n + 1));
            if n == 0 { 0.0 } else { s / n as f64 }
        };
        let early = mean(&mut errors.iter().copied().filter(|e| *e < 0.0));
        let late = mean(&mut errors.iter().copied().filter(|e| *e >= 0.0));
        let w50 = sim.difficulty.window_50.max(1.0);
        let mut histogram = [0.0f32; BINS];
        for h in hits {
            let k = ((h.error / w50 + 1.0) / 2.0 * BINS as f64).floor();
            histogram[(k.max(0.0) as usize).min(BINS - 1)] += 1.0;
        }
        let max = histogram.iter().copied().fold(0.0f32, f32::max);
        if max > 0.0 {
            histogram.iter_mut().for_each(|v| *v /= max);
        }
        let mods = if mods.is_empty() {
            String::new()
        } else {
            format!(" +{}", mods.concat())
        };
        Results {
            range,
            fade_ms: FADE_MS * clock,
            grade,
            grade_text,
            score: format!("{:08}", f.score),
            accuracy: format!("{:.2}%", f.accuracy * 100.0),
            combo: format!("{}x", f.max_combo),
            counts: [f.n300, f.n100, f.n50, f.nmiss].map(|n| format!("{n}x")),
            pp: format!("{:.0}pp", sim.final_pp),
            unstable_rate: format!("{ur:.2} UR"),
            error: format!("{early:.2}ms / +{late:.2}ms"),
            title: format!("{}{mods}", play_info[1]),
            player: if play_info[0].is_empty() {
                String::new()
            } else {
                format!("Played by {}", play_info[0])
            },
            histogram,
        }
    }
}

impl Scene {
    pub(super) fn draw_results(&self, t: f64, fb: &mut FrameBuilder) {
        let r = &self.results;
        let Some(range) = &r.range else { return };
        let since = t - range.start;
        // 0 -> 1 after the fade to black.
        let k = clamp01((since - r.fade_ms) / r.fade_ms);
        let screen = Vec2::new(self.layout.width, self.layout.height);
        if let Some(size) = self.background_size {
            let cover = (screen.x / size.x).max(screen.y / size.y);
            let s = size * cover;
            let min = (screen - s) / 2.0;
            let brightness = (1.0 - self.settings.background_dim).clamp(0.15, 0.35);
            fb.background(min, min + s, brightness);
        }
        // Layout in a 768-unit-high space as wide as the frame.
        let u = self.layout.skin_scale;
        let w = self.layout.width / u;
        let at = |x: f32, y: f32| Vec2::new(x, y) * u;
        let a = &self.assets;
        let (px0, px1) = (w / 2.0 - 430.0, w / 2.0 + 430.0);
        let (py0, py1) = (70.0, 710.0);
        fb.rect(
            at(px0, py0),
            at(px1, py1),
            18.0 * u,
            [0.02, 0.02, 0.05, 0.72],
        );

        // Header: map and player.
        let medium = &a.text.bold_medium;
        medium.draw(
            fb,
            &r.title,
            at(px0 + 28.0, py0 + 22.0),
            Vec2::ZERO,
            TEXT_MEDIUM * u,
            rgba(WHITE, 1.0),
            true,
        );
        if !r.player.is_empty() {
            a.text.small.draw(
                fb,
                &r.player,
                at(px0 + 28.0, py0 + 52.0),
                Vec2::ZERO,
                TEXT_SMALL * u,
                rgba(WHITE, 0.85),
                true,
            );
        }
        fb.rect(
            at(px0 + 24.0, py0 + 80.0),
            at(px1 - 24.0, py0 + 81.5),
            0.0,
            rgba(WHITE, 0.25),
        );

        // Score.
        let left = px0 + 36.0;
        let score_font = &a.score_font;
        let mut y = py0 + 100.0;
        if score_font.covers(&r.score) {
            score_font.draw(
                fb,
                &r.score,
                at(left, y),
                Vec2::ZERO,
                1.3 * u,
                rgba(WHITE, 1.0),
            );
            y += score_font.measure(&r.score).y * 1.3 + 18.0;
        } else {
            a.text.bold_large.draw(
                fb,
                &r.score,
                at(left, y),
                Vec2::ZERO,
                56.0 * u,
                rgba(WHITE, 1.0),
                true,
            );
            y += a.text.bold_large.line_height(56.0 * u) / u + 18.0;
        }

        // Judgment counts, two per row.
        let anims = [&a.hit300, &a.hit100, &a.hit50, &a.hit0];
        let colors = [COLOR_300, COLOR_100, COLOR_50, COLOR_MISS];
        let labels = ["300", "100", "50", "miss"];
        let small = &a.text.bold_small;
        for (i, count) in r.counts.iter().enumerate() {
            let x = left + (i % 2) as f32 * 220.0;
            let row_y = y + (i / 2) as f32 * 70.0 + 30.0;
            match anims[i].first() {
                Some(tex) => {
                    let s = 50.0 / tex.size.y.max(1.0);
                    fb.sprite(
                        tex,
                        at(x + 40.0, row_y),
                        Vec2::splat(s * u),
                        0.0,
                        rgba(WHITE, 1.0),
                    );
                }
                None => small.draw(
                    fb,
                    labels[i],
                    at(x + 40.0, row_y),
                    Vec2::splat(0.5),
                    TEXT_SMALL * u,
                    rgba(colors[i], 1.0),
                    true,
                ),
            }
            medium.draw(
                fb,
                count,
                at(x + 90.0, row_y),
                Vec2::new(0.0, 0.5),
                TEXT_MEDIUM * 1.3 * u,
                rgba(WHITE, 1.0),
                true,
            );
        }
        y += 160.0;

        // Combo, accuracy, pp, unstable rate.
        let stats: [(&str, &str); 4] = [
            ("Max combo", &r.combo),
            ("Accuracy", &r.accuracy),
            ("Performance", &r.pp),
            ("Unstable rate", &r.unstable_rate),
        ];
        for (i, (label, value)) in stats.iter().enumerate() {
            let x = left + (i % 2) as f32 * 220.0;
            let sy = y + (i / 2) as f32 * 64.0;
            a.text.small.draw(
                fb,
                label,
                at(x, sy),
                Vec2::ZERO,
                TEXT_SMALL * u,
                rgba(WHITE, 0.75),
                false,
            );
            medium.draw(
                fb,
                value,
                at(x, sy + 20.0),
                Vec2::ZERO,
                TEXT_MEDIUM * 1.2 * u,
                rgba(WHITE, 1.0),
                true,
            );
        }

        // Grade letter on the right.
        let grade_center = at(px1 - 190.0, py0 + 250.0);
        match a.grades[r.grade] {
            Some(tex) => {
                let s = 300.0 / tex.size.y.max(1.0);
                fb.sprite(
                    &tex,
                    grade_center,
                    Vec2::splat(s * u),
                    0.0,
                    rgba(WHITE, 1.0),
                );
            }
            None => a.text.bold_large.draw(
                fb,
                r.grade_text,
                grade_center,
                Vec2::splat(0.5),
                160.0 * u,
                rgba(WHITE, 1.0),
                true,
            ),
        }
        // Mods under it.
        let mut mx = px1 - 190.0 + (self.mods.len() as f32 - 1.0) * 24.0;
        for m in self.mods.iter().rev() {
            if let Some(icon) = a.mod_icons.get(m.as_str()) {
                fb.sprite(
                    icon,
                    at(mx, py0 + 440.0),
                    Vec2::splat(0.7 * u),
                    0.0,
                    rgba(WHITE, 1.0),
                );
            } else {
                small.draw(
                    fb,
                    m,
                    at(mx, py0 + 440.0),
                    Vec2::splat(0.5),
                    TEXT_SMALL * u,
                    rgba(WHITE, 1.0),
                    true,
                );
            }
            mx -= 48.0;
        }

        // Hit error histogram along the bottom of the panel.
        let (hx0, hx1) = (px0 + 36.0, px1 - 36.0);
        let base = py1 - 40.0;
        let height = 80.0;
        let bw = (hx1 - hx0) / BINS as f32;
        let d = &self.sim.difficulty;
        for (i, v) in r.histogram.iter().enumerate() {
            if *v <= 0.0 {
                continue;
            }
            let centre = ((i as f64 + 0.5) / BINS as f64 * 2.0 - 1.0) * d.window_50;
            let e = centre.abs();
            let color = if e <= d.window_300 {
                COLOR_300
            } else if e <= d.window_100 {
                COLOR_100
            } else {
                COLOR_50
            };
            let x = hx0 + i as f32 * bw;
            fb.rect(
                at(x + 1.0, base - height * v),
                at(x + bw - 1.0, base),
                2.0 * u,
                rgba(color, 0.9),
            );
        }
        let mid = (hx0 + hx1) / 2.0;
        fb.rect(at(hx0, base), at(hx1, base + 1.5), 0.0, rgba(WHITE, 0.4));
        fb.rect(
            at(mid - 0.75, base - height - 6.0),
            at(mid + 0.75, base + 6.0),
            0.0,
            rgba(WHITE, 0.7),
        );
        a.text.small.draw(
            fb,
            &r.error,
            at(mid, base + 10.0),
            Vec2::new(0.5, 0.0),
            TEXT_SMALL * u,
            rgba(WHITE, 0.8),
            false,
        );

        // Fade in from black.
        if k < 1.0 {
            fb.rect(Vec2::ZERO, screen, 0.0, [0.0, 0.0, 0.0, 1.0 - k]);
        }
    }
}
