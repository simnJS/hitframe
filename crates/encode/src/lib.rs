//! Video encoding and audio mixing.
//!
//! * [`VideoEncoder`] runs ffmpeg, takes raw frames on its stdin and writes the
//!   final MP4, muxing in an audio track when given one.
//! * [`mix_audio`] builds that audio track: the beatmap's music, sped up or
//!   slowed down for DT / HT (pitch kept) or NC (pitch raised), plus every
//!   hitsound of the play (beatmap custom samples first, then the skin's),
//!   aligned on the video's timeline.
//!
//! # Contract
//! The public API in this file is used by `osu-pipeline`, developed in
//! parallel: add freely, avoid renaming or removing.

use std::path::{Path, PathBuf};

use osu_sim::Simulation;
use osu_skin::Skin;
use serde::{Deserialize, Serialize};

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
    /// ffmpeg `-pix_fmt` of the raw input frames ("rgba", "yuv420p").
    pub input_pix_fmt: String,
    pub codec: Codec,
    pub quality: Quality,
    /// Use a GPU encoder (NVENC…) when ffmpeg has one that works, else software.
    pub hardware: bool,
    pub output: PathBuf,
}

/// An ffmpeg process encoding raw frames written to it.
pub struct VideoEncoder {
    _private: (),
}

impl VideoEncoder {
    /// Start ffmpeg. `audio`: a track (e.g. from [`mix_audio`]) to mux in,
    /// starting at video time 0.
    pub fn start(opts: &VideoOptions, audio: Option<&Path>) -> anyhow::Result<VideoEncoder> {
        let _ = (opts, audio);
        anyhow::bail!("osu-encode: VideoEncoder::start not implemented yet")
    }

    /// Write one raw frame (exactly one frame of `input_pix_fmt` at width x height).
    pub fn write_frame(&mut self, frame: &[u8]) -> anyhow::Result<()> {
        let _ = frame;
        anyhow::bail!("osu-encode: VideoEncoder::write_frame not implemented yet")
    }

    /// Close the input, wait for ffmpeg and check it succeeded.
    pub fn finish(self) -> anyhow::Result<()> {
        anyhow::bail!("osu-encode: VideoEncoder::finish not implemented yet")
    }

    /// Name of the ffmpeg encoder in use (e.g. "h264_nvenc", "libx264").
    pub fn encoder_name(&self) -> &str {
        ""
    }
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

/// Mix the play's audio track (music + hitsounds) on the video timeline.
/// Clock rate and pitch come from `sim.difficulty.clock_rate` and `sim.mods`
/// (NC raises the pitch, DT/HT keep it).
pub fn mix_audio(sim: &Simulation, skin: &Skin, opts: &AudioOptions) -> anyhow::Result<PathBuf> {
    let _ = (sim, skin, opts);
    anyhow::bail!("osu-encode: mix_audio not implemented yet")
}
