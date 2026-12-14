//! Judgements, score processors (stable ScoreV1, lazer standardised) and
//! health processors (stable, lazer).

use glam::Vec2;

use crate::difficulty::range;

/// osu!lazer's hit results (the ones osu!standard uses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum HitResult {
    Miss,
    Meh,
    Ok,
    Great,
    SmallTickMiss,
    SmallTickHit,
    LargeTickMiss,
    LargeTickHit,
    SmallBonus,
    LargeBonus,
    IgnoreMiss,
    IgnoreHit,
    SliderTailHit,
}

impl HitResult {
    pub fn is_hit(self) -> bool {
        !matches!(
            self,
            HitResult::IgnoreMiss
                | HitResult::Miss
                | HitResult::SmallTickMiss
                | HitResult::LargeTickMiss
        )
    }
    pub fn affects_combo(self) -> bool {
        matches!(
            self,
            HitResult::Miss
                | HitResult::Meh
                | HitResult::Ok
                | HitResult::Great
                | HitResult::LargeTickHit
                | HitResult::LargeTickMiss
                | HitResult::SliderTailHit
        )
    }
    pub fn is_bonus(self) -> bool {
        matches!(self, HitResult::SmallBonus | HitResult::LargeBonus)
    }
    pub fn is_scorable(self) -> bool {
        !matches!(self, HitResult::IgnoreHit | HitResult::IgnoreMiss)
    }
    pub fn affects_accuracy(self) -> bool {
        self.is_scorable() && !self.is_bonus()
    }
    pub fn base_score(self) -> f64 {
        match self {
            HitResult::SmallTickHit => 10.0,
            HitResult::LargeTickHit => 30.0,
            HitResult::SliderTailHit => 150.0,
            HitResult::Meh => 50.0,
            HitResult::Ok => 100.0,
            HitResult::Great => 300.0,
            HitResult::SmallBonus => 10.0,
            HitResult::LargeBonus => 50.0,
            _ => 0.0,
        }
    }
    /// The basic judgement (300/100/50/miss), if this is one.
    pub fn judgment(self) -> Option<crate::Judgment> {
        match self {
            HitResult::Great => Some(crate::Judgment::Great),
            HitResult::Ok => Some(crate::Judgment::Ok),
            HitResult::Meh => Some(crate::Judgment::Meh),
            HitResult::Miss => Some(crate::Judgment::Miss),
            _ => None,
        }
    }
}

/// Which part of an object a judgement is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Circle,
    Head,
    Tick,
    Repeat,
    Tail,
    /// The slider as a whole (stable: 300/100/50/miss from the parts hit).
    Slider,
    Spinner,
    /// Stable: half a spin (no score).
    SpinnerSpin,
    /// Stable: a full spin (100); lazer: spinner tick (small bonus).
    SpinnerTick,
    /// Stable: bonus spin (1000 + 100); lazer: bonus tick (large bonus).
    SpinnerBonus,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Judgement {
    pub time: f64,
    pub object: usize,
    pub part: Part,
    pub result: HitResult,
    pub max: HitResult,
    pub pos: Vec2,
    /// Tick index (into `SliderData::ticks`) or repeat index, else 0.
    pub index: usize,
}

/// Per-object facts the processors need.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ObjInfo {
    pub new_combo: bool,
    pub last_in_combo: bool,
}

pub(crate) trait ScoreProcessor {
    fn apply(&mut self, j: &Judgement);
    fn score(&self) -> u64;
    fn combo(&self) -> u32;
    fn max_combo(&self) -> u32;
    fn accuracy(&self) -> f64;
}

/// osu!stable ScoreV1.
pub(crate) struct ScoreV1 {
    score: u64,
    combo: u32,
    max_combo: u32,
    raw: u64,
    hits: u64,
    difficulty_multiplier: f64,
    mod_multiplier: f64,
}

impl ScoreV1 {
    /// `difficulty_multiplier`: see [`ScoreV1::difficulty_multiplier`].
    pub fn new(difficulty_multiplier: f64, mod_multiplier: f64) -> ScoreV1 {
        ScoreV1 {
            score: 0,
            combo: 0,
            max_combo: 0,
            raw: 0,
            hits: 0,
            difficulty_multiplier,
            mod_multiplier,
        }
    }

