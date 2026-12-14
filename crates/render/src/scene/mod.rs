//! Per-frame scene: turns the simulation state at a map time into sprites
//! and slider bodies, in osu!stable's draw order.

mod cursor;
mod hud;
mod objects;
mod results;

use std::sync::Arc;

use glam::Vec2;
use osu_sim::{EventKind, Judgment, ObjectKind, Simulation};

use crate::RenderSettings;
use crate::assets::Assets;
use crate::frame::FrameBuilder;
use crate::layout::Layout;

/// Lifetime of a judgment burst (fade in 120 ms, out from 500 to 1100 ms).
const JUDGMENT_DURATION: f64 = 1100.0;
/// Follow point lifetime before its fade out (lazer `FollowPoint.PREEMPT`).
const FOLLOW_POINT_PREEMPT: f64 = 800.0;
const FOLLOW_POINT_SPACING: f32 = 32.0;
/// Background parallax: largest shift, as a fraction of the frame size (the
/// background is enlarged by twice this to keep the edges covered).
pub(crate) const PARALLAX: f32 = 0.015;
/// Lifetime of a slider break mark.
const SLIDER_BREAK_DURATION: f64 = 1100.0;
/// Columns of the strain graph.
const STRAIN_COLUMNS: usize = 160;

pub(crate) fn clamp01(x: f64) -> f32 {
    x.clamp(0.0, 1.0) as f32
}

pub(crate) fn ease_out(x: f32) -> f32 {
    1.0 - (1.0 - x) * (1.0 - x)
}

pub(crate) fn ease_in(x: f32) -> f32 {
    x * x
}

pub(crate) fn rgb(c: [u8; 3]) -> [f32; 3] {
    [
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
    ]
}

pub(crate) fn rgba(c: [f32; 3], a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], a]
}

pub(crate) const WHITE: [f32; 3] = [1.0, 1.0, 1.0];

/// Fully saturated colour of hue `h` (turns, any value).
pub(crate) fn hue(h: f64) -> [f32; 3] {
    let h = h.rem_euclid(1.0) as f32 * 6.0;
    let x = 1.0 - ((h % 2.0) - 1.0).abs();
    match h as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    }
}

/// Unstable rate after each hit error: 10 x the (population) standard
/// deviation of all errors so far, in game time (map ms / `clock_rate`), as
/// osu! shows it.
pub(crate) fn unstable_rates(errors: impl IntoIterator<Item = f64>, clock_rate: f64) -> Vec<f64> {
    let rate = if clock_rate > 0.0 { clock_rate } else { 1.0 };
    // Welford's running variance.
    let (mut n, mut mean, mut m2) = (0.0f64, 0.0f64, 0.0f64);
    errors
        .into_iter()
        .map(|e| {
            let e = e / rate;
            n += 1.0;
            let delta = e - mean;
            mean += delta / n;
            m2 += delta * (e - mean);
            10.0 * (m2 / n).max(0.0).sqrt()
        })
        .collect()
}

/// Slider geometry prepared once.
struct SliderGeom {
    /// Simplified path (osu! px) and cumulative lengths.
    points: Vec<Vec2>,
    cum: Vec<f32>,
    /// Direction (radians) the reverse arrow points at the tail / head.
    tail_angle: f32,
    head_angle: f32,
    end: Vec2,
}

impl SliderGeom {
    fn total(&self) -> f32 {
        *self.cum.last().unwrap_or(&0.0)
    }
}

struct FollowPoint {
    fade_in: f64,
    fade_out: f64,
    from: Vec2,
    to: Vec2,
    angle: f32,
    /// Fade duration (the next object's fade-in time).
    fade: f64,
}

struct Burst {
    time: f64,
    pos: Vec2,
    judgment: Judgment,
    object: usize,
}

struct HitTick {
    time: f64,
    error: f64,
}

/// Where a circle / slider head was clicked relative to its centre.
struct AimHit {
    time: f64,
    /// Cursor offset in circle radii.
    offset: Vec2,
    judgment: Judgment,
}

/// Press intervals of one key.
#[derive(Default)]
struct KeyTrack {
    presses: Vec<(f64, f64)>,
}

impl KeyTrack {
    /// Number of presses started at or before `t`.
    fn count(&self, t: f64) -> usize {
        self.presses.partition_point(|p| p.0 <= t)
    }

