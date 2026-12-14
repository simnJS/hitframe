//! Simulation bridge: invokes `osu_sim::Simulation::run` first, and if `osu-sim`
//! is still a stub (returns "not implemented yet"), runs a lightweight fallback
//! osu!standard simulation using `rosu-map` + `rosu-pp` that populates the exact
//! `osu_sim::Simulation` contract.

use anyhow::{Context, Result};
use glam::Vec2;
use osr::{Mods, Replay, ReplayFrame};
use osu_sim::{
    BeatmapInfo, Difficulty, EventKind, GameEvent, Grade, HitObject, HitsoundEvent, HitsoundKind,
    Judgment, ObjectKind, ObjectResult, PLAYFIELD_HEIGHT, Ruleset, SampleSet, Samples, Simulation,
    SliderData, SliderResult, SliderTick, SpinnerResult, Stats, sound,
};
use rosu_map::Beatmap;
use rosu_map::section::hit_objects::hit_samples::{
    HitSampleDefaultName, HitSampleInfo, HitSampleInfoName, SampleBank,
};
use rosu_map::section::hit_objects::{CurveBuffers, HitObjectKind};

pub struct SimOutput {
    pub sim: Simulation,
    pub used_osu_sim_crate: bool,
}

/// Run the gameplay simulation, delegating to `osu-sim` when implemented and
/// falling back to `rosu-map` + `rosu-pp` otherwise.
pub fn run_simulation(osu_bytes: &[u8], replay: &Replay) -> Result<SimOutput> {
    match Simulation::run(osu_bytes, replay) {
        Ok(sim) => Ok(SimOutput {
            sim,
            used_osu_sim_crate: true,
        }),
        Err(err) if err.to_string().contains("not implemented yet") => {
            let sim = run_fallback_sim(osu_bytes, replay)?;
            Ok(SimOutput {
                sim,
                used_osu_sim_crate: false,
            })
        }
        Err(err) => Err(err),
    }
}

