//! osu!stable judgement rules, after danser-go's faithful reimplementation
//! (`app/rulesets/osu`): objects are only processed at replay frame times
//! (integer milliseconds), notelock is stable's, slider tracking uses stable's
//! button state machine, spinners use stable's velocity simulation, and the
//! slider end is judged at stable's "legacy last tick".

use glam::Vec2;
use osr::ReplayFrame;

use crate::HitObject;
use crate::ObjectKind;
use crate::beatmap::{NestedKind, ObjExtra, SliderGeom};
use crate::difficulty::{Rules, range};
use crate::mods::ModSet;
use crate::record::Recorder;
use crate::scoring::{HitResult, Judgement, Part};

/// Clicks further than this from an object's start shake it.
const HITTABLE_RANGE: i64 = 400;
/// Notelock tolerance after the end of an earlier object.
const TOLERANCE: f64 = 3.0;
const FRAME_TIME: f64 = 1000.0 / 60.0;
const SPINNER_CENTRE: Vec2 = Vec2::new(256.0, 192.0);

const LEFT: u8 = 1;
const RIGHT: u8 = 2;

/// Replays older than this score object ends every millisecond between
/// frames (osu!stable cutting-edge 20190506).
const NEW_HANDLING_VERSION: i32 = 20190506;
/// Spinner scoring changed in osu!stable 20190510.
const NEW_SPINNERS_VERSION: i32 = 20190510;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    Hit,
    Shake,
    Ignored,
}

#[derive(Debug, Clone, Copy)]
struct Point {
    time: f64,
    /// Index into the slider's nested objects.
    nested: usize,
}

struct SliderState {
    down_button: u8,
    start_hit: bool,
    start_missed: bool,
    finished: bool,
    points: Vec<Point>,
    scored: usize,
    missed: usize,
    slide_start: f64,
    sliding: bool,
}

struct SpinnerState {
    requirement: i64,
    last_angle: f64,
    updated_before: bool,
    rotation_count: i64,
    last_rotation_count: i64,
    scoring_rotation_count: i64,
    rotation_count_f: f32,
    rotation_count_fd: f64,
    frame_variance: f64,
    theoretical_velocity: f64,
    current_velocity: f64,
    zero_count: i64,
    max_acceleration: f64,
    finished: bool,
    bonus: u32,
}

enum State {
    Circle { hit: bool },
    Slider(Box<SliderState>),
    Spinner(Box<SpinnerState>),
}

/// The player's button bookkeeping (danser's `difficultyPlayer`).
#[derive(Default)]
struct Player {
    pos: Vec2,
    left: bool,
    right: bool,
    prev_left: bool,
    prev_right: bool,
    left_cond: bool,
    right_cond: bool,
    left_cond_e: bool,
    right_cond_e: bool,
    game_down_state: bool,
    last_button: u8,
    last_button2: u8,
    mouse_down_button: u8,
    last_frame_time: Option<f64>,
    current_frame_time: Option<f64>,
}

pub(crate) struct Stable<'a> {
    objects: &'a [HitObject],
    extra: &'a [ObjExtra],
    radius: f32,
    /// Integer hit windows (300, 100, 50).
    windows: [i64; 3],
    speed: f64,
    spun_out: bool,
    relax: bool,
    autopilot: bool,
    old_spinners: bool,
    new_handling: bool,
    fade_times: Vec<f64>,
    st: Vec<State>,
    queue_next: usize,
    processed: Vec<usize>,
    player: Player,
    rec: Recorder<'a>,
}

fn int(v: f64) -> i64 {
    v as i64
}