    /// (pressed now, ms since the last change of state).
    fn state(&self, t: f64) -> (bool, f64) {
        let n = self.count(t);
        if n == 0 {
            return (false, f64::INFINITY);
        }
        let (down, up) = self.presses[n - 1];
        if t < up {
            (true, t - down)
        } else {
            (false, t - up)
        }
    }
}

pub struct Scene {
    sim: Arc<Simulation>,
    settings: RenderSettings,
    layout: Layout,
    assets: Assets,
    background_size: Option<Vec2>,
    colors: Vec<[f32; 3]>,
    sliders: Vec<Option<SliderGeom>>,
    /// Visibility window of each object (map time).
    visible: Vec<(f64, f64)>,
    /// Running max of `visible.1`, for binary search.
    visible_end_max: Vec<f64>,
    follow_points: Vec<FollowPoint>,
    bursts: Vec<Burst>,
    hit_ticks: Vec<HitTick>,
    /// K1, K2, M1, M2.
    keys: [KeyTrack; 4],
    /// Any button.
    press: KeyTrack,
    /// (time, combo) whenever the combo changes.
    combo_changes: Vec<(f64, u32)>,
    /// First object index shown with an approach circle under Hidden.
    first_object: usize,
    radius: f32,
    play_info: [String; 2],
    mods: Vec<String>,
    /// Scratch buffer for slider body points.
    scratch: Vec<Vec2>,
    trail: Vec<(Vec2, f32)>,
    /// Scratch buffer for the cursor path behind the trail.
    trail_path: Vec<(Vec2, f64)>,
    /// Unstable rate after each `hit_ticks` entry.
    unstable_rate: Vec<f64>,
    aim_hits: Vec<AimHit>,
    /// Key presses (time, cursor position) for click ripples.
    presses: Vec<(f64, Vec2)>,
    /// Slider breaks (time, position).
    slider_breaks: Vec<(f64, Vec2)>,
    /// Strain graph column heights (0..=1) from the first to the last object.
    strain_columns: Vec<f32>,
    /// Cursor size factor from circle size (1 when not scaling to CS).
    cursor_cs_scale: f32,
    /// Kiai beat pulse at the frame being built (0..=1, 0 outside kiai).
    pulse: f32,
    results: results::Results,
}

