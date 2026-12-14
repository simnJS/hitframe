//! `Simulation::run`: parse, pick the ruleset, simulate, collect timelines.

use anyhow::bail;
use osr::{GameMode, Replay, ReplayFrame};

use crate::beatmap::{Map, NestedKind};
use crate::difficulty::Rules;
use crate::lazer::{self, Lazer};
use crate::mods::ModSet;
use crate::pp::{self, ObjPp};
use crate::record::{Output, Recorder};
use crate::scoring::{
    HealthProcessor, HealthSim, LazerHealth, ObjInfo, Part, ScoreProcessor, ScoreV1, StableHealth,
    StableHealthObj, Standardised,
};
use crate::stable::{self, Stable};
use crate::{Grade, HitObject, ObjectKind, Ruleset, Simulation, Stats};

/// Replay frames as the games play them: the two stable placeholder frames
/// at (256, -500) and frames going back in time are dropped; old maps
/// (format < 5) are shifted like their objects.
pub(crate) fn prepare_frames(raw: &[ReplayFrame], offset: f64) -> Vec<ReplayFrame> {
    let mut out = Vec::with_capacity(raw.len());
    let mut prev_time = 0.0;
    for (i, f) in raw.iter().enumerate() {
        let diff = f.time - prev_time;
        prev_time = f.time;
        if i < 2 && f.x == 256.0 && f.y == -500.0 {
            continue;
        }
        if diff < 0.0 {
            continue;
        }
        out.push(ReplayFrame {
            time: f.time + offset,
            ..*f
        });
    }
    out
}

fn drain_ms(objects: &[HitObject], breaks: &[(f64, f64)]) -> i64 {
    let (Some(first), Some(last)) = (objects.first(), objects.last()) else {
        return 0;
    };
    let pauses: i64 = breaks.iter().map(|&(s, e)| e as i64 - s as i64).sum();
    last.end_time as i64 - first.start_time as i64 - pauses
}

fn stable_grade(s: &Stats, hidden: bool) -> Grade {
    let total = s.n300 + s.n100 + s.n50 + s.nmiss;
    if total == 0 {
        return if hidden { Grade::SSH } else { Grade::SS };
    }
    let r300 = s.n300 as f64 / total as f64;
    let r50 = s.n50 as f64 / total as f64;
    let grade = if r300 == 1.0 {
        Grade::SS
    } else if r300 > 0.9 && r50 < 0.01 && s.nmiss == 0 {
        Grade::S
    } else if (r300 > 0.8 && s.nmiss == 0) || r300 > 0.9 {
        Grade::A
    } else if (r300 > 0.7 && s.nmiss == 0) || r300 > 0.8 {
        Grade::B
    } else if r300 > 0.6 {
        Grade::C
    } else {
        Grade::D
    };
    silver(grade, hidden)
}

fn lazer_grade(s: &Stats, hidden: bool) -> Grade {
    let acc = s.accuracy;
    let mut grade = if acc == 1.0 {
        Grade::SS
    } else if acc >= 0.95 {
        Grade::S
    } else if acc >= 0.9 {
        Grade::A
    } else if acc >= 0.8 {
        Grade::B
    } else if acc >= 0.7 {
        Grade::C
    } else {
        Grade::D
    };
    if matches!(grade, Grade::S | Grade::SS) && s.nmiss > 0 {
        grade = Grade::A;
    }
    silver(grade, hidden)
}

fn silver(grade: Grade, hidden: bool) -> Grade {
    match (grade, hidden) {
        (Grade::SS, true) => Grade::SSH,
        (Grade::S, true) => Grade::SH,
        (g, _) => g,
    }
}

