//! .osu parsing (through rosu-map) into the contract's hit objects: combo
//! numbers and colours, stacking, slider geometry and nested objects (ticks,
//! repeats, tail), samples.

use anyhow::{Context, bail};
use glam::Vec2;
use rosu_map::section::general::GameMode;
use rosu_map::section::hit_objects::hit_samples::{
    HitSampleDefaultName, HitSampleInfo, HitSampleInfoName, SampleBank,
};
use rosu_map::section::hit_objects::{Curve, CurveBuffers, HitObjectKind};

use crate::difficulty::{BaseDifficulty, Rules};
use crate::{
    BeatmapInfo, HitObject, ObjectKind, Ruleset, SampleSet, Samples, SliderData, SliderTick,
    StrainGraph, TimingPoint, sound,
};

/// Distance under which objects stack.
const STACK_DISTANCE: f32 = 3.0;

/// Kind of a slider's nested object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NestedKind {
    /// Index into `SliderData::ticks`.
    Tick(usize),
    /// Repeat index (0 = first reverse arrow).
    Repeat(usize),
    Tail,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Nested {
    pub kind: NestedKind,
    /// Time at which it is judged (lazer: exact; stable: floored; the tail
    /// is at the slider's end).
    pub time: f64,
    pub pos: Vec2,
}

/// Slider geometry and timing used by the rulesets.
#[derive(Debug, Clone)]
pub(crate) struct SliderGeom {
    curve: Curve,
    /// Head position before stacking (mods applied).
    head: Vec2,
    stack_offset: Vec2,
    flip: (bool, bool),
    pub spans: u32,
    /// Total duration (end - start).
    pub duration: f64,
    /// Ticks, repeats and tail in lazer's nested order (by span).
    pub nested: Vec<Nested>,
    /// Stable's judgement time of the slider end ("legacy last tick").
    pub legacy_last_tick: f64,
}

impl SliderGeom {
    fn transform(&self, rel: Vec2) -> Vec2 {
        let mut v = rel;
        if self.flip.0 {
            v.x = -v.x;
        }
        if self.flip.1 {
            v.y = -v.y;
        }
        self.head + v + self.stack_offset
    }

    /// Position (mods + stacking) at path progress 0..=1.
    pub fn position_at_path(&self, progress: f64) -> Vec2 {
        let p = self.curve.position_at(progress);
        self.transform(Vec2::new(p.x, p.y))
    }

    /// Path progress of the ball at a completion progress 0..=1 (repeats).
    pub fn path_progress(&self, completion: f64) -> f64 {
        let spans = self.spans as f64;
        let p = (completion * spans) % 1.0;
        let span = (completion * spans) as i64;
        if span % 2 == 1 { 1.0 - p } else { p }
    }