impl Scene {
    /// `settings` must be clamped ([`RenderSettings::clamped`]).
    pub fn new(
        sim: Arc<Simulation>,
        settings: RenderSettings,
        layout: Layout,
        assets: Assets,
        background_size: Option<Vec2>,
    ) -> Scene {
        let d = &sim.difficulty;
        let palette: Vec<[f32; 3]> = {
            let beatmap = &sim.info.combo_colors;
            let list: &[[u8; 3]] = if !settings.combo_colors.is_empty() {
                &settings.combo_colors
            } else if settings.beatmap_colors && !beatmap.is_empty() {
                beatmap
            } else if !assets.ini.combo_colors.is_empty() {
                &assets.ini.combo_colors
            } else {
                &[[255, 255, 255]]
            };
            list.iter().map(|c| rgb(*c)).collect()
        };
        let colors = sim
            .objects
            .iter()
            .map(|o| {
                if settings.objects_rainbow {
                    // A full turn of the colour wheel every 4 s of map.
                    hue(o.start_time / 4000.0)
                } else {
                    palette[o.combo_color_index % palette.len()]
                }
            })
            .collect();

        let tolerance = 0.25 / layout.playfield_scale;
        let sliders: Vec<Option<SliderGeom>> = sim
            .objects
            .iter()
            .map(|o| {
                o.slider()
                    .map(|s| slider_geom(&s.path, o.pos, tolerance, d.radius))
            })
            .collect();

        let visible: Vec<(f64, f64)> = sim
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let r = &sim.results.get(i);
                let mut end = o.end_time + 300.0;
                if let Some(r) = r {
                    end = end.max(r.judged_at + 250.0);
                    if let Some(h) = r.hit_time {
                        end = end.max(h + 250.0);
                    }
                }
                (o.start_time - d.preempt, end + d.window_50)
            })
            .collect();
        let mut visible_end_max = Vec::with_capacity(visible.len());
        let mut m = f64::NEG_INFINITY;
        for v in &visible {
            m = m.max(v.1);
            visible_end_max.push(m);
        }

        let mut follow_points = Vec::new();
        for w in sim.objects.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            if b.new_combo || a.is_spinner() || b.is_spinner() {
                continue;
            }
            let start = a.end_pos;
            let dist_v = b.pos - start;
            let distance = dist_v.length();
            let duration = b.start_time - a.end_time;
            let preempt = FOLLOW_POINT_PREEMPT * (d.preempt / 450.0).min(1.0);
            let angle = dist_v.y.atan2(dist_v.x);
            let mut dd = FOLLOW_POINT_SPACING * 1.5;
            while dd < distance - FOLLOW_POINT_SPACING {
                let f = dd / distance;
                let fade_out = a.end_time + f as f64 * duration;
                follow_points.push(FollowPoint {
                    fade_in: fade_out - preempt,
                    fade_out,
                    from: start + (f - 0.1) * dist_v,
                    to: start + f * dist_v,
                    angle,
                    fade: d.fade_in,
                });
                dd += FOLLOW_POINT_SPACING;
            }
        }
        follow_points.sort_by(|a, b| a.fade_in.total_cmp(&b.fade_in));

        let mut bursts = Vec::new();
        let mut hit_ticks = Vec::new();
        for e in &sim.events {
            match e.kind {
                EventKind::Judgment(j) => bursts.push(Burst {
                    time: e.time,
                    pos: e.pos,
                    judgment: j,
                    object: e.object,
                }),
                EventKind::HeadHit => {
                    if let Some(err) = e.hit_error {
                        hit_ticks.push(HitTick {
                            time: e.time,
                            error: err,
                        });
                    }
                }
                _ => {}
            }
        }

        let mut keys: [KeyTrack; 4] = Default::default();
        let mut press = KeyTrack::default();
        {
            let tests: [fn(osu_sim::Keys) -> bool; 4] =
                [|k| k.k1(), |k| k.k2(), |k| k.m1_only(), |k| k.m2_only()];
            let mut down: [Option<f64>; 4] = [None; 4];
            let mut any_down: Option<f64> = None;
            for f in &sim.frames {
                for (i, test) in tests.iter().enumerate() {
                    let now = test(f.keys);
                    match (down[i], now) {
                        (None, true) => down[i] = Some(f.time),
                        (Some(s), false) => {
                            keys[i].presses.push((s, f.time));
                            down[i] = None;
                        }
                        _ => {}
                    }
                }
                let now = f.keys.any();
                match (any_down, now) {
                    (None, true) => any_down = Some(f.time),
                    (Some(s), false) => {
                        press.presses.push((s, f.time));
                        any_down = None;
                    }
                    _ => {}
                }
            }
            for (i, d) in down.iter().enumerate() {
                if let Some(s) = d {
                    keys[i].presses.push((*s, f64::INFINITY));
                }
            }
            if let Some(s) = any_down {
                press.presses.push((s, f64::INFINITY));
            }
        }

        let unstable_rate = unstable_rates(hit_ticks.iter().map(|h| h.error), d.clock_rate);
        let aim_hits = sim
            .objects
            .iter()
            .zip(&sim.results)
            .filter(|(o, _)| !o.is_spinner())
            .filter_map(|(o, r)| {
                let h = r.hit_time?;
                Some(AimHit {
                    time: h,
                    offset: (sim.cursor_at(h).pos - o.pos) / d.radius.max(1.0),
                    judgment: r.head_judgment,
                })
            })
            .collect();
        let mut presses: Vec<(f64, Vec2)> = keys
            .iter()
            .flat_map(|k| k.presses.iter().map(|p| p.0))
            .map(|t| (t, sim.cursor_at(t).pos))
            .collect();
        presses.sort_by(|a, b| a.0.total_cmp(&b.0));
        let cs = d.cs;
        // lazer's "scale cursor with circle size": 1 at CS 4.
        let cursor_cs_scale = if settings.cursor_scale_to_cs {
            (1.0 - 0.7 * (1.0 + cs - 5.0) / 5.0).max(0.1)
        } else {
            1.0
        };

        let mut combo_changes = Vec::new();
        let mut last = 0;
        for (t, s) in &sim.stats {
            if s.combo != last {
                combo_changes.push((*t, s.combo));
                last = s.combo;
            }
        }

        let info = &sim.info;
        let title = if info.title.is_empty() {
            &info.title_unicode
        } else {
            &info.title
        };
        let artist = if info.artist.is_empty() {
            &info.artist_unicode
        } else {
            &info.artist
        };
        let player = settings.player_name.clone().unwrap_or_default();
        let play_info = [
            if player.is_empty() {
                String::new()
            } else {
                player
            },
            format!("{artist} - {title} [{}]", info.version),
        ];
        let mods = if !sim.mod_acronyms.is_empty() {
            sim.mod_acronyms.clone()
        } else {
            sim.mods.acronyms().into_iter().map(String::from).collect()
        };

        // Combo lost on a slider tick, repeat or tail.
        let slider_breaks = sim
            .events
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    EventKind::SliderTick { hit: false }
                        | EventKind::SliderRepeat { hit: false }
                        | EventKind::SliderEnd { hit: false }
                )
            })
            .filter(|e| {
                let before = combo_before(&combo_changes, e.time);
                let after = combo_after(&combo_changes, e.time);
                before > 0 && after == 0
            })
            .map(|e| (e.time, e.pos))
            .collect();
        let strain_columns = strain_columns(&sim);
        let results = results::Results::new(&sim, &settings, &play_info, &mods, &hit_ticks);

        Scene {
            radius: d.radius,
            sim,
            settings,
            layout,
            assets,
            background_size,
            colors,
            sliders,
            visible,
            visible_end_max,
            follow_points,
            bursts,
            hit_ticks,
            keys,
            press,
            combo_changes,
            first_object: 0,
            play_info,
            mods,
            scratch: Vec::new(),
            trail: Vec::new(),
            trail_path: Vec::new(),
            unstable_rate,
            aim_hits,
            presses,
            slider_breaks,
            strain_columns,
            cursor_cs_scale,
            pulse: 0.0,
            results,
        }
    }

    /// Characters outside ASCII that the HUD text needs (to rasterise).
    pub fn extra_chars(sim: &Simulation, settings: &RenderSettings) -> String {
        let info = &sim.info;
        let mut s: Vec<char> = [
            &info.title,
            &info.artist,
            &info.version,
            &info.title_unicode,
            &info.artist_unicode,
        ]
        .iter()
        .flat_map(|x| x.chars())
        .chain(settings.player_name.iter().flat_map(|x| x.chars()))
        .filter(|c| !c.is_ascii())
        .collect();
        s.sort();
        s.dedup();
        s.into_iter().collect()
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Indices of the objects visible at `t`, in time order.
    fn visible_objects(&self, t: f64) -> std::ops::Range<usize> {
        let hi = self.visible.partition_point(|v| v.0 <= t);
        let lo = self.visible_end_max.partition_point(|m| *m < t);
        lo.min(hi)..hi
    }

    /// Fill `fb` with the frame at map time `t`.
    pub fn build(&mut self, t: f64, fb: &mut FrameBuilder) {
        fb.clear();
        if let Some(r) = self.results.range.clone()
            && t >= r.start
        {
            let since = t - r.start;
            let fade_out = self.results.fade_ms;
            if since >= fade_out {
                self.draw_results(t, fb);
                fb.finish();
                return;
            }
            // Fade the play out to black before the results come in.
            self.build_play(t, fb);
            let k = clamp01(since / fade_out);
            let screen = Vec2::new(self.layout.width, self.layout.height);
            fb.rect(Vec2::ZERO, screen, 0.0, [0.0, 0.0, 0.0, k]);
            fb.finish();
            return;
        }
        self.build_play(t, fb);
        fb.finish();
    }

    /// Map-time range of the results screen.
    pub fn results_screen(&self) -> Option<std::ops::Range<f64>> {
        self.results.range.clone()
    }

    /// The play at `t`: background, objects, HUD, cursor.
    fn build_play(&mut self, t: f64, fb: &mut FrameBuilder) {
        self.pulse = self.kiai_pulse(t);
        self.draw_background(t, fb);
        if self.settings.playfield_borders {
            self.draw_playfield_borders(fb);
        }
        let range = self.visible_objects(t);
        // Spinners below everything else on the playfield (as lazer / stable).
        for i in range.clone().rev() {
            if self.sim.objects[i].is_spinner() {
                self.draw_spinner(i, t, fb);
            }
        }
        if self.settings.follow_points {
            self.draw_follow_points(t, fb);
        }
        // Later objects below earlier ones.
        for i in range.clone().rev() {
            match self.sim.objects[i].kind {
                ObjectKind::Circle => self.draw_circle_object(i, t, fb),
                ObjectKind::Slider(_) => self.draw_slider(i, t, fb),
                ObjectKind::Spinner => {}
            }
        }
        if self.settings.hit_lighting {
            self.draw_lighting(t, fb);
        }
        if self.settings.hit_judgments {
            self.draw_bursts(t, fb);
        }
        if self.settings.show_slider_breaks {
            self.draw_slider_breaks(t, fb);
        }
        if self.settings.approach_circles {
            for i in range.rev() {
                if !self.sim.objects[i].is_spinner() {
                    self.draw_approach(i, t, fb);
                }
            }
        }
        if self.sim.mods.fl() {
            self.draw_flashlight(t, fb);
        }
        self.draw_hud(t, fb);
        self.draw_cursor(t, fb);
    }

    /// Beat pulse in kiai sections: 1 on each beat, decaying before the next.
    fn kiai_pulse(&self, t: f64) -> f32 {
        let info = &self.sim.info;
        if !info.in_kiai(t) {
            return 0.0;
        }
        let Some((beat, len, _)) = info.beat_at(t) else {
            return 0.0;
        };
        let k = clamp01((t - beat) / (len * 0.8).clamp(1.0, 400.0));
        1.0 - ease_out(k)
    }

    fn draw_playfield_borders(&self, fb: &mut FrameBuilder) {
        let a = self.layout.osu_to_screen(Vec2::ZERO);
        let b = self.layout.osu_to_screen(Vec2::new(512.0, 384.0));
        let w = (self.layout.playfield_scale * 0.75).max(1.5);
        let c = rgba(WHITE, 0.55);
        fb.rect(Vec2::new(a.x - w, a.y - w), Vec2::new(b.x + w, a.y), 0.0, c);
        fb.rect(Vec2::new(a.x - w, b.y), Vec2::new(b.x + w, b.y + w), 0.0, c);
        fb.rect(Vec2::new(a.x - w, a.y), Vec2::new(a.x, b.y), 0.0, c);
        fb.rect(Vec2::new(b.x, a.y), Vec2::new(b.x + w, b.y), 0.0, c);
    }

    fn in_break(&self, t: f64) -> f32 {
        // 0 outside breaks, 1 inside, with 300 ms transitions.
        let mut k = 0.0f32;
        for &(s, e) in &self.sim.info.breaks {
            if t > s - 300.0 && t < e + 300.0 {
                let a = clamp01((t - s) / 300.0);
                let b = clamp01((e - t) / 300.0);
                k = k.max(a.min(b));
            }
        }
        k
    }

    /// Background brightness (1 = undimmed) at `t`.
    fn background_brightness(&self, t: f64) -> f32 {
        let mut dim = self.settings.background_dim;
        if self.settings.undim_in_breaks {
            let b = self.in_break(t);
            let target = self.settings.break_dim.min(dim);
            dim += (target - dim) * b;
        }
        1.0 - dim
    }

    fn draw_background(&self, t: f64, fb: &mut FrameBuilder) {
        let screen = Vec2::new(self.layout.width, self.layout.height);
        if let Some(size) = self.background_size {
            // Cover fit, centred; enlarged and shifted against the cursor
            // with parallax.
            let mut cover = (screen.x / size.x).max(screen.y / size.y);
            let mut shift = Vec2::ZERO;
            if self.settings.background_parallax {
                cover *= 1.0 + 2.0 * PARALLAX;
                let c = self.smoothed_cursor(t, 6, 20.0);
                let rel = ((c - Vec2::new(256.0, 192.0)) / Vec2::new(256.0, 192.0))
                    .clamp(Vec2::splat(-1.0), Vec2::ONE);
                shift = -rel * screen * PARALLAX;
            }
            let s = size * cover;
            let min = (screen - s) / 2.0 + shift;
            fb.background(min, min + s, self.background_brightness(t));
        }
        if self.settings.kiai_flash && self.pulse > 0.0 {
            let downbeat = self
                .sim
                .info
                .beat_at(t)
                .is_some_and(|(_, _, in_bar)| in_bar == 0);
            let a = self.pulse * if downbeat { 0.18 } else { 0.1 };
            fb.rect(Vec2::ZERO, screen, 0.0, rgba(WHITE, a));
            fb.additive();
        }
    }

    /// Cursor position averaged over `n` samples `step` ms apart (weighted
    /// towards the newest).
    fn smoothed_cursor(&self, t: f64, n: usize, step: f64) -> Vec2 {
        let mut sum = Vec2::ZERO;
        let mut wsum = 0.0;
        for k in 0..n {
            let w = 1.0 / (1.0 + k as f32);
            sum += self.sim.cursor_at(t - k as f64 * step).pos * w;
            wsum += w;
        }
        sum / wsum
    }

    fn draw_flashlight(&self, t: f64, fb: &mut FrameBuilder) {
        // The light follows the cursor with a short lag.
        let center = self.layout.osu_to_screen(self.smoothed_cursor(t, 8, 15.0));
        let combo = self.sim.stats_at(t).combo;
        let mut scale = if combo >= 200 {
            0.625
        } else if combo >= 100 {
            0.8125
        } else {
            1.0
        };
        scale += 1.5 * self.in_break(t);
        let r = 150.0 * scale * self.layout.playfield_scale;
        let screen = Vec2::new(self.layout.width, self.layout.height);
        fb.flashlight(screen, center, r, r * 0.35, 1.0);
    }
}

