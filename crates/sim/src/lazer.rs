//! osu!lazer judgement rules (osu!standard without the Classic mod).
//!
//! Follows lazer's drawable hit objects closely: `DrawableHitCircle` +
//! `HitReceptor`, `StartTimeOrderedHitPolicy` (notelock), `SliderInputManager`
//! (tracking, late head hits), slider nested objects with the tail leniency,
//! `DrawableSpinner` + `SpinnerRotationTracker` + `SpinnerSpinHistory`.
//!
//! Playback is driven like lazer's `FramedReplayInputHandler` +
//! `FrameStabilityContainer`: one update at every replay frame, plus updates
//! at most 1/60 s apart between frames (interpolated cursor) outside
//! "important" sections (a key held with the next frame less than 40 ms away).

use glam::Vec2;
use osr::ReplayFrame;

use crate::HitObject;
use crate::ObjectKind;
use crate::beatmap::{NestedKind, ObjExtra, SliderGeom};
use crate::difficulty::{Rules, range};
use crate::record::Recorder;
use crate::scoring::{HitResult, Judgement, Part};

const MISS_WINDOW: f64 = 400.0;
const TAIL_LENIENCY: f64 = -36.0;
const FOLLOW_AREA: f32 = 2.4;
const SIXTY_FRAME: f64 = 1000.0 / 60.0;
const IMPORTANT_SPAN: f64 = 1000.0 / 30.0 * 1.2;
const SPINNER_CENTRE: Vec2 = Vec2::new(256.0, 192.0);
const BONUS_SPINS_GAP: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Left = 0,
    Right = 1,
}

impl Action {
    fn other(self) -> Action {
        match self {
            Action::Left => Action::Right,
            Action::Right => Action::Left,
        }
    }
}

/// A circle or slider head (`DrawableHitCircle` + its `HitReceptor`).
#[derive(Default)]
struct Receptor {
    judged: bool,
    hit: bool,
    hit_action: Option<Action>,
}

struct SliderState {
    nested_judged: Vec<bool>,
    nested_hit: Vec<bool>,
    /// Nested index of the last tick / repeat.
    last_tick: Option<usize>,
    tracking: bool,
    track_since: f64,
    accept_any_after: Option<f64>,
    last_pressed: [bool; 2],
    judged: bool,
}

struct SpinnerState {
    last_angle: Option<f32>,
    accumulated: f32,
    at_last_completion: f32,
    current_max: f32,
    completed: u32,
    full_spins: u32,
    ticks_judged: u32,
    spins_required: u32,
    max_bonus: u32,
    judged: bool,
}

impl SpinnerState {
    fn total_rotation(&self) -> f32 {
        360.0 * self.completed as f32 + self.current_max
    }

    fn total_ticks(&self) -> u32 {
        self.spins_required + BONUS_SPINS_GAP + self.max_bonus
    }

    /// `SpinnerSpinHistory.ReportDelta` (time only moves forward here).
    fn report_delta(&mut self, delta: f32) {
        if delta == 0.0 {
            return;
        }
        self.accumulated += delta;
        let current = self.accumulated - self.at_last_completion;
        self.current_max = self.current_max.max(current.abs());
        while self.current_max >= 360.0 {
            let current = self.accumulated - self.at_last_completion;
            let direction = current.signum();
            self.completed += 1;
            self.at_last_completion += direction * 360.0;
            self.current_max = (self.accumulated - self.at_last_completion).abs();
        }
    }
}

enum State {
    Circle,
    Slider(Box<SliderState>),
    Spinner(Box<SpinnerState>),
}

struct Obj {
    receptor: Receptor,
    state: State,
    done: bool,
}

/// One gameplay update: time, cursor, pressed (left, right), any key.
#[derive(Debug, Clone, Copy)]
struct Step {
    time: f64,
    pos: Vec2,
    keys: [bool; 2],
}

fn frame_keys(f: &ReplayFrame) -> [bool; 2] {
    [f.keys.left(), f.keys.right()]
}

