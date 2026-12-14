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
//! With motion blur, each output frame is several sub-frames, rendered at
//! evenly spaced times over the frame interval and added into a float
//! accumulation target that the packing pass reads.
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
    /// Unstable rate (UR) next to the hit error meter.
    pub unstable_rate: bool,
    /// Difficulty strain graph behind the progress bar.
    pub strain_graph: bool,
    /// Aim error meter (where hits landed relative to circle centres).
    pub aim_error_meter: bool,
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
            unstable_rate: true,
            strain_graph: false,
            aim_error_meter: false,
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

    // ----- Customisation (all free). Defaults keep the classic osu!stable look.
    // Out-of-range values are clamped by the renderer.
    /// Background dim during breaks when `undim_in_breaks` (0.0..=1.0).
    pub break_dim: f32,
    /// Background blur, 0.0 (sharp) ..= 1.0 (very blurred).
    pub background_blur: f32,
    /// Background drifts slightly with the cursor.
    pub background_parallax: bool,
    /// Brief playfield/background flash on each beat of kiai sections.
    pub kiai_flash: bool,
    /// Cursor trail length multiplier (0.25..=4.0).
    pub cursor_trail_length: f32,
    /// Additive glow on the cursor trail.
    pub cursor_trail_glow: bool,
    /// Cursor and trail cycle through hues.
    pub cursor_rainbow: bool,
    /// Expanding ripple at the cursor on every click.
    pub cursor_ripples: bool,
    /// Scale the cursor with circle size (CS), like lazer's option.
    pub cursor_scale_to_cs: bool,
    /// Use the skin's cursor; false = the built-in skin's cursor.
    pub skin_cursor: bool,
    /// Slider bodies grow from the head as they appear.
    pub slider_snaking_in: bool,
    /// Slider bodies shrink behind the ball as it travels.
    pub slider_snaking_out: bool,
    pub approach_circles: bool,
    /// Numbers on hit circles.
    pub combo_numbers: bool,
    /// Glow under objects when hit (skin `lighting` element).
    pub hit_lighting: bool,
    /// Objects cycle through hues instead of combo colours.
    pub objects_rainbow: bool,
    /// Objects pulse on the beat during kiai sections.
    pub objects_flash_to_beat: bool,
    /// Mark slider breaks (combo lost on a slider tick/tail) with a small icon.
    pub show_slider_breaks: bool,
    /// Custom combo colours overriding skin and beatmap when non-empty.
    pub combo_colors: Vec<[u8; 3]>,
    /// Playfield size multiplier (0.5..=1.2; 1.0 = osu!stable).
    pub playfield_scale: f32,
    /// Draw the playfield's 512x384 border.
    pub playfield_borders: bool,
    /// HUD size multiplier (0.5..=2.0).
    pub hud_scale: f32,
    /// Motion blur: sub-frames rendered and averaged per output frame
    /// (1 = off, up to 16).
    pub motion_blur: u32,
    /// Seconds of results screen (grade, stats, hit error / pp summary)
    /// appended after the play; 0 = none. The pipeline extends the video.
    pub results_screen_s: f32,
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
            break_dim: 0.5,
            background_blur: 0.0,
            background_parallax: false,
            kiai_flash: false,
            cursor_trail_length: 1.0,
            cursor_trail_glow: false,
            cursor_rainbow: false,
            cursor_ripples: false,
            cursor_scale_to_cs: false,
            skin_cursor: true,
            slider_snaking_in: true,
            slider_snaking_out: false,
            approach_circles: true,
            combo_numbers: true,
            hit_lighting: false,
            objects_rainbow: false,
            objects_flash_to_beat: false,
            show_slider_breaks: false,
            combo_colors: Vec::new(),
            playfield_scale: 1.0,
            playfield_borders: false,
            hud_scale: 1.0,
            motion_blur: 1,
            results_screen_s: 0.0,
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

/// Clamp `x` into `lo..=hi`; non-finite values take `default`.
fn clamp_or(x: f32, lo: f32, hi: f32, default: f32) -> f32 {
    if x.is_finite() {
        x.clamp(lo, hi)
    } else {
        default
    }
}

