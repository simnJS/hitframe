//! GPU renderer of a simulated osu!standard play: draws a [`Simulation`]
//! with a [`Skin`] at any map time into video frames streamed to a sink (the
//! encoder, native) or into any wgpu texture view, a browser canvas included
//! (wasm32: WebGPU, WebGL2 fallback).
//!
//! # Contract
//! [`RenderSettings`], [`FrameFormat`] and `Renderer`'s public methods are
//! used by `osu-pipeline` and (settings, through serde) by the web server,
//! developed in parallel: add freely, avoid renaming or removing. The browser
//! player builds on [`SceneRenderer`] and `CanvasRenderer`, same rule.
//!
//! # Three entry points, one core
//! - [`SceneRenderer`], the core: draws the frame at a map time into any
//!   `wgpu::TextureView` of any colour format
//!   ([`SceneRenderer::render_to_view`]); settings, skin, background and size
//!   change live. Built from the caller's device
//!   ([`SceneRenderer::from_device`], async).
//! - `Renderer` (native only): the core on a headless device plus the
//!   packing (RGBA / YUV 4:2:0) and pipelined readback of the frames, for the
//!   video. `new` / `render` / `render_image` are unchanged; it can also
//!   `render_to_view`.
//! - `CanvasRenderer` (wasm32, feature `webgpu` and / or `webgl`): the core
//!   on an `HtmlCanvasElement` or `OffscreenCanvas`.
//!
//! The same passes and shaders draw every frame, so the browser shows what
//! the MP4 shows: `tests/view.rs` checks that views of `Bgra8Unorm` /
//! `Rgba8Unorm` (the canvas formats) get the video frame's very bytes, sRGB
//! formats within 1 (decoded, then encoded back by the hardware), also on a
//! device limited to WebGL2's limits and on wgpu's GL backend.
//!
//! # In the browser (wasm32)
//! Build (from the workspace root; the player crate enables the same features
//! of this crate through its own):
//! ```text
//! cargo build -p osu-renderer --target wasm32-unknown-unknown --features webgpu
//! cargo build -p osu-renderer --target wasm32-unknown-unknown --features webgl
//! cargo build -p osu-renderer --target wasm32-unknown-unknown --features webgpu,webgl
//! ```
//! On wasm32, wgpu is built without its native backends; `webgpu` adds the
//! browser's WebGPU (small: no shader compiler), `webgl` wgpu's GLES backend
//! over WebGL2 (wgpu-core and naga's GLSL output: about +0.5 MiB Brotli). One
//! bundle per backend, picked by feature detection in JS, keeps WebGPU users'
//! download small (see `docs/perf/instant-playback.md`).
//!
//! The player's flow (inside a `#[wasm_bindgen] async fn`, or
//! `wasm_bindgen_futures::spawn_local`):
//! ```ignore
//! use osu_renderer::{CanvasRenderer, RenderSettings, wgpu};
//! // Set canvas.width / height first (CSS size x devicePixelRatio): the
//! // frame size is the canvas's drawing buffer.
//! let mut player = CanvasRenderer::new(
//!     canvas,                                           // web_sys::HtmlCanvasElement
//!     wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL, // WebGPU, else WebGL2
//!     sim,                                              // Arc<osu_sim::Simulation>
//!     skin,                                             // Arc<osu_skin::Skin>
//!     background,                                       // Option<RgbaImage>, straight alpha
//!     settings,                                         // RenderSettings (width/height ignored)
//! )
//! .await?;
//! // Every requestAnimationFrame: the frame at a map time (ms), presented.
//! player.draw(audio_current_time_s * 1000.0)?;
//! // The canvas was resized (debounce: a new height rebuilds the atlas):
//! player.resize(new_width, new_height)?;
//! // A settings toggle, a skin or background change, live:
//! let mut s = player.renderer().settings().clone();
//! s.cursor_trail = false;
//! player.set_settings(s)?;
//! player.set_skin(other_skin);
//! player.set_background(None);
//! ```
//! [`SceneRenderer::from_device`] + [`SceneRenderer::render_to_view`] do the
//! same on a device and views the caller manages (its own surface, an
//! offscreen texture). Good to know:
//! - Map time is the beatmap's clock: under DT / HT, `<audio>.currentTime`
//!   is map time too. The results screen, when `results_screen_s > 0`, is at
//!   the map times [`SceneRenderer::results_screen`] gives; frames are drawn
//!   at any time in any order (no state between frames).
//! - Setup errors are returned (wgpu error scopes); while drawing, wgpu
//!   errors go to the device's uncaptured error handler, which panics by
//!   default: set one (`renderer().device().on_uncaptured_error(..)`).
//! - Setup cost: the atlas (the skin's textures and the HUD text, on the CPU)
//!   and the shaders (on WebGL2, naga translates them to GLSL). Live changes
//!   redo only what they need ([`SceneRenderer::set_settings`]): the atlas
//!   for the HUD scale, the frame height, the player name or the cursor's
//!   skin; the background for the size, blur or parallax; the rest is
//!   cheap.
//! - The background as given is kept (about 8 MB at 1080p) to prepare it
//!   again after a resize.
//! - Nothing blocks, spawns threads or reads `std::time::Instant` on wasm32;
//!   the renderers are not `Send` there (WebGPU handles are not).
//! - WebGL2: the draw path fits `wgpu::Limits::downlevel_webgl2_defaults()`
//!   (no compute shader, no storage buffer; atlas pages of 2048 px; the
//!   background and the frame are clamped to the device's largest texture).
//!   Motion blur needs a blendable float colour buffer
//!   (`EXT_color_buffer_float`); without it `motion_blur` falls back to 1
//!   ([`SceneRenderer::motion_blur_supported`]). The YUV packing and the
//!   readback are native only. Everything else draws as on WebGPU and
//!   natively.
//!
//! # How it draws
//! Everything is drawn on the GPU (wgpu) into a 4x MSAA target: skin
//! elements and glyphs live in one mipmapped texture-array atlas, so a frame
//! is a handful of instanced draws; slider bodies use a depth prepass and a
//! write-once stencil so overlaps never blend twice. Colours are blended as
//! stored (gamma space, like osu!stable) in an `Rgba8Unorm` target. With
//! motion blur, each output frame is several sub-frames, rendered at evenly
//! spaced times over the frame interval and added into a float accumulation
//! target. Then either a full-screen pass copies the frame into the caller's
//! view (any format: sRGB ones get it decoded so the stored bytes are the
//! frame's), or (native video) a compute pass packs it into RGBA or YUV
//! 4:2:0 (BT.709 limited), copied into a ring of staging buffers mapped
//! asynchronously while later frames render.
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
mod present;
#[cfg(not(target_arch = "wasm32"))]
mod readback;
mod scene;
mod text;
#[cfg(all(target_arch = "wasm32", any(feature = "webgpu", feature = "webgl")))]
mod web;

