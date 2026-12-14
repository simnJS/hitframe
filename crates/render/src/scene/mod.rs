//! Per-frame scene: turns the simulation state at a map time into sprites
//! and slider bodies, in osu!stable's draw order.

mod cursor;
mod hud;
mod objects;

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
}

impl Scene {
    pub fn new(
        sim: Arc<Simulation>,
        settings: RenderSettings,
        assets: Assets,
        background_size: Option<Vec2>,
    ) -> Scene {
        let layout = Layout::new(settings.width, settings.height);
        let d = &sim.difficulty;
        let palette: Vec<[f32; 3]> = {
            let beatmap = &sim.info.combo_colors;
            let list: &[[u8; 3]] = if settings.beatmap_colors && !beatmap.is_empty() {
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
            .map(|o| palette[o.combo_color_index % palette.len()])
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
        self.draw_background(t, fb);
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
        if self.settings.hit_judgments {
            self.draw_bursts(t, fb);
        }
        for i in range.rev() {
            if !self.sim.objects[i].is_spinner() {
                self.draw_approach(i, t, fb);
            }
        }
        if self.sim.mods.fl() {
            self.draw_flashlight(t, fb);
        }
        self.draw_hud(t, fb);
        self.draw_cursor(t, fb);
        fb.finish();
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

    fn draw_background(&self, t: f64, fb: &mut FrameBuilder) {
        let Some(size) = self.background_size else {
            return;
        };
        let screen = Vec2::new(self.layout.width, self.layout.height);
        // Cover fit, centred.
        let k = (screen.x / size.x).max(screen.y / size.y);
        let s = size * k;
        let min = (screen - s) / 2.0;
        let mut dim = self.settings.background_dim.clamp(0.0, 1.0);
        if self.settings.undim_in_breaks {
            let b = self.in_break(t);
            dim -= (dim.min(0.3)) * b;
        }
        fb.background(min, min + s, 1.0 - dim);
    }

    fn draw_flashlight(&self, t: f64, fb: &mut FrameBuilder) {
        // The light follows the cursor with a short lag.
        let mut sum = Vec2::ZERO;
        let mut wsum = 0.0;
        for k in 0..8 {
            let w = 1.0 / (1.0 + k as f32);
            sum += self.sim.cursor_at(t - k as f64 * 15.0).pos * w;
            wsum += w;
        }
        let center = self.layout.osu_to_screen(sum / wsum);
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
