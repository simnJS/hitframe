//! Hit objects: circles, sliders, spinners, approach circles, follow points
//! and judgment bursts, with osu!stable's timings.

use std::f32::consts::{PI, TAU};

use glam::Vec2;
use osu_sim::Judgment;

use super::{Scene, WHITE, clamp01, ease_in, ease_out, rgb, rgba};
use crate::frame::{BodyStyle, FrameBuilder};

/// Hit circle "explosion" after a hit (scale to 1.4 and fade).
const HIT_FADE: f64 = 240.0;
/// Fade out of a missed circle.
const MISS_FADE: f64 = 100.0;
/// Fade out of a slider after its end.
const SLIDER_FADE: f64 = 240.0;
/// Hit lighting lifetime.
const LIGHTING_DURATION: f64 = 600.0;

/// Which circle textures to use.
#[derive(Clone, Copy, PartialEq)]
enum CirclePart {
    Circle,
    SliderHead,
    SliderTail,
}

impl Scene {
    /// Fade-in (and Hidden fade-out) opacity of an object appearing for `start`.
    fn appear_alpha(&self, start: f64, t: f64) -> f32 {
        let d = &self.sim.difficulty;
        let appear = start - d.preempt;
        if self.sim.mods.hd() {
            let fade_in = d.preempt * 0.4;
            let a = clamp01((t - appear) / fade_in);
            a * (1.0 - clamp01((t - appear - fade_in) / (d.preempt * 0.3)))
        } else {
            clamp01((t - appear) / d.fade_in.max(1.0))
        }
    }

    fn object_scale(&self) -> f32 {
        self.layout.object_scale(self.radius)
    }

    /// Draw one hit circle (tinted base, number, overlay).
    #[allow(clippy::too_many_arguments)]
    fn draw_circle_sprite(
        &self,
        fb: &mut FrameBuilder,
        part: CirclePart,
        pos: Vec2,
        color: [f32; 3],
        alpha: f32,
        scale: f32,
        number: Option<(u32, f32)>,
        t: f64,
    ) {
        if alpha <= 0.0 {
            return;
        }
        let a = &self.assets;
        let (base, overlay) = match part {
            CirclePart::SliderHead if a.slider_start.is_some() => {
                (a.slider_start, &a.slider_start_overlay)
            }
            CirclePart::SliderTail if a.slider_end.is_some() => {
                (a.slider_end, &a.slider_end_overlay)
            }
            _ => (a.hitcircle, &a.hitcircle_overlay),
        };
        let (color, scale) = if self.settings.objects_flash_to_beat && self.pulse > 0.0 {
            // Kiai: pulse bigger and brighter on each beat.
            let p = self.pulse;
            (
                color.map(|c| c + (1.0 - c) * 0.4 * p),
                scale * (1.0 + 0.06 * p),
            )
        } else {
            (color, scale)
        };
        let s = self.object_scale() * scale;
        let center = self.layout.osu_to_screen(pos);
        if let Some(tex) = base {
            fb.sprite(&tex, center, Vec2::splat(s), 0.0, rgba(color, alpha));
        }
        let overlay_tex = overlay.frame(t.max(0.0), 1000.0 / 2.0, true).copied();
        let draw_number = |fb: &mut FrameBuilder| {
            if let Some((n, number_alpha)) = number.filter(|_| self.settings.combo_numbers) {
                let text = n.to_string();
                a.hitcircle_font.draw(
                    fb,
                    &text,
                    center,
                    Vec2::splat(0.5),
                    s * 0.8,
                    rgba(WHITE, alpha * number_alpha),
                );
            }
        };
        if a.ini.hit_circle_overlay_above_number {
            draw_number(fb);
            if let Some(o) = overlay_tex {
                fb.sprite(&o, center, Vec2::splat(s), 0.0, rgba(WHITE, alpha));
            }
        } else {
            if let Some(o) = overlay_tex {
                fb.sprite(&o, center, Vec2::splat(s), 0.0, rgba(WHITE, alpha));
            }
            draw_number(fb);
        }
    }