fn steps(frames: &[ReplayFrame]) -> Vec<Step> {
    let mut out = Vec::with_capacity(frames.len() * 2);
    for (i, f) in frames.iter().enumerate() {
        let pos = Vec2::new(f.x, f.y);
        let keys = frame_keys(f);
        out.push(Step {
            time: f.time,
            pos,
            keys,
        });
        let Some(next) = frames.get(i + 1) else {
            continue;
        };
        let important = f.keys.any() || f.keys.smoke();
        let mut t = f.time + SIXTY_FRAME;
        while t < next.time {
            if !(important && (next.time - t).abs() <= IMPORTANT_SPAN) {
                let k = ((t - f.time) / (next.time - f.time)) as f32;
                out.push(Step {
                    time: t,
                    pos: pos.lerp(Vec2::new(next.x, next.y), k),
                    keys,
                });
            }
            t += SIXTY_FRAME;
        }
    }
    out
}

pub(crate) struct Lazer<'a> {
    objects: &'a [HitObject],
    extra: &'a [ObjExtra],
    radius: f32,
    preempt: f64,
    windows: [f64; 3],
    rate: f32,
    st: Vec<Obj>,
    rec: Recorder<'a>,
    cursor: Vec2,
    pressed: [bool; 2],
    first_active: usize,
    alive_end: usize,
    /// Estimated interval between the live game's updates when the replay
    /// was recorded (see [`live_update_interval`]).
    live_interval: f64,
}

/// Estimates how often the live game updated while recording, from the
/// replay's regular frames: lazer records a frame on the first update at
/// least 1/60 s (times the rate) after the previous one, so regular frame
/// gaps exceed 1/60 s by half an update interval on average.
pub(crate) fn live_update_interval(frames: &[ReplayFrame], clock_rate: f64) -> f64 {
    let cadence = SIXTY_FRAME * clock_rate;
    let gaps: Vec<f64> = frames
        .windows(2)
        .filter(|w| w[0].keys == w[1].keys)
        .map(|w| w[1].time - w[0].time)
        .filter(|&d| d >= cadence - 1.0 && d <= cadence * 2.5)
        .collect();
    if gaps.is_empty() {
        return SIXTY_FRAME;
    }
    let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
    (2.0 * (mean - cadence)).clamp(1.0, SIXTY_FRAME * clock_rate)
}