pub use gpu::GpuInfo;
#[cfg(not(target_arch = "wasm32"))]
pub use gpu::native_adapters;
pub use layout::Layout;
#[cfg(all(target_arch = "wasm32", any(feature = "webgpu", feature = "webgl")))]
pub use web::CanvasRenderer;
/// The wgpu this crate draws with (version 31), for callers that bring their
/// own device or surface.
pub use wgpu;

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

/// GPU handles to draw with, from the caller (the browser player's own
/// device, a window's) for [`SceneRenderer::from_device`].
pub struct WgpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// What the atlas was built for: it is rebuilt only when this changes.
#[derive(Debug, Clone, PartialEq)]
struct AtlasKey {
    skin: usize,
    hud_scale: u32,
    extra_chars: String,
    builtin_cursor: bool,
}

/// What the uploaded background was prepared for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BackgroundKey {
    width: u32,
    height: u32,
    blur: u32,
}

/// The renderer's core, for any target: draws a play at any map time into a
/// texture view of any colour format ([`SceneRenderer::render_to_view`]): a
/// browser canvas, a window, a texture. Settings, skin, background and size
/// can change between frames. The native video path (`Renderer`, not on
/// wasm32) is this core plus the packing and readback of the frames.
///
/// Not `Send` on wasm32 (WebGPU handles are not); on native it is.
pub struct SceneRenderer {
    gpu: gpu::Gpu,
    /// Copy into the caller's views, set up on first use.
    present: Option<present::Present>,
    scene: scene::Scene,
    /// One draw list per motion blur sub-frame.
    frames: Vec<frame::FrameBuilder>,
    /// Map time between two motion blur sub-frames.
    subframe_ms: f64,
    sim: Arc<Simulation>,
    skin: Arc<Skin>,
    /// The settings in effect (clamped; see [`SceneRenderer::settings`]).
    settings: RenderSettings,
    /// The skin's elements in the atlas; each scene gets a copy.
    assets: assets::Assets,
    atlas_key: AtlasKey,
    /// The background as given (straight alpha, full size), to prepare it
    /// again for another frame size or blur. The native `Renderer` never
    /// does and drops it.
    background: Option<RgbaImage>,
    /// Size of the background as given.
    background_size: Option<glam::Vec2>,
    background_key: Option<BackgroundKey>,
}