    /// Circle or slider head state at `t`: (alpha, scale, number alpha).
    fn head_state(&self, i: usize, t: f64) -> (f32, f32, f32) {
        let o = &self.sim.objects[i];
        let r = &self.sim.results[i];
        let mut alpha = self.appear_alpha(o.start_time, t);
        let mut scale = 1.0;
        let mut number = 1.0;
        match r.hit_time {
            Some(h) if t >= h => {
                let k = clamp01((t - h) / HIT_FADE);
                // Hidden: a hit circle just disappears.
                if self.sim.mods.hd() {
                    return (0.0, 1.0, 0.0);
                }
                alpha = 1.0 - ease_out(k);
                scale = 1.0 + 0.4 * ease_out(k);
                number = 0.0;
            }
            Some(_) => {}
            None => {
                let missed_at = o.start_time + self.sim.difficulty.window_50;
                alpha *= 1.0 - clamp01((t - missed_at) / MISS_FADE);
            }
        }
        (alpha, scale, number)
    }

    pub(super) fn draw_circle_object(&self, i: usize, t: f64, fb: &mut FrameBuilder) {
        let o = &self.sim.objects[i];
        let (alpha, scale, number) = self.head_state(i, t);
        let color = self.colors[i];
        self.draw_circle_sprite(
            fb,
            CirclePart::Circle,
            o.pos,
            color,
            alpha,
            scale,
            Some((o.combo_number, number)),
            t - o.start_time,
        );
    }

    pub(super) fn draw_approach(&self, i: usize, t: f64, fb: &mut FrameBuilder) {
        if self.sim.mods.hd() && i != self.first_object {
            return;
        }
        let Some(tex) = self.assets.approach else {
            return;
        };
        let o = &self.sim.objects[i];
        let r = &self.sim.results[i];
        let d = &self.sim.difficulty;
        let appear = o.start_time - d.preempt;
        let end = match r.hit_time {
            Some(h) => h,
            None => o.start_time + d.window_50,
        };
        if t < appear || t >= end {
            return;
        }
        let k = clamp01((t - appear) / d.preempt);
        let scale = 4.0 - 3.0 * k;
        let alpha = 0.9 * clamp01((t - appear) / (d.fade_in * 2.0).min(d.preempt).max(1.0));
        let center = self.layout.osu_to_screen(o.pos);
        fb.sprite(
            &tex,
            center,
            Vec2::splat(self.object_scale() * scale),
            0.0,
            rgba(self.colors[i], alpha),
        );
    }

