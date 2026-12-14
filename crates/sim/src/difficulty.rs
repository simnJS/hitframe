//! Difficulty values with mods applied: CS/AR/OD/HP, radius, preempt, hit
//! windows, spinner requirements.

use crate::mods::ModSet;
use crate::{Difficulty, Ruleset};

/// The map's own difficulty settings.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BaseDifficulty {
    pub cs: f32,
    pub ar: f32,
    pub od: f32,
    pub hp: f32,
}

/// osu! difficulty scaling: `min` at 0, `mid` at 5, `max` at 10.
pub(crate) fn range(difficulty: f64, min: f64, mid: f64, max: f64) -> f64 {
    if difficulty > 5.0 {
        mid + (max - mid) * (difficulty - 5.0) / 5.0
    } else if difficulty < 5.0 {
        mid + (mid - min) * (difficulty - 5.0) / 5.0
    } else {
        mid
    }
}

/// Stable's fudge on the playfield size, kept by lazer for replay accuracy.
const BROKEN_GAMEFIELD_ROUNDING_ALLOWANCE: f32 = 1.00041;

/// Circle scale (radius / 64) for a circle size, as lazer computes it.
pub(crate) fn scale_from_cs(cs: f32) -> f32 {
    let r = (1.0f32 as f64 - 0.7f32 as f64 * ((cs as f64 - 5.0) / 5.0)) as f32;
    r / 2.0 * BROKEN_GAMEFIELD_ROUNDING_ALLOWANCE
}

/// Everything the rulesets need, derived from difficulty + mods.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rules {
    pub difficulty: Difficulty,
    /// Circle scale (radius = 64 * scale).
    pub scale: f32,
    /// HP drain rate with mods (for the health processors).
    pub hp: f64,
}

impl Rules {
    pub fn new(base: BaseDifficulty, mods: &ModSet, ruleset: Ruleset) -> Rules {
        let (mut cs, mut ar, mut od, mut hp) = (base.cs, base.ar, base.od, base.hp);
        if let Some(v) = mods.da.cs {
            cs = v;
        }
        if let Some(v) = mods.da.ar {
            ar = v;
        }
        if let Some(v) = mods.da.od {
            od = v;
        }
        if let Some(v) = mods.da.hp {
            hp = v;
        }
        if mods.hr {
            cs = (cs * 1.3).min(10.0);
            ar = (ar * 1.4).min(10.0);
            od = (od * 1.4).min(10.0);
            hp = (hp * 1.4).min(10.0);
        }
        if mods.ez {
            cs *= 0.5;
            ar *= 0.5;
            od *= 0.5;
            hp *= 0.5;
        }
        let scale = scale_from_cs(cs);
        let radius = 64.0 * scale;
        let preempt_raw = range(ar as f64, 1800.0, 1200.0, 450.0);
        let preempt = preempt_raw.trunc();
        let fade_in = match ruleset {
            Ruleset::Lazer => 400.0 * (preempt / 450.0).min(1.0),
            Ruleset::Stable => 400.0 * (preempt_raw / 450.0).min(1.0),
        };
        let window = |min, mid, max| range(od as f64, min, mid, max).floor() - 0.5;
        Rules {
            difficulty: Difficulty {
                cs,
                ar,
                od,
                hp,
                radius,
                preempt,
                fade_in,
                window_300: window(80.0, 50.0, 20.0),
                window_100: window(140.0, 100.0, 60.0),
                window_50: window(200.0, 150.0, 100.0),
                clock_rate: mods.clock_rate,
            },
            scale,
            hp: hp as f64,
        }
    }

    pub fn radius(&self) -> f32 {
        self.difficulty.radius
    }

    pub fn od(&self) -> f64 {
        self.difficulty.od as f64
    }

    /// Stack offset per stack level (osu! px, applied to x and y).
    pub fn stack_offset(&self) -> f32 {
        self.scale * -6.4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(cs: f32, ar: f32, od: f32, hp: f32, f: impl FnOnce(&mut ModSet)) -> Rules {
        let mut m = ModSet {
            clock_rate: 1.0,
            ..ModSet::default()
        };
        f(&mut m);
        Rules::new(BaseDifficulty { cs, ar, od, hp }, &m, Ruleset::Stable)
    }

    #[test]
    fn nomod_windows_and_preempt() {
        let r = rules(4.0, 8.5, 8.0, 6.0, |_| {});
        let d = r.difficulty;
        assert_eq!(d.window_300, 31.5);
        assert_eq!(d.window_100, 75.5);
        assert_eq!(d.window_50, 119.5);
        // AR 8.5: 1200 - 750 * 0.7 = 675
        assert_eq!(d.preempt, 675.0);
        assert!((d.radius - 36.48 * 1.00041).abs() < 1e-3, "{}", d.radius);
    }

    #[test]
    fn hard_rock_and_easy() {
        let r = rules(4.0, 9.0, 8.0, 6.0, |m| m.hr = true);
        let d = r.difficulty;
        assert!((d.cs - 5.2).abs() < 1e-5);
        assert_eq!(d.ar, 10.0);
        assert_eq!(d.od, 10.0);
        assert!((d.hp - 8.4).abs() < 1e-5);
        assert_eq!(d.preempt, 450.0);
        assert_eq!(d.window_300, 19.5);
        assert_eq!(d.window_50, 99.5);

        let r = rules(4.0, 9.0, 8.0, 6.0, |m| m.ez = true);
        let d = r.difficulty;
        assert_eq!((d.cs, d.ar, d.od, d.hp), (2.0, 4.5, 4.0, 3.0));
        // AR 4.5: 1200 + 600 * 0.1 = 1260
        assert_eq!(d.preempt, 1260.0);
        assert_eq!(d.window_300, 55.5);
    }

    #[test]
    fn rate_mods_keep_map_time_values() {
        let r = rules(4.0, 9.0, 8.0, 6.0, |m| {
            m.dt = true;
            m.clock_rate = 1.5;
        });
        assert_eq!(r.difficulty.clock_rate, 1.5);
        assert_eq!(r.difficulty.preempt, 600.0);
        assert_eq!(r.difficulty.window_300, 31.5);
    }

    #[test]
    fn difficulty_adjust_overrides() {
        let r = rules(4.0, 9.0, 8.0, 6.0, |m| {
            m.da.ar = Some(10.5);
            m.da.cs = Some(3.0);
        });
        assert_eq!(r.difficulty.cs, 3.0);
        // AR 10.5: 450 - 750 * 0.1 = 375
        assert_eq!(r.difficulty.preempt, 375.0);
    }
}
