//! osu!standard gameplay simulation.
//!
//! [`Simulation::run`] replays a [`osr::Replay`] on a beatmap and produces
//! everything a renderer needs to draw any instant of the play: hit objects
//! with mods applied (HR flip, stacking, CS/AR/OD changes), per-object results
//! (when each circle was hit, slider tracking, spinner rotation), timed events
//! (judgment bursts, combo breaks), hitsounds to play, and stats / pp timelines.
//!
//! # Contract
//! The public types in this file are the interface used by `osu-renderer`,
//! `osu-encode`, `osu-pipeline` and the server, which are developed in
//! parallel. Adding fields or methods is fine; renaming or removing them
//! breaks other crates — avoid it, or coordinate.
//!
//! All times are **map time in milliseconds** (the clock hit objects and replay
//! frames use, before DT/HT): video time = map time / `difficulty.clock_rate`.
//! All positions are **osu! pixels** in the 512x384 playfield, with mods
//! already applied (HR vertical flip, stacking offsets).

use glam::Vec2;
use serde::{Deserialize, Serialize};

mod beatmap;
mod difficulty;
mod lazer;
mod mods;
mod pp;
mod record;
mod run;
mod scoring;
mod stable;

pub use osr::{Keys, Mods, Replay, ReplayFrame};

pub const PLAYFIELD_WIDTH: f32 = 512.0;
pub const PLAYFIELD_HEIGHT: f32 = 384.0;

/// Which judgement rules the simulation used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ruleset {
    /// osu!stable rules (also lazer with the Classic mod).
    Stable,
    /// osu!lazer rules (slider head accuracy, lazer tail leniency…).
    Lazer,
}

/// Map metadata, from the .osu file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BeatmapInfo {
    pub title: String,
    pub title_unicode: String,
    pub artist: String,
    pub artist_unicode: String,
    pub version: String,
    pub creator: String,
    pub beatmap_id: i32,
    pub beatmapset_id: i32,
    /// Audio file name, relative to the beatmap folder.
    pub audio_file: String,
    /// Background image file name (from [Events]), relative to the folder.
    pub background_file: Option<String>,
    pub audio_lead_in: f64,
    pub preview_time: f64,
    /// Combo colours from the .osu [Colours] section (may be empty: use the skin's).
    pub combo_colors: Vec<[u8; 3]>,
    pub slider_border: Option<[u8; 3]>,
    pub slider_track_override: Option<[u8; 3]>,
    /// Break periods (start, end) in map time.
    pub breaks: Vec<(f64, f64)>,
    /// Star rating with the replay's mods.
    pub stars: f64,
    /// Max combo of the map.
    pub max_combo: u32,
    /// Beat length (ms) of the main (longest) timing section, for BPM display.
    pub main_beat_length: f64,
    /// Uninherited timing points (red lines), sorted by time: beat times for
    /// effects that follow the music. Empty for maps without any.
    #[serde(default)]
    pub timing_points: Vec<TimingPoint>,
    /// Kiai sections (start, end) in map time, sorted. A kiai still on at the
    /// end of the map ends with the last object.
    #[serde(default)]
    pub kiai: Vec<(f64, f64)>,
    /// Difficulty strain over time with the replay's mods (rosu-pp), to plot.
    #[serde(default)]
    pub strains: StrainGraph,
}

/// An uninherited timing point: where beats fall from `time` on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TimingPoint {
    /// Map time (ms) of the first beat.
    pub time: f64,
    /// Beat length (ms, map time).
    pub beat_length: f64,
    /// Beats per bar (time signature numerator).
    pub meter: u32,
}

/// Strain peaks of fixed-length sections (rosu-pp's `Difficulty::strains`):
/// `peaks[i]` is the hardest strain in map time
/// `[start + i * section, start + (i + 1) * section)`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StrainGraph {
    /// Map time (ms) the first section starts at.
    pub start: f64,
    /// Section length (ms, map time; 400 ms of real time).
    pub section: f64,
    /// Aim + speed strain peak of each section.
    pub peaks: Vec<f64>,
}

impl StrainGraph {
    /// Strain peak of the section containing map time `t` (0 outside).
    pub fn at(&self, t: f64) -> f64 {
        if self.section <= 0.0 || t < self.start {
            return 0.0;
        }
        let i = ((t - self.start) / self.section) as usize;
        self.peaks.get(i).copied().unwrap_or(0.0)
    }
}

