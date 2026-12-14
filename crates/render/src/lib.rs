//! Headless GPU renderer: draws a [`Simulation`] with a [`Skin`] at any map
//! time and streams the frames to a sink (the video encoder).
//!
//! # Contract
//! [`RenderSettings`], [`FrameFormat`] and [`Renderer`]'s public methods are
//! used by `osu-pipeline` and (settings, through serde) by the web server,
//! developed in parallel: add freely, avoid renaming or removing.

use std::sync::Arc;

use osu_sim::Simulation;
use osu_skin::{RgbaImage, Skin};
use serde::{Deserialize, Serialize};

/// What the HUD shows. Every element is free and on by default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HudSettings {
    pub score: bool,
    pub combo: bool,
    pub accuracy: bool,
    pub hp_bar: bool,
    pub progress: bool,
    pub key_overlay: bool,
    pub hit_error_meter: bool,
    pub pp_counter: bool,
    pub judgment_counter: bool,
    pub mods: bool,
    /// Player name, map title / difficulty.
    pub play_info: bool,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            score: true,
            combo: true,
            accuracy: true,
            hp_bar: true,
            progress: true,
            key_overlay: true,
            hit_error_meter: true,
            pp_counter: true,
            judgment_counter: true,
            mods: true,
            play_info: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Background dim, 0.0 (none) ..= 1.0 (black).
    pub background_dim: f32,
    /// Lift the dim during breaks, like the game.
    pub undim_in_breaks: bool,
    /// Cursor size multiplier.
    pub cursor_size: f32,
    pub cursor_trail: bool,
    /// Use the beatmap's combo colours over the skin's.
    pub beatmap_colors: bool,
    pub hit_judgments: bool,
    /// Hide 300 bursts (show only 100/50/miss), as many players do.
    pub hide_300s: bool,
    pub follow_points: bool,
    pub hud: HudSettings,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            background_dim: 0.8,
            undim_in_breaks: true,
            cursor_size: 1.0,
            cursor_trail: true,
            beatmap_colors: true,
            hit_judgments: true,
            hide_300s: false,
            follow_points: true,
            hud: HudSettings::default(),
        }
    }
}

/// Pixel layout of the frames handed to the sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameFormat {
    /// 4 bytes per pixel, rows top to bottom, no padding. ffmpeg `rgba`.
    Rgba,
    /// Planar YUV 4:2:0, BT.709 limited range: Y plane then U then V, no
    /// padding (width and height even). ffmpeg `yuv420p`.
    Yuv420p,
}

impl FrameFormat {
    /// The ffmpeg `-pix_fmt` name of this layout.
    pub fn ffmpeg_pix_fmt(self) -> &'static str {
        match self {
            FrameFormat::Rgba => "rgba",
            FrameFormat::Yuv420p => "yuv420p",
        }
    }

    pub fn frame_bytes(self, width: u32, height: u32) -> usize {
        let px = width as usize * height as usize;
        match self {
            FrameFormat::Rgba => px * 4,
            FrameFormat::Yuv420p => px + px / 2,
        }
    }
}

/// Headless renderer of one play.
pub struct Renderer {
    _private: (),
}

impl Renderer {
    /// Set up the GPU (any adapter wgpu finds, software included) and upload
    /// the skin's textures and the background.
    pub fn new(
        sim: Arc<Simulation>,
        skin: Arc<Skin>,
        background: Option<RgbaImage>,
        settings: RenderSettings,
    ) -> anyhow::Result<Renderer> {
        let _ = (sim, skin, background, settings);
        anyhow::bail!("osu-renderer: Renderer::new not implemented yet")
    }

    /// Layout of the frames passed to the sink.
    pub fn frame_format(&self) -> FrameFormat {
        FrameFormat::Rgba
    }

    /// Render one frame per entry of `map_times` (map time, ms), in order, and
    /// hand each to `sink` in that order. The renderer may pipeline GPU work
    /// and readback internally; the slice passed to `sink` is only valid
    /// during the call.
    pub fn render(
        &mut self,
        map_times: &[f64],
        sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let _ = (map_times, sink);
        anyhow::bail!("osu-renderer: Renderer::render not implemented yet")
    }

    /// Render a single frame at `map_time` as an RGBA image (thumbnails, tests).
    pub fn render_image(&mut self, map_time: f64) -> anyhow::Result<RgbaImage> {
        let _ = map_time;
        anyhow::bail!("osu-renderer: Renderer::render_image not implemented yet")
    }
}