impl RenderSettings {
    /// Longest results screen the renderer draws (seconds).
    pub const MAX_RESULTS_SCREEN_S: f32 = 60.0;
    /// Most motion blur sub-frames per output frame.
    pub const MAX_MOTION_BLUR: u32 = 16;

    /// A copy with every value brought into its documented range; non-finite
    /// numbers take their default. The renderer only ever uses this.
    pub fn clamped(&self) -> RenderSettings {
        let d = RenderSettings::default();
        RenderSettings {
            fps: self.fps.max(1),
            background_dim: clamp_or(self.background_dim, 0.0, 1.0, d.background_dim),
            cursor_size: clamp_or(self.cursor_size, 0.05, 10.0, d.cursor_size),
            break_dim: clamp_or(self.break_dim, 0.0, 1.0, d.break_dim),
            background_blur: clamp_or(self.background_blur, 0.0, 1.0, d.background_blur),
            cursor_trail_length: clamp_or(
                self.cursor_trail_length,
                0.25,
                4.0,
                d.cursor_trail_length,
            ),
            playfield_scale: clamp_or(self.playfield_scale, 0.5, 1.2, d.playfield_scale),
            hud_scale: clamp_or(self.hud_scale, 0.5, 2.0, d.hud_scale),
            motion_blur: self.motion_blur.clamp(1, Self::MAX_MOTION_BLUR),
            results_screen_s: clamp_or(
                self.results_screen_s,
                0.0,
                Self::MAX_RESULTS_SCREEN_S,
                d.results_screen_s,
            ),
            ..self.clone()
        }
    }
}

/// Headless renderer of one play.
pub struct Renderer {
    gpu: gpu::Gpu,
    scene: scene::Scene,
    /// One draw list per motion blur sub-frame.
    frames: Vec<frame::FrameBuilder>,
    /// Map time between two motion blur sub-frames.
    subframe_ms: f64,
}