fn run_fallback_sim(osu_bytes: &[u8], replay: &Replay) -> Result<Simulation> {
    let mut map = Beatmap::from_bytes(osu_bytes).context("rosu-map failed to parse .osu")?;

    let mods = replay.mods;
    let is_lazer = replay.is_lazer();
    let ruleset = if is_lazer && !replay.lazer.as_ref().is_some_and(|l| l.has_mod("CL")) {
        Ruleset::Lazer
    } else {
        Ruleset::Stable
    };

    // Resolve clock rate (supporting lazer custom speed_change).
    let mut clock_rate = mods.clock_rate();
    if let Some(lazer) = &replay.lazer {
        for m in &lazer.mods {
            if let Some(rate) = m
                .settings
                .get("speed_change")
                .and_then(|v| v.as_f64())
                .filter(|r| *r > 0.0 && r.is_finite())
            {
                clock_rate = rate;
            }
        }
    }

    let mod_acronyms: Vec<String> = if let Some(lazer) = &replay.lazer
        && !lazer.mods.is_empty()
    {
        lazer
            .mods
            .iter()
            .map(|m| m.acronym.to_ascii_uppercase())
            .collect()
    } else {
        mods.acronyms().into_iter().map(str::to_string).collect()
    };

    // Difficulty with HR/EZ applied.
    let diff_mult = if mods.hr() {
        1.4f32
    } else if mods.ez() {
        0.5f32
    } else {
        1.0f32
    };
    let cs = (map.circle_size
        * if mods.hr() {
            1.3
        } else if mods.ez() {
            0.5
        } else {
            1.0
        })
    .clamp(0.0, 10.0);
    let ar = (map.approach_rate * diff_mult).clamp(0.0, 10.0);
    let od = (map.overall_difficulty * diff_mult).clamp(0.0, 10.0);
    let hp = (map.hp_drain_rate * diff_mult).clamp(0.0, 10.0);

    let radius = 54.4 - 4.48 * cs;
    let preempt = if ar < 5.0 {
        1200.0 + 600.0 * (5.0 - ar as f64) / 5.0
    } else {
        1200.0 - 750.0 * (ar as f64 - 5.0) / 5.0
    };
    let fade_in = if ar < 5.0 {
        800.0 + 400.0 * (5.0 - ar as f64) / 5.0
    } else {
        800.0 - 500.0 * (ar as f64 - 5.0) / 5.0
    };
    let window_300 = 80.0 - 6.0 * od as f64;
    let window_100 = 140.0 - 8.0 * od as f64;
    let window_50 = 200.0 - 10.0 * od as f64;

    let difficulty = Difficulty {
        cs,
        ar,
        od,
        hp,
        radius,
        preempt,
        fade_in,
        window_300,
        window_100,
        window_50,
        clock_rate,
    };

    // Compute real star rating + pp via rosu-pp (verifying rosu-pp runs in WASM!).
    let (stars, max_combo_pp, final_pp) = compute_rosu_pp(osu_bytes, replay, clock_rate);

    let hr = mods.hr();
    let flip = |p: Vec2| -> Vec2 {
        if hr {
            Vec2::new(p.x, PLAYFIELD_HEIGHT - p.y)
        } else {
            p
        }
    };

    // Build HitObjects with slider curves, ticks, and combo colors.
    let mut curve_bufs = CurveBuffers::default();
    let mut objects: Vec<HitObject> = Vec::with_capacity(map.hit_objects.len());
    let mut combo_color_index = 0usize;
    let mut combo_number = 0u32;
    let default_bank = map.default_sample_bank;
    let default_vol = (map.default_sample_volume.clamp(0, 100) as f32) / 100.0;

    for (idx, ho) in map.hit_objects.iter_mut().enumerate() {
        let start_time = ho.start_time;
        let tp = map.control_points.timing_point_at(start_time);
        let beat_len = tp.map(|t| t.beat_len).unwrap_or(500.0);
        let dp = map.control_points.difficulty_point_at(start_time);
        let slider_vel = dp
            .map(|d| d.slider_velocity)
            .unwrap_or(1.0)
            .clamp(0.1, 10.0);
        let sp = map.control_points.sample_point_at(start_time);
        let tp_bank = sp.map(|s| s.sample_bank).unwrap_or(default_bank);
        let tp_vol = sp
            .map(|s| (s.sample_volume.clamp(0, 100) as f32) / 100.0)
            .unwrap_or(default_vol);
        let tp_custom = sp.map(|s| s.custom_sample_bank.max(0) as u32).unwrap_or(0);

        let is_new_combo = ho.kind.new_combo() || idx == 0;
        let combo_offset = match &ho.kind {
            HitObjectKind::Circle(c) => c.combo_offset,
            HitObjectKind::Slider(s) => s.combo_offset,
            HitObjectKind::Spinner(_) | HitObjectKind::Hold(_) => 0,
        };
        if is_new_combo {
            combo_number = 1;
            if idx > 0 {
                combo_color_index += 1 + combo_offset.max(0) as usize;
            }
        } else {
            combo_number += 1;
        }

        let base_samples = resolve_samples(&ho.samples, tp_bank, tp_vol, tp_custom);

        match &mut ho.kind {
            HitObjectKind::Circle(c) => {
                let pos = flip(Vec2::new(c.pos.x, c.pos.y));
                objects.push(HitObject {
                    index: idx,
                    start_time,
                    end_time: start_time,
                    pos,
                    end_pos: pos,
                    stack_height: 0,
                    new_combo: is_new_combo,
                    combo_number,
                    combo_color_index,
                    kind: ObjectKind::Circle,
                    samples: base_samples,
                });
            }
            HitObjectKind::Slider(s) => {
                let head = Vec2::new(s.pos.x, s.pos.y);
                let spans = s.span_count().max(1) as u32;
                let curve = s.path.curve_with_bufs(&mut curve_bufs);
                let dist = curve.dist().max(1.0);
                let px_per_beat = map.slider_multiplier * 100.0 * slider_vel;
                let span_duration = (dist / px_per_beat.max(1e-3)) * beat_len;
                let end_time = start_time + span_duration * spans as f64;

                // Sample polyline densely (~6 osu px per segment) for smooth rendering.
                let segments = ((dist / 6.0).ceil() as usize).clamp(2, 160);
                let mut path = Vec::with_capacity(segments + 1);
                for i in 0..=segments {
                    let frac = i as f64 / segments as f64;
                    let rel = curve.position_at(frac);
                    path.push(flip(Vec2::new(head.x + rel.x, head.y + rel.y)));
                }
                let head_pos = path[0];
                let tail_pos = if spans % 2 == 1 {
                    *path.last().unwrap_or(&head_pos)
                } else {
                    head_pos
                };

                // Generate slider ticks.
                let tick_dist =
                    (map.slider_multiplier * 100.0 * slider_vel) / map.slider_tick_rate.max(0.01);
                let mut ticks = Vec::new();
                if tick_dist > 1.0 && dist > tick_dist + 10.0 {
                    for span in 0..spans {
                        let reverse = span % 2 == 1;
                        let mut d = tick_dist;
                        while d < dist - 10.0 {
                            let frac_along_span = d / dist;
                            let path_frac = if reverse {
                                1.0 - frac_along_span
                            } else {
                                frac_along_span
                            };
                            let rel = curve.position_at(path_frac);
                            let t = start_time + (span as f64 + frac_along_span) * span_duration;
                            ticks.push(SliderTick {
                                time: t,
                                pos: flip(Vec2::new(head.x + rel.x, head.y + rel.y)),
                                span,
                            });
                            d += tick_dist;
                        }
                    }
                    ticks.sort_by(|a, b| a.time.total_cmp(&b.time));
                }

                let node_samples = if s.node_samples.len() == (spans + 1) as usize {
                    s.node_samples
                        .iter()
                        .enumerate()
                        .map(|(ni, list)| {
                            let nt = start_time + ni as f64 * span_duration;
                            let nsp = map.control_points.sample_point_at(nt);
                            let nb = nsp.map(|p| p.sample_bank).unwrap_or(tp_bank);
                            let nv = nsp
                                .map(|p| (p.sample_volume.clamp(0, 100) as f32) / 100.0)
                                .unwrap_or(tp_vol);
                            let nc = nsp
                                .map(|p| p.custom_sample_bank.max(0) as u32)
                                .unwrap_or(tp_custom);
                            resolve_samples(list, nb, nv, nc)
                        })
                        .collect()
                } else {
                    vec![base_samples.clone(); (spans + 1) as usize]
                };

                objects.push(HitObject {
                    index: idx,
                    start_time,
                    end_time,
                    pos: head_pos,
                    end_pos: tail_pos,
                    stack_height: 0,
                    new_combo: is_new_combo,
                    combo_number,
                    combo_color_index,
                    kind: ObjectKind::Slider(SliderData {
                        path,
                        spans,
                        span_duration,
                        length: dist,
                        ticks,
                        node_samples,
                    }),
                    samples: base_samples,
                });
            }
            HitObjectKind::Spinner(sp_obj) => {
                let center = Vec2::new(256.0, 192.0);
                objects.push(HitObject {
                    index: idx,
                    start_time,
                    end_time: start_time + sp_obj.duration.max(0.0),
                    pos: center,
                    end_pos: center,
                    stack_height: 0,
                    new_combo: true,
                    combo_number: 1,
                    combo_color_index,
                    kind: ObjectKind::Spinner,
                    samples: base_samples,
                });
            }
            HitObjectKind::Hold(_) => {}
        }
    }

    // Apply replay frames (HR flip if needed) sorted by time.
    let mut frames: Vec<ReplayFrame> = replay
        .frames
        .iter()
        .map(|f| ReplayFrame {
            time: f.time,
            x: f.x,
            y: if hr { PLAYFIELD_HEIGHT - f.y } else { f.y },
            keys: f.keys,
        })
        .collect();
    frames.sort_by(|a, b| a.time.total_cmp(&b.time));

    // Extract fresh key-press events from replay frames for hit detection.
    let mut presses: Vec<(f64, Vec2, bool)> = Vec::new();
    let mut prev_left = false;
    let mut prev_right = false;
    for f in &frames {
        let left = f.keys.left();
        let right = f.keys.right();
        if left && !prev_left {
            presses.push((f.time, Vec2::new(f.x, f.y), false));
        }
        if right && !prev_right {
            presses.push((f.time, Vec2::new(f.x, f.y), false));
        }
        prev_left = left;
        prev_right = right;
    }

    // Simulate judgments, combo, stats, game events, and hitsounds.
    let mut results = Vec::with_capacity(objects.len());
    let mut events = Vec::with_capacity(objects.len() * 2);
    let mut hitsounds = Vec::with_capacity(objects.len() * 2);
    let mut stats_timeline = Vec::with_capacity(objects.len());
    let mut pp_timeline = Vec::with_capacity(objects.len());

    let mut cur_stats = Stats {
        accuracy: 1.0,
        hp: 1.0,
        ..Stats::default()
    };

    for (obj_idx, obj) in objects.iter().enumerate() {
        let head_hit = find_press(&mut presses, obj.start_time, obj.pos, radius, window_50);
        match &obj.kind {
            ObjectKind::Circle => {
                let (judgment, hit_time, hit_error, judged_at) = match head_hit {
                    Some((t, err)) => {
                        let a = err.abs();
                        let j = if a <= window_300 {
                            Judgment::Great
                        } else if a <= window_100 {
                            Judgment::Ok
                        } else {
                            Judgment::Meh
                        };
                        (j, Some(t), Some(err), t)
                    }
                    None => (Judgment::Miss, None, None, obj.start_time + window_50),
                };

                if let Some(ht) = hit_time {
                    events.push(GameEvent {
                        time: ht,
                        object: obj_idx,
                        kind: EventKind::HeadHit,
                        pos: obj.pos,
                        hit_error,
                    });
                    hitsounds.push(HitsoundEvent {
                        time: ht,
                        kind: HitsoundKind::Hit,
                        samples: obj.samples.clone(),
                    });
                }
                events.push(GameEvent {
                    time: judged_at,
                    object: obj_idx,
                    kind: EventKind::Judgment(judgment),
                    pos: obj.pos,
                    hit_error,
                });

                apply_judgment(
                    &mut cur_stats,
                    judgment,
                    judged_at,
                    obj_idx,
                    obj.pos,
                    &mut events,
                    &mut hitsounds,
                );
                stats_timeline.push((judged_at, cur_stats));
                results.push(ObjectResult {
                    judgment,
                    judged_at,
                    hit_time,
                    hit_error,
                    head_judgment: judgment,
                    slider: None,
                    spinner: None,
                });
            }
            ObjectKind::Slider(sd) => {
                let (head_judgment, hit_time, hit_error) = match head_hit {
                    Some((t, err)) => {
                        let a = err.abs();
                        let j = if a <= window_300 {
                            Judgment::Great
                        } else if a <= window_100 {
                            Judgment::Ok
                        } else {
                            Judgment::Meh
                        };
                        (j, Some(t), Some(err))
                    }
                    None => (Judgment::Miss, None, None),
                };

                if let Some(ht) = hit_time {
                    events.push(GameEvent {
                        time: ht,
                        object: obj_idx,
                        kind: EventKind::HeadHit,
                        pos: obj.pos,
                        hit_error,
                    });
                    if let Some(s) = sd.node_samples.first() {
                        hitsounds.push(HitsoundEvent {
                            time: ht,
                            kind: HitsoundKind::Hit,
                            samples: s.clone(),
                        });
                    }
                    cur_stats.combo += 1;
                    cur_stats.max_combo = cur_stats.max_combo.max(cur_stats.combo);
                }

                // Track ball in 12 ms steps.
                let follow_r = radius * 2.4;
                let mut tracking = Vec::new();
                let mut in_track = hit_time.is_some();
                let mut seg_start = hit_time.unwrap_or(obj.start_time);
                let mut t = obj.start_time;
                while t <= obj.end_time {
                    let cur = cursor_at_frames(&frames, t);
                    let ball = sd.ball_position(obj.start_time, t);
                    let active_r = if in_track { follow_r } else { radius };
                    let now_track = cur.keys.any() && cur.pos.distance(ball) <= active_r;
                    if now_track && !in_track {
                        in_track = true;
                        seg_start = t;
                    } else if !now_track && in_track {
                        in_track = false;
                        if t > seg_start {
                            tracking.push((seg_start, t));
                        }
                    }
                    t += 12.0;
                }
                if in_track && obj.end_time > seg_start {
                    tracking.push((seg_start, obj.end_time));
                }

                let is_tracked_at = |time: f64| -> bool {
                    tracking
                        .iter()
                        .any(|(a, b)| time >= *a - 12.0 && time <= *b + 12.0)
                };

                let mut hits = usize::from(hit_time.is_some());
                let total_checkpoints = 1 + sd.ticks.len() + sd.spans as usize;

                let mut ticks_hit = Vec::with_capacity(sd.ticks.len());
                for tick in &sd.ticks {
                    let ok = is_tracked_at(tick.time);
                    ticks_hit.push(ok);
                    if ok {
                        hits += 1;
                        cur_stats.combo += 1;
                        cur_stats.max_combo = cur_stats.max_combo.max(cur_stats.combo);
                        cur_stats.slider_ticks_hit += 1;
                        hitsounds.push(HitsoundEvent {
                            time: tick.time,
                            kind: HitsoundKind::SliderTick,
                            samples: obj.samples.clone(),
                        });
                    } else {
                        cur_stats.combo = 0;
                    }
                    events.push(GameEvent {
                        time: tick.time,
                        object: obj_idx,
                        kind: EventKind::SliderTick { hit: ok },
                        pos: tick.pos,
                        hit_error: None,
                    });
                }

                let mut repeats_hit = Vec::new();
                for rep in 1..sd.spans {
                    let rt = obj.start_time + rep as f64 * sd.span_duration;
                    let ok = is_tracked_at(rt);
                    repeats_hit.push(ok);
                    if ok {
                        hits += 1;
                        cur_stats.combo += 1;
                        cur_stats.max_combo = cur_stats.max_combo.max(cur_stats.combo);
                        if let Some(s) = sd.node_samples.get(rep as usize) {
                            hitsounds.push(HitsoundEvent {
                                time: rt,
                                kind: HitsoundKind::Hit,
                                samples: s.clone(),
                            });
                        }
                    } else {
                        cur_stats.combo = 0;
                    }
                    events.push(GameEvent {
                        time: rt,
                        object: obj_idx,
                        kind: EventKind::SliderRepeat { hit: ok },
                        pos: sd.ball_position(obj.start_time, rt),
                        hit_error: None,
                    });
                }

                let end_hit = is_tracked_at((obj.end_time - 36.0).max(obj.start_time));
                if end_hit {
                    hits += 1;
                    cur_stats.slider_ends_hit += 1;
                    if let Some(s) = sd.node_samples.last() {
                        hitsounds.push(HitsoundEvent {
                            time: obj.end_time,
                            kind: HitsoundKind::Hit,
                            samples: s.clone(),
                        });
                    }
                }
                events.push(GameEvent {
                    time: obj.end_time,
                    object: obj_idx,
                    kind: EventKind::SliderEnd { hit: end_hit },
                    pos: obj.end_pos,
                    hit_error: None,
                });

                let judgment = if hits == total_checkpoints {
                    Judgment::Great
                } else if hits * 2 >= total_checkpoints {
                    Judgment::Ok
                } else if hits > 0 {
                    Judgment::Meh
                } else {
                    Judgment::Miss
                };

                events.push(GameEvent {
                    time: obj.end_time,
                    object: obj_idx,
                    kind: EventKind::Judgment(judgment),
                    pos: obj.end_pos,
                    hit_error: None,
                });
                apply_judgment(
                    &mut cur_stats,
                    judgment,
                    obj.end_time,
                    obj_idx,
                    obj.end_pos,
                    &mut events,
                    &mut hitsounds,
                );
                stats_timeline.push((obj.end_time, cur_stats));
                results.push(ObjectResult {
                    judgment,
                    judged_at: obj.end_time,
                    hit_time,
                    hit_error,
                    head_judgment,
                    slider: Some(SliderResult {
                        ticks_hit,
                        repeats_hit,
                        end_hit,
                        tracking,
                    }),
                    spinner: None,
                });
            }
            ObjectKind::Spinner => {
                let judgment = Judgment::Great;
                hitsounds.push(HitsoundEvent {
                    time: obj.end_time,
                    kind: HitsoundKind::Hit,
                    samples: obj.samples.clone(),
                });
                events.push(GameEvent {
                    time: obj.end_time,
                    object: obj_idx,
                    kind: EventKind::Judgment(judgment),
                    pos: obj.pos,
                    hit_error: None,
                });
                apply_judgment(
                    &mut cur_stats,
                    judgment,
                    obj.end_time,
                    obj_idx,
                    obj.pos,
                    &mut events,
                    &mut hitsounds,
                );
                stats_timeline.push((obj.end_time, cur_stats));
                results.push(ObjectResult {
                    judgment,
                    judged_at: obj.end_time,
                    hit_time: Some(obj.start_time),
                    hit_error: Some(0.0),
                    head_judgment: judgment,
                    slider: None,
                    spinner: Some(SpinnerResult::default()),
                });
            }
        }

        // Smooth progressive PP curve up to rosu-pp final_pp.
        let frac = (obj_idx + 1) as f64 / objects.len().max(1) as f64;
        pp_timeline.push((obj.end_time, final_pp * frac));
    }

    events.sort_by(|a, b| a.time.total_cmp(&b.time));
    hitsounds.sort_by(|a, b| a.time.total_cmp(&b.time));
    stats_timeline.sort_by(|a, b| a.0.total_cmp(&b.0));

    let main_beat_length = map
        .control_points
        .timing_points
        .first()
        .map(|t| t.beat_len)
        .unwrap_or(500.0);

    let info = BeatmapInfo {
        title: map.title,
        title_unicode: map.title_unicode,
        artist: map.artist,
        artist_unicode: map.artist_unicode,
        version: map.version,
        creator: map.creator,
        beatmap_id: map.beatmap_id,
        beatmapset_id: map.beatmap_set_id,
        audio_file: map.audio_file,
        background_file: if map.background_file.is_empty() {
            None
        } else {
            Some(map.background_file)
        },
        audio_lead_in: map.audio_lead_in,
        preview_time: map.preview_time as f64,
        combo_colors: map
            .custom_combo_colors
            .into_iter()
            .map(|c| [c.red(), c.green(), c.blue()])
            .collect(),
        slider_border: None,
        slider_track_override: None,
        breaks: map
            .breaks
            .into_iter()
            .map(|b| (b.start_time, b.end_time))
            .collect(),
        stars,
        max_combo: max_combo_pp,
        main_beat_length,
    };

    let grade = compute_grade(&cur_stats, mods);

    Ok(Simulation {
        info,
        mods,
        mod_acronyms,
        ruleset,
        difficulty,
        objects,
        results,
        events,
        hitsounds,
        frames,
        stats: stats_timeline,
        pp: pp_timeline,
        final_stats: cur_stats,
        final_pp,
        grade,
    })
}