impl BeatmapInfo {
    /// Whether map time `t` is inside a kiai section.
    pub fn in_kiai(&self, t: f64) -> bool {
        let i = self.kiai.partition_point(|k| k.0 <= t);
        i > 0 && t < self.kiai[i - 1].1
    }

    /// The beat at map time `t`: (time of the last beat at or before `t`,
    /// beat length, index of that beat in its bar: 0 = downbeat). `None`
    /// without timing points.
    pub fn beat_at(&self, t: f64) -> Option<(f64, f64, u32)> {
        let tps = &self.timing_points;
        if tps.is_empty() {
            return None;
        }
        let i = tps.partition_point(|p| p.time <= t).max(1) - 1;
        let tp = tps[i];
        if tp.beat_length <= 0.0 {
            return None;
        }
        let n = ((t - tp.time) / tp.beat_length).floor();
        let meter = tp.meter.max(1) as f64;
        let in_bar = n.rem_euclid(meter) as u32;
        Some((tp.time + n * tp.beat_length, tp.beat_length, in_bar))
    }
}

/// Difficulty values with mods applied.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Difficulty {
    pub cs: f32,
    pub ar: f32,
    pub od: f32,
    pub hp: f32,
    /// Hit circle radius in osu! pixels.
    pub radius: f32,
    /// Time before an object's start at which it starts appearing (ms, map time).
    pub preempt: f64,
    /// Fade-in duration (ms, map time).
    pub fade_in: f64,
    /// Hit windows (± ms, map time).
    pub window_300: f64,
    pub window_100: f64,
    pub window_50: f64,
    /// 1.5 for DT/NC, 0.75 for HT, custom for lazer rate mods, else 1.0.
    pub clock_rate: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SampleSet {
    Normal,
    Soft,
    Drum,
}

/// Hitsound flags (bitwise).
pub mod sound {
    pub const NORMAL: u8 = 1;
    pub const WHISTLE: u8 = 2;
    pub const FINISH: u8 = 4;
    pub const CLAP: u8 = 8;
}

