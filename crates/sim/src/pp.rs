//! Star rating and pp (rosu-pp), gradually over the play.

use anyhow::Context;
use rosu_mods::{GameMode, GameModsIntermode, serde::GameModsSeed};
use rosu_pp::any::ScoreState;
use rosu_pp::{Beatmap, Difficulty, GameMods};
use serde::de::DeserializeSeed;

use crate::mods::ModSet;
use crate::{Judgment, Stats, StrainGraph};

/// Most points in the pp timeline (one per object on shorter maps).
const MAX_POINTS: usize = 600;

/// What one object contributed to the score, for pp.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ObjPp {
    /// Map time at which the object was fully judged.
    pub time: f64,
    pub judgment: Judgment,
    /// Slider ticks + repeats hit (lazer).
    pub ticks_hit: u32,
    /// Slider head hit (counts as a large tick without slider head accuracy).
    pub head_hit: bool,
    pub tail_hit: bool,
}

pub(crate) struct PpResult {
    pub stars: f64,
    pub max_combo: u32,
    pub timeline: Vec<(f64, f64)>,
    pub final_pp: f64,
    pub strains: StrainGraph,
}

/// rosu-pp's strain peaks (aim + speed) placed in map time. The first
/// section ends at the first multiple of the section length (real time) at
/// or after the second object, which is where rosu-pp starts counting.
fn strain_graph(
    diff: &Difficulty,
    map: &Beatmap,
    second_object: Option<f64>,
    clock_rate: f64,
) -> StrainGraph {
    let rosu_pp::any::Strains::Osu(s) = diff.strains(map) else {
        return StrainGraph::default();
    };
    let Some(second) = second_object else {
        return StrainGraph::default();
    };
    let clock = if clock_rate > 0.0 { clock_rate } else { 1.0 };
    let len = rosu_pp::osu::OsuStrains::SECTION_LEN;
    let first_end = (second / clock / len).ceil() * len;
    let n = s.aim.len().max(s.speed.len());
    let peaks = (0..n)
        .map(|i| s.aim.get(i).copied().unwrap_or(0.0) + s.speed.get(i).copied().unwrap_or(0.0))
        .collect();
    StrainGraph {
        start: (first_end - len) * clock,
        section: len * clock,
        peaks,
    }
}

fn game_mods(mods: &ModSet) -> GameMods {
    if let Some(json) = &mods.lazer_json {
        let seed = GameModsSeed::Mode {
            mode: GameMode::Osu,
            deny_unknown_fields: false,
        };
        if let Ok(m) = seed.deserialize(json) {
            return m.into();
        }
        return GameModsIntermode::from_acronyms(&mods.acronyms.concat()).into();
    }
    mods.legacy_bits().into()
}

fn difficulty(mods: &ModSet) -> Difficulty {
    let mut d = Difficulty::new()
        .mods(game_mods(mods))
        .lazer(mods.lazer)
        .clock_rate(mods.clock_rate);
    if let Some(v) = mods.da.ar {
        d = d.ar(v, false);
    }
    if let Some(v) = mods.da.cs {
        d = d.cs(v, false);
    }
    if let Some(v) = mods.da.od {
        d = d.od(v, false);
    }
    if let Some(v) = mods.da.hp {
        d = d.hp(v, false);
    }
    d
}

/// Stats in effect at `t` in a sorted stats timeline.
fn stats_at(stats: &[(f64, Stats)], t: f64) -> Stats {
    let i = stats.partition_point(|(time, _)| *time <= t);
    if i == 0 {
        Stats::default()
    } else {
        stats[i - 1].1
    }
}

pub(crate) fn compute(
    osu_file: &[u8],
    mods: &ModSet,
    objects: &[ObjPp],
    stats: &[(f64, Stats)],
    legacy_score: bool,
    second_object: Option<f64>,
) -> anyhow::Result<PpResult> {
    let map = Beatmap::from_bytes(osu_file).context("rosu-pp could not parse the beatmap")?;
    let diff = difficulty(mods);
    let mut gradual = diff.clone().gradual_performance(&map);
    let slider_acc = mods.lazer && !mods.classic;

    let mut state = ScoreState::new();
    let mut time = f64::NEG_INFINITY;
    let mut timeline = Vec::with_capacity(objects.len());
    let mut last = None;
    // A performance calculation per object is the costly part on long maps:
    // keep the timeline to at most `MAX_POINTS` points.
    let stride = objects.len().div_ceil(MAX_POINTS).max(1);
    let mut pending = 0;
    for (i, o) in objects.iter().enumerate() {
        match o.judgment {
            Judgment::Great => state.n300 += 1,
            Judgment::Ok => state.n100 += 1,
            Judgment::Meh => state.n50 += 1,
            Judgment::Miss => state.misses += 1,
        }
        if slider_acc {
            state.osu_large_tick_hits += o.ticks_hit;
            state.slider_end_hits += o.tail_hit as u32;
        } else {
            state.osu_large_tick_hits += o.ticks_hit + o.head_hit as u32;
            state.osu_small_tick_hits += o.tail_hit as u32;
            state.slider_end_hits += o.tail_hit as u32;
        }
        time = time.max(o.time);
        if (i + 1) % stride != 0 && i + 1 != objects.len() {
            pending += 1;
            continue;
        }
        let s = stats_at(stats, time);
        state.max_combo = s.max_combo;
        if legacy_score {
            state.legacy_total_score = Some(s.score.min(u32::MAX as u64) as u32);
        }
        let skip = std::mem::take(&mut pending);
        match gradual.nth(state.clone(), skip) {
            Some(attrs) => {
                timeline.push((time, attrs.pp()));
                last = Some(attrs);
            }
            None => break,
        }
    }
    let (stars, max_combo, final_pp) = match &last {
        Some(a) => (a.stars(), a.max_combo(), a.pp()),
        None => {
            let attrs = diff.calculate(&map);
            (attrs.stars(), attrs.max_combo(), 0.0)
        }
    };
    let strains = strain_graph(&diff, &map, second_object, mods.clock_rate);
    Ok(PpResult {
        stars,
        max_combo,
        timeline,
        final_pp,
        strains,
    })
}
