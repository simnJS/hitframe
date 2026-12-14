//! Parser for osu! replay files (`.osr`), as written by osu!stable and by
//! osu!lazer's legacy export (version >= 30000000, with a trailing LZMA JSON
//! block carrying lazer-only data such as lazer mods and statistics).
//!
//! Format reference: <https://osu.ppy.sh/wiki/en/Client/File_formats/osr_(file_format)>

use std::collections::BTreeMap;
use std::io::{BufReader, Cursor};

use serde::{Deserialize, Serialize};

mod mods;
pub use mods::Mods;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unexpected end of replay data at byte {0}")]
    Eof(usize),
    #[error("invalid string marker {0:#x} at byte {1}")]
    BadString(u8, usize),
    #[error("invalid utf-8 string at byte {0}")]
    Utf8(usize),
    #[error("lzma decompression failed: {0}")]
    Lzma(String),
    #[error("invalid replay frame {0:?}")]
    BadFrame(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Game mode of a replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameMode {
    Osu,
    Taiko,
    Catch,
    Mania,
}

impl GameMode {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => GameMode::Taiko,
            2 => GameMode::Catch,
            3 => GameMode::Mania,
            _ => GameMode::Osu,
        }
    }
}

/// Key state of a replay frame (osu!standard).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Keys(pub u32);

impl Keys {
    pub const M1: u32 = 1;
    pub const M2: u32 = 2;
    pub const K1: u32 = 4;
    pub const K2: u32 = 8;
    pub const SMOKE: u32 = 16;

    /// Left button pressed (mouse 1 or key 1; K1 always sets M1 too).
    pub fn left(self) -> bool {
        self.0 & (Self::M1 | Self::K1) != 0
    }
    /// Right button pressed (mouse 2 or key 2; K2 always sets M2 too).
    pub fn right(self) -> bool {
        self.0 & (Self::M2 | Self::K2) != 0
    }
    pub fn k1(self) -> bool {
        self.0 & Self::K1 != 0
    }
    pub fn k2(self) -> bool {
        self.0 & Self::K2 != 0
    }
    /// M1 without K1 (a mouse click, not a keyboard key).
    pub fn m1_only(self) -> bool {
        self.0 & Self::M1 != 0 && self.0 & Self::K1 == 0
    }
    /// M2 without K2.
    pub fn m2_only(self) -> bool {
        self.0 & Self::M2 != 0 && self.0 & Self::K2 == 0
    }
    pub fn any(self) -> bool {
        self.left() || self.right()
    }
    pub fn smoke(self) -> bool {
        self.0 & Self::SMOKE != 0
    }
}

/// One replay frame, with its time made absolute.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReplayFrame {
    /// Absolute time in ms (map time, at the map's own speed, i.e. before any
    /// DT/HT rate is applied: same clock as hit object times).
    pub time: f64,
    /// Cursor position in osu! pixels (playfield 512x384, not flipped for HR).
    pub x: f32,
    pub y: f32,
    pub keys: Keys,
}

/// A point of the life bar graph stored in the replay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LifePoint {
    pub time: f64,
    /// 0.0..=1.0
    pub hp: f32,
}

/// A lazer mod as stored in the lazer data block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LazerMod {
    pub acronym: String,
    #[serde(default)]
    pub settings: serde_json::Value,
}

/// Data appended by osu!lazer to exported replays (`LegacyReplaySoloScoreInfo`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LazerInfo {
    #[serde(default)]
    pub online_id: Option<i64>,
    #[serde(default)]
    pub mods: Vec<LazerMod>,
    /// e.g. great, ok, meh, miss, large_tick_hit, large_tick_miss,
    /// slider_tail_hit, small_tick_hit…
    #[serde(default)]
    pub statistics: BTreeMap<String, u32>,
    #[serde(default)]
    pub maximum_statistics: BTreeMap<String, u32>,
    #[serde(default)]
    pub client_version: Option<String>,
    #[serde(default)]
    pub rank: Option<String>,
    #[serde(default)]
    pub user_id: Option<i64>,
    #[serde(default)]
    pub total_score_without_mods: Option<i64>,
}