impl SceneRenderer {
    /// Set up the renderer on `ctx`'s device from its prepared inputs:
    /// upload the skin's textures and the background, build the pipelines.
    fn build(ctx: gpu::Context, p: Prepared) -> anyhow::Result<SceneRenderer> {
        let mut settings = p.settings;
        if !ctx.accum_supported {
            settings.motion_blur = 1;
        }
        let samples = settings.motion_blur;
        let gpu = gpu::Gpu::new(
            ctx,
            settings.width,
            settings.height,
            samples,
            gpu::Textures {
                atlas_levels: p.atlas_levels,
                background: p.prepared_background.as_ref(),
            },
        )?;
        let scene = scene::Scene::new(
            p.sim.clone(),
            settings.clone(),
            p.layout,
            p.assets.clone(),
            p.background_size,
        );
        Ok(SceneRenderer {
            gpu,
            present: None,
            scene,
            frames: (0..samples)
                .map(|_| frame::FrameBuilder::default())
                .collect(),
            subframe_ms: subframe_ms(&p.sim, &settings),
            sim: p.sim,
            skin: p.skin,
            settings,
            assets: p.assets,
            atlas_key: p.atlas_key,
            background: p.background,
            background_size: p.background_size,
            background_key: p.background_key,
        })
    }

    /// Set up the renderer on the caller's device (async: the browser has
    /// no blocking wait). `target_format` is the format of the views it
    /// will mostly draw into (e.g. the canvas surface's); its pipeline is
    /// built now, others on first use. `settings.width` / `height` are the
    /// frame size ([`SceneRenderer::resize`] changes it); out-of-range
    /// settings are clamped. Errors the device reports while setting up
    /// (validation, out of memory, a shader the WebGL2 driver rejects) are
    /// returned, not sent to the device's uncaptured error handler.
    pub async fn from_device(
        gpu: WgpuContext,
        target_format: wgpu::TextureFormat,
        sim: Arc<Simulation>,
        skin: Arc<Skin>,
        background: Option<RgbaImage>,
        settings: RenderSettings,
    ) -> anyhow::Result<SceneRenderer> {
        let WgpuContext {
            adapter,
            device,
            queue,
        } = gpu;
        let scopes = [
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Validation,
            wgpu::ErrorFilter::Internal,
        ]
        .map(|f| device.push_error_scope(f));
        let ctx = gpu::Context::new(&adapter, device, queue);
        let result = Prepared::new(sim, skin, background, settings, true)
            .and_then(|p| Self::build(ctx, p))
            .map(|mut r| {
                r.ensure_present();
                let present = r.present.as_mut().expect("set up above");
                present.prepare(&r.gpu.ctx.device, target_format);
                r
            });
        let mut errors = Vec::new();
        for scope in scopes.into_iter().rev() {
            if let Some(e) = scope.pop().await {
                errors.push(e.to_string());
            }
        }
        let renderer = result?;
        if !errors.is_empty() {
            anyhow::bail!("setting up the GPU renderer failed: {}", errors.join("; "));
        }
        Ok(renderer)
    }