impl Renderer {
    /// Set up the GPU (any adapter wgpu finds, software included) and upload
    /// the skin's textures and the background. Out-of-range settings are
    /// clamped ([`RenderSettings::clamped`]).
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
        let settings = settings.clamped();
        let layout = Layout::scaled(
            settings.width,
            settings.height,
            settings.playfield_scale,
            settings.hud_scale,
        );
        let mut atlas = atlas::AtlasBuilder::new();
        let extra = scene::Scene::extra_chars(&sim, &settings);
        let assets = assets::Assets::load(
            &skin,
            &mut atlas,
            layout.hud_scale,
            &extra,
            !settings.skin_cursor,
        );
        let background = background.filter(|b| b.width() > 0 && b.height() > 0);
        let background_size = background
            .as_ref()
            .map(|b| glam::Vec2::new(b.width() as f32, b.height() as f32));
        // Parallax moves a slightly enlarged background: keep the pixels it needs.
        let cover = if settings.background_parallax {
            1.0 + 2.0 * scene::PARALLAX
        } else {
            1.0
        };
        let background = background.map(|b| {
            prepare_background(
                b,
                (settings.width as f32 * cover) as u32,
                (settings.height as f32 * cover) as u32,
                settings.background_blur,
            )
        });
        let samples = settings.motion_blur;
        let gpu = gpu::Gpu::new(
            settings.width,
            settings.height,
            settings.frame_format,
            samples,
            gpu::Textures {
                atlas_levels: atlas.into_mips(),
                background: background.as_ref(),
            },
        )?;
        let clock = if sim.difficulty.clock_rate > 0.0 {
            sim.difficulty.clock_rate
        } else {
            1.0
        };
        let subframe_ms = 1000.0 / settings.fps as f64 * clock / samples as f64;
        let scene = scene::Scene::new(sim, settings, layout, assets, background_size);
        Ok(Renderer {
            gpu,
            scene,
            frames: (0..samples)
                .map(|_| frame::FrameBuilder::default())
                .collect(),
            subframe_ms,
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

    /// Map-time range of the results screen, `None` when
    /// `results_screen_s` is 0. It starts one second (video time) after the
    /// play ends (last object, last judgment) and lasts `results_screen_s`
    /// seconds of video (`results_screen_s * 1000 * clock_rate` ms of map
    /// time). Frames at map times inside it show the results; to include
    /// it, a video must run until its end.
    pub fn results_screen(&self) -> Option<std::ops::Range<f64>> {
        self.scene.results_screen()
    }

    /// Start of [`Renderer::results_screen`] (map time, ms).
    pub fn results_screen_start(&self) -> Option<f64> {
        self.results_screen().map(|r| r.start)
    }

    /// Fill the sub-frame draw lists for an output frame at `t`: with motion
    /// blur, sub-frames are evenly spaced over the frame interval ending at
    /// `t`.
    fn build(&mut self, t: f64) {
        let n = self.frames.len();
        for (k, fb) in self.frames.iter_mut().enumerate() {
            let sub = t - (n - 1 - k) as f64 * self.subframe_ms;
            self.scene.build(sub, fb);
        }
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
                self.build(t);
                self.gpu.submit(&self.frames, sink)?;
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
        self.build(map_time);
        self.gpu.render_image(&self.frames)
    }
}

/// Downscale the background to what covering the frame needs, premultiplied,
/// blurred once (`blur`, 0..=1) when asked.
fn prepare_background(img: RgbaImage, width: u32, height: u32, blur: f32) -> RgbaImage {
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
    if blur > 0.0 {
        img = blur_background(img, width, height, blur);
    }
    img
}

/// Gaussian-like blur of the background: standard deviation up to 2.5 % of
/// the frame height. Wide blurs run on a downscaled copy (the GPU's linear
/// filtering upscales it smoothly), then three box blurs approximate the
/// Gaussian.
fn blur_background(img: RgbaImage, width: u32, height: u32, blur: f32) -> RgbaImage {
    let (iw, ih) = img.dimensions();
    // Frame px per image px when the image covers the frame.
    let k = (width as f32 / iw as f32).max(height as f32 / ih as f32);
    let sigma_frame = blur.clamp(0.0, 1.0) * 0.025 * height as f32;
    let mut sigma = sigma_frame / k;
    if sigma < 0.5 {
        return img;
    }
    const TARGET_SIGMA: f32 = 4.0;
    let mut img = img;
    if sigma > TARGET_SIGMA {
        let down = sigma / TARGET_SIGMA;
        let w = ((iw as f32 / down).round() as u32).max(4);
        let h = ((ih as f32 / down).round() as u32).max(4);
        img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
        sigma = TARGET_SIGMA;
    }
    // Three boxes of width w have a variance of 3 * (w^2 - 1) / 12.
    let w = (4.0 * sigma * sigma + 1.0).sqrt();
    let r = ((w - 1.0) / 2.0).round().max(1.0) as usize;
    for _ in 0..3 {
        box_blur(&mut img, r);
    }
    img
}

/// Separable box blur of radius `r` (window 2r + 1), edges clamped.
fn box_blur(img: &mut RgbaImage, r: usize) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut line: Vec<[u32; 4]> = Vec::with_capacity(w.max(h));
    let raw: &mut [u8] = img;
    let mut pass = |len: usize, count: usize, index: &dyn Fn(usize, usize) -> usize| {
        let win = (2 * r + 1) as u32;
        for c in 0..count {
            line.clear();
            line.extend((0..len).map(|i| {
                let o = index(c, i) * 4;
                [
                    raw[o] as u32,
                    raw[o + 1] as u32,
                    raw[o + 2] as u32,
                    raw[o + 3] as u32,
                ]
            }));
            let at = |i: isize| line[i.clamp(0, len as isize - 1) as usize];
            let mut sum = [0u32; 4];
            for i in -(r as isize)..=(r as isize) {
                let p = at(i);
                for k in 0..4 {
                    sum[k] += p[k];
                }
            }
            for i in 0..len {
                let o = index(c, i) * 4;
                for k in 0..4 {
                    raw[o + k] = ((sum[k] + win / 2) / win) as u8;
                }
                let add = at(i as isize + r as isize + 1);
                let sub = at(i as isize - r as isize);
                for k in 0..4 {
                    sum[k] = sum[k] + add[k] - sub[k];
                }
            }
        }
    };
    pass(w, h, &|row, x| row * w + x);
    pass(h, w, &|col, y| y * w + col);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_out_of_range_settings() {
        let s = RenderSettings {
            fps: 0,
            background_dim: 1.5,
            break_dim: -1.0,
            background_blur: f32::NAN,
            cursor_size: 0.0,
            cursor_trail_length: 10.0,
            playfield_scale: 0.1,
            hud_scale: 3.0,
            motion_blur: 0,
            results_screen_s: -4.0,
            ..Default::default()
        }
        .clamped();
        assert_eq!(s.fps, 1);
        assert_eq!(s.background_dim, 1.0);
        assert_eq!(s.break_dim, 0.0);
        assert_eq!(s.background_blur, 0.0);
        assert_eq!(s.cursor_size, 0.05);
        assert_eq!(s.cursor_trail_length, 4.0);
        assert_eq!(s.playfield_scale, 0.5);
        assert_eq!(s.hud_scale, 2.0);
        assert_eq!(s.motion_blur, 1);
        assert_eq!(s.results_screen_s, 0.0);

        let s = RenderSettings {
            cursor_trail_length: 0.0,
            playfield_scale: 5.0,
            hud_scale: 0.0,
            motion_blur: 100,
            results_screen_s: f32::INFINITY,
            ..Default::default()
        }
        .clamped();
        assert_eq!(s.cursor_trail_length, 0.25);
        assert_eq!(s.playfield_scale, 1.2);
        assert_eq!(s.hud_scale, 0.5);
        assert_eq!(s.motion_blur, 16);
        assert_eq!(s.results_screen_s, 0.0);
        assert_eq!(
            RenderSettings {
                results_screen_s: 90.0,
                ..Default::default()
            }
            .clamped()
            .results_screen_s,
            RenderSettings::MAX_RESULTS_SCREEN_S
        );
    }

    #[test]
    fn in_range_settings_are_kept() {
        let s = RenderSettings {
            background_dim: 0.3,
            break_dim: 0.1,
            background_blur: 0.5,
            cursor_trail_length: 2.0,
            playfield_scale: 0.8,
            hud_scale: 1.5,
            motion_blur: 8,
            results_screen_s: 5.0,
            combo_colors: vec![[1, 2, 3]],
            ..Default::default()
        };
        let c = s.clamped();
        assert_eq!(
            serde_json::to_string(&c).unwrap(),
            serde_json::to_string(&s).unwrap()
        );
    }

    #[test]
    fn box_blur_spreads_and_keeps_flat_areas() {
        let mut img = RgbaImage::from_pixel(9, 9, image::Rgba([100, 100, 100, 255]));
        box_blur(&mut img, 2);
        assert!(img.pixels().all(|p| p.0 == [100, 100, 100, 255]));
        let mut img = RgbaImage::from_pixel(9, 9, image::Rgba([0, 0, 0, 255]));
        img.put_pixel(4, 4, image::Rgba([250, 250, 250, 255]));
        box_blur(&mut img, 1);
        // 250 / 9 spread over the 3x3 neighbourhood.
        assert_eq!(img.get_pixel(3, 5).0[0], 28);
        assert_eq!(img.get_pixel(4, 4).0[0], 28);
        assert_eq!(img.get_pixel(1, 1).0[0], 0);
    }

    #[test]
    fn blurred_background_is_smaller_and_smooth() {
        let img = RgbaImage::from_fn(1920, 1080, |x, _| {
            if (x / 40) % 2 == 0 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([0, 0, 0, 255])
            }
        });
        let sharp = prepare_background(img.clone(), 1920, 1080, 0.0);
        assert_eq!(sharp.dimensions(), (1920, 1080));
        let soft = prepare_background(img, 1920, 1080, 1.0);
        assert!(soft.width() < 1920 && soft.width() > 100);
        // Stripes 40 px wide are washed out by a 27 px blur (away from the
        // edges, which keep their colour).
        let w = soft.width();
        let row: Vec<u8> = (w / 10..w - w / 10)
            .map(|x| soft.get_pixel(x, 10).0[0])
            .collect();
        let (lo, hi) = (*row.iter().min().unwrap(), *row.iter().max().unwrap());
        assert!(hi - lo < 30 && lo > 100, "{lo}..{hi}");
    }
}