fn compute_rosu_pp(osu_bytes: &[u8], replay: &Replay, clock_rate: f64) -> (f64, u32, f64) {
    let Ok(pp_map) = rosu_pp::Beatmap::from_bytes(osu_bytes) else {
        return (0.0, 0, 0.0);
    };
    let diff = rosu_pp::Difficulty::new()
        .mods(replay.mods.0)
        .clock_rate(clock_rate)
        .calculate(&pp_map);
    let stars = diff.stars();
    let max_combo = diff.max_combo();
    let perf = rosu_pp::Performance::new(diff)
        .mods(replay.mods.0)
        .clock_rate(clock_rate)
        .combo(replay.max_combo as u32)
        .n300(replay.n300 as u32)
        .n100(replay.n100 as u32)
        .n50(replay.n50 as u32)
        .misses(replay.nmiss as u32)
        .calculate();
    (stars, max_combo, perf.pp())
}

fn find_press(
    presses: &mut [(f64, Vec2, bool)],
    target_time: f64,
    pos: Vec2,
    radius: f32,
    window_50: f64,
) -> Option<(f64, f64)> {
    let start_idx = presses.partition_point(|(t, _, _)| *t < target_time - window_50);
    for (t, p, used) in &mut presses[start_idx..] {
        if *t > target_time + window_50 {
            break;
        }
        if *used {
            continue;
        }
        if p.distance(pos) <= radius * 1.05 {
            *used = true;
            return Some((*t, *t - target_time));
        }
    }
    None
}