    fn ensure_present(&mut self) {
        if self.present.is_none() {
            let ctx = &self.gpu.ctx;
            self.present = Some(present::Present::new(&ctx.device, &ctx.queue));
        }
    }

    /// Fill the sub-frame draw lists for an output frame at `t`: with motion
    /// blur, sub-frames are evenly spaced over the frame interval ending at
    /// `t`.
    fn build_frames(&mut self, t: f64) {
        let n = self.frames.len();
        for (k, fb) in self.frames.iter_mut().enumerate() {
            let sub = t - (n - 1 - k) as f64 * self.subframe_ms;
            self.scene.build(sub, fb);
        }
    }

    /// Draw the frame at `map_time_ms` (map time, ms) into `view` and submit
    /// it. The view's format is its texture's (`view.texture().format()`);
    /// use [`SceneRenderer::render_to_view_as`] for a view that reinterprets
    /// it. Colours are the video's on any format: bytes identical on
    /// `Rgba8Unorm` / `Bgra8Unorm` (the browser canvas formats), decoded on
    /// sRGB formats so that the stored bytes are again the video's. A view
    /// of another size than the frame's gets the frame stretched (nearest
    /// texel). Output is opaque. GPU errors go to the device's error handler.
    pub fn render_to_view(&mut self, view: &wgpu::TextureView, map_time_ms: f64) {
        let format = view.texture().format();
        self.render_to_view_as(view, format, map_time_ms);
    }

    /// [`SceneRenderer::render_to_view`] into a view of `format`.
    pub fn render_to_view_as(
        &mut self,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        map_time_ms: f64,
    ) {
        self.build_frames(map_time_ms);
        let mut encoder = self.gpu.encode_render(&self.frames);
        let size = view.texture().size();
        self.ensure_present();
        let present = self.present.as_mut().expect("set up above");
        present.encode(
            &self.gpu,
            &mut encoder,
            view,
            format,
            (size.width, size.height),
        );
        self.gpu.ctx.queue.submit(Some(encoder.finish()));
    }

    /// Change the frame size (the canvas was resized). Costs a new atlas when
    /// the height changes (HUD text is rasterised for it): debounce live
    /// resizes. Fails when larger than the device's textures
    /// ([`SceneRenderer::max_frame_size`]).
    pub fn resize(&mut self, width: u32, height: u32) -> anyhow::Result<()> {
        self.set_settings(RenderSettings {
            width,
            height,
            ..self.settings.clone()
        })
    }

    /// Change any setting between two frames (`width` / `height` included).
    /// Only what the change needs is redone: the atlas when the HUD scale,
    /// the cursor's skin or the player name changes, the background when the
    /// size, blur or parallax changes, the frame targets when the size or
    /// motion blur changes; the scene (cheap) always. Out-of-range values are
    /// clamped; `frame_format` is ignored (video readback only).
    pub fn set_settings(&mut self, settings: RenderSettings) -> anyhow::Result<()> {
        let settings = effective_settings(settings, &self.gpu.ctx);
        check_frame_size(&settings)?;
        let max = self.gpu.ctx.max_texture;
        if settings.width > max || settings.height > max {
            anyhow::bail!(
                "frame size {}x{} exceeds the GPU's largest texture ({max} px)",
                settings.width,
                settings.height
            );
        }
        let layout = layout_of(&settings);
        let key = AtlasKey::of(&self.skin, &self.sim, &settings, &layout);
        if key != self.atlas_key {
            let (assets, levels, key) = load_atlas(&self.skin, &self.sim, &settings, &layout);
            self.gpu.set_atlas(&levels);
            self.assets = assets;
            self.atlas_key = key;
        }
        if (settings.width, settings.height) != (self.gpu.width(), self.gpu.height())
            || settings.motion_blur != self.settings.motion_blur
        {
            self.gpu
                .set_targets(settings.width, settings.height, settings.motion_blur)?;
        }
        let key = BackgroundKey::of(&settings);
        if let Some(bg) = &self.background
            && self.background_key != Some(key)
        {
            let prepared =
                prepare_background(bg.clone(), key.width, key.height, settings.background_blur);
            self.gpu.set_background(Some(&prepared));
            self.background_key = Some(key);
        }
        self.frames
            .resize_with(settings.motion_blur as usize, Default::default);
        self.subframe_ms = subframe_ms(&self.sim, &settings);
        self.settings = settings;
        self.rebuild_scene(layout);
        Ok(())
    }

