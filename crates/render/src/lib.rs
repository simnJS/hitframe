//! Headless GPU renderer: draws a [`Simulation`] with a [`Skin`] at any map
//! time and streams the frames to a sink (the video encoder).
//!
//! # Contract
//! [`RenderSettings`], [`FrameFormat`] and [`Renderer`]'s public methods are
//! used by `osu-pipeline` and (settings, through serde) by the web server,
//! developed in parallel: add freely, avoid renaming or removing.
//!
//! # How it draws
//! Everything is drawn on the GPU (wgpu, headless) into a 4x MSAA target:
//! skin elements and glyphs live in one mipmapped texture-array atlas, so a
//! frame is a handful of instanced draws; slider bodies use a depth prepass
//! and a write-once stencil so overlaps never blend twice. A compute pass
//! packs the frame into RGBA or YUV 4:2:0 (BT.709 limited), copied into a
//! ring of staging buffers mapped asynchronously while later frames render.
//! Layout follows osu!stable (see [`layout`]).

use std::sync::Arc;

use osu_sim::Simulation;
use osu_skin::{RgbaImage, Skin};
use serde::{Deserialize, Serialize};

mod assets;
mod atlas;
pub mod demo;
mod frame;
mod gpu;
pub mod layout;
mod scene;
mod text;

pub use gpu::GpuInfo;
pub use layout::Layout;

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
    /// Player name shown by `hud.play_info` (the pipeline sets it from the replay).
    pub player_name: Option<String>,
    /// Layout of the frames handed to the sink. `Yuv420p` (the default) needs
    /// an even width and height; odd sizes fall back to `Rgba`.
    pub frame_format: FrameFormat,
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
            player_name: None,
            frame_format: FrameFormat::Yuv420p,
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
    gpu: gpu::Gpu,
    scene: scene::Scene,
    frame: frame::FrameBuilder,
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
        if settings.width == 0 || settings.height == 0 {
            anyhow::bail!(
                "frame size must not be zero ({}x{})",
                settings.width,
                settings.height
            );
        }
        let layout = Layout::new(settings.width, settings.height);
        let mut atlas = atlas::AtlasBuilder::new();
        let extra = scene::Scene::extra_chars(&sim, &settings);
        let assets = assets::Assets::load(&skin, &mut atlas, layout.hud_scale, &extra);
        let background = background.filter(|b| b.width() > 0 && b.height() > 0);
        let background_size = background
            .as_ref()
            .map(|b| glam::Vec2::new(b.width() as f32, b.height() as f32));
        let background = background.map(|b| prepare_background(b, settings.width, settings.height));
        let gpu = gpu::Gpu::new(
            settings.width,
            settings.height,
            settings.frame_format,
            gpu::Textures {
                atlas_levels: atlas.into_mips(),
                background: background.as_ref(),
            },
        )?;
        let scene = scene::Scene::new(sim, settings, assets, background_size);
        Ok(Renderer {
            gpu,
            scene,
            frame: frame::FrameBuilder::default(),
        })
    }

    /// Layout of the frames passed to the sink.
    pub fn frame_format(&self) -> FrameFormat {
        self.gpu.format()
    }

    /// The GPU in use.
    pub fn gpu_info(&self) -> &GpuInfo {
        &self.gpu.info
    }

    /// Screen layout of the frames.
    pub fn layout(&self) -> &Layout {
        self.scene.layout()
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
        let result = (|| {
            for &t in map_times {
                self.scene.build(t, &mut self.frame);
                self.gpu.submit(&self.frame, sink)?;
            }
            self.gpu.flush(sink)
        })();
        if result.is_err() {
            self.gpu.abandon();
        }
        result
    }

    /// Render a single frame at `map_time` as an RGBA image (thumbnails, tests).
    pub fn render_image(&mut self, map_time: f64) -> anyhow::Result<RgbaImage> {
        self.scene.build(map_time, &mut self.frame);
        self.gpu.render_image(&self.frame)
    }
}

/// Downscale the background to what covering the frame needs, premultiplied.
fn prepare_background(img: RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (bw, bh) = img.dimensions();
    let k = (width as f32 / bw as f32).max(height as f32 / bh as f32);
    let mut img = if k < 1.0 {
        let w = ((bw as f32 * k).round() as u32).max(1);
        let h = ((bh as f32 * k).round() as u32).max(1);
        image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    for p in img.pixels_mut() {
        let a = p.0[3] as u32;
        if a < 255 {
            for v in p.0.iter_mut().take(3) {
                *v = ((*v as u32 * a + 127) / 255) as u8;
            }
        }
    }
    img
}