    pub(super) fn draw_slider(&mut self, i: usize, t: f64, fb: &mut FrameBuilder) {
        let sim = self.sim.clone();
        let o = &sim.objects[i];
        let r = &sim.results[i];
        let Some(data) = o.slider() else { return };
        let Some(geom) = self.sliders[i].as_ref() else {
            return;
        };
        let d = &sim.difficulty;
        let appear = o.start_time - d.preempt;
        let color = self.colors[i];
        let hd = sim.mods.hd();

        // Body opacity.
        let mut body_alpha = if hd {
            let fade_in = d.preempt * 0.4;
            let out_start = appear + fade_in;
            clamp01((t - appear) / fade_in)
                * (1.0 - clamp01((t - out_start) / (o.end_time - out_start).max(1.0)))
        } else {
            clamp01((t - appear) / d.fade_in.max(1.0))
        };
        body_alpha *= 1.0 - clamp01((t - o.end_time) / SLIDER_FADE);
        if body_alpha <= 0.0 && t > o.end_time {
            return;
        }

        // Snaking in over the first third of the approach.
        let snake = if self.settings.slider_snaking_in {
            clamp01((t - appear) / (d.preempt / 3.0))
        } else {
            1.0
        };
        let total = geom.total();
        let (mut from, mut to) = (0.0, total * snake);
        let spans = data.spans.max(1);
        if self.settings.slider_snaking_out && t > o.start_time && data.span_duration > 0.0 {
            // The last span's body shrinks behind the ball.
            let last_start = o.start_time + (spans - 1) as f64 * data.span_duration;
            if t >= last_start {
                let ball = data.progress_at(o.start_time, t.min(o.end_time)) * total;
                if (spans - 1) % 2 == 0 {
                    from = ball;
                } else {
                    to = to.min(ball);
                }
            }
        }
        self.scratch.clear();
        sub_path(geom, from, to, &self.layout, &mut self.scratch);
        let border = match (sim.info.slider_border, self.settings.beatmap_colors) {
            (Some(c), true) => rgb(c),
            _ => rgb(self.assets.ini.slider_border),
        };
        let track = match (sim.info.slider_track_override, self.settings.beatmap_colors) {
            (Some(c), true) => rgb(c),
            _ => self
                .assets
                .ini
                .slider_track_override
                .map(rgb)
                .unwrap_or(color),
        };
        let style = BodyStyle {
            radius: self.radius * self.layout.playfield_scale,
            alpha: body_alpha,
            border,
            track,
        };
        fb.body(&self.scratch, &style);

        let os = self.object_scale();
        let span_ms = data.span_duration;
        let elapsed = t - o.start_time;
        let current_span = if span_ms > 0.0 {
            ((elapsed / span_ms).floor().max(0.0) as u32).min(spans - 1)
        } else {
            0
        };
        let fade_alpha =
            self.appear_alpha(o.start_time, t)
                .max(if hd { 0.0 } else { body_alpha.min(1.0) });
        // Under Hidden the tail and arrows fade out with the head circle.
        let circle_alpha = if hd {
            self.appear_alpha(o.start_time, t)
        } else {
            fade_alpha
        } * (1.0 - clamp01((t - o.end_time) / SLIDER_FADE));

        // Ticks.
        if let Some(tex) = self.assets.slider_tick {
            for tick in &data.ticks {
                if tick.time <= t {
                    continue;
                }
                let span_start = o.start_time + tick.span as f64 * span_ms;
                let offset = if tick.span == 0 {
                    d.preempt * 0.66
                } else {
                    200.0
                };
                let tick_appear = tick.time - ((tick.time - span_start) / 2.0 + offset);
                if t < tick_appear || tick.span > current_span + 1 {
                    continue;
                }
                let a = clamp01((t - tick_appear) / 150.0);
                let s = 0.5 + 0.5 * ease_out(clamp01((t - tick_appear) / 300.0));
                let alpha = a * body_alpha;
                fb.sprite(
                    &tex,
                    self.layout.osu_to_screen(tick.pos),
                    Vec2::splat(os * s),
                    0.0,
                    rgba(WHITE, alpha),
                );
            }
        }

        // Tail circle at the end of the path.
        self.draw_circle_sprite(
            fb,
            CirclePart::SliderTail,
            geom.end,
            color,
            circle_alpha,
            1.0,
            None,
            t - o.start_time,
        );

        // Reverse arrows.
        if let Some(tex) = self.assets.reverse_arrow {
            let beat = if sim.info.main_beat_length > 0.0 {
                sim.info.main_beat_length
            } else {
                300.0
            };
            for rep in 0..spans.saturating_sub(1) {
                let rep_time = o.start_time + (rep + 1) as f64 * span_ms;
                let from = if rep == 0 {
                    appear
                } else {
                    o.start_time + (rep - 1) as f64 * span_ms
                };
                if t < from || t > rep_time + 200.0 {
                    continue;
                }
                let at_tail = rep % 2 == 0;
                let (pos, angle) = if at_tail {
                    (geom.end, geom.tail_angle)
                } else {
                    (geom.points[0], geom.head_angle)
                };
                let mut alpha =
                    clamp01((t - from) / 150.0_f64.min(span_ms.max(1.0))) * circle_alpha;
                if rep == 0 {
                    // Appears once the body has snaked to the tail.
                    alpha *= if snake >= 1.0 { 1.0 } else { 0.0 };
                }
                let mut scale =
                    1.0 + 0.3 * (1.0 - ease_out(clamp01((t.rem_euclid(beat)) / beat.min(300.0))));
                if t > rep_time {
                    let k = clamp01((t - rep_time) / 200.0);
                    alpha *= 1.0 - k;
                    scale = 1.0 + 0.4 * ease_out(k);
                }
                fb.sprite(
                    &tex,
                    self.layout.osu_to_screen(pos),
                    Vec2::splat(os * scale),
                    angle,
                    rgba(WHITE, alpha),
                );
            }
        }

        // Head circle.
        let (head_alpha, head_scale, number) = self.head_state(i, t);
        self.draw_circle_sprite(
            fb,
            CirclePart::SliderHead,
            o.pos,
            color,
            head_alpha,
            head_scale,
            Some((o.combo_number, number)),
            t - o.start_time,
        );

        // Ball and follow circle while the slider runs.
        if t >= o.start_time && t <= o.end_time + 200.0 {
            let tc = t.min(o.end_time);
            let progress = data.progress_at(o.start_time, tc);
            let ball = data.position_at_progress(progress);
            let center = self.layout.osu_to_screen(ball);
            let forward = current_span % 2 == 0;
            let step = 0.01f32;
            let (pa, pb) = if forward {
                if progress + step <= 1.0 {
                    (progress, progress + step)
                } else {
                    (progress - step, progress)
                }
            } else if progress - step >= 0.0 {
                (progress, progress - step)
            } else {
                (progress + step, progress)
            };
            let dir = data.position_at_progress(pb) - data.position_at_progress(pa);
            let angle = dir.y.atan2(dir.x);
            if t <= o.end_time {
                self.draw_ball(fb, i, center, angle, forward, elapsed);
            }
            if let Some(res) = r.slider.as_ref() {
                self.draw_follow_circle(fb, i, t, center, res, data);
            }
        }
    }

