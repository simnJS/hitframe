//! Mods in effect for a replay: legacy bits (stable) or lazer mods with
//! their settings, resolved into what the simulation needs.

use serde_json::Value;

use crate::difficulty::BaseDifficulty;

use crate::{Mods, Replay, Ruleset};

/// Difficulty Adjust overrides (lazer "DA").
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct DifficultyAdjust {
    pub cs: Option<f32>,
    pub ar: Option<f32>,
    pub od: Option<f32>,
    pub hp: Option<f32>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ModSet {
    /// Legacy bits (from the replay header).
    pub legacy: Mods,
    /// All mods in effect, display order.
    pub acronyms: Vec<String>,
    /// Replay recorded by osu!lazer.
    pub lazer: bool,
    /// Lazer replay with the Classic mod.
    pub classic: bool,
    pub clock_rate: f64,
    pub hr: bool,
    pub ez: bool,
    pub hd: bool,
    pub fl: bool,
    pub nf: bool,
    pub so: bool,
    pub rx: bool,
    pub ap: bool,
    pub sd: bool,
    pub pf: bool,
    pub ht: bool,
    pub dt: bool,
    pub v2: bool,
    /// Lazer Mirror: (horizontal, vertical) reflection.
    pub mirror: (bool, bool),
    pub da: DifficultyAdjust,
    /// Lazer mods as JSON (`[{acronym, settings}]`), for rosu-pp.
    pub lazer_json: Option<Value>,
}

fn setting_f64(settings: &Value, key: &str) -> Option<f64> {
    match settings.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

impl ModSet {
    pub fn from_replay(replay: &Replay) -> ModSet {
        let legacy = replay.mods;
        let mut m = ModSet {
            legacy,
            lazer: replay.is_lazer(),
            clock_rate: 1.0,
            ..ModSet::default()
        };
        let lazer_mods = replay.lazer.as_ref().map(|l| &l.mods);
        match lazer_mods {
            Some(list) if m.lazer => {
                let mut json = Vec::new();
                for lm in list {
                    let acr = lm.acronym.to_ascii_uppercase();
                    let s = &lm.settings;
                    match acr.as_str() {
                        "HR" => m.hr = true,
                        "EZ" => m.ez = true,
                        "HD" => m.hd = true,
                        "FL" => m.fl = true,
                        "NF" => m.nf = true,
                        "SO" => m.so = true,
                        "RX" => m.rx = true,
                        "AP" => m.ap = true,
                        "SD" => m.sd = true,
                        "PF" => m.pf = true,
                        "SV2" => m.v2 = true,
                        "CL" => m.classic = true,
                        "DT" | "NC" => {
                            m.dt = true;
                            m.clock_rate = setting_f64(s, "speed_change").unwrap_or(1.5);
                        }
                        "HT" | "DC" => {
                            m.ht = true;
                            m.clock_rate = setting_f64(s, "speed_change").unwrap_or(0.75);
                        }
                        "DA" => {
                            m.da = DifficultyAdjust {
                                cs: setting_f64(s, "circle_size").map(|v| v as f32),
                                ar: setting_f64(s, "approach_rate").map(|v| v as f32),
                                od: setting_f64(s, "overall_difficulty").map(|v| v as f32),
                                hp: setting_f64(s, "drain_rate").map(|v| v as f32),
                            }
                        }
                        "MR" => {
                            // OsuModMirror.Reflection: 0 horizontal (default), 1 vertical, 2 both.
                            let r = s.get("reflection").and_then(|v| match v {
                                Value::Number(n) => n.as_i64(),
                                Value::String(s) => s.parse().ok().or(match s.as_str() {
                                    "Horizontal" => Some(0),
                                    "Vertical" => Some(1),
                                    "Both" => Some(2),
                                    _ => None,
                                }),
                                _ => None,
                            });
                            m.mirror = match r.unwrap_or(0) {
                                1 => (false, true),
                                2 => (true, true),
                                _ => (true, false),
                            };
                        }
                        _ => {}
                    }
                    m.acronyms.push(acr.clone());
                    json.push(serde_json::json!({ "acronym": acr, "settings": s }));
                }
                m.lazer_json = Some(Value::Array(json));
            }
            _ => {
                m.hr = legacy.hr();
                m.ez = legacy.ez();
                m.hd = legacy.hd();
                m.fl = legacy.fl();
                m.nf = legacy.contains(Mods::NO_FAIL);
                m.so = legacy.contains(Mods::SPUN_OUT);
                m.rx = legacy.contains(Mods::RELAX);
                m.ap = legacy.contains(Mods::RELAX2);
                m.sd = legacy.contains(Mods::SUDDEN_DEATH);
                m.pf = legacy.contains(Mods::PERFECT);
                m.v2 = legacy.contains(Mods::SCORE_V2);
                m.dt = legacy.dt();
                m.ht = legacy.ht();
                m.clock_rate = legacy.clock_rate();
                m.acronyms = legacy.acronyms().into_iter().map(String::from).collect();
            }
        }
        if !(m.clock_rate.is_finite() && m.clock_rate > 0.0) {
            m.clock_rate = 1.0;
        }
        m
    }

    pub fn ruleset(&self) -> Ruleset {
        if self.lazer && !self.classic {
            Ruleset::Lazer
        } else {
            Ruleset::Stable
        }
    }

    /// Vertical / horizontal reflection of the playfield (HR, MR).
    pub fn flips(&self) -> (bool, bool) {
        (self.mirror.0, self.hr != self.mirror.1)
    }

    /// Legacy mod bits for rosu-pp when no lazer mod list is available.
    pub fn legacy_bits(&self) -> u32 {
        self.legacy.0
    }

    /// osu!stable (ScoreV1) score multiplier of the mods.
    pub fn stable_score_multiplier(&self) -> f64 {
        let mut m = 1.0;
        if self.nf {
            m *= 0.5;
        }
        if self.ez {
            m *= 0.5;
        }
        if self.ht {
            m *= 0.3;
        }
        if self.hd {
            m *= 1.06;
        }
        if self.hr {
            m *= 1.06;
        }
        if self.dt {
            m *= 1.12;
        }
        if self.fl {
            m *= 1.12;
        }
        if self.so {
            m *= 0.9;
        }
        if self.rx || self.ap {
            m *= 0.0;
        }
        m
    }

    /// Settings of a lazer mod, if present.
    fn lazer_settings(&self, acronym: &str) -> Option<&Value> {
        self.lazer_json
            .as_ref()?
            .as_array()?
            .iter()
            .find(|m| m.get("acronym").and_then(Value::as_str) == Some(acronym))
            .map(|m| m.get("settings").unwrap_or(&Value::Null))
    }

    fn has(&self, acronym: &str) -> bool {
        self.acronyms.iter().any(|a| a == acronym)
    }

    fn setting(&self, acronym: &str, key: &str) -> Option<f64> {
        let s = self.lazer_settings(acronym)?;
        match s.get(key)? {
            Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => setting_f64(s, key),
        }
    }

    fn default_config(&self, acronym: &str) -> bool {
        self.lazer_settings(acronym)
            .and_then(Value::as_object)
            .is_none_or(|o| o.is_empty())
    }

    /// osu!lazer score multiplier of the mods: `OsuScoreMultiplierCalculatorV1`
    /// for scores older than 30000017, `…V2` otherwise.
    pub fn lazer_score_multiplier(&self, score_version: i32, base: BaseDifficulty) -> f64 {
        let mut m = 1.0;
        if score_version < 30000017 {
            let rate = |speed: f64| {
                let v = (speed * 10.0).trunc() / 10.0 - 1.0;
                if speed >= 1.0 { 1.0 + v / 5.0 } else { 0.6 + v }
            };
            for a in &self.acronyms {
                m *= match a.as_str() {
                    "EZ" | "NF" | "DA" | "WU" | "WD" | "MG" | "AS" => 0.5,
                    "HT" | "DC" | "DT" | "NC" => rate(self.clock_rate),
                    "HR" | "HD" if self.default_config(a) => 1.06,
                    "FL" | "BL" if self.default_config(a) => 1.12,
                    "TP" | "RX" | "AP" => 0.1,
                    "CL" => 0.96,
                    "SO" => 0.9,
                    "SY" => 0.8,
                    _ => 1.0,
                };
            }
            return m;
        }
        let half_time = |speed: f64| (speed * 20.0).trunc() / 20.0 * 1.4 - 0.5;
        let double_time = |speed: f64| {
            let v = (speed * 10.0).trunc() / 10.0;
            let penalty = if v != 1.5 && v != 1.0 { 0.01 } else { 0.0 };
            (v - 1.0) * 0.46 + 1.0 - penalty
        };
        let timing_info = ["BL", "WG", "GR", "DF", "RP", "DP"]
            .iter()
            .any(|a| self.has(a));
        for a in &self.acronyms {
            m *= match a.as_str() {
                "EZ" => {
                    let retries = self.setting("EZ", "retries").unwrap_or(2.0);
                    (0.8 - (0.1 * (retries - 2.0)).max(0.0)).max(0.4)
                }
                "NF" => 0.5,
                "HT" | "DC" => half_time(self.clock_rate),
                "HR" => 1.09,
                "DT" | "NC" => double_time(self.clock_rate),
                "HD" if self.has("BL") => 1.0,
                "HD" => {
                    let mut v = 1.04;
                    if self
                        .setting("HD", "only_fade_approach_circles")
                        .unwrap_or(0.0)
                        != 0.0
                    {
                        v -= 0.02;
                    }
                    if timing_info {
                        v -= 0.02;
                    }
                    v
                }
                "TC" if self.has("BL") => 1.0,
                "TC" => 1.02,
                "FL" => {
                    let size = self.setting("FL", "size_multiplier").unwrap_or(1.0);
                    let mut v = (1.2 - 0.2 * (size - 1.0)).clamp(1.02, 1.2);
                    if self.setting("FL", "combo_based_size").unwrap_or(1.0) == 0.0 {
                        v = 1.0 + (v - 1.0) / 5.0;
                    }
                    if self.has("FR") {
                        1.0 + (v - 1.0) / 2.0
                    } else {
                        v
                    }
                }
                "BL" => 1.24,
                "TP" => 0.01,
                "DA" => {
                    let f = |sel: Option<f32>, base: f32| {
                        let d = (sel.unwrap_or(base) - base).abs() as f64;
                        (1.0 - d * 0.5).max(0.1)
                    };
                    (f(self.da.cs, base.cs)
                        * f(self.da.hp, base.hp)
                        * f(self.da.od, base.od)
                        * f(self.da.ar, base.ar))
                    .max(0.1)
                }
                "CL" => {
                    if self.setting("CL", "classic_note_lock").unwrap_or(1.0) != 0.0 {
                        0.985
                    } else {
                        0.96
                    }
                }
                "RD" | "AD" => 0.7,
                "RX" | "AP" | "AS" => 0.1,
                "SO" => 0.95,
                "SY" => 0.99,
                _ => 1.0,
            };
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lazer(mods: &[(&str, Value)]) -> ModSet {
        let mut m = ModSet {
            lazer: true,
            clock_rate: 1.0,
            ..ModSet::default()
        };
        let mut json = Vec::new();
        for (a, s) in mods {
            m.acronyms.push(a.to_string());
            json.push(serde_json::json!({ "acronym": a, "settings": s }));
            match *a {
                "DT" | "NC" => m.clock_rate = setting_f64(s, "speed_change").unwrap_or(1.5),
                "HT" | "DC" => m.clock_rate = setting_f64(s, "speed_change").unwrap_or(0.75),
                _ => {}
            }
        }
        m.lazer_json = Some(Value::Array(json));
        m
    }

    const BASE: BaseDifficulty = BaseDifficulty {
        cs: 4.0,
        ar: 9.0,
        od: 8.0,
        hp: 5.0,
    };

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn lazer_multipliers_v2() {
        let empty = || Value::Object(Default::default());
        let v = 30000019;
        assert!(close(lazer(&[]).lazer_score_multiplier(v, BASE), 1.0));
        assert!(close(
            lazer(&[("DT", empty())]).lazer_score_multiplier(v, BASE),
            1.23
        ));
        assert!(close(
            lazer(&[("HT", empty())]).lazer_score_multiplier(v, BASE),
            0.55
        ));
        assert!(close(
            lazer(&[("HD", empty()), ("HR", empty())]).lazer_score_multiplier(v, BASE),
            1.04 * 1.09
        ));
        // Custom rate: floored to 0.1, 0.01 penalty.
        let dt = lazer(&[("DT", serde_json::json!({ "speed_change": 1.35 }))]);
        assert!(close(dt.clock_rate, 1.35));
        assert!(close(
            dt.lazer_score_multiplier(v, BASE),
            1.0 + 0.3 * 0.46 - 0.01
        ));
        assert!(close(
            lazer(&[("CL", empty())]).lazer_score_multiplier(v, BASE),
            0.985
        ));
    }

    #[test]
    fn lazer_multipliers_v1() {
        let empty = || Value::Object(Default::default());
        let v = 30000016;
        assert!(close(
            lazer(&[("DT", empty())]).lazer_score_multiplier(v, BASE),
            1.1
        ));
        assert!(close(
            lazer(&[("HR", empty())]).lazer_score_multiplier(v, BASE),
            1.06
        ));
        assert!(close(
            lazer(&[("HT", empty())]).lazer_score_multiplier(v, BASE),
            0.3
        ));
    }

    #[test]
    fn stable_multiplier_and_ruleset() {
        let m = ModSet {
            hd: true,
            hr: true,
            dt: true,
            ..ModSet::default()
        };
        assert!(close(m.stable_score_multiplier(), 1.06 * 1.06 * 1.12));
        assert_eq!(m.ruleset(), Ruleset::Stable);
        assert_eq!(lazer(&[]).ruleset(), Ruleset::Lazer);
        let mut cl = lazer(&[]);
        cl.classic = true;
        assert_eq!(cl.ruleset(), Ruleset::Stable);
        assert_eq!(m.flips(), (false, true));
    }
}