pub(crate) fn run(osu_file: &[u8], replay: &Replay) -> anyhow::Result<Simulation> {
    if replay.mode != GameMode::Osu {
        bail!(
            "only osu!standard replays are supported (mode {:?})",
            replay.mode
        );
    }
    let mods = ModSet::from_replay(replay);
    let ruleset = mods.ruleset();
    let (mut map, rules) = Map::parse(
        osu_file,
        |base| Rules::new(base, &mods, ruleset),
        mods.flips(),
        ruleset,
    )?;
    let offset = if map.format_version < 5 { 24.0 } else { 0.0 };
    let frames = prepare_frames(&replay.frames, offset);

    let objects = &map.objects;
    let extra = &map.extra;
    let info: Vec<ObjInfo> = objects
        .iter()
        .zip(extra)
        .map(|(o, x)| ObjInfo {
            new_combo: o.new_combo,
            last_in_combo: x.last_in_combo,
        })
        .collect();
    let d = rules.difficulty;
    let windows = (d.window_300, d.window_100, d.window_50);
    let breaks = map.info.breaks.clone();

    let rec = match ruleset {
        Ruleset::Lazer => {
            let auto = lazer::autoplay(objects, extra, &rules);
            let maxima: Vec<_> = auto.iter().map(|a| a.2).collect();
            let score: Box<dyn ScoreProcessor> = Box::new(Standardised::new(
                &maxima,
                mods.lazer_score_multiplier(replay.version, map.base),
            ));
            let sim: Vec<HealthSim> = auto
                .iter()
                .map(|&(time, part, result)| HealthSim { time, part, result })
                .collect();
            let times: Vec<(f64, f64)> =
                objects.iter().map(|o| (o.start_time, o.end_time)).collect();
            let health: Box<dyn HealthProcessor> = Box::new(LazerHealth::new(
                rules.hp,
                &sim,
                objects.first().map_or(0.0, |o| o.start_time),
                objects.iter().map(|o| o.end_time).fold(0.0, f64::max),
                &breaks,
                &times,
            ));
            let rec = Recorder::new(objects, info, score, health, windows);
            let live = lazer::live_update_interval(&frames, d.clock_rate);
            Lazer::new(objects, extra, &rules, live, rec).run(&frames)
        }
        Ruleset::Stable => {
            let base = map.base;
            let diff_mult = ScoreV1::difficulty_multiplier(
                base.hp,
                base.od,
                base.cs,
                objects.len(),
                drain_ms(objects, &breaks),
            );
            let score: Box<dyn ScoreProcessor> =
                Box::new(ScoreV1::new(diff_mult, mods.stable_score_multiplier()));
            let hp_objects: Vec<StableHealthObj> = objects
                .iter()
                .zip(extra)
                .map(|(o, x)| StableHealthObj {
                    start: o.start_time,
                    end: o.end_time,
                    slider: x.slider.as_ref().map(|g| {
                        let repeats = g
                            .nested
                            .iter()
                            .filter(|n| !matches!(n.kind, NestedKind::Tick(_)))
                            .count() as u32;
                        let ticks = g.nested.len() as u32 - repeats;
                        (repeats, ticks)
                    }),
                    spinner_requirement: o
                        .is_spinner()
                        .then(|| stable::spinner_requirement(o, rules.od()).max(0) as u32),
                    last_in_combo: x.last_in_combo,
                })
                .collect();
            let health: Box<dyn HealthProcessor> = Box::new(StableHealth::new(
                rules.hp,
                &hp_objects,
                &breaks,
                d.preempt.floor(),
                map.format_version,
                mods.ht,
            ));
            let rec = Recorder::new(objects, info, score, health, windows);
            Stable::new(objects, extra, &rules, &mods, replay.version, rec).run(&frames)
        }
    };

    let Output {
        mut results,
        mut events,
        mut hitsounds,
        stats,
        judgements,
        final_stats,
    } = rec.finish();
    events.sort_by(|a, b| a.time.total_cmp(&b.time));
    hitsounds.sort_by(|a, b| a.time.total_cmp(&b.time));

    // pp, one point per object.
    let mut obj_pp: Vec<ObjPp> = results
        .iter()
        .map(|r| ObjPp {
            time: f64::NEG_INFINITY,
            judgment: r.judgment,
            ticks_hit: 0,
            head_hit: false,
            tail_hit: false,
        })
        .collect();
    for j in &judgements {
        let o = &mut obj_pp[j.object];
        o.time = o.time.max(j.time);
        let hit = j.result.is_hit();
        match j.part {
            Part::Tick | Part::Repeat if hit => o.ticks_hit += 1,
            Part::Head if hit => o.head_hit = true,
            Part::Tail if hit => o.tail_hit = true,
            _ => {}
        }
    }
    for (o, r) in obj_pp.iter_mut().zip(&results) {
        if !o.time.is_finite() {
            o.time = r.judged_at;
        }
    }
    let pp = pp::compute(
        osu_file,
        &mods,
        &obj_pp,
        &stats,
        ruleset == Ruleset::Stable,
        objects.get(1).map(|o| o.start_time),
    )?;
    map.info.stars = pp.stars;
    map.info.max_combo = pp.max_combo;
    map.info.strains = pp.strains;

    for (r, o) in results.iter_mut().zip(objects) {
        if let (Some(s), ObjectKind::Slider(_)) = (r.slider.as_mut(), &o.kind) {
            s.tracking.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
    }

    let hidden = mods.hd || mods.fl;
    let grade = match ruleset {
        Ruleset::Stable => stable_grade(&final_stats, hidden),
        Ruleset::Lazer => lazer_grade(&final_stats, hidden),
    };

    Ok(Simulation {
        info: map.info,
        mods: replay.mods,
        mod_acronyms: mods.acronyms.clone(),
        ruleset,
        difficulty: d,
        objects: map.objects,
        results,
        events,
        hitsounds,
        frames,
        stats,
        pp: pp.timeline,
        final_stats,
        final_pp: pp.final_pp,
        grade,
    })
}