    /// Ball position at map time `t` for a slider starting at `start`.
    pub fn ball_at(&self, start: f64, t: f64) -> Vec2 {
        let completion = if self.duration > 0.0 {
            ((t - start) / self.duration).clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.position_at_path(self.path_progress(completion))
    }
}

/// Per-object data the contract does not carry.
#[derive(Debug, Clone)]
pub(crate) struct ObjExtra {
    pub last_in_combo: bool,
    pub slider: Option<SliderGeom>,
}

/// The parsed beatmap, ready for simulation.
pub(crate) struct Map {
    pub info: BeatmapInfo,
    pub base: BaseDifficulty,
    pub format_version: i32,
    pub objects: Vec<HitObject>,
    pub extra: Vec<ObjExtra>,
}

/// Object before stacking / mods.
struct Raw {
    start: f64,
    end: f64,
    pos: Vec2,
    end_pos: Vec2,
    kind: RawKind,
    new_combo: bool,
    combo_offset: i32,
    samples: Vec<HitSampleInfo>,
}

enum RawKind {
    Circle,
    Spinner,
    Slider(Box<RawSlider>),
}

struct RawSlider {
    curve: Curve,
    spans: u32,
    span_duration: f64,
    /// Lazer nested events relative to the slider start: (kind, offset, path progress, span).
    events: Vec<(NestedKind, f64, f64, u32)>,
    node_samples: Vec<Vec<HitSampleInfo>>,
    length: f64,
}

fn bank(b: SampleBank, default: SampleBank) -> SampleSet {
    match b {
        SampleBank::Soft => SampleSet::Soft,
        SampleBank::Drum => SampleSet::Drum,
        SampleBank::Normal => SampleSet::Normal,
        SampleBank::None => match default {
            SampleBank::Soft => SampleSet::Soft,
            SampleBank::Drum => SampleSet::Drum,
            _ => SampleSet::Normal,
        },
    }
}

/// Resolved rosu-map samples (sample points already applied) to the contract type.
fn convert_samples(list: &[HitSampleInfo], default: SampleBank) -> Samples {
    let normal = list.iter().find(|s| {
        matches!(
            s.name,
            HitSampleInfoName::Default(HitSampleDefaultName::Normal) | HitSampleInfoName::File(_)
        )
    });
    let mut out = Samples {
        sample_set: bank(normal.map_or(SampleBank::None, |s| s.bank), default),
        addition_set: bank(normal.map_or(SampleBank::None, |s| s.bank), default),
        sounds: sound::NORMAL,
        volume: normal.map_or(100, |s| s.volume).clamp(0, 100) as f32 / 100.0,
        custom_index: normal.map_or(0, |s| s.custom_sample_bank.max(0) as u32),
        filename: None,
    };
    let mut addition_seen = false;
    for s in list {
        match &s.name {
            HitSampleInfoName::File(f) => out.filename = Some(f.clone()),
            HitSampleInfoName::Default(name) => {
                let flag = match name {
                    HitSampleDefaultName::Normal => continue,
                    HitSampleDefaultName::Whistle => sound::WHISTLE,
                    HitSampleDefaultName::Finish => sound::FINISH,
                    HitSampleDefaultName::Clap => sound::CLAP,
                };
                out.sounds |= flag;
                if !addition_seen {
                    out.addition_set = bank(s.bank, default);
                    addition_seen = true;
                }
            }
        }
    }
    out
}

/// Lazer's slider event generator (`SliderEventGenerator`), relative to the
/// slider start. Returns ticks/repeats in nested order, then the tail.
fn slider_events(
    span_duration: f64,
    velocity: f64,
    tick_distance: f64,
    total_distance: f64,
    spans: u32,
) -> Vec<(NestedKind, f64, f64, u32)> {
    const MAX_LENGTH: f64 = 100_000.0;
    let length = total_distance.min(MAX_LENGTH);
    let tick_distance = if tick_distance.is_finite() {
        tick_distance.clamp(0.0, length.max(0.0))
    } else {
        0.0
    };
    let min_distance_from_end = velocity * 10.0;
    let mut out = Vec::new();
    let mut tick_index = 0;
    for span in 0..spans {
        let span_start = span as f64 * span_duration;
        let reversed = span % 2 == 1;
        if tick_distance != 0.0 && length > 0.0 {
            let mut ticks = Vec::new();
            let mut d = tick_distance;
            while d <= length {
                if d >= length - min_distance_from_end {
                    break;
                }
                let path_progress = d / length;
                let time_progress = if reversed {
                    1.0 - path_progress
                } else {
                    path_progress
                };
                ticks.push((span_start + time_progress * span_duration, path_progress));
                d += tick_distance;
                if ticks.len() > 10_000 {
                    break;
                }
            }
            if reversed {
                ticks.reverse();
            }
            for (t, p) in ticks {
                out.push((NestedKind::Tick(tick_index), t, p, span));
                tick_index += 1;
            }
        }
        if span < spans - 1 {
            out.push((
                NestedKind::Repeat(span as usize),
                (span + 1) as f64 * span_duration,
                ((span + 1) % 2) as f64,
                span,
            ));
        }
    }
    out.push((
        NestedKind::Tail,
        spans as f64 * span_duration,
        (spans % 2) as f64,
        spans - 1,
    ));
    out
}

/// Main timing section's beat length, as lazer's most common beat length.
fn main_beat_length(map: &rosu_map::Beatmap, last_time: f64) -> f64 {
    let tps = &map.control_points.timing_points;
    if tps.is_empty() {
        return 0.0;
    }
    let mut totals: Vec<(f64, f64)> = Vec::new();
    for (i, tp) in tps.iter().enumerate() {
        let end = tps.get(i + 1).map_or(last_time, |n| n.time).max(tp.time);
        let start = if i == 0 { tp.time.min(end) } else { tp.time };
        let dur = (end - start).max(0.0);
        let bl = (tp.beat_len * 1000.0).round() / 1000.0;
        match totals.iter_mut().find(|(b, _)| *b == bl) {
            Some(e) => e.1 += dur,
            None => totals.push((bl, dur)),
        }
    }
    totals
        .iter()
        .fold((tps[0].beat_len, -1.0), |acc, &(b, d)| {
            if d > acc.1 { (b, d) } else { acc }
        })
        .0
}

/// Kiai sections (start, end), shifted by `offset`; one still on at the end
/// closes at `last_time`.
fn kiai_sections(map: &rosu_map::Beatmap, offset: f64, last_time: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut start: Option<f64> = None;
    for e in &map.control_points.effect_points {
        let t = e.time + offset;
        match (start, e.kiai) {
            (None, true) => start = Some(t),
            (Some(s), false) => {
                if t > s {
                    out.push((s, t));
                }
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start
        && last_time > s
    {
        out.push((s, last_time));
    }
    out
}

impl Map {
    pub fn parse(
        osu_file: &[u8],
        rules: impl Fn(BaseDifficulty) -> Rules,
        flips: (bool, bool),
        ruleset: Ruleset,
    ) -> anyhow::Result<(Map, Rules)> {
        let bm = rosu_map::Beatmap::from_bytes(osu_file).context("invalid .osu file")?;
        if bm.mode != GameMode::Osu {
            bail!(
                "only osu!standard beatmaps are supported (mode {:?})",
                bm.mode
            );
        }
        let base = BaseDifficulty {
            cs: bm.circle_size,
            ar: bm.approach_rate,
            od: bm.overall_difficulty,
            hp: bm.hp_drain_rate,
        };
        let rules = rules(base);
        // Old maps: osu! shifts all times by 24 ms.
        let offset = if bm.format_version < 5 { 24.0 } else { 0.0 };
        let default_bank = bm.default_sample_bank;
        let mut bufs = CurveBuffers::default();

        let mut raws: Vec<Raw> = Vec::with_capacity(bm.hit_objects.len());
        for h in &bm.hit_objects {
            let start = h.start_time + offset;
            match &h.kind {
                HitObjectKind::Circle(c) => raws.push(Raw {
                    start,
                    end: start,
                    pos: Vec2::new(c.pos.x, c.pos.y),
                    end_pos: Vec2::new(c.pos.x, c.pos.y),
                    kind: RawKind::Circle,
                    new_combo: c.new_combo,
                    combo_offset: c.combo_offset,
                    samples: h.samples.clone(),
                }),
                HitObjectKind::Spinner(s) => raws.push(Raw {
                    start,
                    end: start + s.duration,
                    pos: Vec2::new(256.0, 192.0),
                    end_pos: Vec2::new(256.0, 192.0),
                    kind: RawKind::Spinner,
                    new_combo: s.new_combo,
                    combo_offset: 0,
                    samples: h.samples.clone(),
                }),
                HitObjectKind::Slider(s) => {
                    let curve = s.path.borrowed_curve(&mut bufs).to_owned_curve();
                    let spans = s.span_count().max(1) as u32;
                    let length = curve.dist().max(0.0);
                    let velocity = if s.velocity > 0.0 && s.velocity.is_finite() {
                        s.velocity
                    } else {
                        1.0
                    };
                    let span_duration = length / velocity;
                    let tp = bm.control_points.timing_point_at(h.start_time);
                    let beat_len = tp.map_or(1000.0, |t| t.beat_len);
                    let dp = bm.control_points.difficulty_point_at(h.start_time);
                    let generate_ticks = dp.is_none_or(|d| d.generate_ticks);
                    let sv = dp.map_or(1.0, |d| d.slider_velocity);
                    let tick_mult = if bm.format_version < 8 && sv > 0.0 {
                        1.0 / sv
                    } else {
                        1.0
                    };
                    let scoring_distance = velocity * beat_len;
                    let tick_distance = if generate_ticks && bm.slider_tick_rate > 0.0 {
                        scoring_distance / bm.slider_tick_rate * tick_mult
                    } else {
                        f64::INFINITY
                    };
                    let events =
                        slider_events(span_duration, velocity, tick_distance, length, spans);
                    let end_rel = curve.position_at(if spans % 2 == 1 { 1.0 } else { 0.0 });
                    raws.push(Raw {
                        start,
                        end: start + span_duration * spans as f64,
                        pos: Vec2::new(s.pos.x, s.pos.y),
                        end_pos: Vec2::new(s.pos.x + end_rel.x, s.pos.y + end_rel.y),
                        kind: RawKind::Slider(Box::new(RawSlider {
                            curve,
                            spans,
                            span_duration,
                            events,
                            node_samples: s.node_samples.clone(),
                            length,
                        })),
                        new_combo: s.new_combo,
                        combo_offset: s.combo_offset,
                        samples: h.samples.clone(),
                    });
                }
                HitObjectKind::Hold(_) => bail!("osu!mania hold notes are not supported"),
            }
        }

        // Stable judges on integer times: slider ends and nested times floored.
        if ruleset == Ruleset::Stable {
            for r in raws.iter_mut() {
                r.start = r.start.floor();
                r.end = r.end.floor();
            }
        }

        // Stacking, on positions before mods (reflections keep distances).
        let preempt = rules.difficulty.preempt;
        let stacks = if bm.format_version >= 6 {
            stacking(&raws, preempt, bm.stack_leniency)
        } else {
            stacking_old(&raws, preempt, bm.stack_leniency)
        };

        // Combo numbers / colours / last in combo (spinners never start a combo).
        let n = raws.len();
        let mut combo_number = vec![0u32; n];
        let mut color_index = vec![0usize; n];
        let mut new_combo = vec![false; n];
        let mut last_in_combo = vec![false; n];
        {
            let mut number = 0u32;
            let mut index_with_offsets = 0usize;
            for i in 0..n {
                let r = &raws[i];
                let is_spinner = matches!(r.kind, RawKind::Spinner);
                let prev_spinner = i > 0 && matches!(raws[i - 1].kind, RawKind::Spinner);
                if !is_spinner && (r.new_combo || i == 0 || prev_spinner) {
                    number = 1;
                    index_with_offsets += r.combo_offset.max(0) as usize + 1;
                    new_combo[i] = true;
                    if i > 0 {
                        last_in_combo[i - 1] = true;
                    }
                } else {
                    number += 1;
                }
                combo_number[i] = number;
                color_index[i] = index_with_offsets;
            }
            if n > 0 {
                last_in_combo[n - 1] = true;
            }
        }

        let (flip_x, flip_y) = flips;
        let apply_flip = |p: Vec2| {
            Vec2::new(
                if flip_x { 512.0 - p.x } else { p.x },
                if flip_y { 384.0 - p.y } else { p.y },
            )
        };
        let unit = rules.stack_offset();
        let mut objects = Vec::with_capacity(n);
        let mut extra = Vec::with_capacity(n);
        for (i, r) in raws.into_iter().enumerate() {
            let samples = convert_samples(&r.samples, default_bank);
            let stack = stacks[i];
            let stack_offset = if matches!(r.kind, RawKind::Spinner) {
                Vec2::ZERO
            } else {
                Vec2::splat(unit * stack as f32)
            };
            let pos = apply_flip(r.pos) + stack_offset;
            let (kind, end_pos, geom) = match r.kind {
                RawKind::Circle => (ObjectKind::Circle, pos, None),
                RawKind::Spinner => (ObjectKind::Spinner, pos, None),
                RawKind::Slider(s) => {
                    let RawSlider {
                        curve,
                        spans,
                        span_duration,
                        events,
                        node_samples,
                        length,
                    } = *s;
                    let mut geom = SliderGeom {
                        curve,
                        head: apply_flip(r.pos),
                        stack_offset,
                        flip: (flip_x, flip_y),
                        spans,
                        duration: r.end - r.start,
                        nested: Vec::with_capacity(events.len()),
                        legacy_last_tick: 0.0,
                    };
                    let mut ticks = Vec::new();
                    for &(kind, offset, progress, span) in &events {
                        let pos = geom.position_at_path(progress);
                        let time = match (ruleset, kind) {
                            (_, NestedKind::Tail) => r.end,
                            (Ruleset::Stable, _) => r.start + offset.floor(),
                            (Ruleset::Lazer, _) => r.start + offset,
                        };
                        if let NestedKind::Tick(_) = kind {
                            ticks.push(SliderTick { time, pos, span });
                        }
                        geom.nested.push(Nested { kind, time, pos });
                    }
                    geom.legacy_last_tick = match ruleset {
                        Ruleset::Stable => {
                            (r.start + ((r.end - r.start) / 2.0).trunc()).max(r.end - 36.0)
                        }
                        Ruleset::Lazer => {
                            let total = r.end - r.start;
                            (r.start + total / 2.0).max(r.end - 36.0)
                        }
                    };
                    ticks.sort_by(|a, b| a.time.total_cmp(&b.time));
                    // Tick indices follow nested order; re-map to time order.
                    let mut order: Vec<usize> = (0..ticks.len()).collect();
                    let tick_nested: Vec<f64> = geom
                        .nested
                        .iter()
                        .filter_map(|n| match n.kind {
                            NestedKind::Tick(_) => Some(n.time),
                            _ => None,
                        })
                        .collect();
                    order.sort_by(|&a, &b| tick_nested[a].total_cmp(&tick_nested[b]));
                    let mut rank = vec![0; order.len()];
                    for (sorted_i, &orig) in order.iter().enumerate() {
                        rank[orig] = sorted_i;
                    }
                    for nested in geom.nested.iter_mut() {
                        if let NestedKind::Tick(t) = nested.kind {
                            nested.kind = NestedKind::Tick(rank[t]);
                        }
                    }
                    let path = polyline(&geom);
                    let end_pos = geom.position_at_path(if spans % 2 == 1 { 1.0 } else { 0.0 });
                    let node_samples = (0..=spans as usize)
                        .map(|k| {
                            node_samples
                                .get(k)
                                .map(|s| convert_samples(s, default_bank))
                                .unwrap_or_else(|| samples.clone())
                        })
                        .collect();
                    let data = SliderData {
                        path,
                        spans,
                        span_duration: if spans > 0 {
                            (r.end - r.start) / spans as f64
                        } else {
                            span_duration
                        },
                        length,
                        ticks,
                        node_samples,
                    };
                    (ObjectKind::Slider(data), end_pos, Some(geom))
                }
            };
            objects.push(HitObject {
                index: i,
                start_time: r.start,
                end_time: r.end,
                pos,
                end_pos,
                stack_height: stack,
                new_combo: new_combo[i],
                combo_number: combo_number[i],
                combo_color_index: color_index[i],
                kind,
                samples,
            });
            extra.push(ObjExtra {
                last_in_combo: last_in_combo[i],
                slider: geom,
            });
        }

        let last_time = objects.iter().map(|o| o.end_time).fold(0.0, f64::max);
        let color = |c: rosu_map::section::colors::Color| [c.red(), c.green(), c.blue()];
        let custom = |name: &str| {
            bm.custom_colors
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(name))
                .map(|c| color(c.color))
        };
        let info = BeatmapInfo {
            title: bm.title.clone(),
            title_unicode: bm.title_unicode.clone(),
            artist: bm.artist.clone(),
            artist_unicode: bm.artist_unicode.clone(),
            version: bm.version.clone(),
            creator: bm.creator.clone(),
            beatmap_id: bm.beatmap_id,
            beatmapset_id: bm.beatmap_set_id,
            audio_file: bm.audio_file.clone(),
            background_file: (!bm.background_file.is_empty()).then(|| bm.background_file.clone()),
            audio_lead_in: bm.audio_lead_in,
            preview_time: bm.preview_time as f64,
            combo_colors: bm.custom_combo_colors.iter().map(|&c| color(c)).collect(),
            slider_border: custom("SliderBorder"),
            slider_track_override: custom("SliderTrackOverride"),
            breaks: bm
                .breaks
                .iter()
                .map(|b| (b.start_time + offset, b.end_time + offset))
                .collect(),
            stars: 0.0,
            max_combo: 0,
            main_beat_length: main_beat_length(&bm, last_time - offset),
            timing_points: bm
                .control_points
                .timing_points
                .iter()
                .map(|tp| TimingPoint {
                    time: tp.time + offset,
                    beat_length: tp.beat_len,
                    meter: tp.time_signature.numerator.get(),
                })
                .collect(),
            kiai: kiai_sections(&bm, offset, last_time),
            strains: StrainGraph::default(),
        };

        Ok((
            Map {
                info,
                base,
                format_version: bm.format_version,
                objects,
                extra,
            },
            rules,
        ))
    }
}

/// One span of the slider as a polyline (mods + stacking applied).
fn polyline(geom: &SliderGeom) -> Vec<Vec2> {
    let path = geom.curve.path();
    let lengths = geom.curve.lengths();
    let dist = geom.curve.dist();
    let mut out: Vec<Vec2> = Vec::with_capacity(path.len() + 1);
    for (i, p) in path.iter().enumerate() {
        if i > 0 && lengths.get(i).is_some_and(|&l| l >= dist) {
            break;
        }
        let v = geom.transform(Vec2::new(p.x, p.y));
        if out.last() != Some(&v) {
            out.push(v);
        }
    }
    let last = geom.position_at_path(1.0);
    if out.last() != Some(&last) {
        out.push(last);
    }
    if out.is_empty() {
        out.push(geom.position_at_path(0.0));
    }
    out
}

fn stack_threshold(preempt: f64, leniency: f32) -> f32 {
    (preempt as i32) as f32 * leniency
}

/// Stacking for beatmap version >= 6 (lazer's `OsuBeatmapProcessor.applyStacking`,
/// itself a port of stable's).
fn stacking(raws: &[Raw], preempt: f64, leniency: f32) -> Vec<i32> {
    let n = raws.len();
    let mut stack = vec![0i32; n];
    if n == 0 {
        return stack;
    }
    let threshold = stack_threshold(preempt, leniency);
    let is_spinner = |i: usize| matches!(raws[i].kind, RawKind::Spinner);
    let is_slider = |i: usize| matches!(raws[i].kind, RawKind::Slider(_));
    let dist = |a: Vec2, b: Vec2| a.distance(b);

    // (start index 0, end index n-1: the extension pass is a no-op)
    let start_index = 0;
    for i in (start_index + 1..n).rev() {
        let mut n_idx = i;
        let mut obj_i = i;
        if stack[obj_i] != 0 || is_spinner(obj_i) {
            continue;
        }
        if matches!(raws[obj_i].kind, RawKind::Circle) {
            while n_idx > 0 {
                n_idx -= 1;
                let obj_n = n_idx;
                if is_spinner(obj_n) {
                    continue;
                }
                let end_time = raws[obj_n].end;
                if (raws[obj_i].start as i64 - end_time as i64) as f32 > threshold {
                    break;
                }
                if is_slider(obj_n) && dist(raws[obj_n].end_pos, raws[obj_i].pos) < STACK_DISTANCE {
                    let offset = stack[obj_i] - stack[obj_n] + 1;
                    for j in obj_n + 1..=i {
                        if dist(raws[obj_n].end_pos, raws[j].pos) < STACK_DISTANCE {
                            stack[j] -= offset;
                        }
                    }
                    break;
                }
                if dist(raws[obj_n].pos, raws[obj_i].pos) < STACK_DISTANCE {
                    stack[obj_n] = stack[obj_i] + 1;
                    obj_i = obj_n;
                }
            }
        } else if is_slider(obj_i) {
            while n_idx > start_index {
                n_idx -= 1;
                let obj_n = n_idx;
                if is_spinner(obj_n) {
                    continue;
                }
                if raws[obj_i].start - raws[obj_n].start > threshold as f64 {
                    break;
                }
                if dist(raws[obj_n].end_pos, raws[obj_i].pos) < STACK_DISTANCE {
                    stack[obj_n] = stack[obj_i] + 1;
                    obj_i = obj_n;
                }
            }
        }
    }
    stack
}

/// Stacking for beatmap version < 6 (`applyStackingOld`).
fn stacking_old(raws: &[Raw], preempt: f64, leniency: f32) -> Vec<i32> {
    let n = raws.len();
    let mut stack = vec![0i32; n];
    let threshold = stack_threshold(preempt, leniency) as f64;
    for i in 0..n {
        let curr = &raws[i];
        let curr_slider = matches!(curr.kind, RawKind::Slider(_));
        if stack[i] != 0 && !curr_slider {
            continue;
        }
        let mut start_time = curr.end;
        let mut slider_stack = 0;
        for j in i + 1..n {
            if raws[j].start - threshold > start_time {
                break;
            }
            let position2 = if curr_slider { curr.end_pos } else { curr.pos };
            if raws[j].pos.distance(curr.pos) < STACK_DISTANCE {
                stack[i] += 1;
                start_time = raws[j].start;
            } else if raws[j].pos.distance(position2) < STACK_DISTANCE {
                slider_stack += 1;
                stack[j] -= slider_stack;
                start_time = raws[j].start;
            }
        }
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(t: f64, x: f32, y: f32) -> Raw {
        Raw {
            start: t,
            end: t,
            pos: Vec2::new(x, y),
            end_pos: Vec2::new(x, y),
            kind: RawKind::Circle,
            new_combo: false,
            combo_offset: 0,
            samples: vec![],
        }
    }

    fn slider(t: f64, end: f64, from: Vec2, to: Vec2) -> Raw {
        let mut bufs = CurveBuffers::default();
        let curve = Curve::new(GameMode::Osu, &[], None, &mut bufs);
        Raw {
            start: t,
            end,
            pos: from,
            end_pos: to,
            kind: RawKind::Slider(Box::new(RawSlider {
                curve,
                spans: 1,
                span_duration: end - t,
                events: vec![],
                node_samples: vec![],
                length: 0.0,
            })),
            new_combo: false,
            combo_offset: 0,
            samples: vec![],
        }
    }

    #[test]
    fn stacks_circles_upwards() {
        // Three circles on the same spot, close in time: earliest is highest.
        let raws = vec![
            circle(1000.0, 100.0, 100.0),
            circle(1100.0, 100.0, 100.0),
            circle(1200.0, 101.0, 101.0),
        ];
        assert_eq!(stacking(&raws, 600.0, 0.7), vec![2, 1, 0]);
        // Too far apart in time: no stacking (threshold = 600 * 0.2 = 120).
        let raws = vec![circle(1000.0, 100.0, 100.0), circle(1200.0, 100.0, 100.0)];
        assert_eq!(stacking(&raws, 600.0, 0.2), vec![0, 0]);
    }

    #[test]
    fn circles_under_slider_end_stack_downwards() {
        let raws = vec![
            slider(1000.0, 1200.0, Vec2::new(0.0, 0.0), Vec2::new(200.0, 200.0)),
            circle(1300.0, 200.0, 200.0),
            circle(1400.0, 200.0, 200.0),
        ];
        assert_eq!(stacking(&raws, 600.0, 0.7), vec![0, -1, -2]);
    }

    #[test]
    fn old_stacking() {
        let raws = vec![
            circle(1000.0, 100.0, 100.0),
            circle(1100.0, 100.0, 100.0),
            circle(1200.0, 100.0, 100.0),
        ];
        assert_eq!(stacking_old(&raws, 600.0, 0.7), vec![2, 1, 0]);
    }

    #[test]
    fn slider_events_ticks_repeats_tail() {
        // 200 px slider, 2 spans, velocity 1 px/ms, tick every 50 px.
        let ev = slider_events(200.0, 1.0, 50.0, 200.0, 2);
        let kinds: Vec<_> = ev.iter().map(|e| (e.0, e.1)).collect();
        assert_eq!(
            kinds,
            vec![
                (NestedKind::Tick(0), 50.0),
                (NestedKind::Tick(1), 100.0),
                (NestedKind::Tick(2), 150.0),
                (NestedKind::Repeat(0), 200.0),
                (NestedKind::Tick(3), 250.0),
                (NestedKind::Tick(4), 300.0),
                (NestedKind::Tick(5), 350.0),
                (NestedKind::Tail, 400.0),
            ]
        );
        // Reversed span: path progress mirrors.
        assert_eq!(ev[4].2, 0.75);
        // A tick closer than 10 ms of travel to the end is dropped.
        let ev = slider_events(105.0, 1.0, 100.0, 105.0, 1);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].0, NestedKind::Tail);
    }
}

#[cfg(test)]
mod parse_tests {
    use super::*;
    use crate::mods::ModSet;

    /// A small v14 map: circle, 2-span linear slider with a tick per span,
    /// spinner, then a circle starting a new combo with a colour skip.
    const MAP: &str = "osu file format v14

[General]
AudioFilename: audio.mp3
SampleSet: Soft
StackLeniency: 0.7
Mode: 0

[Metadata]
Title:Test
Artist:Someone
Creator:Me
Version:Hard

[Difficulty]
HPDrainRate:5
CircleSize:4
OverallDifficulty:8
ApproachRate:9
SliderMultiplier:1
SliderTickRate:2

[Events]
0,0,\"bg.png\",0,0
2,5000,6000

[TimingPoints]
1000,500,4,2,0,60,1,0
3000,-100,4,2,0,60,0,1
5000,-100,4,2,0,60,0,0
6500,750,3,2,0,60,1,1

[Colours]
Combo1 : 255,0,0
Combo2 : 0,255,0
Combo3 : 0,0,255

[HitObjects]
100,100,1000,1,0,0:0:0:0:
200,100,1500,2,2,L|300:100,2,100,2|0|8,0:0|0:0|0:0,0:0:0:0:
256,192,3000,12,0,4000,0:0:0:0:
300,300,7000,37,0,0:0:0:0:
";

    fn parse(hr: bool, ruleset: Ruleset) -> (Map, Rules) {
        let mods = ModSet {
            clock_rate: 1.0,
            hr,
            ..ModSet::default()
        };
        Map::parse(
            MAP.as_bytes(),
            |b| Rules::new(b, &mods, ruleset),
            (false, hr),
            ruleset,
        )
        .expect("valid map")
    }

    #[test]
    fn slider_path_ticks_repeats_and_samples() {
        let (map, _) = parse(false, Ruleset::Lazer);
        assert_eq!(map.objects.len(), 4);
        let o = &map.objects[1];
        let s = o.slider().expect("slider");
        // 100 px at 100 px/beat (SV 1, multiplier 1), 500 ms per beat.
        assert_eq!(s.spans, 2);
        assert!((s.span_duration - 500.0).abs() < 1e-6);
        assert!((o.end_time - 2500.0).abs() < 1e-6);
        assert!((s.length - 100.0).abs() < 1e-3);
        // Tick rate 2: a tick in the middle of each span.
        let ticks: Vec<f64> = s.ticks.iter().map(|t| t.time).collect();
        assert_eq!(ticks.len(), 2);
        assert!((ticks[0] - 1750.0).abs() < 1e-6 && (ticks[1] - 2250.0).abs() < 1e-6);
        assert_eq!(s.ticks[1].span, 1);
        assert!(s.ticks[0].pos.distance(Vec2::new(250.0, 100.0)) < 0.01);
        // Path from head to the far end, back to the head at the end.
        assert!(s.path.first().unwrap().distance(Vec2::new(200.0, 100.0)) < 0.01);
        assert!(s.path.last().unwrap().distance(Vec2::new(300.0, 100.0)) < 0.01);
        assert!(o.end_pos.distance(o.pos) < 0.01);
        assert!(
            s.ball_position(o.start_time, 1750.0)
                .distance(Vec2::new(250.0, 100.0))
                < 0.5
        );
        // Node samples: head whistle, repeat normal, tail clap; soft set.
        assert_eq!(s.node_samples.len(), 3);
        assert_eq!(s.node_samples[0].sounds, sound::NORMAL | sound::WHISTLE);
        assert_eq!(s.node_samples[1].sounds, sound::NORMAL);
        assert_eq!(s.node_samples[2].sounds, sound::NORMAL | sound::CLAP);
        assert_eq!(s.node_samples[0].sample_set, SampleSet::Soft);
        assert!((s.node_samples[0].volume - 0.6).abs() < 1e-6);
        // Nested objects in judgement order: tick, repeat, tick, tail.
        let kinds: Vec<NestedKind> = map.extra[1]
            .slider
            .as_ref()
            .unwrap()
            .nested
            .iter()
            .map(|n| n.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                NestedKind::Tick(0),
                NestedKind::Repeat(0),
                NestedKind::Tick(1),
                NestedKind::Tail
            ]
        );
    }

    #[test]
    fn combos_colours_and_info() {
        let (map, _) = parse(false, Ruleset::Lazer);
        let o = &map.objects;
        // Circle starts combo 1; slider continues it; the spinner never starts
        // a combo; the circle after it starts a new one, skipping 2 colours.
        assert_eq!((o[0].combo_number, o[0].combo_color_index), (1, 1));
        assert_eq!((o[1].combo_number, o[1].combo_color_index), (2, 1));
        assert!(o[2].is_spinner() && o[2].pos == Vec2::new(256.0, 192.0));
        assert_eq!((o[3].combo_number, o[3].combo_color_index), (1, 4));
        assert!(o[3].new_combo);
        // The spinner closes the first combo (lazer `UpdateComboInformation`).
        let last: Vec<bool> = map.extra.iter().map(|e| e.last_in_combo).collect();
        assert_eq!(last, vec![false, false, true, true]);
        let info = &map.info;
        assert_eq!(info.title, "Test");
        assert_eq!(info.background_file.as_deref(), Some("bg.png"));
        assert_eq!(info.breaks, vec![(5000.0, 6000.0)]);
        assert_eq!(info.combo_colors.len(), 3);
        assert!((info.main_beat_length - 500.0).abs() < 1e-6);
    }

    #[test]
    fn timing_points_and_kiai() {
        let (map, _) = parse(false, Ruleset::Lazer);
        let info = &map.info;
        assert_eq!(
            info.timing_points,
            vec![
                TimingPoint {
                    time: 1000.0,
                    beat_length: 500.0,
                    meter: 4
                },
                TimingPoint {
                    time: 6500.0,
                    beat_length: 750.0,
                    meter: 3
                },
            ]
        );
        // Kiai from 3000 to 5000, then from 6500 to the end of the last object.
        assert_eq!(info.kiai, vec![(3000.0, 5000.0), (6500.0, 7000.0)]);
        assert!(!info.in_kiai(2999.0) && info.in_kiai(3000.0) && info.in_kiai(4999.0));
        assert!(!info.in_kiai(5000.0) && info.in_kiai(6600.0) && !info.in_kiai(7000.0));
        // Beats: every 500 ms from 1000 (4/4), then every 750 ms from 6500 (3/4).
        assert_eq!(info.beat_at(2600.0), Some((2500.0, 500.0, 3)));
        assert_eq!(info.beat_at(3000.0), Some((3000.0, 500.0, 0)));
        assert_eq!(info.beat_at(8000.0), Some((8000.0, 750.0, 2)));
        // Before the first timing point, beats extend backwards.
        assert_eq!(info.beat_at(600.0), Some((500.0, 500.0, 3)));
    }

    #[test]
    fn hard_rock_flips_objects_vertically() {
        let (map, rules) = parse(true, Ruleset::Lazer);
        assert_eq!(map.objects[0].pos, Vec2::new(100.0, 284.0));
        let s = map.objects[1].slider().unwrap();
        assert!(s.path.last().unwrap().distance(Vec2::new(300.0, 284.0)) < 0.01);
        // CS 4 * 1.3 = 5.2.
        assert!((rules.difficulty.cs - 5.2).abs() < 1e-5);
    }

    #[test]
    fn stable_floors_nested_times() {
        let (map, _) = parse(false, Ruleset::Stable);
        let g = map.extra[1].slider.as_ref().unwrap();
        assert!(g.nested.iter().all(|n| n.time.fract() == 0.0));
        // Legacy last tick: max(start + duration / 2, end - 36).
        assert_eq!(g.legacy_last_tick, 2464.0);
    }
}
