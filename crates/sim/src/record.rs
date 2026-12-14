//! Collects what the rulesets judge into the simulation's timelines:
//! per-object results, events, hitsounds, stats.

use glam::Vec2;

use crate::scoring::{HealthProcessor, Judgement, ObjInfo, Part, ScoreProcessor};
use crate::{
    EventKind, GameEvent, HitObject, HitsoundEvent, HitsoundKind, Judgment, ObjectKind,
    ObjectResult, SampleSet, Samples, SliderResult, SpinnerResult, Stats, sound,
};

/// Combo lost above this plays the combo break sound.
const COMBO_BREAK_MIN: u32 = 20;

pub(crate) struct Recorder<'a> {
    objects: &'a [HitObject],
    info: Vec<ObjInfo>,
    score: Box<dyn ScoreProcessor + 'a>,
    health: Box<dyn HealthProcessor + 'a>,
    windows: (f64, f64, f64),
    pub results: Vec<ObjectResult>,
    pub events: Vec<GameEvent>,
    pub hitsounds: Vec<HitsoundEvent>,
    pub stats: Vec<(f64, Stats)>,
    pub judgements: Vec<Judgement>,
    current: Stats,
    last_hp_sample: f64,
}

impl<'a> Recorder<'a> {
    pub fn new(
        objects: &'a [HitObject],
        info: Vec<ObjInfo>,
        score: Box<dyn ScoreProcessor + 'a>,
        health: Box<dyn HealthProcessor + 'a>,
        windows: (f64, f64, f64),
    ) -> Recorder<'a> {
        let results = objects
            .iter()
            .map(|o| ObjectResult {
                judgment: Judgment::Miss,
                judged_at: o.end_time,
                hit_time: None,
                hit_error: None,
                head_judgment: Judgment::Miss,
                slider: o.slider().map(|s| SliderResult {
                    ticks_hit: vec![false; s.ticks.len()],
                    repeats_hit: vec![false; s.spans.saturating_sub(1) as usize],
                    end_hit: false,
                    tracking: Vec::new(),
                }),
                spinner: o.is_spinner().then(SpinnerResult::default),
            })
            .collect();
        Recorder {
            objects,
            info,
            score,
            health,
            windows,
            results,
            events: Vec::new(),
            hitsounds: Vec::new(),
            stats: Vec::new(),
            judgements: Vec::new(),
            current: Stats {
                accuracy: 1.0,
                hp: 1.0,
                ..Stats::default()
            },
            last_hp_sample: f64::NEG_INFINITY,
        }
    }

    fn window_judgment(&self, error: f64) -> Judgment {
        let e = error.abs();
        if e <= self.windows.0 {
            Judgment::Great
        } else if e <= self.windows.1 {
            Judgment::Ok
        } else if e <= self.windows.2 {
            Judgment::Meh
        } else {
            Judgment::Miss
        }
    }

    /// Passive HP drain up to `t`; adds an HP sample to the stats timeline
    /// every 50 ms while draining.
    pub fn advance(&mut self, t: f64) {
        self.health.drain_to(t);
        let hp = self.health.health();
        if hp != self.current.hp {
            self.current.hp = hp;
            if t - self.last_hp_sample >= 50.0 {
                self.push_stats(t);
            }
        }
    }

    fn push_stats(&mut self, t: f64) {
        self.last_hp_sample = t;
        match self.stats.last_mut() {
            Some((time, s)) if *time == t => *s = self.current,
            Some((time, _)) if *time > t => {
                let t = *time;
                self.stats.push((t, self.current));
            }
            _ => self.stats.push((t, self.current)),
        }
    }

    fn event(
        &mut self,
        time: f64,
        object: usize,
        kind: EventKind,
        pos: Vec2,
        hit_error: Option<f64>,
    ) {
        self.events.push(GameEvent {
            time,
            object,
            kind,
            pos,
            hit_error,
        });
    }

    fn sound(&mut self, time: f64, kind: HitsoundKind, samples: Samples) {
        self.hitsounds.push(HitsoundEvent {
            time,
            kind,
            samples,
        });
    }

    pub fn judge(&mut self, j: Judgement, hit_error: Option<f64>) {
        let obj = &self.objects[j.object];
        let info = self.info[j.object];
        self.health.drain_to(j.time);
        let combo_before = self.score.combo();
        self.score.apply(&j);
        self.health.apply(&j, info);
        let hit = j.result.is_hit();

        // Stats.
        let c = &mut self.current;
        match j.result.judgment() {
            Some(Judgment::Great) => c.n300 += 1,
            Some(Judgment::Ok) => c.n100 += 1,
            Some(Judgment::Meh) => c.n50 += 1,
            Some(Judgment::Miss) => c.nmiss += 1,
            None => {}
        }
        match j.part {
            Part::Tick | Part::Repeat if hit => c.slider_ticks_hit += 1,
            Part::Tail if hit => c.slider_ends_hit += 1,
            _ => {}
        }
        c.score = self.score.score();
        c.combo = self.score.combo();
        c.max_combo = self.score.max_combo();
        c.accuracy = self.score.accuracy();
        c.hp = self.health.health();
        self.push_stats(j.time);

        // Events, hitsounds, results.
        let slider = obj.slider();
        let res = &mut self.results[j.object];
        match j.part {
            Part::Circle | Part::Head => {
                let basic = j.result.judgment();
                if hit {
                    res.hit_time = Some(j.time);
                    res.hit_error = hit_error;
                }
                let head_judgment = match basic {
                    Some(b) => b,
                    None if hit => self.window_judgment(hit_error.unwrap_or(0.0)),
                    None => Judgment::Miss,
                };
                let res = &mut self.results[j.object];
                res.head_judgment = head_judgment;
                if let Some(b) = basic {
                    res.judgment = b;
                    res.judged_at = j.time;
                    self.event(j.time, j.object, EventKind::Judgment(b), j.pos, None);
                }
                if hit {
                    self.event(j.time, j.object, EventKind::HeadHit, j.pos, hit_error);
                    let samples = match (j.part, slider) {
                        (Part::Head, Some(s)) => s.node_samples.first().cloned(),
                        _ => None,
                    }
                    .unwrap_or_else(|| obj.samples.clone());
                    self.sound(j.time, HitsoundKind::Hit, samples);
                }
            }
            Part::Tick => {
                if let Some(r) = res.slider.as_mut()
                    && let Some(t) = r.ticks_hit.get_mut(j.index)
                {
                    *t = hit;
                }
                self.event(j.time, j.object, EventKind::SliderTick { hit }, j.pos, None);
                if hit && let Some(s) = slider {
                    let time = s.ticks.get(j.index).map_or(j.time, |t| t.time);
                    self.sound(time, HitsoundKind::SliderTick, obj.samples.clone());
                }
            }
            Part::Repeat => {
                if let Some(r) = res.slider.as_mut()
                    && let Some(t) = r.repeats_hit.get_mut(j.index)
                {
                    *t = hit;
                }
                self.event(
                    j.time,
                    j.object,
                    EventKind::SliderRepeat { hit },
                    j.pos,
                    None,
                );
                if hit && let Some(s) = slider {
                    let time = obj.start_time + (j.index + 1) as f64 * s.span_duration;
                    let samples = s.node_samples.get(j.index + 1).cloned();
                    self.sound(
                        time,
                        HitsoundKind::Hit,
                        samples.unwrap_or_else(|| obj.samples.clone()),
                    );
                }
            }
            Part::Tail => {
                if let Some(r) = res.slider.as_mut() {
                    r.end_hit = hit;
                }
                self.event(j.time, j.object, EventKind::SliderEnd { hit }, j.pos, None);
                if hit {
                    self.tail_sound(j.object);
                }
            }
            Part::Slider => {
                if let Some(b) = j.result.judgment() {
                    res.judgment = b;
                    res.judged_at = j.time;
                    self.event(j.time, j.object, EventKind::Judgment(b), j.pos, None);
                }
            }
            Part::Spinner => {
                if let Some(b) = j.result.judgment() {
                    res.judgment = b;
                    res.judged_at = j.time;
                    res.head_judgment = b;
                    self.event(j.time, j.object, EventKind::Judgment(b), j.pos, None);
                    if hit {
                        self.sound(obj.end_time, HitsoundKind::Hit, obj.samples.clone());
                    }
                }
            }
            Part::SpinnerBonus => {
                if hit {
                    self.event(j.time, j.object, EventKind::SpinnerBonus, j.pos, None);
                    self.sound(j.time, HitsoundKind::SpinnerBonus, obj.samples.clone());
                }
            }
            Part::SpinnerSpin | Part::SpinnerTick => {}
        }

        if combo_before > COMBO_BREAK_MIN && self.score.combo() == 0 {
            self.event(j.time, j.object, EventKind::ComboBreak, j.pos, None);
            self.sound(
                j.time,
                HitsoundKind::ComboBreak,
                Samples {
                    sample_set: SampleSet::Normal,
                    addition_set: SampleSet::Normal,
                    sounds: sound::NORMAL,
                    volume: 1.0,
                    custom_index: 0,
                    filename: None,
                },
            );
        }
        self.judgements.push(j);
    }

    fn tail_sound(&mut self, object: usize) {
        let obj = &self.objects[object];
        if let ObjectKind::Slider(s) = &obj.kind {
            let samples = s
                .node_samples
                .last()
                .cloned()
                .unwrap_or_else(|| obj.samples.clone());
            self.sound(obj.end_time, HitsoundKind::Hit, samples);
        }
    }

    pub fn finish(self) -> Output {
        Output {
            results: self.results,
            events: self.events,
            hitsounds: self.hitsounds,
            stats: self.stats,
            judgements: self.judgements,
            final_stats: self.current,
        }
    }
}

/// Everything recorded, detached from the processors.
pub(crate) struct Output {
    pub results: Vec<ObjectResult>,
    pub events: Vec<GameEvent>,
    pub hitsounds: Vec<HitsoundEvent>,
    pub stats: Vec<(f64, Stats)>,
    pub judgements: Vec<Judgement>,
    pub final_stats: Stats,
}