impl LazerInfo {
    pub fn has_mod(&self, acronym: &str) -> bool {
        self.mods.iter().any(|m| m.acronym.eq_ignore_ascii_case(acronym))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replay {
    pub mode: GameMode,
    /// Game version, e.g. 20151228 for stable; >= 30000000 for lazer exports.
    pub version: i32,
    pub beatmap_md5: String,
    pub player_name: String,
    pub replay_md5: String,
    pub n300: u16,
    pub n100: u16,
    pub n50: u16,
    pub ngeki: u16,
    pub nkatu: u16,
    pub nmiss: u16,
    pub score: i32,
    pub max_combo: u16,
    pub perfect: bool,
    pub mods: Mods,
    pub life_bar: Vec<LifePoint>,
    /// Windows ticks (100 ns since 0001-01-01 UTC).
    pub timestamp_ticks: i64,
    /// Frames in file order with absolute times. The RNG seed frame
    /// (`-12345|0|0|seed`) is removed and stored in `rng_seed`.
    pub frames: Vec<ReplayFrame>,
    pub rng_seed: Option<i32>,
    pub online_score_id: i64,
    /// Target practice accuracy, when the TP mod is set.
    pub target_practice_accuracy: Option<f64>,
    /// Lazer-only data, present in replays exported by osu!lazer.
    pub lazer: Option<LazerInfo>,
}

impl Replay {
    /// True for replays recorded by osu!lazer.
    pub fn is_lazer(&self) -> bool {
        self.version >= 30_000_000 || self.lazer.is_some()
    }

    /// Unix timestamp in seconds.
    pub fn unix_timestamp(&self) -> i64 {
        (self.timestamp_ticks - 621_355_968_000_000_000) / 10_000_000
    }

    /// Accuracy (0..=1) from the header counts, osu!standard formula.
    pub fn accuracy(&self) -> f64 {
        let total = self.n300 as f64 + self.n100 as f64 + self.n50 as f64 + self.nmiss as f64;
        if total == 0.0 {
            return 1.0;
        }
        (300.0 * self.n300 as f64 + 100.0 * self.n100 as f64 + 50.0 * self.n50 as f64)
            / (300.0 * total)
    }
}

/// Parse a full `.osr` file.
pub fn parse(bytes: &[u8]) -> Result<Replay> {
    let mut r = Reader { b: bytes, pos: 0 };
    let mode = GameMode::from_u8(r.u8()?);
    let version = r.i32()?;
    let beatmap_md5 = r.string()?;
    let player_name = r.string()?;
    let replay_md5 = r.string()?;
    let n300 = r.u16()?;
    let n100 = r.u16()?;
    let n50 = r.u16()?;
    let ngeki = r.u16()?;
    let nkatu = r.u16()?;
    let nmiss = r.u16()?;
    let score = r.i32()?;
    let max_combo = r.u16()?;
    let perfect = r.u8()? != 0;
    let mods = Mods(r.i32()? as u32);
    let life_bar = parse_life_bar(&r.string()?);
    let timestamp_ticks = r.i64()?;
    let data_len = r.i32()?.max(0) as usize;
    let data = r.bytes(data_len)?;
    let (frames, rng_seed) = if data.is_empty() {
        (Vec::new(), None)
    } else {
        parse_frames(&lzma(data)?)?
    };
    let online_score_id = if version >= 20140721 {
        r.i64().unwrap_or(0)
    } else {
        r.i32().unwrap_or(0) as i64
    };
    let target_practice_accuracy = if mods.contains(Mods::TARGET) {
        r.f64().ok()
    } else {
        None
    };
    let mut lazer = None;
    if version >= 30_000_000
        && let Ok(len) = r.i32()
        && len > 0
        && let Ok(block) = r.bytes(len as usize)
        && let Ok(json) = lzma(block)
    {
        lazer = serde_json::from_slice::<LazerInfo>(&json).ok();
    }
    Ok(Replay {
        mode,
        version,
        beatmap_md5,
        player_name,
        replay_md5,
        n300,
        n100,
        n50,
        ngeki,
        nkatu,
        nmiss,
        score,
        max_combo,
        perfect,
        mods,
        life_bar,
        timestamp_ticks,
        frames,
        rng_seed,
        online_score_id,
        target_practice_accuracy,
        lazer,
    })
}

fn lzma(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    lzma_rs::lzma_decompress(&mut BufReader::new(Cursor::new(data)), &mut out)
        .map_err(|e| Error::Lzma(e.to_string()))?;
    Ok(out)
}

fn parse_life_bar(s: &str) -> Vec<LifePoint> {
    s.split(',')
        .filter_map(|p| {
            let (t, hp) = p.split_once('|')?;
            Some(LifePoint {
                time: t.trim().parse().ok()?,
                hp: hp.trim().parse().ok()?,
            })
        })
        .collect()
}

fn parse_frames(data: &[u8]) -> Result<(Vec<ReplayFrame>, Option<i32>)> {
    let text = String::from_utf8_lossy(data);
    let mut frames = Vec::new();
    let mut seed = None;
    let mut time = 0f64;
    for raw in text.split(',') {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let mut it = raw.split('|');
        let (Some(w), Some(x), Some(y), Some(z)) = (it.next(), it.next(), it.next(), it.next())
        else {
            return Err(Error::BadFrame(raw.to_string()));
        };
        let w: f64 = w.parse().map_err(|_| Error::BadFrame(raw.to_string()))?;
        if w == -12345.0 {
            seed = z.parse::<f64>().ok().map(|v| v as i32);
            continue;
        }
        let x: f32 = x.parse().map_err(|_| Error::BadFrame(raw.to_string()))?;
        let y: f32 = y.parse().map_err(|_| Error::BadFrame(raw.to_string()))?;
        let keys: f64 = z.parse().map_err(|_| Error::BadFrame(raw.to_string()))?;
        time += w;
        frames.push(ReplayFrame {
            time,
            x,
            y,
            keys: Keys(keys as u32),
        });
    }
    Ok((frames, seed))
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(Error::Eof(self.pos))?;
        let s = self.b.get(self.pos..end).ok_or(Error::Eof(self.pos))?;
        self.pos = end;
        Ok(s)
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.bytes(N)?.try_into().unwrap())
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.arr::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.arr()?))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.arr()?))
    }
    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.arr()?))
    }
    fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.arr()?))
    }
    fn uleb(&mut self) -> Result<usize> {
        let mut result = 0usize;
        let mut shift = 0;
        loop {
            let byte = self.u8()?;
            result |= ((byte & 0x7f) as usize) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
            if shift > 63 {
                return Err(Error::BadString(byte, self.pos));
            }
        }
    }
    fn string(&mut self) -> Result<String> {
        match self.u8()? {
            0x00 => Ok(String::new()),
            0x0b => {
                let len = self.uleb()?;
                let start = self.pos;
                let s = self.bytes(len)?;
                String::from_utf8(s.to_vec()).map_err(|_| Error::Utf8(start))
            }
            other => Err(Error::BadString(other, self.pos - 1)),
        }
    }
}