/// Combo just before `t`, from the (time, combo) changes.
fn combo_before(changes: &[(f64, u32)], t: f64) -> u32 {
    let i = changes.partition_point(|c| c.0 < t);
    if i == 0 { 0 } else { changes[i - 1].1 }
}

/// Combo right after the changes at `t`.
fn combo_after(changes: &[(f64, u32)], t: f64) -> u32 {
    let i = changes.partition_point(|c| c.0 <= t);
    if i == 0 { 0 } else { changes[i - 1].1 }
}

/// Strain graph resampled into columns spanning the first to the last
/// object, each the highest peak it covers, normalised to the hardest.
fn strain_columns(sim: &Simulation) -> Vec<f32> {
    let g = &sim.info.strains;
    if g.peaks.is_empty() || g.section <= 0.0 {
        return Vec::new();
    }
    let first = sim.first_object_time();
    let last = sim.last_object_time().max(first + 1.0);
    let step = (last - first) / STRAIN_COLUMNS as f64;
    let mut cols: Vec<f32> = (0..STRAIN_COLUMNS)
        .map(|c| {
            let (a, b) = (first + c as f64 * step, first + (c + 1) as f64 * step);
            let mut m = g.at(a).max(g.at(b - 1e-6));
            let mut x = (a - g.start).div_euclid(g.section) * g.section + g.start;
            while x < b {
                m = m.max(g.at(x.max(a)));
                x += g.section;
            }
            m as f32
        })
        .collect();
    // Light smoothing so the outline reads as a curve.
    let raw = cols.clone();
    for (i, c) in cols.iter_mut().enumerate() {
        let l = raw[i.saturating_sub(1)];
        let r = raw[(i + 1).min(raw.len() - 1)];
        *c = 0.25 * l + 0.5 * *c + 0.25 * r;
    }
    let max = cols.iter().copied().fold(0.0f32, f32::max);
    if max > 0.0 {
        for c in &mut cols {
            *c /= max;
        }
    }
    cols
}