    /// Draw with another skin (rebuilds the atlas).
    pub fn set_skin(&mut self, skin: Arc<Skin>) {
        self.skin = skin;
        let layout = layout_of(&self.settings);
        let (assets, levels, key) = load_atlas(&self.skin, &self.sim, &self.settings, &layout);
        self.gpu.set_atlas(&levels);
        self.assets = assets;
        self.atlas_key = key;
        self.rebuild_scene(layout);
    }

    /// Draw over another background (straight alpha, any size), or none
    /// (black).
    pub fn set_background(&mut self, background: Option<RgbaImage>) {
        let background = background.filter(|b| b.width() > 0 && b.height() > 0);
        self.background_size = background
            .as_ref()
            .map(|b| glam::Vec2::new(b.width() as f32, b.height() as f32));
        let key = BackgroundKey::of(&self.settings);
        let prepared = background.as_ref().map(|b| {
            prepare_background(
                b.clone(),
                key.width,
                key.height,
                self.settings.background_blur,
            )
        });
        self.gpu.set_background(prepared.as_ref());
        self.background_key = background.as_ref().map(|_| key);
        self.background = background;
        self.rebuild_scene(layout_of(&self.settings));
    }

    fn rebuild_scene(&mut self, layout: Layout) {
        self.scene = scene::Scene::new(
            self.sim.clone(),
            self.settings.clone(),
            layout,
            self.assets.clone(),
            self.background_size,
        );
    }

    /// The settings in effect: clamped ([`RenderSettings::clamped`]), and
    /// `motion_blur` 1 where the device cannot blend into a float target
    /// (some WebGL2 devices, see [`SceneRenderer::motion_blur_supported`]).
    pub fn settings(&self) -> &RenderSettings {
        &self.settings
    }

    /// Motion blur works on this device (WebGPU and native always; WebGL2
    /// only with float colour buffers). Without it, `motion_blur` is 1.
    pub fn motion_blur_supported(&self) -> bool {
        self.gpu.ctx.accum_supported
    }

    /// Largest frame side the device allows (2048 or more; WebGL2 devices
    /// commonly 4096 to 16384).
    pub fn max_frame_size(&self) -> u32 {
        self.gpu.ctx.max_texture
    }

    /// The GPU in use.
    pub fn gpu_info(&self) -> &GpuInfo {
        &self.gpu.ctx.info
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.gpu.ctx.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.gpu.ctx.queue
    }

    /// Screen layout of the frames.
    pub fn layout(&self) -> &Layout {
        self.scene.layout()
    }

    /// Map-time range of the results screen, `None` when
    /// `results_screen_s` is 0. It starts one second (video time) after the
    /// play ends (last object, last judgment) and lasts `results_screen_s`
    /// seconds of video (`results_screen_s * 1000 * clock_rate` ms of map
    /// time). Frames at map times inside it show the results (a player
    /// keeps drawing past the audio's end to show them).
    pub fn results_screen(&self) -> Option<std::ops::Range<f64>> {
        self.scene.results_screen()
    }
}