    /// Stable's "difficulty points" multiplier, from the map's own settings.
    pub fn difficulty_multiplier(
        hp: f32,
        od: f32,
        cs: f32,
        object_count: usize,
        drain_ms: i64,
    ) -> f64 {
        let drain_s = (drain_ms / 1000) as f32;
        let density = if drain_s > 0.0 {
            (object_count as f32 / drain_s * 8.0).clamp(0.0, 16.0)
        } else {
            16.0
        };
        ((hp as f64 + od as f64 + cs as f64 + density as f64) / 38.0 * 5.0).round_ties_even()
    }
}

impl ScoreProcessor for ScoreV1 {
    fn apply(&mut self, j: &Judgement) {
        let hit = j.result.is_hit();
        let combo_before = self.combo.saturating_sub(1) as f64;
        let (points, raw, combo_effect) = match j.part {
            Part::Circle | Part::Spinner | Part::Slider | Part::Head
                if j.result.judgment().is_some() =>
            {
                let v = j.result.base_score();
                // Slider: combo was given by its parts.
                let effect = match (j.part, hit) {
                    (_, false) => -1,
                    (Part::Slider, true) => 0,
                    _ => 1,
                };
                (v, false, effect)
            }
            Part::Head | Part::Repeat => {
                (if hit { 30.0 } else { 0.0 }, true, if hit { 1 } else { -1 })
            }
            Part::Tick => (if hit { 10.0 } else { 0.0 }, true, if hit { 1 } else { -1 }),
            Part::Tail => (if hit { 30.0 } else { 0.0 }, true, if hit { 1 } else { 0 }),
            Part::SpinnerSpin => (0.0, true, 0),
            Part::SpinnerTick => (100.0, true, 0),
            Part::SpinnerBonus => (1100.0, true, 0),
            _ => (0.0, true, 0),
        };
        if points > 0.0 {
            self.score += points as u64;
            if !raw {
                self.score +=
                    (points * combo_before * self.difficulty_multiplier * self.mod_multiplier
                        / 25.0) as u64;
            }
        }
        match combo_effect {
            1 => self.combo += 1,
            -1 => self.combo = 0,
            _ => {}
        }
        self.max_combo = self.max_combo.max(self.combo);
        if let Some(jd) = j.result.judgment() {
            self.raw += jd.score() as u64;
            self.hits += 1;
        }
    }
    fn score(&self) -> u64 {
        self.score
    }
    fn combo(&self) -> u32 {
        self.combo
    }
    fn max_combo(&self) -> u32 {
        self.max_combo
    }
    fn accuracy(&self) -> f64 {
        if self.hits == 0 {
            1.0
        } else {
            self.raw as f64 / (self.hits * 300) as f64
        }
    }
}

/// osu!lazer standardised score (`ScoreProcessor`).
pub(crate) struct Standardised {
    combo: u32,
    max_combo: u32,
    base: f64,
    max_base: f64,
    acc_count: u64,
    combo_portion: f64,
    bonus: f64,
    maximum_base: f64,
    maximum_combo_portion: f64,
    maximum_acc_count: u64,
    multiplier: f64,
}

impl Standardised {
    /// `autoplay`: max results of every judgement of the map, in the order
    /// lazer simulates them (nested objects first, then the object).
    pub fn new(autoplay: &[HitResult], multiplier: f64) -> Standardised {
        let mut s = Standardised {
            combo: 0,
            max_combo: 0,
            base: 0.0,
            max_base: 0.0,
            acc_count: 0,
            combo_portion: 0.0,
            bonus: 0.0,
            maximum_base: 0.0,
            maximum_combo_portion: 0.0,
            maximum_acc_count: 0,
            multiplier,
        };
        for &r in autoplay {
            s.apply_result(r, r);
        }
        s.maximum_base = s.base;
        s.maximum_combo_portion = s.combo_portion;
        s.maximum_acc_count = s.acc_count;
        s.combo = 0;
        s.max_combo = 0;
        s.base = 0.0;
        s.max_base = 0.0;
        s.acc_count = 0;
        s.combo_portion = 0.0;
        s.bonus = 0.0;
        s
    }

