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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioOptions {
    /// The beatmap's music file, if any.
    pub music: Option<PathBuf>,
    /// Beatmap folder, for custom hitsound samples.
    pub beatmap_dir: Option<PathBuf>,
    /// 0.0..=1.0
    pub music_volume: f32,
    /// 0.0..=1.0
    pub hitsound_volume: f32,
    /// Map time (ms) shown at video time 0. May be negative (lead-in).
    pub start_map_time: f64,
    /// Length of the video in seconds.
    pub duration: f64,
    /// Where to write the mixed track (a format ffmpeg reads: .wav, .flac…).
    pub output: PathBuf,
}