/// The CPU side of a renderer's setup (atlas, background), done before the
/// device is opened: the native renderer always did it in that order, and
/// with several renderers set up at once (one per video chunk) memory peaks
/// lower that way.
struct Prepared {
    sim: Arc<Simulation>,
    skin: Arc<Skin>,
    /// Clamped.
    settings: RenderSettings,
    layout: Layout,
    assets: assets::Assets,
    atlas_levels: Vec<Vec<RgbaImage>>,
    atlas_key: AtlasKey,
    /// The background as given, when kept for live changes.
    background: Option<RgbaImage>,
    background_size: Option<glam::Vec2>,
    background_key: Option<BackgroundKey>,
    prepared_background: Option<RgbaImage>,
}

impl Prepared {
    /// `keep_background`: keep the background as given, for live changes
    /// of size or blur (else only its prepared copy on the GPU stays).
    fn new(
        sim: Arc<Simulation>,
        skin: Arc<Skin>,
        background: Option<RgbaImage>,
        settings: RenderSettings,
        keep_background: bool,
    ) -> anyhow::Result<Prepared> {
        let settings = settings.clamped();
        check_frame_size(&settings)?;
        let layout = layout_of(&settings);
        let (assets, atlas_levels, atlas_key) = load_atlas(&skin, &sim, &settings, &layout);
        let background = background.filter(|b| b.width() > 0 && b.height() > 0);
        let background_size = background
            .as_ref()
            .map(|b| glam::Vec2::new(b.width() as f32, b.height() as f32));
        let background_key = background.as_ref().map(|_| BackgroundKey::of(&settings));
        let prepare = |b: RgbaImage, k: BackgroundKey| {
            prepare_background(b, k.width, k.height, settings.background_blur)
        };
        let (background, prepared_background) = match (background, background_key) {
            (Some(b), Some(k)) if keep_background => {
                let prepared = prepare(b.clone(), k);
                (Some(b), Some(prepared))
            }
            (Some(b), Some(k)) => (None, Some(prepare(b, k))),
            _ => (None, None),
        };
        Ok(Prepared {
            sim,
            skin,
            settings,
            layout,
            assets,
            atlas_levels,
            atlas_key,
            background,
            background_size,
            background_key,
            prepared_background,
        })
    }
}

/// The settings a renderer on `ctx` uses: clamped, without motion blur where
/// the device cannot do it.
fn effective_settings(settings: RenderSettings, ctx: &gpu::Context) -> RenderSettings {
    let mut settings = settings.clamped();
    if !ctx.accum_supported {
        settings.motion_blur = 1;
    }
    settings
}

fn check_frame_size(settings: &RenderSettings) -> anyhow::Result<()> {
    if settings.width == 0 || settings.height == 0 {
        anyhow::bail!(
            "frame size must not be zero ({}x{})",
            settings.width,
            settings.height
        );
    }
    Ok(())
}

fn layout_of(settings: &RenderSettings) -> Layout {
    Layout::scaled(
        settings.width,
        settings.height,
        settings.playfield_scale,
        settings.hud_scale,
    )
}

/// Map time between two motion blur sub-frames.
fn subframe_ms(sim: &Simulation, settings: &RenderSettings) -> f64 {
    let clock = if sim.difficulty.clock_rate > 0.0 {
        sim.difficulty.clock_rate
    } else {
        1.0
    };
    1000.0 / settings.fps as f64 * clock / settings.motion_blur as f64
}

/// The skin's elements and the HUD text packed into an atlas
/// (`levels[mip][layer]`).
fn load_atlas(
    skin: &Arc<Skin>,
    sim: &Simulation,
    settings: &RenderSettings,
    layout: &Layout,
) -> (assets::Assets, Vec<Vec<RgbaImage>>, AtlasKey) {
    let key = AtlasKey::of(skin, sim, settings, layout);
    let mut atlas = atlas::AtlasBuilder::new();
    let assets = assets::Assets::load(
        skin,
        &mut atlas,
        layout.hud_scale,
        &key.extra_chars,
        key.builtin_cursor,
    );
    (assets, atlas.into_mips(), key)
}

