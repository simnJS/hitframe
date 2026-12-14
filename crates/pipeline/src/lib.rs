//! End-to-end render of a replay to a video file, shared by the CLI and the
//! web server.
//!
//! # Contract
//! The public API in this file is used by `osu-render-cli` and
//! `osu-replay-server`, developed in parallel: add freely, avoid renaming or
//! removing.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

pub use osr;
pub use osu_encode::{Codec, Quality};
pub use osu_renderer::{HudSettings, RenderSettings};
pub use osu_sim::{BeatmapInfo, Grade, Stats};

/// Everything about how the video looks and sounds. Serializable: the web
/// server takes it as JSON from the upload form.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderOptions {
    /// Resolution, fps, dim, cursor, HUD elements.
    pub render: RenderSettings,
    pub codec: Codec,
    pub quality: Quality,
    /// Use the GPU encoder when available.
    pub hardware_encoding: bool,
    /// 0.0..=1.0
    pub music_volume: f32,
    /// 0.0..=1.0
    pub hitsound_volume: f32,
    /// Start shortly before the first object instead of at the song's start.
    pub skip_intro: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            render: RenderSettings::default(),
            codec: Codec::H264,
            quality: Quality::Standard,
            hardware_encoding: true,
            music_volume: 0.6,
            hitsound_volume: 0.6,
            skip_intro: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderJob {
    /// The `.osr` file.
    pub replay: PathBuf,
    /// The beatmap: a `.osz` archive, or a folder holding the .osu files,
    /// audio and background. The .osu whose MD5 matches the replay is used.
    pub beatmap: PathBuf,
    /// A `.osk` archive or skin folder; `None` = built-in default skin.
    pub skin: Option<PathBuf>,
    /// Output video file (.mp4).
    pub output: PathBuf,
    /// Also write a JPEG thumbnail of the play here.
    pub thumbnail: Option<PathBuf>,
    /// Progressive playback: when set, also publish the video as a live HLS
    /// stream in this folder while it renders (`stream.m3u8`, an EVENT
    /// playlist of fMP4 segments of ~1-2 s, each starting on a keyframe,
    /// listed in timeline order as soon as they are complete, audio included,
    /// `#EXT-X-ENDLIST` once done), so viewers can watch before the MP4 is
    /// finished. The final `output` MP4 is still written.
    #[serde(default)]
    pub stream_dir: Option<PathBuf>,
    /// Scratch folder for extracted archives and the audio track.
    pub work_dir: PathBuf,
    pub options: RenderOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Preparing,
    Simulating,
    Audio,
    Rendering,
    Finalizing,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub stage: Stage,
    /// Overall progress, 0.0..=1.0.
    pub fraction: f32,
    pub frames_done: u64,
    pub frames_total: u64,
    /// Current render speed in frames per second.
    pub render_fps: f32,
}

/// What the play was, for share pages.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaySummary {
    pub player_name: String,
    pub mods: Vec<String>,
    pub beatmap: BeatmapInfo,
    pub stats: Stats,
    pub pp: f64,
    pub grade: Grade,
    /// Header values of the replay file (what the game recorded).
    pub replay_score: i64,
    pub replay_max_combo: u32,
    pub played_at_unix: i64,
    pub online_score_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderSummary {
    pub play: PlaySummary,
    pub video_duration_s: f64,
    pub frames: u64,
    pub elapsed_s: f64,
    pub encoder: String,
    pub output_bytes: u64,
}

/// Render `job`. Calls `on_progress` regularly; stops early with an error
/// when `cancel` becomes true.
pub fn render(
    job: &RenderJob,
    on_progress: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> anyhow::Result<RenderSummary> {
    let _ = (job, on_progress, cancel);
    anyhow::bail!("osu-pipeline: render not implemented yet")
}

/// Find, in a `.osz` archive or a folder, the `.osu` file whose MD5 is
/// `beatmap_md5`; archives are extracted under `work_dir`. Returns the folder
/// and the .osu path.
pub fn locate_beatmap(
    beatmap: &Path,
    beatmap_md5: &str,
    work_dir: &Path,
) -> anyhow::Result<(PathBuf, PathBuf)> {
    let _ = (beatmap, beatmap_md5, work_dir);
    anyhow::bail!("osu-pipeline: locate_beatmap not implemented yet")
}
