//! Video encoding and audio mixing.
//!
//! * [`VideoEncoder`] runs ffmpeg, takes raw frames on its stdin and writes the
//!   final MP4, muxing in an audio track when given one.
//! * [`ChunkedEncoder`] writes one H.264 MP4 from independently rendered frame
//!   ranges and muxes the audio once, after encoding.
//! * [`mix_audio`] builds that audio track: the beatmap's music, sped up or
//!   slowed down for DT / HT (pitch kept) or NC (pitch raised), plus every
//!   hitsound of the play (beatmap custom samples first, then the skin's),
//!   aligned on the video's timeline.
//!
//! # Contract
//! The public API in this file is used by `osu-pipeline`, developed in
//! parallel: add freely, avoid renaming or removing.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

mod audio;
mod chunked;
mod ffmpeg;
mod frame_pipe;
mod hls;
mod video;

pub use audio::mix_audio;
pub use chunked::{ChunkSink, ChunkedEncoder};
pub use video::VideoEncoder;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    /// H.264, the most compatible (browsers, Discord embeds).
    #[default]
    H264,
    Hevc,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    /// Small files, fast.
    Low,
    #[default]
    Standard,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoOptions {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Raw input format: "rgba" or planar "yuv420p" (limited-range BT.709).
    pub input_pix_fmt: String,
    pub codec: Codec,
    pub quality: Quality,
    /// Use a GPU encoder (NVENC…) when ffmpeg has one that works, else software.
    pub hardware: bool,
    pub output: PathBuf,
    /// Also publish an EVENT HLS playlist and fMP4 media in this render's directory.
    #[serde(default)]
    pub stream_dir: Option<PathBuf>,
}

/// Audio customisation shared by the mixer and the render API.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// Final gain applied to music and effects, 0.0..=1.0.
    pub master_volume: f32,
    /// Allow beatmap files to override skin hitsounds.
    pub use_beatmap_hitsounds: bool,
    pub combo_break_sound: bool,
    pub slider_slide_sounds: bool,
    pub spinner_sounds: bool,
    pub nightcore_beats: bool,
    /// Applies to DT/HT. NC/DC always shift pitch.
    pub keep_pitch_on_rate_change: bool,
    /// Delay in video milliseconds (negative values advance the audio).
    pub audio_offset_ms: i32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            use_beatmap_hitsounds: true,
            combo_break_sound: true,
            slider_slide_sounds: false,
            spinner_sounds: true,
            nightcore_beats: true,
            keep_pitch_on_rate_change: true,
            audio_offset_ms: 0,
        }
    }
}

impl AudioSettings {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (0.0..=1.0).contains(&self.master_volume),
            "the master volume must be between 0 and 1 (got {})",
            self.master_volume
        );
        anyhow::ensure!(
            (-200..=200).contains(&self.audio_offset_ms),
            "the audio offset must be between -200 and 200 ms (got {})",
            self.audio_offset_ms
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioOptions {
    /// The beatmap's music file, if any.
    pub music: Option<PathBuf>,
    /// Beatmap folder, for custom hitsound samples.
    pub beatmap_dir: Option<PathBuf>,
    /// 0.0..=1.0
    pub music_volume: f32,
    /// 0.0..=1.0
    pub hitsound_volume: f32,
    #[serde(default)]
    pub settings: AudioSettings,
    /// Map time (ms) shown at video time 0. May be negative (lead-in).
    pub start_map_time: f64,
    /// Length of the video in seconds.
    pub duration: f64,
    /// Video seconds at which to start fading just the music to silence.
    #[serde(default)]
    pub music_fade_start: Option<f64>,
    /// Where to write the mixed track (a format ffmpeg reads: .wav, .flac…).
    pub output: PathBuf,
}