    fn draw_ball(
        &self,
        fb: &mut FrameBuilder,
        i: usize,
        center: Vec2,
        angle: f32,
        forward: bool,
        elapsed: f64,
    ) {
        let a = &self.assets;
        let os = self.object_scale();
        if let Some(nd) = a.slider_ball_nd {
            fb.sprite(&nd, center, Vec2::splat(os), 0.0, [0.0, 0.0, 0.0, 1.0]);
        }
        let tint = match a.ini.slider_ball {
            Some(c) => rgb(c),
            None if a.ini.allow_slider_ball_tint => self.colors[i],
            None => WHITE,
        };
        if let Some(tex) = a.slider_ball.frame(elapsed, 1000.0 / 60.0, true) {
            let (rot, sx) = if a.ini.slider_ball_flip && !forward {
                (angle + PI, -1.0)
            } else {
                (angle, 1.0)
            };
            fb.sprite(tex, center, Vec2::new(os * sx, os), rot, rgba(tint, 1.0));
        }
        if let Some(spec) = a.slider_ball_spec {
            fb.sprite(&spec, center, Vec2::splat(os), 0.0, rgba(WHITE, 1.0));
            fb.additive();
        }
    }

    fn draw_follow_circle(
        &self,
        fb: &mut FrameBuilder,
        i: usize,
        t: f64,
        center: Vec2,
        res: &osu_sim::SliderResult,
        data: &osu_sim::SliderData,
    ) {
        let o = &self.sim.objects[i];
        let Some(tex) = self.assets.follow_circle.first().copied() else {
            return;
        };
        // The tracking interval containing t, or the last one that ended.
        let mut state: Option<(f64, f64)> = None;
        for &(s, e) in &res.tracking {
            if s <= t {
                state = Some((s, e));
            }
        }
        let Some((s, e)) = state else { return };
        let (alpha, scale) = if t <= e {
            let k = clamp01((t - s) / 180.0);
            let mut scale = 0.5 + 0.5 * ease_out(k);
            // Pulse on ticks.
            if let Some(tick) = data
                .ticks
                .iter()
                .zip(&res.ticks_hit)
                .filter(|(tk, hit)| **hit && tk.time <= t && tk.time >= s)
                .map(|(tk, _)| tk.time)
                .next_back()
            {
                scale *= 1.0 + 0.1 * (1.0 - clamp01((t - tick) / 200.0));
            }
            (clamp01((t - s) / 60.0), scale)
        } else {
            let k = clamp01((t - e) / 200.0);
            if k >= 1.0 {
                return;
            }
            let released_early = e < o.end_time - 1.0;
            let target = if released_early { 2.0 } else { 0.8 };
            (1.0 - ease_in(k), 1.0 + (target - 1.0) * ease_out(k))
        };
        let frame = self
            .assets
            .follow_circle
            .frame(t - s, 1000.0 / 60.0, true)
            .copied()
            .unwrap_or(tex);
        fb.sprite(
            &frame,
            center,
            Vec2::splat(self.object_scale() * scale),
            0.0,
            rgba(WHITE, alpha),
        );
    }