impl AtlasKey {
    fn of(skin: &Arc<Skin>, sim: &Simulation, settings: &RenderSettings, layout: &Layout) -> Self {
        AtlasKey {
            skin: Arc::as_ptr(skin) as usize,
            hud_scale: layout.hud_scale.to_bits(),
            extra_chars: scene::Scene::extra_chars(sim, settings),
            builtin_cursor: !settings.skin_cursor,
        }
    }
}

impl BackgroundKey {
    /// Parallax moves a slightly enlarged background: keep the pixels it
    /// needs.
    fn of(settings: &RenderSettings) -> Self {
        let cover = if settings.background_parallax {
            1.0 + 2.0 * scene::PARALLAX
        } else {
            1.0
        };
        BackgroundKey {
            width: (settings.width as f32 * cover) as u32,
            height: (settings.height as f32 * cover) as u32,
            blur: settings.background_blur.to_bits(),
        }
    }
}

/// Headless renderer of one play into video frames: [`SceneRenderer`] plus
/// the packing (RGBA / YUV 4:2:0) and pipelined readback of the frames.
/// Native only.
#[cfg(not(target_arch = "wasm32"))]
pub struct Renderer {
    core: SceneRenderer,
    readback: readback::Readback,
}

#[cfg(not(target_arch = "wasm32"))]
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
        check_frame_size(&settings)?;
        let frame_format = settings.frame_format;
        // The size never changes: the prepared copy on the GPU is enough.
        let prepared = Prepared::new(sim, skin, background, settings, false)?;
        let ctx = gpu::open_device(prepared.settings.width, prepared.settings.height)?;
        let core = SceneRenderer::build(ctx, prepared)?;
        let readback = readback::Readback::new(&core.gpu, frame_format);
        Ok(Renderer { core, readback })
    }

    /// Layout of the frames passed to the sink.
    pub fn frame_format(&self) -> FrameFormat {
        self.readback.format()
    }

    /// The GPU in use.
    pub fn gpu_info(&self) -> &GpuInfo {
        self.core.gpu_info()
    }

    /// Screen layout of the frames.
    pub fn layout(&self) -> &Layout {
        self.core.layout()
    }

    /// Map-time range of the results screen, `None` when
    /// `results_screen_s` is 0. It starts one second (video time) after the
    /// play ends (last object, last judgment) and lasts `results_screen_s`
    /// seconds of video (`results_screen_s * 1000 * clock_rate` ms of map
    /// time). Frames at map times inside it show the results; to include
    /// it, a video must run until its end.
    pub fn results_screen(&self) -> Option<std::ops::Range<f64>> {
        self.core.results_screen()
    }

    /// Start of [`Renderer::results_screen`] (map time, ms).
    pub fn results_screen_start(&self) -> Option<f64> {
        self.results_screen().map(|r| r.start)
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
                self.core.build_frames(t);
                self.readback
                    .submit(&mut self.core.gpu, &self.core.frames, sink)?;
            }
            self.readback.flush(&self.core.gpu.ctx.device, sink)
        })();
        if result.is_err() {
            self.readback.abandon(&self.core.gpu.ctx.device);
        }
        result
    }

    /// Render a single frame at `map_time` as an RGBA image (thumbnails, tests).
    pub fn render_image(&mut self, map_time: f64) -> anyhow::Result<RgbaImage> {
        self.core.build_frames(map_time);
        self.readback
            .render_image(&mut self.core.gpu, &self.core.frames)
    }

    /// Draw the frame at `map_time_ms` into `view` (see
    /// [`SceneRenderer::render_to_view`]), on this renderer's device
    /// ([`Renderer::device`]).
    pub fn render_to_view(&mut self, view: &wgpu::TextureView, map_time_ms: f64) {
        self.core.render_to_view(view, map_time_ms);
    }

    /// The core this renderer draws with.
    pub fn scene_renderer(&self) -> &SceneRenderer {
        &self.core
    }

    pub fn device(&self) -> &wgpu::Device {
        self.core.device()
    }

    pub fn queue(&self) -> &wgpu::Queue {
        self.core.queue()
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
