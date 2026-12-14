use serde::{Deserialize, Serialize};

/// Legacy (stable) mod bitflags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub struct Mods(pub u32);

impl Mods {
    pub const NONE: u32 = 0;
    pub const NO_FAIL: u32 = 1 << 0;
    pub const EASY: u32 = 1 << 1;
    pub const TOUCH_DEVICE: u32 = 1 << 2;
    pub const HIDDEN: u32 = 1 << 3;
    pub const HARD_ROCK: u32 = 1 << 4;
    pub const SUDDEN_DEATH: u32 = 1 << 5;
    pub const DOUBLE_TIME: u32 = 1 << 6;
    pub const RELAX: u32 = 1 << 7;
    pub const HALF_TIME: u32 = 1 << 8;
    /// Always set together with DOUBLE_TIME.
    pub const NIGHTCORE: u32 = 1 << 9;
    pub const FLASHLIGHT: u32 = 1 << 10;
    pub const AUTOPLAY: u32 = 1 << 11;
    pub const SPUN_OUT: u32 = 1 << 12;
    /// Autopilot.
    pub const RELAX2: u32 = 1 << 13;
    /// Always set together with SUDDEN_DEATH.
    pub const PERFECT: u32 = 1 << 14;
    pub const SCORE_V2: u32 = 1 << 29;
    pub const TARGET: u32 = 1 << 23;
    pub const MIRROR: u32 = 1 << 30;

    pub fn contains(self, flag: u32) -> bool {
        self.0 & flag == flag && flag != 0
    }

    pub fn hr(self) -> bool {
        self.contains(Self::HARD_ROCK)
    }
    pub fn ez(self) -> bool {
        self.contains(Self::EASY)
    }
    pub fn hd(self) -> bool {
        self.contains(Self::HIDDEN)
    }
    pub fn fl(self) -> bool {
        self.contains(Self::FLASHLIGHT)
    }
    pub fn dt(self) -> bool {
        self.contains(Self::DOUBLE_TIME) || self.contains(Self::NIGHTCORE)
    }
    pub fn nc(self) -> bool {
        self.contains(Self::NIGHTCORE)
    }
    pub fn ht(self) -> bool {
        self.contains(Self::HALF_TIME)
    }

    /// Clock rate implied by the legacy mods (1.5 DT/NC, 0.75 HT, else 1.0).
    /// Lazer replays may carry a custom rate in their lazer mod settings.
    pub fn clock_rate(self) -> f64 {
        if self.dt() {
            1.5
        } else if self.ht() {
            0.75
        } else {
            1.0
        }
    }

    /// Mod acronyms in the usual display order (NC replaces DT, PF replaces SD).
    pub fn acronyms(self) -> Vec<&'static str> {
        const TABLE: &[(u32, &str)] = &[
            (Mods::EASY, "EZ"),
            (Mods::NO_FAIL, "NF"),
            (Mods::HALF_TIME, "HT"),
            (Mods::HARD_ROCK, "HR"),
            (Mods::SUDDEN_DEATH, "SD"),
            (Mods::PERFECT, "PF"),
            (Mods::DOUBLE_TIME, "DT"),
            (Mods::NIGHTCORE, "NC"),
            (Mods::HIDDEN, "HD"),
            (Mods::FLASHLIGHT, "FL"),
            (Mods::RELAX, "RX"),
            (Mods::RELAX2, "AP"),
            (Mods::SPUN_OUT, "SO"),
            (Mods::AUTOPLAY, "AT"),
            (Mods::TOUCH_DEVICE, "TD"),
            (Mods::SCORE_V2, "V2"),
            (Mods::MIRROR, "MR"),
        ];
        let mut out: Vec<&'static str> = TABLE
            .iter()
            .filter(|(f, _)| self.contains(*f))
            .map(|(_, a)| *a)
            .collect();
        if self.nc() {
            out.retain(|a| *a != "DT");
        }
        if self.contains(Self::PERFECT) {
            out.retain(|a| *a != "SD");
        }
        out
    }
}

impl std::fmt::Display for Mods {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let a = self.acronyms();
        if a.is_empty() {
            f.write_str("NM")
        } else {
            f.write_str(&a.concat())
        }
    }
}