    pub(super) fn draw_spinner(&self, i: usize, t: f64, fb: &mut FrameBuilder) {
        let o = &self.sim.objects[i];
        let d = &self.sim.difficulty;
        let appear = o.start_time - d.preempt;
        if t < appear || t > o.end_time + 300.0 {
            return;
        }
        let alpha = clamp01((t - appear) / (d.fade_in / 2.0).max(1.0))
            * (1.0 - clamp01((t - o.end_time) / 300.0));
        let res = self.sim.results[i].spinner.as_ref();
        let rotation = res.map(|r| rotation_at(&r.rotation, t)).unwrap_or(0.0);
        let required = res.map(|r| r.spins_required).unwrap_or(1.0).max(0.01);
        let spins = (rotation.abs() / TAU).min(res.map(|r| r.spins).unwrap_or(f32::MAX).max(0.0));
        let progress = (spins / required).clamp(0.0, 1.0);
        let center = self.layout.osu_to_screen(Vec2::new(256.0, 192.0));
        let hs = self.layout.skin_scale;
        let a = &self.assets;

        if a.spinner_top.is_some() || a.spinner_background.is_none() {
            // Modern spinner (skin version 2+).
            let pop = 0.9 + 0.1 * ease_out(clamp01((t - appear) / d.fade_in.max(1.0)));
            let s = Vec2::splat(hs * 0.8 * pop);
            if let Some(glow) = a.spinner_glow {
                fb.sprite(
                    &glow,
                    center,
                    s,
                    0.0,
                    [3.0 / 255.0, 151.0 / 255.0, 1.0, alpha * progress],
                );
                fb.additive();
            }
            if let Some(tex) = a.spinner_bottom {
                fb.sprite(&tex, center, s, rotation / 3.0, rgba(WHITE, alpha));
            }
            if let Some(tex) = a.spinner_top {
                fb.sprite(&tex, center, s, rotation * 0.5, rgba(WHITE, alpha));
            }
            if let Some(tex) = a.spinner_middle2 {
                fb.sprite(&tex, center, s, rotation, rgba(WHITE, alpha));
            }
            if let Some(tex) = a.spinner_middle {
                let red = [1.0, 1.0 - progress, 1.0 - progress];
                fb.sprite(&tex, center, s, 0.0, rgba(red, alpha));
            }
        } else {
            // Old style: background, spinning circle, metre, approach circle.
            let screen_center = Vec2::new(self.layout.width / 2.0, self.layout.height / 2.0);
            let bg_color = a.ini.spinner_background.map(rgb).unwrap_or(WHITE);
            if let Some(tex) = a.spinner_background {
                fb.sprite(
                    &tex,
                    screen_center,
                    Vec2::splat(hs),
                    0.0,
                    rgba(bg_color, alpha),
                );
            }
            if let Some(tex) = a.spinner_metre {
                let shown = (progress * 10.0).floor() / 10.0;
                let crop = tex.crop(0.0, 1.0 - shown, 1.0, 1.0);
                let top_left = screen_center - tex.size * hs / 2.0
                    + Vec2::new(0.0, tex.size.y * hs * (1.0 - shown));
                fb.sprite_at(
                    &crop,
                    top_left,
                    Vec2::ZERO,
                    Vec2::splat(hs),
                    0.0,
                    rgba(WHITE, alpha),
                );
            }
            if let Some(tex) = a.spinner_circle {
                fb.sprite(
                    &tex,
                    center,
                    Vec2::splat(hs * 0.8),
                    rotation,
                    rgba(WHITE, alpha),
                );
            }
            if let Some(tex) = a.spinner_approach {
                let k = clamp01((t - o.start_time) / (o.end_time - o.start_time).max(1.0));
                let s = (1.0 - k).max(0.05) * hs * 1.86 * 0.8;
                fb.sprite(&tex, center, Vec2::splat(s), 0.0, rgba(WHITE, alpha));
            }
        }

        // "Spin!" before it starts, "Clear!" once enough spins are done.
        if let Some(tex) = a.spinner_spin {
            let k = alpha * (1.0 - clamp01((t - o.start_time) / 300.0));
            let pos = center + Vec2::new(0.0, 120.0 * hs);
            fb.sprite(&tex, pos, Vec2::splat(hs * 0.8), 0.0, rgba(WHITE, k));
        }
        if let (Some(tex), Some(r)) = (a.spinner_clear, res) {
            let cleared_at = time_at_rotation(&r.rotation, required * TAU);
            if let Some(ct) = cleared_at.filter(|ct| *ct <= t) {
                let k = clamp01((t - ct) / 150.0);
                let s = hs * 0.8 * (2.0 - ease_out(k));
                let pos = center - Vec2::new(0.0, 110.0 * hs);
                fb.sprite(&tex, pos, Vec2::splat(s), 0.0, rgba(WHITE, alpha * k));
            }
        }
        // Bonus counter.
        let bonus = self
            .sim
            .events
            .iter()
            .filter(|e| {
                e.object == i && matches!(e.kind, osu_sim::EventKind::SpinnerBonus) && e.time <= t
            })
            .fold((0u32, f64::NEG_INFINITY), |(n, _), e| (n + 1, e.time));
        if bonus.0 > 0 {
            let k = 1.0 - clamp01((t - bonus.1) / 800.0);
            let text = (bonus.0 * 1000).to_string();
            let pos = center + Vec2::new(0.0, 80.0 * hs);
            let font = &a.score_font;
            if font.covers(&text) {
                font.draw(
                    fb,
                    &text,
                    pos,
                    Vec2::splat(0.5),
                    hs * 1.2,
                    rgba(WHITE, alpha * (0.4 + 0.6 * k)),
                );
            } else {
                a.text.bold_large.draw(
                    fb,
                    &text,
                    pos,
                    Vec2::splat(0.5),
                    40.0 * hs,
                    rgba(WHITE, alpha),
                    true,
                );
            }
        }
        // RPM over the last half second.
        if let Some(r) = res {
            let rpm = if t > o.start_time {
                let dt = 500.0f64.min(t - o.start_time).max(1.0);
                let dr = (rotation_at(&r.rotation, t) - rotation_at(&r.rotation, t - dt)).abs();
                (dr / TAU) as f64 / dt * 60000.0
            } else {
                0.0
            };
            let text = format!("{:.0}", rpm.min(9999.0));
            // Bottom centre, above the hit error meter.
            let bottom = Vec2::new(self.layout.width / 2.0, self.layout.height - 36.0 * hs);
            match a.spinner_rpm {
                Some(tex) => {
                    // Stable's box carries the "RPM" label: the value goes on
                    // its right side.
                    fb.sprite_at(
                        &tex,
                        bottom,
                        Vec2::new(0.5, 1.0),
                        Vec2::splat(hs),
                        0.0,
                        rgba(WHITE, alpha),
                    );
                    let right = bottom + Vec2::new(tex.size.x * 0.5 - 14.0, -tex.size.y * 0.5) * hs;
                    let font = &a.score_font;
                    if font.covers(&text) {
                        let k = (tex.size.y * 0.55 / font.measure(&text).y.max(1.0)).min(1.0);
                        font.draw(
                            fb,
                            &text,
                            right,
                            Vec2::new(1.0, 0.5),
                            k * hs,
                            rgba(WHITE, alpha),
                        );
                    } else {
                        a.text.bold_medium.draw(
                            fb,
                            &text,
                            right,
                            Vec2::new(1.0, 0.5),
                            22.0 * hs,
                            rgba(WHITE, alpha),
                            true,
                        );
                    }
                }
                None => {
                    a.text.bold_medium.draw(
                        fb,
                        &format!("{text} RPM"),
                        bottom - Vec2::new(0.0, 14.0 * hs),
                        Vec2::new(0.5, 0.5),
                        22.0 * hs,
                        rgba(WHITE, alpha),
                        true,
                    );
                }
            }
        }
    }