    fn apply_result(&mut self, result: HitResult, max: HitResult) {
        if result.affects_combo() {
            if result.is_hit() {
                self.combo += 1;
            } else {
                self.combo = 0;
            }
        }
        self.max_combo = self.max_combo.max(self.combo);
        if max.affects_accuracy() {
            self.max_base += max.base_score();
            self.acc_count += 1;
        }
        if result.affects_accuracy() {
            self.base += result.base_score();
        }
        if result.is_bonus() {
            self.bonus += result.base_score();
        } else if result.is_scorable() {
            self.combo_portion += max.base_score() * (self.combo as f64).sqrt();
        }
    }

    pub fn score_without_mods(&self) -> f64 {
        let acc = self.accuracy();
        let combo_progress = if self.maximum_combo_portion > 0.0 {
            self.combo_portion / self.maximum_combo_portion
        } else {
            1.0
        };
        let acc_progress = if self.maximum_acc_count > 0 {
            self.acc_count as f64 / self.maximum_acc_count as f64
        } else {
            1.0
        };
        (500_000.0 * acc * combo_progress + 500_000.0 * acc.powi(5) * acc_progress + self.bonus)
            .round()
    }
}

impl ScoreProcessor for Standardised {
    fn apply(&mut self, j: &Judgement) {
        self.apply_result(j.result, j.max);
    }
    fn score(&self) -> u64 {
        (self.score_without_mods() * self.multiplier)
            .round()
            .max(0.0) as u64
    }
    fn combo(&self) -> u32 {
        self.combo
    }
    fn max_combo(&self) -> u32 {
        self.max_combo
    }
    fn accuracy(&self) -> f64 {
        if self.max_base > 0.0 {
            self.base / self.max_base
        } else {
            1.0
        }
    }
}

pub(crate) trait HealthProcessor {
    fn apply(&mut self, j: &Judgement, info: ObjInfo);
    /// Passive drain from the last call up to map time `t`.
    fn drain_to(&mut self, t: f64);
    /// 0..=1
    fn health(&self) -> f64;
}

/// osu!lazer's `OsuHealthProcessor` (a `DrainingHealthProcessor`).
pub(crate) struct LazerHealth {
    hp_setting: f64,
    drain_rate: f64,
    health: f64,
    last_time: f64,
    drain_start: f64,
    gameplay_end: f64,
    no_drain: Vec<(f64, f64)>,
    combo_result: u8,
}

/// One entry of lazer's autoplay simulation for health.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HealthSim {
    pub time: f64,
    pub part: Part,
    pub result: HitResult,
}

impl LazerHealth {
    fn increase_for(hp: f64, part: Part, result: HitResult) -> f64 {
        match result {
            HitResult::SmallTickMiss | HitResult::LargeTickMiss => range(hp, -0.02, -0.075, -0.14),
            HitResult::Miss => range(hp, -0.03, -0.125, -0.2),
            HitResult::SmallTickHit => 0.02,
            HitResult::SliderTailHit | HitResult::LargeTickHit => match part {
                Part::Tick => 0.015,
                Part::Head | Part::Tail | Part::Repeat => 0.02,
                _ => 0.05,
            },
            HitResult::Meh => 0.002,
            HitResult::Ok => 0.011,
            HitResult::Great => 0.03,
            HitResult::SmallBonus => 0.0085,
            HitResult::LargeBonus => 0.01,
            _ => 0.0,
        }
    }

