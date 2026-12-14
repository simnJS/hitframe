//! Browser target (wasm32): a [`SceneRenderer`] drawing into an
//! `HtmlCanvasElement` / `OffscreenCanvas`, over WebGPU when the browser has
//! a usable adapter, else WebGL2 (each with its Cargo feature, `webgpu` /
//! `webgl`).

use std::sync::Arc;

use anyhow::{Context, anyhow, bail};
use osu_sim::Simulation;
use osu_skin::{RgbaImage, Skin};

use crate::{GpuInfo, RenderSettings, SceneRenderer, WgpuContext};

/// A [`SceneRenderer`] drawing into a browser canvas. See the crate docs
/// ("In the browser") for the whole flow.
pub struct CanvasRenderer {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: SceneRenderer,
}

impl CanvasRenderer {
    /// Set up wgpu on `canvas` and the renderer. The frame size is the
    /// canvas's drawing buffer (`canvas.width` x `canvas.height`, which the
    /// page sets, e.g. CSS size x `devicePixelRatio`), clamped to the
    /// device's largest texture; `settings.width` / `height` are ignored.
    ///
    /// `backends`: `Backends::BROWSER_WEBGPU | Backends::GL` (the usual
    /// choice) tries WebGPU first and falls back to WebGL2 when the browser
    /// has no usable WebGPU adapter (`wgpu::util::new_instance_with_webgpu_detection`);
    /// `Backends::GL` forces WebGL2. A backend whose Cargo feature is off is
    /// not available.
    pub async fn new(
        canvas: web_sys::HtmlCanvasElement,
        backends: wgpu::Backends,
        sim: Arc<Simulation>,
        skin: Arc<Skin>,
        background: Option<RgbaImage>,
        settings: RenderSettings,
    ) -> anyhow::Result<CanvasRenderer> {
        let size = (canvas.width(), canvas.height());
        Self::with_target(
            wgpu::SurfaceTarget::Canvas(canvas),
            size,
            backends,
            sim,
            skin,
            background,
            settings,
        )
        .await
    }

    /// [`CanvasRenderer::new`] on an `OffscreenCanvas` (e.g. in a Web
    /// Worker, `canvas.transferControlToOffscreen()`).
    pub async fn new_offscreen(
        canvas: web_sys::OffscreenCanvas,
        backends: wgpu::Backends,
        sim: Arc<Simulation>,
        skin: Arc<Skin>,
        background: Option<RgbaImage>,
        settings: RenderSettings,
    ) -> anyhow::Result<CanvasRenderer> {
        let size = (canvas.width(), canvas.height());
        Self::with_target(
            wgpu::SurfaceTarget::OffscreenCanvas(canvas),
            size,
            backends,
            sim,
            skin,
            background,
            settings,
        )
        .await
    }