    pub(super) fn draw_follow_points(&self, t: f64, fb: &mut FrameBuilder) {
        let anim = &self.assets.follow_point;
        if anim.frames.is_empty() {
            return;
        }
        let max_fade = self.sim.difficulty.fade_in.max(1.0);
        let lo = self
            .follow_points
            .partition_point(|p| p.fade_in < t - (super::FOLLOW_POINT_PREEMPT + max_fade));
        let hi = self.follow_points.partition_point(|p| p.fade_in <= t);
        let s = self.layout.playfield_scale;
        for p in &self.follow_points[lo..hi] {
            let fade = p.fade.max(1.0);
            let k = clamp01((t - p.fade_in) / fade);
            let out = clamp01((t - p.fade_out) / fade);
            let alpha = k * (1.0 - out);
            if alpha <= 0.0 {
                continue;
            }
            let pos = p.from.lerp(p.to, ease_out(k));
            let scale = 1.5 - 0.5 * ease_out(k);
            let frame_ms = 1000.0 / anim.len() as f64;
            let tex = anim.frame(t - p.fade_in, frame_ms, true).unwrap();
            fb.sprite(
                tex,
                self.layout.osu_to_screen(pos),
                Vec2::splat(s * scale),
                p.angle,
                rgba(WHITE, alpha),
            );
        }
    }