/// Samples attached to a hit object or one of its nodes, resolved against the
/// timing point in effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Samples {
    pub sample_set: SampleSet,
    pub addition_set: SampleSet,
    /// Bitwise `sound::*` flags. The normal sound always plays.
    pub sounds: u8,
    /// 0.0..=1.0
    pub volume: f32,
    /// Custom sample index (0 = skin default; >= 1 = beatmap file suffix).
    pub custom_index: u32,
    /// Explicit sample file name from the hit object, if any.
    pub filename: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliderTick {
    pub time: f64,
    pub pos: Vec2,
    /// Index of the span (0-based) the tick is on.
    pub span: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliderData {
    /// Curve as a polyline (osu! px, mods and stacking applied), from head to
    /// tail of one span. Dense enough to draw directly.
    pub path: Vec<Vec2>,
    /// Number of spans (1 = no repeat, 2 = one reverse arrow…).
    pub spans: u32,
    pub span_duration: f64,
    /// Pixel length of one span.
    pub length: f64,
    /// Ticks of all spans, sorted by time.
    pub ticks: Vec<SliderTick>,
    /// Samples of each node: head, each repeat, tail (spans + 1 entries).
    pub node_samples: Vec<Samples>,
}

impl SliderData {
    /// Progress (0..=1 along `path`) of the ball at `t` for a slider starting
    /// at `start_time`, taking repeats into account.
    pub fn progress_at(&self, start_time: f64, t: f64) -> f32 {
        if self.span_duration <= 0.0 {
            return 0.0;
        }
        let total = self.span_duration * self.spans as f64;
        let e = ((t - start_time).clamp(0.0, total)) / self.span_duration;
        let span = (e.floor() as u32).min(self.spans.saturating_sub(1));
        let frac = (e - span as f64).clamp(0.0, 1.0) as f32;
        if span % 2 == 1 { 1.0 - frac } else { frac }
    }

    /// Point at `progress` (0..=1) along the path, by arc length.
    pub fn position_at_progress(&self, progress: f32) -> Vec2 {
        let p = &self.path;
        match p.len() {
            0 => Vec2::ZERO,
            1 => p[0],
            _ => {
                let total: f32 = p.windows(2).map(|w| w[0].distance(w[1])).sum();
                let mut target = progress.clamp(0.0, 1.0) * total;
                for w in p.windows(2) {
                    let d = w[0].distance(w[1]);
                    if target <= d && d > 0.0 {
                        return w[0].lerp(w[1], target / d);
                    }
                    target -= d;
                }
                *p.last().unwrap()
            }
        }
    }

    /// Ball position at map time `t`.
    pub fn ball_position(&self, start_time: f64, t: f64) -> Vec2 {
        self.position_at_progress(self.progress_at(start_time, t))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ObjectKind {
    Circle,
    Slider(SliderData),
    Spinner,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HitObject {
    pub index: usize,
    pub start_time: f64,
    /// Same as start_time for circles.
    pub end_time: f64,
    /// Head position (osu! px, mods + stacking applied). Spinners: (256, 192).
    pub pos: Vec2,
    /// Tail position for sliders (end of the last span), `pos` otherwise.
    pub end_pos: Vec2,
    pub stack_height: i32,
    pub new_combo: bool,
    /// Number drawn on the circle (1-based, within its combo).
    pub combo_number: u32,
    /// Index into the combo colour list (beatmap colours, else skin colours),
    /// to be taken modulo the list length.
    pub combo_color_index: usize,
    pub kind: ObjectKind,
    /// Samples of the object (circle hit / spinner end; sliders: see node_samples).
    pub samples: Samples,
}

impl HitObject {
    pub fn is_circle(&self) -> bool {
        matches!(self.kind, ObjectKind::Circle)
    }
    pub fn is_spinner(&self) -> bool {
        matches!(self.kind, ObjectKind::Spinner)
    }
    pub fn slider(&self) -> Option<&SliderData> {
        match &self.kind {
            ObjectKind::Slider(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Judgment {
    Great,
    Ok,
    Meh,
    Miss,
}

impl Judgment {
    pub fn score(self) -> u32 {
        match self {
            Judgment::Great => 300,
            Judgment::Ok => 100,
            Judgment::Meh => 50,
            Judgment::Miss => 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SliderResult {
    /// One per `SliderData::ticks` entry.
    pub ticks_hit: Vec<bool>,
    /// One per repeat (spans - 1 entries).
    pub repeats_hit: Vec<bool>,
    pub end_hit: bool,
    /// Intervals (map time) during which the ball was followed: draw the follow circle.
    pub tracking: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpinnerResult {
    /// (map time, total rotation in radians, signed) samples, sorted by time;
    /// interpolate to draw the spinner at any instant.
    pub rotation: Vec<(f64, f32)>,
    /// Full spins required to clear it.
    pub spins_required: f32,
    /// Full spins done.
    pub spins: f32,
    /// Bonus spins (+1000 each).
    pub bonus_spins: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectResult {
    /// Final judgment of the object.
    pub judgment: Judgment,
    /// Map time at which the final judgment is given (and its burst appears).
    pub judged_at: f64,
    /// Map time the circle / slider head was clicked successfully (None = missed).
    pub hit_time: Option<f64>,
    /// Signed hit error of the head in ms (hit_time - start_time).
    pub hit_error: Option<f64>,
    /// Judgment of the head alone (lazer slider head accuracy; = judgment for circles).
    pub head_judgment: Judgment,
    pub slider: Option<SliderResult>,
    pub spinner: Option<SpinnerResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum EventKind {
    /// Final judgment of an object: draw the 300/100/50/miss burst.
    Judgment(Judgment),
    /// Circle / slider head clicked: draw the hit explosion, add to hit error meter.
    HeadHit,
    SliderTick {
        hit: bool,
    },
    SliderRepeat {
        hit: bool,
    },
    SliderEnd {
        hit: bool,
    },
    SpinnerBonus,
    /// Combo of more than 20 lost (the game plays the combobreak sound).
    ComboBreak,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct GameEvent {
    pub time: f64,
    pub object: usize,
    pub kind: EventKind,
    /// Where to draw it (osu! px).
    pub pos: Vec2,
    /// Signed hit error in ms (for HeadHit).
    pub hit_error: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HitsoundKind {
    /// Circle hit, slider head / repeat / tail, spinner end: play
    /// `<set>-hitnormal` + additions.
    Hit,
    /// Slider tick: `<set>-slidertick`.
    SliderTick,
    SpinnerBonus,
    ComboBreak,
}

/// A sound to play, at map time `time`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HitsoundEvent {
    pub time: f64,
    pub kind: HitsoundKind,
    pub samples: Samples,
}

/// Score state at an instant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub score: u64,
    pub combo: u32,
    pub max_combo: u32,
    /// 0.0..=1.0
    pub accuracy: f64,
    pub n300: u32,
    pub n100: u32,
    pub n50: u32,
    pub nmiss: u32,
    /// Lazer: slider ticks / tails hit.
    pub slider_ticks_hit: u32,
    pub slider_ends_hit: u32,
    /// 0.0..=1.0
    pub hp: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Grade {
    SSH,
    SS,
    SH,
    S,
    A,
    B,
    C,
    D,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CursorState {
    pub pos: Vec2,
    pub keys: Keys,
}

/// Result of simulating a replay on a beatmap.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Simulation {
    pub info: BeatmapInfo,
    pub mods: Mods,
    /// Acronyms of all mods in effect (legacy and lazer-only ones).
    pub mod_acronyms: Vec<String>,
    pub ruleset: Ruleset,
    pub difficulty: Difficulty,
    pub objects: Vec<HitObject>,
    /// One per object, same order.
    pub results: Vec<ObjectResult>,
    /// Sorted by time.
    pub events: Vec<GameEvent>,
    /// Sorted by time.
    pub hitsounds: Vec<HitsoundEvent>,
    /// Replay frames in the same space as the objects, sorted by time. HR
    /// replays are recorded in the flipped playfield, so their positions are
    /// kept as is. The `(256, -500)` placeholders and frames with a negative
    /// delta are dropped; maps older than format v5 get the +24 ms offset.
    pub frames: Vec<ReplayFrame>,
    /// Stats after each change, sorted by time. Before the first entry: zero
    /// stats with full HP.
    pub stats: Vec<(f64, Stats)>,
    /// (map time, pp so far), sorted by time.
    pub pp: Vec<(f64, f64)>,
    pub final_stats: Stats,
    pub final_pp: f64,
    pub grade: Grade,
}

impl Simulation {
    /// Simulate `replay` on the beatmap given as raw .osu file contents.
    pub fn run(osu_file: &[u8], replay: &Replay) -> anyhow::Result<Simulation> {
        run::run(osu_file, replay)
    }

    /// Map time of the first object's start.
    pub fn first_object_time(&self) -> f64 {
        self.objects.first().map(|o| o.start_time).unwrap_or(0.0)
    }

    /// Map time of the last object's end.
    pub fn last_object_time(&self) -> f64 {
        self.objects.iter().map(|o| o.end_time).fold(0.0, f64::max)
    }

    /// Stats at map time `t`.
    pub fn stats_at(&self, t: f64) -> Stats {
        let i = self.stats.partition_point(|(time, _)| *time <= t);
        if i == 0 {
            Stats {
                accuracy: 1.0,
                hp: 1.0,
                ..Stats::default()
            }
        } else {
            self.stats[i - 1].1
        }
    }

    /// pp at map time `t`.
    pub fn pp_at(&self, t: f64) -> f64 {
        let i = self.pp.partition_point(|(time, _)| *time <= t);
        if i == 0 { 0.0 } else { self.pp[i - 1].1 }
    }

    /// Cursor position (interpolated between frames) and keys at map time `t`.
    pub fn cursor_at(&self, t: f64) -> CursorState {
        let f = &self.frames;
        if f.is_empty() {
            return CursorState::default();
        }
        let i = f.partition_point(|fr| fr.time <= t);
        if i == 0 {
            let a = f[0];
            return CursorState {
                pos: Vec2::new(a.x, a.y),
                keys: a.keys,
            };
        }
        if i >= f.len() {
            let a = f[f.len() - 1];
            return CursorState {
                pos: Vec2::new(a.x, a.y),
                keys: a.keys,
            };
        }
        let (a, b) = (f[i - 1], f[i]);
        let span = b.time - a.time;
        let k = if span > 0.0 {
            ((t - a.time) / span) as f32
        } else {
            0.0
        };
        CursorState {
            pos: Vec2::new(a.x, a.y).lerp(Vec2::new(b.x, b.y), k),
            keys: a.keys,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strain_graph_lookup() {
        let g = StrainGraph {
            start: 1000.0,
            section: 400.0,
            peaks: vec![1.0, 2.0, 3.0],
        };
        assert_eq!(g.at(999.0), 0.0);
        assert_eq!(g.at(1000.0), 1.0);
        assert_eq!(g.at(1799.0), 2.0);
        assert_eq!(g.at(2199.0), 3.0);
        assert_eq!(g.at(2200.0), 0.0);
        assert_eq!(StrainGraph::default().at(5.0), 0.0);
    }

    #[test]
    fn beats_need_timing() {
        let info = BeatmapInfo::default();
        assert_eq!(info.beat_at(100.0), None);
        assert!(!info.in_kiai(100.0));
    }
}