/// Simplify a slider path and measure it.
fn slider_geom(path: &[Vec2], head: Vec2, tolerance: f32, radius: f32) -> SliderGeom {
    let mut pts: Vec<Vec2> = if path.is_empty() {
        vec![head]
    } else {
        path.to_vec()
    };
    pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-8);
    let points = simplify(&pts, tolerance);
    let mut cum = Vec::with_capacity(points.len());
    let mut acc = 0.0;
    cum.push(0.0);
    for w in points.windows(2) {
        acc += w[0].distance(w[1]);
        cum.push(acc);
    }
    let end = *points.last().unwrap();
    // Reverse arrows point back along the path, measured over about a radius
    // so a tiny last segment does not skew them.
    let back = |pts: &mut dyn Iterator<Item = Vec2>, from: Vec2| -> f32 {
        let mut target = from;
        for p in pts {
            target = p;
            if p.distance(from) >= radius * 0.5 {
                break;
            }
        }
        let d = target - from;
        if d.length_squared() < 1e-6 {
            0.0
        } else {
            d.y.atan2(d.x)
        }
    };
    let tail_angle = back(&mut points.iter().rev().skip(1).copied(), end);
    let head_angle = back(&mut points.iter().skip(1).copied(), points[0]);
    SliderGeom {
        points,
        cum,
        tail_angle,
        head_angle,
        end,
    }
}