    /// Additive glow under hit objects when hit (skin `lighting`, else a
    /// soft disc), in the object's colour.
    pub(super) fn draw_lighting(&self, t: f64, fb: &mut FrameBuilder) {
        let lo = self
            .bursts
            .partition_point(|b| b.time < t - LIGHTING_DURATION);
        let hi = self.bursts.partition_point(|b| b.time <= t);
        let os = self.object_scale();
        for b in &self.bursts[lo..hi] {
            if b.judgment == Judgment::Miss {
                continue;
            }
            let k = clamp01((t - b.time) / LIGHTING_DURATION);
            let alpha = (1.0 - k) * clamp01((t - b.time) / 40.0);
            let color = rgba(self.colors[b.object], alpha);
            let pos = self.layout.osu_to_screen(b.pos);
            let scale = 1.2 + 0.6 * ease_out(k);
            match self.assets.lighting {
                Some(tex) => fb.sprite(&tex, pos, Vec2::splat(os * scale), 0.0, color),
                None => fb.glow(pos, 128.0 * os * scale, color),
            }
            fb.additive();
        }
    }

    /// A small red mark with a cross where a slider broke the combo.
    pub(super) fn draw_slider_breaks(&self, t: f64, fb: &mut FrameBuilder) {
        let lo = self
            .slider_breaks
            .partition_point(|b| b.0 < t - super::SLIDER_BREAK_DURATION);
        let hi = self.slider_breaks.partition_point(|b| b.0 <= t);
        let r = self.radius * self.layout.playfield_scale * 0.32;
        for &(time, pos) in &self.slider_breaks[lo..hi] {
            let e = t - time;
            let alpha = clamp01(e / 80.0) * (1.0 - clamp01((e - 700.0) / 400.0));
            let pop = 1.0 + 0.4 * (1.0 - ease_out(clamp01(e / 150.0)));
            let center = self.layout.osu_to_screen(pos)
                - Vec2::new(0.0, self.radius * self.layout.playfield_scale * 0.9);
            let r = r * pop;
            fb.pie(center, r, 0.0, 1.0, [0.86, 0.1, 0.12, 0.92 * alpha]);
            fb.pie(
                center,
                r,
                r - 1.5 * pop.max(1.0),
                1.0,
                rgba(WHITE, 0.9 * alpha),
            );
            let half = Vec2::new(r * 0.55, r * 0.13);
            for a in [PI / 4.0, -PI / 4.0] {
                fb.rotated_rect(center, half, a, half.y, rgba(WHITE, alpha));
            }
        }
    }