    /// `sim`: every non-bonus judgement of a perfect play, in lazer's order.
    pub fn new(
        hp: f64,
        sim: &[HealthSim],
        drain_start: f64,
        gameplay_end: f64,
        breaks: &[(f64, f64)],
        object_times: &[(f64, f64)],
    ) -> LazerHealth {
        let increases: Vec<(f64, f64)> = sim
            .iter()
            .filter(|s| !s.result.is_bonus())
            .map(|s| (s.time, Self::increase_for(hp, s.part, s.result)))
            .collect();
        let target = range(hp, 0.99, 0.9, 0.4).clamp(0.0, 1.0);
        let drain_rate = if increases.len() <= 1 {
            0.0
        } else {
            let mut adjustment = 1i64;
            let mut result = 1.0f64;
            loop {
                let mut current = 1.0f64;
                let mut lowest = 1.0f64;
                let mut current_break = 0;
                for i in 0..increases.len() {
                    let t = increases[i].0;
                    let mut last = if i > 0 {
                        increases[i - 1].0
                    } else {
                        drain_start
                    };
                    while current_break < breaks.len() && breaks[current_break].1 <= t {
                        last = t;
                        current_break += 1;
                    }
                    current -= (t - last) * result;
                    lowest = lowest.min(current);
                    current = (current + increases[i].1).min(1.0);
                    if lowest < 0.0 {
                        break;
                    }
                }
                if (lowest - target).abs() <= 0.01 {
                    break;
                }
                adjustment *= 2;
                if adjustment > (1 << 40) {
                    break;
                }
                result += 1.0 / adjustment as f64 * (lowest - target).signum();
            }
            result
        };
        let no_drain = breaks
            .iter()
            .map(|&(bs, be)| {
                let before = object_times
                    .iter()
                    .map(|o| o.1)
                    .filter(|&e| e <= bs)
                    .fold(f64::MIN, f64::max);
                let after = object_times
                    .iter()
                    .map(|o| o.0)
                    .filter(|&s| s >= be)
                    .fold(f64::MAX, f64::min);
                (before, after)
            })
            .collect();
        LazerHealth {
            hp_setting: hp,
            drain_rate,
            health: 1.0,
            last_time: f64::NEG_INFINITY,
            drain_start,
            gameplay_end,
            no_drain,
            combo_result: 2,
        }
    }
}

impl HealthProcessor for LazerHealth {
    fn apply(&mut self, j: &Judgement, info: ObjInfo) {
        let top_level = matches!(j.part, Part::Circle | Part::Slider | Part::Spinner);
        let mut inc = Self::increase_for(self.hp_setting, j.part, j.result);
        if top_level && info.new_combo {
            self.combo_result = 2;
        }
        // Combo results: 2 perfect, 1 good, 0 none.
        match j.result {
            HitResult::LargeTickMiss | HitResult::Ok => {
                self.combo_result = self.combo_result.min(1)
            }
            HitResult::Meh | HitResult::Miss => self.combo_result = 0,
            _ => {}
        }
        if j.part == Part::Tail && !j.result.is_hit() {
            self.combo_result = self.combo_result.min(1);
        }
        if top_level && info.last_in_combo && j.result.is_hit() {
            inc += match self.combo_result {
                2 => 0.07,
                1 => 0.05,
                _ => 0.03,
            };
        }
        self.health = (self.health + inc).clamp(0.0, 1.0);
    }

    fn drain_to(&mut self, t: f64) {
        let last = if self.last_time.is_finite() {
            self.last_time
        } else {
            t
        };
        self.last_time = t;
        if self.no_drain.iter().any(|&(a, b)| t >= a && t <= b) {
            return;
        }
        let a = last.clamp(self.drain_start, self.gameplay_end);
        let b = t.clamp(self.drain_start, self.gameplay_end);
        if b > a {
            self.health = (self.health - self.drain_rate * (b - a)).clamp(0.0, 1.0);
        }
    }

    fn health(&self) -> f64 {
        self.health
    }
}

/// osu!stable's health processor (as reimplemented by danser-go).
pub(crate) struct StableHealth {
    hp_setting: f64,
    passive_drain: f64,
    mult_normal: f64,
    mult_combo_end: f64,
    health: f64,
    health_uncapped: f64,
    drains: Vec<(f64, f64)>,
    spinners: Vec<(f64, f64)>,
    half_time: bool,
    last_time: f64,
    /// Combo-end bookkeeping (geki/katu).
    katu: u32,
    bad: u32,
}

const MAX_HP: f64 = 200.0;

/// Object facts for stable's health rate calculation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StableHealthObj {
    pub start: f64,
    pub end: f64,
    /// Slider: (repeats + 1 incl. the end, ticks).
    pub slider: Option<(u32, u32)>,
    /// Spinner: half-spins required.
    pub spinner_requirement: Option<u32>,
    pub last_in_combo: bool,
}

#[derive(Clone, Copy)]
enum StableHp {
    SliderMiss,
    Miss,
    Hit50,
    Hit100,
    Hit300,
    SliderTick,
    SliderRepeat,
    SpinnerSpin,
    SpinnerBonus,
    Mu,
    Katu,
    Geki,
}