impl<'a> Lazer<'a> {
    pub fn new(
        objects: &'a [HitObject],
        extra: &'a [ObjExtra],
        rules: &Rules,
        live_interval: f64,
        rec: Recorder<'a>,
    ) -> Lazer<'a> {
        let d = &rules.difficulty;
        let od = rules.od();
        let st = objects
            .iter()
            .zip(extra)
            .map(|(o, x)| {
                let state = match &o.kind {
                    ObjectKind::Circle => State::Circle,
                    ObjectKind::Slider(_) => {
                        let geom = x.slider.as_ref().expect("slider geometry");
                        let n = geom.nested.len();
                        State::Slider(Box::new(SliderState {
                            nested_judged: vec![false; n],
                            nested_hit: vec![false; n],
                            last_tick: geom
                                .nested
                                .iter()
                                .rposition(|n| !matches!(n.kind, NestedKind::Tail)),
                            tracking: false,
                            track_since: 0.0,
                            accept_any_after: None,
                            last_pressed: [false; 2],
                            judged: false,
                        }))
                    }
                    ObjectKind::Spinner => {
                        let secs = (o.end_time - o.start_time) / 1000.0;
                        let min_rps = range(od, 90.0, 150.0, 225.0) / 60.0;
                        let max_rps = range(od, 250.0, 380.0, 430.0) / 60.0;
                        let spins_required = (min_rps * secs + 0.0001).max(0.0) as u32;
                        let max_bonus = ((max_rps * secs + 0.0001).max(0.0) as i64
                            - spins_required as i64
                            - BONUS_SPINS_GAP as i64)
                            .max(0) as u32;
                        State::Spinner(Box::new(SpinnerState {
                            last_angle: None,
                            accumulated: 0.0,
                            at_last_completion: 0.0,
                            current_max: 0.0,
                            completed: 0,
                            full_spins: 0,
                            ticks_judged: 0,
                            spins_required,
                            max_bonus,
                            judged: false,
                        }))
                    }
                };
                Obj {
                    receptor: Receptor::default(),
                    state,
                    done: false,
                }
            })
            .collect();
        Lazer {
            objects,
            extra,
            radius: rules.radius(),
            preempt: d.preempt,
            windows: [d.window_300, d.window_100, d.window_50],
            rate: d.clock_rate as f32,
            st,
            rec,
            cursor: Vec2::ZERO,
            pressed: [false; 2],
            first_active: 0,
            alive_end: 0,
            live_interval,
        }
    }

    pub fn run(mut self, frames: &[ReplayFrame]) -> Recorder<'a> {
        for s in steps(frames) {
            self.step(s);
        }
        // Past the last frame: let everything left time out (no input).
        let end = self
            .objects
            .iter()
            .map(|o| o.end_time)
            .fold(f64::NEG_INFINITY, f64::max);
        let last = frames.last().map_or(f64::NEG_INFINITY, |f| f.time);
        let mut t = last + SIXTY_FRAME;
        let limit = end + MISS_WINDOW + 1000.0;
        while self.first_active < self.objects.len() && t <= limit.max(last + SIXTY_FRAME) {
            self.step(Step {
                time: t,
                pos: self.cursor,
                keys: [false; 2],
            });
            t += SIXTY_FRAME;
        }
        self.rec
    }

    fn step(&mut self, s: Step) {
        let t = s.time;
        self.cursor = s.pos;
        let n = self.objects.len();
        while self.alive_end < n && self.objects[self.alive_end].start_time - self.preempt <= t {
            self.alive_end += 1;
        }
        // Input: releases, then presses (left before right).
        for a in [Action::Left, Action::Right] {
            if !s.keys[a as usize] {
                self.pressed[a as usize] = false;
            }
        }
        for a in [Action::Left, Action::Right] {
            if s.keys[a as usize] && !self.pressed[a as usize] {
                self.pressed[a as usize] = true;
                self.press(a, t);
            }
        }
        // Updates: later objects first.
        for i in (self.first_active..self.alive_end).rev() {
            if !self.st[i].done {
                self.update(i, t);
            }
        }
        while self.first_active < self.alive_end && self.st[self.first_active].done {
            self.first_active += 1;
        }
        self.rec.advance(t);
    }

    fn press(&mut self, a: Action, t: f64) {
        for i in self.first_active..self.alive_end {
            let o = &self.objects[i];
            if o.is_spinner() || self.st[i].receptor.judged {
                continue;
            }
            if self.cursor.distance(o.pos) <= self.radius {
                self.hit_attempt(i, t);
                let r = &mut self.st[i].receptor;
                r.hit_action.get_or_insert(a);
                return;
            }
        }
    }

    fn result_for(&self, offset: f64) -> Option<HitResult> {
        let o = offset.abs();
        if o <= self.windows[0] {
            Some(HitResult::Great)
        } else if o <= self.windows[1] {
            Some(HitResult::Ok)
        } else if o <= self.windows[2] {
            Some(HitResult::Meh)
        } else if o <= MISS_WINDOW {
            Some(HitResult::Miss)
        } else {
            None
        }
    }

    /// `StartTimeOrderedHitPolicy.CheckHittable`: true = hit, false = shake.
    fn hittable(&self, i: usize, t: f64, result: Option<HitResult>) -> bool {
        let start = self.objects[i].start_time;
        let blocking = (self.first_active..i)
            .rev()
            .find(|&k| !self.objects[k].is_spinner() && self.objects[k].start_time < start);
        if let Some(k) = blocking
            && !self.st[k].receptor.judged
            && t < self.objects[k].start_time
        {
            return false;
        }
        result.is_some()
    }

    /// User-triggered `CheckForResult` of a circle / slider head.
    fn hit_attempt(&mut self, i: usize, t: f64) {
        let offset = t - self.objects[i].start_time;
        let result = self.result_for(offset);
        if !self.hittable(i, t, result) {
            return;
        }
        let result = result.expect("hittable implies a result");
        self.judge_receptor(i, t, result, Some(offset));
        if self.objects[i].slider().is_some() {
            self.post_process_head(i, t);
        }
    }

    /// Applies a circle / head result; `HandleHit` first misses every earlier
    /// unjudged circle / head.
    fn judge_receptor(&mut self, i: usize, t: f64, result: HitResult, hit_error: Option<f64>) {
        let start = self.objects[i].start_time;
        for k in self.first_active..i {
            if self.objects[k].start_time >= start {
                break;
            }
            if !self.objects[k].is_spinner() && !self.st[k].receptor.judged {
                self.apply_receptor(k, t, HitResult::Miss, None);
            }
        }
        self.apply_receptor(i, t, result, hit_error);
    }

    fn apply_receptor(&mut self, i: usize, t: f64, result: HitResult, hit_error: Option<f64>) {
        let o = &self.objects[i];
        let is_circle = o.is_circle();
        let r = &mut self.st[i].receptor;
        r.judged = true;
        r.hit = result.is_hit();
        if is_circle {
            self.st[i].done = true;
        }
        let hit = result.is_hit();
        self.rec.judge(
            Judgement {
                time: t,
                object: i,
                part: if is_circle { Part::Circle } else { Part::Head },
                result,
                max: HitResult::Great,
                pos: o.pos,
                index: 0,
            },
            if hit { hit_error } else { None },
        );
    }

    fn geom(&self, i: usize) -> &'a SliderGeom {
        self.extra[i].slider.as_ref().expect("slider geometry")
    }

    fn slider_state(&mut self, i: usize) -> &mut SliderState {
        match &mut self.st[i].state {
            State::Slider(s) => s,
            _ => unreachable!("not a slider"),
        }
    }

    fn in_follow_area(&self, i: usize, t: f64, expanded: bool) -> bool {
        let r = if expanded {
            self.radius * FOLLOW_AREA
        } else {
            self.radius
        };
        let ball = self.geom(i).ball_at(self.objects[i].start_time, t);
        self.cursor.distance_squared(ball) <= r * r
    }

    /// `SliderInputManager.PostProcessHeadJudgement`.
    fn post_process_head(&mut self, i: usize, t: f64) {
        if !self.st[i].receptor.hit || !self.in_follow_area(i, t, true) {
            return;
        }
        let geom = self.geom(i);
        let start = self.objects[i].start_time;
        let r = self.radius * FOLLOW_AREA;
        let mut all_in_range = true;
        {
            let ss = match &self.st[i].state {
                State::Slider(s) => s,
                _ => unreachable!(),
            };
            for (k, n) in geom.nested.iter().enumerate() {
                if ss.nested_judged[k] {
                    continue;
                }
                if n.time > t {
                    break;
                }
                let p = geom.ball_at(start, n.time);
                if self.cursor.distance_squared(p) > r * r {
                    all_in_range = false;
                    break;
                }
            }
        }
        for (k, n) in geom.nested.iter().enumerate() {
            if self.slider_state(i).nested_judged[k] {
                continue;
            }
            if n.time > t {
                break;
            }
            self.judge_nested(i, k, t, all_in_range);
        }
        let valid = all_in_range || self.in_follow_area(i, t, false);
        self.update_tracking(i, t, valid);
    }

    fn judge_nested(&mut self, i: usize, k: usize, t: f64, hit: bool) {
        let n = self.geom(i).nested[k];
        let ss = self.slider_state(i);
        ss.nested_judged[k] = true;
        ss.nested_hit[k] = hit;
        let (part, index, result, max) = match n.kind {
            NestedKind::Tick(x) => (
                Part::Tick,
                x,
                if hit {
                    HitResult::LargeTickHit
                } else {
                    HitResult::LargeTickMiss
                },
                HitResult::LargeTickHit,
            ),
            NestedKind::Repeat(x) => (
                Part::Repeat,
                x,
                if hit {
                    HitResult::LargeTickHit
                } else {
                    HitResult::LargeTickMiss
                },
                HitResult::LargeTickHit,
            ),
            NestedKind::Tail => (
                Part::Tail,
                0,
                if hit {
                    HitResult::SliderTailHit
                } else {
                    HitResult::IgnoreMiss
                },
                HitResult::SliderTailHit,
            ),
        };
        self.rec.judge(
            Judgement {
                time: t,
                object: i,
                part,
                result,
                max,
                pos: n.pos,
                index,
            },
            None,
        );
    }

    /// `SliderInputManager.updateTracking`.
    fn update_tracking(&mut self, i: usize, t: f64, valid_position: bool) {
        let hit_action = self.st[i].receptor.hit_action;
        let end = self.objects[i].end_time;
        let pressed = self.pressed;
        let ss = self.slider_state(i);
        let was = ss.tracking;
        if hit_action.is_none() {
            ss.accept_any_after = None;
        }
        if let Some(h) = hit_action
            && ss.accept_any_after.is_none()
            && !ss.last_pressed[h.other() as usize]
        {
            ss.accept_any_after = Some(t);
        }
        ss.last_pressed = pressed;
        let accept_any_after = ss.accept_any_after;
        let valid_action = [Action::Left, Action::Right].into_iter().any(|a| {
            pressed[a as usize]
                && match hit_action {
                    Some(h) if accept_any_after.is_none_or(|x| t <= x) => a == h,
                    _ => true,
                }
        });
        ss.tracking = (!ss.judged || t <= end) && valid_position && valid_action;
        if ss.tracking != was {
            if ss.tracking {
                ss.track_since = t;
            } else {
                let since = ss.track_since;
                if let Some(r) = self.rec.results[i].slider.as_mut() {
                    r.tracking.push((since, t));
                }
            }
        }
    }

    fn update(&mut self, i: usize, t: f64) {
        match self.st[i].state {
            State::Circle => {
                if !self.st[i].receptor.judged && t - self.objects[i].start_time > self.windows[2] {
                    self.judge_receptor(i, t, HitResult::Miss, None);
                }
            }
            State::Slider(_) => self.update_slider(i, t),
            State::Spinner(_) => self.update_spinner(i, t),
        }
    }

    fn update_slider(&mut self, i: usize, t: f64) {
        let tracking = self.slider_state(i).tracking;
        let valid = self.in_follow_area(i, t, tracking);
        self.update_tracking(i, t, valid);

        let geom = self.geom(i);
        for pass in 0..3 {
            for (k, n) in geom.nested.iter().enumerate() {
                let this_pass = match n.kind {
                    NestedKind::Tick(_) => 0,
                    NestedKind::Repeat(_) => 1,
                    NestedKind::Tail => 2,
                };
                if this_pass == pass && !self.slider_state(i).nested_judged[k] {
                    self.try_judge_nested(i, k, t);
                }
            }
        }

        let start = self.objects[i].start_time;
        if !self.st[i].receptor.judged && t - start > self.windows[2] {
            self.judge_receptor(i, t, HitResult::Miss, None);
        }

        let end = self.objects[i].end_time;
        let head_hit = self.st[i].receptor.hit;
        let ss = self.slider_state(i);
        let tail_judged = *ss.nested_judged.last().unwrap_or(&true);
        if !ss.judged && tail_judged && t >= end {
            ss.judged = true;
            let any = head_hit || ss.nested_hit.iter().any(|&h| h);
            if ss.tracking {
                let since = ss.track_since;
                if let Some(r) = self.rec.results[i].slider.as_mut() {
                    r.tracking.push((since, t.min(end)));
                }
            }
            self.st[i].done = true;
            self.rec.judge(
                Judgement {
                    time: t,
                    object: i,
                    part: Part::Slider,
                    result: if any {
                        HitResult::IgnoreHit
                    } else {
                        HitResult::IgnoreMiss
                    },
                    max: HitResult::IgnoreHit,
                    pos: self.objects[i].end_pos,
                    index: 0,
                },
                None,
            );
        }
    }

    /// `SliderInputManager.TryJudgeNestedObject`.
    fn try_judge_nested(&mut self, i: usize, k: usize, t: f64) {
        let n = self.geom(i).nested[k];
        let offset = t - n.time;
        match n.kind {
            NestedKind::Tick(_) | NestedKind::Repeat(_) => {
                if offset < 0.0 {
                    return;
                }
            }
            NestedKind::Tail => {
                if offset < TAIL_LENIENCY {
                    return;
                }
                let ss = self.slider_state(i);
                if let Some(lt) = ss.last_tick
                    && !ss.nested_judged[lt]
                {
                    return;
                }
            }
        }
        if !self.st[i].receptor.judged {
            return;
        }
        if n.kind == NestedKind::Tail && self.slider_state(i).tracking {
            // Lazer records a replay frame on every judgement, and the live
            // game judges a tracked tail on its first update past the
            // leniency point. A tail tracked since before that point but only
            // judgeable now, well after it, means live tracking broke there
            // (the cursor left the follow area between recorded frames).
            let threshold = n.time + TAIL_LENIENCY;
            let live_interval = self.live_interval;
            let ss = self.slider_state(i);
            if ss.track_since <= threshold && t - threshold > live_interval + 0.5 {
                ss.tracking = false;
                let since = ss.track_since;
                if let Some(r) = self.rec.results[i].slider.as_mut() {
                    r.tracking.push((since, threshold));
                }
            }
        }
        if self.slider_state(i).tracking {
            self.judge_nested(i, k, t, true);
        } else if offset >= 0.0 {
            self.judge_nested(i, k, t, false);
        }
    }

    fn update_spinner(&mut self, i: usize, t: f64) {
        let o = &self.objects[i];
        let (start, end) = (o.start_time, o.end_time);
        let any_pressed = self.pressed[0] || self.pressed[1];
        let cursor = self.cursor;
        let rate = self.rate.abs();
        let State::Spinner(sp) = &mut self.st[i].state else {
            unreachable!()
        };
        let tracking = !sp.judged && any_pressed && t >= start && t <= end;
        let d = cursor - SPINNER_CENTRE;
        let angle = -d.x.atan2(d.y).to_degrees();
        let mut delta = sp.last_angle.map_or(0.0, |last| angle - last);
        if delta > 180.0 {
            delta -= 360.0;
        }
        if delta < -180.0 {
            delta += 360.0;
        }
        sp.last_angle = Some(angle);
        let mut rotated = false;
        if tracking && t >= start && t < end {
            sp.report_delta(delta * rate);
            rotated = delta != 0.0;
        }
        let accumulated = sp.accumulated;
        if let Some(r) = self.rec.results[i].spinner.as_mut()
            && (rotated || (t >= start && r.rotation.is_empty()))
        {
            r.rotation.push((t, accumulated.to_radians()));
        }

        // CheckForResult.
        if t >= end && !self.spinner(i).judged {
            loop {
                let sp = self.spinner(i);
                if sp.ticks_judged >= sp.total_ticks() {
                    break;
                }
                self.judge_spinner_tick(i, t, false);
            }
            let sp = self.spinner(i);
            let progress = if sp.spins_required == 0 {
                1.0
            } else {
                (sp.total_rotation() / 360.0 / sp.spins_required as f32).clamp(0.0, 1.0)
            };
            let result = if progress >= 1.0 {
                HitResult::Great
            } else if progress > 0.9 {
                HitResult::Ok
            } else if progress > 0.75 {
                HitResult::Meh
            } else {
                HitResult::Miss
            };
            let spins = sp.total_rotation() / 360.0;
            let required = sp.spins_required;
            sp.judged = true;
            self.st[i].done = true;
            if let Some(r) = self.rec.results[i].spinner.as_mut() {
                r.spins_required = required as f32;
                r.spins = spins;
            }
            self.rec.judge(
                Judgement {
                    time: t,
                    object: i,
                    part: Part::Spinner,
                    result,
                    max: HitResult::Great,
                    pos: SPINNER_CENTRE,
                    index: 0,
                },
                None,
            );
        }

        // updateBonusScore.
        let spins = (self.spinner(i).total_rotation() / 360.0).max(0.0) as u32;
        while self.spinner(i).full_spins < spins {
            let sp = self.spinner(i);
            sp.full_spins += 1;
            if sp.ticks_judged < sp.total_ticks() {
                self.judge_spinner_tick(i, t, true);
            }
        }
    }

    fn spinner(&mut self, i: usize) -> &mut SpinnerState {
        match &mut self.st[i].state {
            State::Spinner(s) => s,
            _ => unreachable!("not a spinner"),
        }
    }

    fn judge_spinner_tick(&mut self, i: usize, t: f64, hit: bool) {
        let sp = self.spinner(i);
        let index = sp.ticks_judged;
        sp.ticks_judged += 1;
        let bonus = index >= sp.spins_required + BONUS_SPINS_GAP;
        let max = if bonus {
            HitResult::LargeBonus
        } else {
            HitResult::SmallBonus
        };
        if hit
            && bonus
            && let Some(r) = self.rec.results[i].spinner.as_mut()
        {
            r.bonus_spins += 1;
        }
        self.rec.judge(
            Judgement {
                time: t,
                object: i,
                part: if bonus {
                    Part::SpinnerBonus
                } else {
                    Part::SpinnerTick
                },
                result: if hit { max } else { HitResult::IgnoreMiss },
                max,
                pos: SPINNER_CENTRE,
                index: index as usize,
            },
            None,
        );
    }
}