    pub(super) fn draw_bursts(&self, t: f64, fb: &mut FrameBuilder) {
        let lo = self
            .bursts
            .partition_point(|b| b.time < t - super::JUDGMENT_DURATION);
        let hi = self.bursts.partition_point(|b| b.time <= t);
        let os = self.object_scale();
        for b in &self.bursts[lo..hi] {
            if self.settings.hide_300s && b.judgment == Judgment::Great {
                continue;
            }
            let anim = match b.judgment {
                Judgment::Great => &self.assets.hit300,
                Judgment::Ok => &self.assets.hit100,
                Judgment::Meh => &self.assets.hit50,
                Judgment::Miss => &self.assets.hit0,
            };
            if anim.frames.is_empty() {
                continue;
            }
            let e = t - b.time;
            let alpha = clamp01(e / 120.0) * (1.0 - clamp01((e - 500.0) / 600.0));
            if alpha <= 0.0 {
                continue;
            }
            let frame_ms = self
                .assets
                .ini
                .animation_framerate
                .map(|f| 1000.0 / f.max(1.0) as f64)
                .unwrap_or(1000.0 / anim.len() as f64);
            let tex = anim.frame(e, frame_ms, false).unwrap();
            let mut pos = self.layout.osu_to_screen(b.pos);
            let (mut scale, mut rot) = (1.0, 0.0);
            if anim.len() == 1 {
                if b.judgment == Judgment::Miss {
                    scale = 1.6 - 0.6 * ease_in(clamp01(e / 100.0));
                    let drop = -2.0 + 20.0 * ease_in(clamp01(e / super::JUDGMENT_DURATION));
                    pos.y += drop * self.layout.playfield_scale;
                    // Deterministic tilt per object (stable uses a random one).
                    let h = (b.object as u32).wrapping_mul(2654435761) >> 16;
                    let r = ((h % 1000) as f32 / 1000.0 * 2.0 - 1.0) * 8.6f32.to_radians();
                    rot = if e < 120.0 {
                        r * clamp01(e / 120.0)
                    } else {
                        r + r * ease_in(clamp01((e - 120.0) / (super::JUDGMENT_DURATION - 120.0)))
                    };
                } else {
                    scale = if e < 400.0 {
                        0.9 + 0.15 * ease_out(clamp01(e / 400.0))
                    } else {
                        1.05 - 0.05 * clamp01((e - 400.0) / 100.0)
                    };
                }
            }
            fb.sprite(tex, pos, Vec2::splat(os * scale), rot, rgba(WHITE, alpha));
        }
    }
}

/// Screen-space points of the slider path between arc lengths `from` and
/// `to` (osu! px), into `out`.
fn sub_path(
    geom: &super::SliderGeom,
    from: f32,
    to: f32,
    layout: &crate::layout::Layout,
    out: &mut Vec<Vec2>,
) {
    if to < from || geom.points.is_empty() {
        return;
    }
    let at = |len: f32| -> Vec2 {
        let i = geom.cum.partition_point(|c| *c < len);
        if i == 0 {
            return geom.points[0];
        }
        if i >= geom.points.len() {
            return *geom.points.last().unwrap();
        }
        let seg = geom.cum[i] - geom.cum[i - 1];
        let k = if seg > 0.0 {
            (len - geom.cum[i - 1]) / seg
        } else {
            0.0
        };
        geom.points[i - 1].lerp(geom.points[i], k)
    };
    out.push(layout.osu_to_screen(at(from)));
    for (p, c) in geom.points.iter().zip(&geom.cum) {
        if *c > from && *c < to {
            out.push(layout.osu_to_screen(*p));
        }
    }
    out.push(layout.osu_to_screen(at(to)));
}

/// Interpolated spinner rotation at `t`.
fn rotation_at(samples: &[(f64, f32)], t: f64) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let i = samples.partition_point(|s| s.0 <= t);
    if i == 0 {
        return 0.0;
    }
    if i >= samples.len() {
        return samples[samples.len() - 1].1;
    }
    let (a, b) = (samples[i - 1], samples[i]);
    let k = if b.0 > a.0 {
        ((t - a.0) / (b.0 - a.0)) as f32
    } else {
        0.0
    };
    a.1 + (b.1 - a.1) * k
}

/// First time the absolute rotation reaches `target` radians.
fn time_at_rotation(samples: &[(f64, f32)], target: f32) -> Option<f64> {
    samples.iter().find(|s| s.1.abs() >= target).map(|s| s.0)
}