    async fn with_target(
        target: wgpu::SurfaceTarget<'static>,
        size: (u32, u32),
        backends: wgpu::Backends,
        sim: Arc<Simulation>,
        skin: Arc<Skin>,
        background: Option<RgbaImage>,
        settings: RenderSettings,
    ) -> anyhow::Result<CanvasRenderer> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = backends & wgpu::Instance::enabled_backend_features();
        if desc.backends.is_empty() {
            bail!(
                "no wgpu backend among {backends:?} is built in (Cargo features `webgpu` / `webgl`)"
            );
        }
        // Linux Chrome can expose navigator.gpu without a usable adapter:
        // this drops WebGPU then, and WebGL2 takes over.
        let instance = wgpu::util::new_instance_with_webgpu_detection(desc).await;
        let surface = instance
            .create_surface(target)
            .map_err(|e| anyhow!("creating the canvas surface: {e}"))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| anyhow!("no GPU adapter for the canvas ({backends:?}): {e}"))?;
        // The draw path fits WebGL2's limits; only the texture size is the
        // adapter's.
        let required_limits =
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("osu-renderer"),
                required_features: wgpu::Features::empty(),
                required_limits,
                memory_hints: wgpu::MemoryHints::Performance,
                ..Default::default()
            })
            .await
            .context("opening the GPU device")?;

        let caps = surface.get_capabilities(&adapter);
        // A non-sRGB format: the frame's bytes go to the canvas as they are,
        // like the video's (sRGB ones work too, at the cost of a decode).
        let format = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ]
        .into_iter()
        .find(|f| caps.formats.contains(f))
        .or_else(|| caps.formats.iter().copied().find(|f| !f.has_srgb_suffix()))
        .or_else(|| caps.formats.first().copied())
        .context("the canvas surface supports no format")?;
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };
        let (width, height) = fit(size, device.limits().max_texture_dimension_2d);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        let renderer = SceneRenderer::from_device(
            WgpuContext {
                adapter,
                device,
                queue,
            },
            format,
            sim,
            skin,
            background,
            RenderSettings {
                width,
                height,
                ..settings
            },
        )
        .await?;
        Ok(CanvasRenderer {
            surface,
            config,
            renderer,
        })
    }

    /// Draw the frame at `map_time_ms` (map time, ms: e.g. the `<audio>`
    /// element's `currentTime * 1000`, smoothed) and present it. Call it from
    /// `requestAnimationFrame`. `Ok(false)`: no frame this time (the canvas
    /// is hidden, or its surface was outdated and has been set up again);
    /// draw the next one as usual.
    pub fn draw(&mut self, map_time_ms: f64) -> anyhow::Result<bool> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                // Draw this one; configure again for the next.
                let view = frame.texture.create_view(&Default::default());
                self.renderer
                    .render_to_view_as(&view, self.config.format, map_time_ms);
                self.renderer.queue().present(frame);
                self.surface.configure(self.renderer.device(), &self.config);
                return Ok(true);
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(self.renderer.device(), &self.config);
                return Ok(false);
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(false);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                bail!("the canvas surface failed validation")
            }
        };
        let view = frame.texture.create_view(&Default::default());
        self.renderer
            .render_to_view_as(&view, self.config.format, map_time_ms);
        self.renderer.queue().present(frame);
        Ok(true)
    }

    /// The canvas's drawing buffer changed size (set `canvas.width` /
    /// `height` first): configure the surface and the frame for it (clamped
    /// to the device's largest texture, aspect ratio kept). Rebuilds the
    /// atlas when the height changes: debounce live resizes.
    pub fn resize(&mut self, width: u32, height: u32) -> anyhow::Result<()> {
        let (width, height) = fit((width, height), self.renderer.max_frame_size());
        if (width, height) == (self.config.width, self.config.height) {
            return Ok(());
        }
        self.renderer.resize(width, height)?;
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(self.renderer.device(), &self.config);
        Ok(())
    }

    /// Change settings live (see [`SceneRenderer::set_settings`]); the size
    /// stays the canvas's.
    pub fn set_settings(&mut self, settings: RenderSettings) -> anyhow::Result<()> {
        self.renderer.set_settings(RenderSettings {
            width: self.config.width,
            height: self.config.height,
            ..settings
        })
    }

    /// Draw with another skin (see [`SceneRenderer::set_skin`]).
    pub fn set_skin(&mut self, skin: Arc<Skin>) {
        self.renderer.set_skin(skin);
    }

    /// Draw over another background, or none.
    pub fn set_background(&mut self, background: Option<RgbaImage>) {
        self.renderer.set_background(background);
    }

    /// The surface's format (what [`CanvasRenderer::draw`] writes).
    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Frame size in use (the canvas's, clamped).
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// The adapter in use: `backend` is `BrowserWebGpu` or `Gl` (WebGL2).
    pub fn gpu_info(&self) -> &GpuInfo {
        self.renderer.gpu_info()
    }

    /// The core (settings in effect, layout, results screen, device).
    pub fn renderer(&self) -> &SceneRenderer {
        &self.renderer
    }

    pub fn renderer_mut(&mut self) -> &mut SceneRenderer {
        &mut self.renderer
    }
}

/// `size` (at least 1x1) scaled down to fit `max` on both sides, aspect
/// ratio kept.
fn fit((width, height): (u32, u32), max: u32) -> (u32, u32) {
    let (w, h) = (width.max(1), height.max(1));
    if w <= max && h <= max {
        return (w, h);
    }
    let k = max as f64 / w.max(h) as f64;
    (
        ((w as f64 * k) as u32).clamp(1, max),
        ((h as f64 * k) as u32).clamp(1, max),
    )
}