/// Ramer–Douglas–Peucker polyline simplification (iterative).
pub(crate) fn simplify(pts: &[Vec2], tolerance: f32) -> Vec<Vec2> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (pts[a], pts[b]);
        let ab = pb - pa;
        let len2 = ab.length_squared();
        let mut best = (0.0f32, a);
        for (i, p) in pts.iter().enumerate().take(b).skip(a + 1) {
            let d = if len2 < 1e-12 {
                p.distance(pa)
            } else {
                let k = ((*p - pa).dot(ab) / len2).clamp(0.0, 1.0);
                p.distance(pa + ab * k)
            };
            if d > best.0 {
                best = (d, i);
            }
        }
        if best.0 > tolerance {
            keep[best.1] = true;
            stack.push((a, best.1));
            stack.push((best.1, b));
        }
    }
    pts.iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(p, _)| *p)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplify_keeps_shape() {
        let line: Vec<Vec2> = (0..100).map(|i| Vec2::new(i as f32, 0.0)).collect();
        assert_eq!(simplify(&line, 0.1), vec![Vec2::ZERO, Vec2::new(99.0, 0.0)]);
        let arc: Vec<Vec2> = (0..=100)
            .map(|i| {
                let a = i as f32 / 100.0 * std::f32::consts::PI;
                Vec2::new(a.cos(), a.sin()) * 100.0
            })
            .collect();
        let s = simplify(&arc, 0.25);
        assert!(s.len() > 5 && s.len() < 60, "{}", s.len());
        // Every original point is within tolerance of the simplified polyline.
        for p in &arc {
            let d = s
                .windows(2)
                .map(|w| {
                    let ab = w[1] - w[0];
                    let k = ((*p - w[0]).dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
                    p.distance(w[0] + ab * k)
                })
                .fold(f32::MAX, f32::min);
            assert!(d <= 0.25 + 1e-4);
        }
    }

    #[test]
    fn unstable_rate_is_ten_standard_deviations() {
        // Errors -10 and +10: mean 0, standard deviation 10.
        let ur = unstable_rates([-10.0, 10.0], 1.0);
        assert_eq!(ur.len(), 2);
        assert_eq!(ur[0], 0.0);
        assert!((ur[1] - 100.0).abs() < 1e-9);
        // Population deviation of 2, 4, 4, 4, 5, 5, 7, 9 is 2.
        let ur = unstable_rates([2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0], 1.0);
        assert!((ur[7] - 20.0).abs() < 1e-9);
        // Running values: after 2 and 4, deviation 1.
        assert!((ur[1] - 10.0).abs() < 1e-9);
        // DT: map-time errors are 1.5x the game-time ones.
        let ur = unstable_rates([-15.0, 15.0], 1.5);
        assert!((ur[1] - 100.0).abs() < 1e-9);
        // A constant offset is not instability.
        let ur = unstable_rates([12.0; 5], 1.0);
        assert!(ur[4].abs() < 1e-9);
        assert!(unstable_rates(std::iter::empty(), 1.0).is_empty());
    }

    #[test]
    fn hues_cycle() {
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        assert!(close(hue(0.0), [1.0, 0.0, 0.0]));
        assert!(close(hue(1.0 / 3.0), [0.0, 1.0, 0.0]));
        assert!(close(hue(2.0 / 3.0), [0.0, 0.0, 1.0]));
        assert!(close(hue(1.0 / 6.0), [1.0, 1.0, 0.0]));
        assert!(close(hue(1.5), hue(0.5)));
        assert!(close(hue(-0.25), hue(0.75)));
    }

    #[test]
    fn combo_lookups() {
        let c = [(100.0, 1), (200.0, 2), (300.0, 0)];
        assert_eq!(combo_before(&c, 300.0), 2);
        assert_eq!(combo_after(&c, 300.0), 0);
        assert_eq!(combo_before(&c, 50.0), 0);
        assert_eq!(combo_after(&c, 250.0), 2);
    }

    #[test]
    fn key_track_counts() {
        let k = KeyTrack {
            presses: vec![(100.0, 150.0), (300.0, 400.0)],
        };
        assert_eq!(k.count(50.0), 0);
        assert_eq!(k.count(100.0), 1);
        assert_eq!(k.count(350.0), 2);
        assert_eq!(k.state(120.0), (true, 20.0));
        assert_eq!(k.state(200.0), (false, 50.0));
    }
}