/// Max results of a perfect play, in the order lazer's autoplay simulation
/// applies them (nested objects first), with health parts and times.
pub(crate) fn autoplay(
    objects: &[HitObject],
    extra: &[ObjExtra],
    rules: &Rules,
) -> Vec<(f64, Part, HitResult)> {
    let od = rules.od();
    let mut out = Vec::new();
    for (o, x) in objects.iter().zip(extra) {
        match &o.kind {
            ObjectKind::Circle => out.push((o.start_time, Part::Circle, HitResult::Great)),
            ObjectKind::Slider(_) => {
                out.push((o.start_time, Part::Head, HitResult::Great));
                if let Some(g) = &x.slider {
                    for n in &g.nested {
                        out.push(match n.kind {
                            NestedKind::Tick(_) => (n.time, Part::Tick, HitResult::LargeTickHit),
                            NestedKind::Repeat(_) => {
                                (n.time, Part::Repeat, HitResult::LargeTickHit)
                            }
                            NestedKind::Tail => (n.time, Part::Tail, HitResult::SliderTailHit),
                        });
                    }
                }
                out.push((o.end_time, Part::Slider, HitResult::IgnoreHit));
            }
            ObjectKind::Spinner => {
                let secs = (o.end_time - o.start_time) / 1000.0;
                let req = (range(od, 90.0, 150.0, 225.0) / 60.0 * secs + 0.0001).max(0.0) as u32;
                let max = ((range(od, 250.0, 380.0, 430.0) / 60.0 * secs + 0.0001).max(0.0) as i64
                    - req as i64
                    - BONUS_SPINS_GAP as i64)
                    .max(0) as u32;
                let total = req + BONUS_SPINS_GAP + max;
                for k in 0..total {
                    let t =
                        o.start_time + (k + 1) as f64 / total as f64 * (o.end_time - o.start_time);
                    if k < req + BONUS_SPINS_GAP {
                        out.push((t, Part::SpinnerTick, HitResult::SmallBonus));
                    } else {
                        out.push((t, Part::SpinnerBonus, HitResult::LargeBonus));
                    }
                }
                out.push((o.end_time, Part::Spinner, HitResult::Great));
            }
        }
    }
    out
}