impl<'a> Stable<'a> {
    pub fn new(
        objects: &'a [HitObject],
        extra: &'a [ObjExtra],
        rules: &Rules,
        mods: &ModSet,
        replay_version: i32,
        rec: Recorder<'a>,
    ) -> Stable<'a> {
        let od = rules.od();
        let d = &rules.difficulty;
        let old_spinners = !mods.lazer && replay_version < NEW_SPINNERS_VERSION;
        let new_handling = mods.lazer || replay_version >= NEW_HANDLING_VERSION;
        let st = objects
            .iter()
            .zip(extra)
            .map(|(o, x)| match &o.kind {
                ObjectKind::Circle => State::Circle { hit: false },
                ObjectKind::Slider(_) => {
                    let geom = x.slider.as_ref().expect("slider geometry");
                    let mut points: Vec<Point> = geom
                        .nested
                        .iter()
                        .enumerate()
                        .map(|(k, n)| Point {
                            time: n.time,
                            nested: k,
                        })
                        .collect();
                    points.sort_by(|a, b| a.time.total_cmp(&b.time));
                    // Stable judges the end at the "legacy last tick".
                    if let Some(last) = points.last_mut() {
                        last.time = geom.legacy_last_tick;
                    }
                    State::Slider(Box::new(SliderState {
                        down_button: 0,
                        start_hit: false,
                        start_missed: false,
                        finished: false,
                        points,
                        scored: 0,
                        missed: 0,
                        slide_start: 0.0,
                        sliding: false,
                    }))
                }
                ObjectKind::Spinner => {
                    let spinner_time = int(o.end_time) - int(o.start_time);
                    State::Spinner(Box::new(SpinnerState {
                        requirement: spinner_requirement(o, od),
                        last_angle: 0.0,
                        updated_before: false,
                        rotation_count: 0,
                        last_rotation_count: 0,
                        scoring_rotation_count: 0,
                        rotation_count_f: 0.0,
                        rotation_count_fd: 0.0,
                        frame_variance: FRAME_TIME,
                        theoretical_velocity: 0.0,
                        current_velocity: 0.0,
                        zero_count: 0,
                        max_acceleration: 0.00008
                            + ((5000.0 - spinner_time as f64) / 1000.0 / 2000.0).max(0.0),
                        finished: false,
                        bonus: 0,
                    }))
                }
            })
            .collect();
        let preempt = d.preempt.floor();
        Stable {
            objects,
            extra,
            radius: rules.radius(),
            windows: [
                int(range(od, 80.0, 50.0, 20.0)),
                int(range(od, 140.0, 100.0, 60.0)),
                int(range(od, 200.0, 150.0, 100.0)),
            ],
            speed: d.clock_rate,
            spun_out: mods.so,
            relax: mods.rx,
            autopilot: mods.ap,
            old_spinners,
            new_handling,
            fade_times: objects
                .iter()
                .map(|o| (o.start_time - preempt).trunc())
                .collect(),
            st,
            queue_next: 0,
            processed: Vec::new(),
            player: Player::default(),
            rec,
        }
    }

    pub fn run(mut self, frames: &[ReplayFrame]) -> Recorder<'a> {
        let mut last_ms = i64::MIN;
        for (fi, f) in frames.iter().enumerate() {
            let t = f.time.floor();
            if int(t) > last_ms {
                if last_ms != i64::MIN {
                    // `OsuRuleSet.Update` runs every millisecond between frames.
                    self.rec.advance(t - 1.0);
                }
                self.ruleset_update(t - 1.0);
                last_ms = int(t);
            }
            self.player.pos = Vec2::new(f.x, f.y);
            self.player.last_frame_time = self.player.current_frame_time;
            self.player.current_frame_time = Some(t);
            self.player.left = f.keys.left();
            self.player.right = f.keys.right();
            self.update_click(t);
            self.update_normal(t, true);
            if self.new_handling || fi + 1 == frames.len() {
                self.update_post(t);
            } else {
                let next = frames[fi + 1].time.floor();
                let mut lt = t;
                while lt < next {
                    self.update_post(lt);
                    lt += 1.0;
                }
            }
            self.rec.advance(t);
        }
        // After the last frame: buttons released, everything left times out.
        let mut t = frames.last().map_or(0.0, |f| f.time.floor()) + 1.0;
        let end = self
            .objects
            .iter()
            .map(|o| o.end_time)
            .fold(f64::NEG_INFINITY, f64::max);
        self.player.left = false;
        self.player.right = false;
        let limit = end + 1000.0;
        while (self.queue_next < self.objects.len() || !self.processed.is_empty()) && t <= limit {
            self.ruleset_update(t - 1.0);
            self.update_click(t);
            self.update_normal(t, false);
            self.update_post(t);
            self.rec.advance(t);
            t += 1.0;
        }
        self.rec
    }

    /// `OsuRuleSet.Update`: drop finished objects, load the ones fading in.
    fn ruleset_update(&mut self, t: f64) {
        let st = &self.st;
        self.processed.retain(|&i| !done(&st[i]));
        while self.queue_next < self.objects.len() && self.fade_times[self.queue_next] <= t {
            self.processed.push(self.queue_next);
            self.queue_next += 1;
        }
    }

    fn update_click(&mut self, t: f64) {
        let p = &mut self.player;
        p.left_cond = !p.prev_left && p.left;
        p.right_cond = !p.prev_right && p.right;
        p.left_cond_e = p.left_cond;
        p.right_cond_e = p.right_cond;
        if p.prev_left != p.left || p.prev_right != p.right {
            p.game_down_state = p.left || p.right;
            p.last_button2 = p.last_button;
            p.last_button = p.mouse_down_button;
            p.mouse_down_button =
                (if p.left { LEFT } else { 0 }) | (if p.right { RIGHT } else { 0 });
        }
        for k in 0..self.processed.len() {
            let i = self.processed[k];
            match self.st[i] {
                State::Circle { .. } => self.circle_click(k, i, t),
                State::Slider(_) => self.slider_click(i, t),
                State::Spinner(_) => {}
            }
        }
        let p = &mut self.player;
        p.prev_left = p.left;
        p.prev_right = p.right;
    }

    fn is_hit(&self, i: usize) -> bool {
        match &self.st[i] {
            State::Circle { hit } => *hit,
            State::Slider(s) => s.finished,
            State::Spinner(s) => s.finished,
        }
    }

    /// `CanBeHit` with stable's notelock.
    fn can_be_hit(&self, k: usize, i: usize, t: f64) -> Click {
        if self.objects[i].is_circle() && k > 0 {
            let prev = self.processed[k - 1];
            if self.objects[prev].stack_height > 0 && !self.is_hit(prev) {
                return Click::Ignored;
            }
        }
        for &g in &self.processed {
            if self.is_hit(g) {
                continue;
            }
            if g == i {
                break;
            }
            if self.objects[g].end_time + TOLERANCE < self.objects[i].start_time {
                return Click::Shake;
            }
        }
        let range = if self.autopilot {
            HITTABLE_RANGE - 200
        } else {
            HITTABLE_RANGE
        };
        if (int(t) - int(self.objects[i].start_time)).abs() >= range {
            return Click::Shake;
        }
        Click::Hit
    }

    fn result_for_delta(&self, delta: f64) -> HitResult {
        let d = int(delta);
        if d < self.windows[0] {
            HitResult::Great
        } else if d < self.windows[1] {
            HitResult::Ok
        } else if d < self.windows[2] {
            HitResult::Meh
        } else {
            HitResult::Miss
        }
    }

    fn consume_click(&mut self) {
        let p = &mut self.player;
        if p.left_cond_e {
            p.left_cond_e = false;
        } else if p.right_cond_e {
            p.right_cond_e = false;
        }
    }

    fn circle_click(&mut self, k: usize, i: usize, t: f64) {
        if self.is_hit(i) {
            return;
        }
        let o = &self.objects[i];
        let clicked = self.player.left_cond_e || self.player.right_cond_e;
        if !clicked {
            return;
        }
        let in_range = self.player.pos.distance(o.pos) <= self.radius;
        let action = self.can_be_hit(k, i, t);
        if !in_range {
            return;
        }
        if action != Click::Hit {
            self.player.left_cond_e = false;
            self.player.right_cond_e = false;
            return;
        }
        self.consume_click();
        let delta = t - o.start_time;
        let result = self.result_for_delta(delta.abs());
        self.st[i] = State::Circle { hit: true };
        self.rec.judge(
            Judgement {
                time: t,
                object: i,
                part: Part::Circle,
                result,
                max: HitResult::Great,
                pos: o.pos,
                index: 0,
            },
            if result.is_hit() { Some(delta) } else { None },
        );
    }

    fn slider_state(&mut self, i: usize) -> &mut SliderState {
        match &mut self.st[i] {
            State::Slider(s) => s,
            _ => unreachable!("not a slider"),
        }
    }

    fn geom(&self, i: usize) -> &'a SliderGeom {
        self.extra[i].slider.as_ref().expect("slider geometry")
    }

    fn down_button_from_conds(&self) -> u8 {
        let p = &self.player;
        if p.left_cond {
            LEFT
        } else if p.right_cond {
            RIGHT
        } else {
            p.mouse_down_button
        }
    }

    fn slider_click(&mut self, i: usize, t: f64) {
        let clicked = self.player.left_cond_e || self.player.right_cond_e;
        let (start_hit, finished) = match &self.st[i] {
            State::Slider(s) => (s.start_hit, s.finished),
            _ => unreachable!(),
        };
        if !clicked || start_hit || finished {
            return;
        }
        let k = self.processed.iter().position(|&g| g == i).unwrap_or(0);
        let action = self.can_be_hit(k, i, t);
        let o = &self.objects[i];
        if self.player.pos.distance(o.pos) > self.radius {
            return;
        }
        if action != Click::Hit {
            self.player.left_cond_e = false;
            self.player.right_cond_e = false;
            return;
        }
        self.consume_click();
        let down = self.down_button_from_conds();
        let delta = t - o.start_time;
        let result = self.result_for_delta(delta.abs());
        let hit = result != HitResult::Miss;
        let pos = o.pos;
        let s = self.slider_state(i);
        s.down_button = down;
        s.start_hit = true;
        s.start_missed = !hit;
        self.rec.judge(
            Judgement {
                time: t,
                object: i,
                part: Part::Head,
                result: if hit {
                    HitResult::LargeTickHit
                } else {
                    HitResult::LargeTickMiss
                },
                max: HitResult::LargeTickHit,
                pos,
                index: 0,
            },
            if hit { Some(delta) } else { None },
        );
    }

    fn update_normal(&mut self, t: f64, replay_frame: bool) {
        let mut was_slider_already = false;
        for k in 0..self.processed.len() {
            let i = self.processed[k];
            match self.st[i] {
                State::Circle { .. } => {}
                State::Slider(ref s) => {
                    if was_slider_already {
                        continue;
                    }
                    if !s.finished {
                        was_slider_already = true;
                    }
                    self.slider_update(i, t);
                }
                State::Spinner(_) => {
                    if replay_frame {
                        self.spinner_update(i, t);
                    }
                }
            }
        }
    }

    fn slider_update(&mut self, i: usize, t: f64) {
        let o = &self.objects[i];
        let start = o.start_time;
        if t < start.trunc() || self.slider_state(i).finished {
            return;
        }
        let ball = self.geom(i).ball_at(start, t);
        let p = &self.player;
        let (left_cond, right_cond) = (p.left_cond, p.right_cond);
        let game_down = p.game_down_state;
        let mouse_down = p.mouse_down_button;
        let swap = game_down && !(p.last_button == (LEFT | RIGHT) && p.last_button2 == mouse_down);
        let dist_sq = {
            let dx = (p.pos.x - ball.x) as f64;
            let dy = (p.pos.y - ball.y) as f64;
            dx * dx + dy * dy
        };
        let relax = self.relax;
        let radius = self.radius as f64;
        let s = self.slider_state(i);
        let mut acceptable = false;
        if game_down {
            if s.down_button == 0 || (mouse_down != (LEFT | RIGHT) && swap) {
                s.down_button = if left_cond {
                    LEFT
                } else if right_cond {
                    RIGHT
                } else {
                    mouse_down
                };
                acceptable = true;
            } else if mouse_down & s.down_button != 0 {
                acceptable = true;
            }
        } else {
            s.down_button = 0;
        }
        acceptable = acceptable || swap || relax;
        let r = if s.sliding { radius * 2.4 } else { radius };
        let allowable = acceptable && dist_sq < r * r;
        if allowable && !s.sliding {
            s.sliding = true;
            s.slide_start = t;
        }
        // One score point per update.
        let passed = s.points.iter().take_while(|p| p.time <= t).count();
        let mut judged = None;
        if s.scored + s.missed < passed {
            let index = s.scored + s.missed;
            let point = s.points[index];
            let hit = allowable && s.slide_start <= point.time;
            if hit {
                s.scored += 1;
            } else {
                s.missed += 1;
            }
            judged = Some((point, hit));
        }
        if !allowable && s.sliding && s.scored + s.missed < s.points.len() {
            s.sliding = false;
            let since = s.slide_start;
            if let Some(r) = self.rec.results[i].slider.as_mut() {
                r.tracking.push((since, t));
            }
        }
        if let Some((point, hit)) = judged {
            let n = self.geom(i).nested[point.nested];
            let (part, index) = match n.kind {
                NestedKind::Tick(x) => (Part::Tick, x),
                NestedKind::Repeat(x) => (Part::Repeat, x),
                NestedKind::Tail => (Part::Tail, 0),
            };
            let (result, max) = match (part, hit) {
                (Part::Tail, true) => (HitResult::SmallTickHit, HitResult::SmallTickHit),
                (Part::Tail, false) => (HitResult::SmallTickMiss, HitResult::SmallTickHit),
                (_, true) => (HitResult::LargeTickHit, HitResult::LargeTickHit),
                (_, false) => (HitResult::LargeTickMiss, HitResult::LargeTickHit),
            };
            self.rec.judge(
                Judgement {
                    time: t,
                    object: i,
                    part,
                    result,
                    max,
                    pos: ball,
                    index,
                },
                None,
            );
        }
    }

    fn update_post(&mut self, t: f64) {
        for k in 0..self.processed.len() {
            let i = self.processed[k];
            match self.st[i] {
                State::Circle { hit } => {
                    let o = &self.objects[i];
                    if !hit && int(t) > int(o.start_time) + self.windows[2] {
                        self.st[i] = State::Circle { hit: true };
                        self.rec.judge(
                            Judgement {
                                time: t,
                                object: i,
                                part: Part::Circle,
                                result: HitResult::Miss,
                                max: HitResult::Great,
                                pos: o.pos,
                                index: 0,
                            },
                            None,
                        );
                    }
                }
                State::Slider(_) => self.slider_post(i, t),
                State::Spinner(_) => self.spinner_post(i, t),
            }
        }
    }

    fn slider_post(&mut self, i: usize, t: f64) {
        let o = &self.objects[i];
        let (start, end, pos, end_pos) = (o.start_time, o.end_time, o.pos, o.end_pos);
        // processHeadMiss
        if int(t) > int(start) + self.windows[2] && !self.slider_state(i).start_hit {
            let down = self.down_button_from_conds();
            let s = self.slider_state(i);
            s.down_button = down;
            s.start_hit = true;
            s.start_missed = true;
            self.rec.judge(
                Judgement {
                    time: t,
                    object: i,
                    part: Part::Head,
                    result: HitResult::LargeTickMiss,
                    max: HitResult::LargeTickHit,
                    pos,
                    index: 0,
                },
                None,
            );
        }
        let s = self.slider_state(i);
        if int(t) >= int(end) && !s.finished {
            if !s.start_missed && s.start_hit {
                s.scored += 1;
            }
            let rate = s.scored as f64 / (s.points.len() + 1) as f64;
            let result = if rate == 1.0 {
                HitResult::Great
            } else if rate >= 0.5 {
                HitResult::Ok
            } else if rate > 0.0 {
                HitResult::Meh
            } else {
                HitResult::Miss
            };
            s.finished = true;
            if s.sliding {
                let since = s.slide_start;
                if let Some(r) = self.rec.results[i].slider.as_mut() {
                    r.tracking.push((since, t.min(end)));
                }
            }
            self.rec.judge(
                Judgement {
                    time: t,
                    object: i,
                    part: Part::Slider,
                    result,
                    max: HitResult::Great,
                    pos: end_pos,
                    index: 0,
                },
                None,
            );
        }
    }

    fn spinner_update(&mut self, i: usize, t: f64) {
        let o = &self.objects[i];
        let (start, end) = (int(o.start_time), int(o.end_time));
        let time = int(t);
        let time_diff = match self.player.last_frame_time {
            Some(lt) => t - lt,
            None => FRAME_TIME,
        };
        let speed = self.speed;
        let spun_out = self.spun_out || self.autopilot;
        let relax = self.relax;
        let game_down = self.player.game_down_state;
        let pos = self.player.pos;
        let old_spinners = self.old_spinners;
        let State::Spinner(s) = &mut self.st[i] else {
            unreachable!()
        };
        if s.finished || !(time > start && time < end) {
            return;
        }
        let max_accel = s.max_acceleration * time_diff / speed;
        if spun_out {
            s.current_velocity = 0.03;
        } else if s.theoretical_velocity > s.current_velocity {
            let mut accel = max_accel;
            if s.current_velocity < 0.0 && relax {
                accel /= 4.0;
            }
            s.current_velocity += (s.theoretical_velocity - s.current_velocity).min(accel);
        } else {
            let mut accel = -max_accel;
            if s.current_velocity > 0.0 && relax {
                accel /= 4.0;
            }
            s.current_velocity += (s.theoretical_velocity - s.current_velocity).max(accel);
        }
        s.current_velocity = s.current_velocity.clamp(-0.05, 0.05);

        let d = pos - SPINNER_CENTRE;
        let mouse_angle = d.y.atan2(d.x) as f64;
        if !old_spinners && !s.updated_before {
            s.last_angle = mouse_angle;
            s.updated_before = true;
        }
        let pi = std::f64::consts::PI;
        let mut angle_diff = mouse_angle - s.last_angle;
        if mouse_angle - s.last_angle < -pi {
            angle_diff = 2.0 * pi + mouse_angle - s.last_angle;
        } else if s.last_angle - mouse_angle < -pi {
            angle_diff = -2.0 * pi - s.last_angle + mouse_angle;
        }
        let decay = 0.999f64.powf(time_diff);
        s.frame_variance = decay * s.frame_variance + (1.0 - decay) * time_diff;
        if angle_diff == 0.0 {
            s.zero_count += 1;
            if s.zero_count < 2 {
                s.theoretical_velocity /= 3.0;
            } else {
                s.theoretical_velocity = 0.0;
            }
        } else {
            s.zero_count = 0;
            if (!game_down && !relax) || time < start || time > end {
                angle_diff = 0.0;
            }
            if angle_diff.abs() < pi {
                if s.frame_variance / speed > FRAME_TIME * 1.04 {
                    s.theoretical_velocity = if time_diff > 0.0 {
                        angle_diff / (time_diff / speed)
                    } else {
                        0.0
                    };
                } else {
                    s.theoretical_velocity = angle_diff / FRAME_TIME;
                }
            } else {
                s.theoretical_velocity = 0.0;
            }
        }
        s.last_angle = mouse_angle;

        let addition = s.current_velocity * time_diff;
        s.rotation_count_fd += addition;
        s.rotation_count_f += ((addition as f32) as f64 / pi).abs() as f32;
        s.rotation_count = s.rotation_count_f as i64;
        let rotation = (s.rotation_count_fd / speed) as f32;

        let mut part = None;
        if s.rotation_count != s.last_rotation_count {
            s.scoring_rotation_count += 1;
            let c = s.scoring_rotation_count;
            let req = s.requirement;
            if c > req + 3 && (c - (req + 3)) % 2 == 0 {
                part = Some(Part::SpinnerBonus);
                s.bonus += 1;
            } else if c > 1 && c % 2 == 0 {
                part = Some(Part::SpinnerTick);
            } else if c > 1 {
                part = Some(Part::SpinnerSpin);
            }
            s.last_rotation_count = s.rotation_count;
        }
        if let Some(r) = self.rec.results[i].spinner.as_mut() {
            r.rotation.push((t, rotation));
        }
        if let Some(part) = part {
            let result = if part == Part::SpinnerBonus {
                HitResult::LargeBonus
            } else {
                HitResult::SmallBonus
            };
            self.rec.judge(
                Judgement {
                    time: t,
                    object: i,
                    part,
                    result,
                    max: result,
                    pos: SPINNER_CENTRE,
                    index: 0,
                },
                None,
            );
        }
    }

    fn spinner_post(&mut self, i: usize, t: f64) {
        let end = int(self.objects[i].end_time);
        let old = self.old_spinners;
        let State::Spinner(s) = &mut self.st[i] else {
            unreachable!()
        };
        if int(t) < end || s.finished {
            return;
        }
        let req = s.requirement;
        let (meh, ok, great) = if old {
            (req, req + 1, req + 2)
        } else {
            (req / 4, req - 1, req + 1)
        };
        let c = s.scoring_rotation_count;
        let result = if (!old && req == 0) || c >= great {
            HitResult::Great
        } else if c >= ok {
            HitResult::Ok
        } else if c >= meh {
            HitResult::Meh
        } else {
            HitResult::Miss
        };
        s.finished = true;
        let (spins, bonus) = (c as f32 / 2.0, s.bonus);
        if let Some(r) = self.rec.results[i].spinner.as_mut() {
            r.spins_required = req as f32 / 2.0;
            r.spins = spins;
            r.bonus_spins = bonus;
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
}

/// Half spins a stable spinner requires.
pub(crate) fn spinner_requirement(o: &HitObject, od: f64) -> i64 {
    let spinner_time = int(o.end_time) - int(o.start_time);
    int(spinner_time as f64 / 1000.0 * range(od, 3.0, 5.0, 7.5))
}

fn done(s: &State) -> bool {
    match s {
        State::Circle { hit } => *hit,
        State::Slider(s) => s.finished && s.start_hit,
        State::Spinner(s) => s.finished,
    }
}