impl StableHealth {
    pub fn new(
        hp: f64,
        objects: &[StableHealthObj],
        breaks: &[(f64, f64)],
        preempt: f64,
        format_version: i32,
        half_time: bool,
    ) -> StableHealth {
        let mut s = StableHealth {
            hp_setting: hp,
            passive_drain: 0.05,
            mult_normal: 1.0,
            mult_combo_end: 1.0,
            health: MAX_HP,
            health_uncapped: MAX_HP,
            drains: Vec::new(),
            spinners: objects
                .iter()
                .filter(|o| o.spinner_requirement.is_some())
                .map(|o| (o.start, o.end))
                .collect(),
            half_time,
            last_time: f64::NAN,
            katu: 0,
            bad: 0,
        };
        if objects.is_empty() {
            return s;
        }
        // Drain periods.
        let first = (objects[0].start as i64 - preempt as i64) as f64;
        let (mut drain_start, mut drain_end) = (first, first);
        let mut break_number = 0;
        for o in objects {
            if break_number < breaks.len() {
                let (bs, be) = breaks[break_number];
                if bs >= drain_end && be <= o.start {
                    break_number += 1;
                    if format_version < 8 {
                        drain_end = bs.trunc();
                    }
                    s.drains.push((drain_start, drain_end));
                    drain_start = o.start.trunc();
                }
            }
            drain_end = o.end.trunc();
        }
        s.drains.push((drain_start, drain_end));
        s.calculate_rate(objects, breaks, first, format_version);
        s.health = MAX_HP;
        s.health_uncapped = MAX_HP;
        s
    }

    fn calculate_rate(
        &mut self,
        objects: &[StableHealthObj],
        breaks: &[(f64, f64)],
        first: f64,
        format_version: i32,
    ) {
        let hp = self.hp_setting;
        let lowest_hp_ever = range(hp, 195.0, 160.0, 60.0);
        let lowest_hp_combo_end = range(hp, 198.0, 170.0, 80.0);
        let lowest_hp_end = range(hp, 198.0, 180.0, 80.0);
        let hp_recovery_available = range(hp, 8.0, 4.0, 0.0);
        self.passive_drain = 0.05;
        self.mult_normal = 1.0;
        self.mult_combo_end = 1.0;
        let mut iterations = 0;
        loop {
            iterations += 1;
            if iterations > 10_000 {
                break;
            }
            self.health = MAX_HP;
            self.health_uncapped = MAX_HP;
            let mut last_time = first;
            let mut fail = false;
            let mut break_number = 0;
            let mut combo_too_low = 0;
            for (i, o) in objects.iter().enumerate() {
                let mut break_time = 0.0;
                if break_number < breaks.len() {
                    let (bs, be) = breaks[break_number];
                    if bs >= last_time && be <= o.start {
                        break_time = if format_version < 8 {
                            (be - bs).trunc()
                        } else {
                            be.trunc() - last_time
                        };
                        break_number += 1;
                    }
                }
                self.increase(-self.passive_drain * (o.start - (last_time + break_time)));
                last_time = o.end.trunc();
                if self.health <= lowest_hp_ever {
                    fail = true;
                    self.passive_drain *= 0.96;
                    break;
                }
                let decr = self.passive_drain * (o.end - o.start);
                let hp_under = (self.health - decr).min(0.0);
                self.increase(-decr);
                if let Some((repeats, ticks)) = o.slider {
                    for _ in 0..repeats {
                        self.add(StableHp::SliderRepeat);
                    }
                    for _ in 0..ticks {
                        self.add(StableHp::SliderTick);
                    }
                } else if let Some(req) = o.spinner_requirement {
                    for _ in 0..req {
                        self.add(StableHp::SpinnerSpin);
                    }
                }
                if hp_under < 0.0 && self.health + hp_under <= lowest_hp_ever {
                    fail = true;
                    self.passive_drain *= 0.96;
                    break;
                }
                if i == objects.len() - 1 || o.last_in_combo {
                    self.add(StableHp::Hit300);
                    self.add(StableHp::Geki);
                    if self.health < lowest_hp_combo_end {
                        combo_too_low += 1;
                        if combo_too_low > 2 {
                            self.mult_combo_end *= 1.07;
                            self.mult_normal *= 1.03;
                            fail = true;
                            break;
                        }
                    }
                } else {
                    self.add(StableHp::Hit300);
                }
            }
            if !fail && self.health < lowest_hp_end {
                fail = true;
                self.passive_drain *= 0.94;
                self.mult_combo_end *= 1.01;
                self.mult_normal *= 1.01;
            }
            let recovery = (self.health_uncapped - MAX_HP) / objects.len() as f64;
            if !fail && recovery < hp_recovery_available {
                fail = true;
                self.passive_drain *= 0.96;
                self.mult_combo_end *= 1.02;
                self.mult_normal *= 1.01;
            }
            if !fail {
                break;
            }
        }
    }