fn cursor_at_frames(frames: &[ReplayFrame], t: f64) -> osu_sim::CursorState {
    if frames.is_empty() {
        return osu_sim::CursorState::default();
    }
    let i = frames.partition_point(|fr| fr.time <= t);
    if i == 0 {
        let a = frames[0];
        return osu_sim::CursorState {
            pos: Vec2::new(a.x, a.y),
            keys: a.keys,
        };
    }
    if i >= frames.len() {
        let a = frames[frames.len() - 1];
        return osu_sim::CursorState {
            pos: Vec2::new(a.x, a.y),
            keys: a.keys,
        };
    }
    let (a, b) = (frames[i - 1], frames[i]);
    let span = b.time - a.time;
    let k = if span > 0.0 {
        ((t - a.time) / span) as f32
    } else {
        0.0
    };
    osu_sim::CursorState {
        pos: Vec2::new(a.x, a.y).lerp(Vec2::new(b.x, b.y), k),
        keys: a.keys,
    }
}

fn apply_judgment(
    stats: &mut Stats,
    judgment: Judgment,
    time: f64,
    obj_idx: usize,
    pos: Vec2,
    events: &mut Vec<GameEvent>,
    hitsounds: &mut Vec<HitsoundEvent>,
) {
    match judgment {
        Judgment::Great => {
            stats.n300 += 1;
            stats.combo += 1;
            stats.score += 300 + (300 * stats.combo as u64) / 25;
            stats.hp = (stats.hp + 0.03).min(1.0);
        }
        Judgment::Ok => {
            stats.n100 += 1;
            stats.combo += 1;
            stats.score += 100 + (100 * stats.combo as u64) / 25;
            stats.hp = (stats.hp + 0.01).min(1.0);
        }
        Judgment::Meh => {
            stats.n50 += 1;
            stats.combo += 1;
            stats.score += 50;
            stats.hp = (stats.hp - 0.02).max(0.0);
        }
        Judgment::Miss => {
            if stats.combo >= 20 {
                events.push(GameEvent {
                    time,
                    object: obj_idx,
                    kind: EventKind::ComboBreak,
                    pos,
                    hit_error: None,
                });
                hitsounds.push(HitsoundEvent {
                    time,
                    kind: HitsoundKind::ComboBreak,
                    samples: Samples {
                        sample_set: SampleSet::Normal,
                        addition_set: SampleSet::Normal,
                        sounds: sound::NORMAL,
                        volume: 0.7,
                        custom_index: 0,
                        filename: None,
                    },
                });
            }
            stats.nmiss += 1;
            stats.combo = 0;
            stats.hp = (stats.hp - 0.08).max(0.0);
        }
    }
    stats.max_combo = stats.max_combo.max(stats.combo);
    let total = (stats.n300 + stats.n100 + stats.n50 + stats.nmiss) as f64;
    stats.accuracy = if total > 0.0 {
        (300.0 * stats.n300 as f64 + 100.0 * stats.n100 as f64 + 50.0 * stats.n50 as f64)
            / (300.0 * total)
    } else {
        1.0
    };
}