    fn increase(&mut self, amount: f64) {
        self.health_uncapped = (self.health_uncapped + amount).max(0.0);
        self.health = (self.health + amount).clamp(0.0, MAX_HP);
    }

    fn add(&mut self, r: StableHp) {
        let hp = self.hp_setting;
        let v = match r {
            StableHp::SliderMiss => range(hp, -4.0, -15.0, -28.0),
            StableHp::Miss => range(hp, -6.0, -25.0, -40.0),
            StableHp::Hit50 => self.mult_normal * range(hp, 8.0 * 0.4, 0.4, 0.4),
            StableHp::Hit100 => self.mult_normal * range(hp, 8.0 * 2.2, 2.2, 2.2),
            StableHp::Hit300 => self.mult_normal * 6.0,
            StableHp::SliderTick => self.mult_normal * 3.0,
            StableHp::SliderRepeat => self.mult_normal * 4.0,
            StableHp::SpinnerSpin => self.mult_normal * 1.7,
            StableHp::SpinnerBonus => self.mult_normal * 2.0,
            StableHp::Mu => self.mult_combo_end * 6.0,
            StableHp::Katu => self.mult_combo_end * 10.0,
            StableHp::Geki => self.mult_combo_end * 14.0,
        };
        self.increase(v);
    }
}

impl HealthProcessor for StableHealth {
    fn apply(&mut self, j: &Judgement, info: ObjInfo) {
        let hit = j.result.is_hit();
        match (j.part, j.result.judgment()) {
            (Part::Circle | Part::Slider | Part::Spinner, Some(jd)) => {
                match jd {
                    crate::Judgment::Great => self.add(StableHp::Hit300),
                    crate::Judgment::Ok => {
                        self.add(StableHp::Hit100);
                        self.katu += 1;
                    }
                    crate::Judgment::Meh => {
                        self.add(StableHp::Hit50);
                        self.bad += 1;
                    }
                    crate::Judgment::Miss => {
                        self.add(StableHp::Miss);
                        self.bad += 1;
                    }
                }
                if info.last_in_combo {
                    if hit {
                        if self.katu == 0 && self.bad == 0 {
                            self.add(StableHp::Geki);
                        } else if self.bad == 0 {
                            self.add(StableHp::Katu);
                        } else {
                            self.add(StableHp::Mu);
                        }
                    }
                    self.katu = 0;
                    self.bad = 0;
                }
            }
            (Part::Head | Part::Repeat | Part::Tail, _) if hit => self.add(StableHp::SliderRepeat),
            (Part::Tick, _) if hit => self.add(StableHp::SliderTick),
            (Part::Head | Part::Repeat | Part::Tail | Part::Tick, _) => {
                self.add(StableHp::SliderMiss)
            }
            (Part::SpinnerSpin | Part::SpinnerTick, _) => self.add(StableHp::SpinnerSpin),
            (Part::SpinnerBonus, _) => self.add(StableHp::SpinnerBonus),
            _ => {}
        }
    }

    fn drain_to(&mut self, t: f64) {
        let t = t.floor();
        if self.last_time.is_nan() {
            self.last_time = t;
            return;
        }
        if t <= self.last_time {
            return;
        }
        // Drain ms by ms boundaries collapsed: per-interval with constant state.
        let from = self.last_time;
        self.last_time = t;
        let mut total = 0.0;
        for &(a, b) in &self.drains {
            let lo = from.max(a - 1.0);
            let hi = t.min(b);
            if hi > lo {
                total += hi - lo;
            }
        }
        if total <= 0.0 {
            return;
        }
        let mut scale = 1.0;
        if self.spinners.iter().any(|&(s, e)| t >= s && t <= e) {
            scale = 0.25;
        }
        if self.half_time {
            scale *= 0.75;
        }
        self.increase(-self.passive_drain * total * scale);
    }

    fn health(&self) -> f64 {
        self.health / MAX_HP
    }
}