fn compute_grade(s: &Stats, mods: Mods) -> Grade {
    let silver = mods.hd() || mods.fl();
    let total = s.n300 + s.n100 + s.n50 + s.nmiss;
    if total == 0 {
        return if silver { Grade::SSH } else { Grade::SS };
    }
    let r300 = s.n300 as f64 / total as f64;
    let r50 = s.n50 as f64 / total as f64;
    if s.nmiss == 0 && s.n100 == 0 && s.n50 == 0 {
        if silver { Grade::SSH } else { Grade::SS }
    } else if s.nmiss == 0 && r300 > 0.9 && r50 <= 0.01 {
        if silver { Grade::SH } else { Grade::S }
    } else if (r300 > 0.8 && s.nmiss == 0) || r300 > 0.9 {
        Grade::A
    } else if (r300 > 0.7 && s.nmiss == 0) || r300 > 0.8 {
        Grade::B
    } else if r300 > 0.6 {
        Grade::C
    } else {
        Grade::D
    }
}

fn bank_to_set(bank: SampleBank) -> SampleSet {
    match bank {
        SampleBank::Soft => SampleSet::Soft,
        SampleBank::Drum => SampleSet::Drum,
        _ => SampleSet::Normal,
    }
}

fn resolve_samples(
    infos: &[HitSampleInfo],
    default_bank: SampleBank,
    default_vol: f32,
    default_custom: u32,
) -> Samples {
    let mut sounds = sound::NORMAL;
    let mut sample_set = bank_to_set(default_bank);
    let mut addition_set = sample_set;
    let mut volume = default_vol.clamp(0.05, 1.0);
    let mut custom_index = default_custom;
    let mut filename = None;

    for info in infos {
        if info.volume > 0 {
            volume = (info.volume.clamp(0, 100) as f32) / 100.0;
        }
        if let Some(suffix) = info.suffix {
            custom_index = suffix.get();
        }
        match &info.name {
            HitSampleInfoName::Default(HitSampleDefaultName::Normal) => {
                sounds |= sound::NORMAL;
                if info.bank_specified {
                    sample_set = bank_to_set(info.bank);
                }
            }
            HitSampleInfoName::Default(HitSampleDefaultName::Whistle) => {
                sounds |= sound::WHISTLE;
                if info.bank_specified {
                    addition_set = bank_to_set(info.bank);
                }
            }
            HitSampleInfoName::Default(HitSampleDefaultName::Finish) => {
                sounds |= sound::FINISH;
                if info.bank_specified {
                    addition_set = bank_to_set(info.bank);
                }
            }
            HitSampleInfoName::Default(HitSampleDefaultName::Clap) => {
                sounds |= sound::CLAP;
                if info.bank_specified {
                    addition_set = bank_to_set(info.bank);
                }
            }
            HitSampleInfoName::File(f) => {
                filename = Some(f.clone());
            }
        }
    }

    Samples {
        sample_set,
        addition_set,
        sounds,
        volume,
        custom_index,
        filename,
    }
}
