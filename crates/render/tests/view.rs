//! Drawing into texture views (the browser canvas path, run natively): the
//! frames must be the video's. GPU tests skip (with a message) when no wgpu
//! adapter exists.

use std::sync::{Arc, OnceLock};

use osu_renderer::wgpu;
use osu_renderer::{FrameFormat, RenderSettings, Renderer, SceneRenderer, WgpuContext, demo};
use osu_sim::Simulation;
use osu_skin::{RgbaImage, Skin};

fn sim() -> Arc<Simulation> {
    static SIM: OnceLock<Arc<Simulation>> = OnceLock::new();
    SIM.get_or_init(|| Arc::new(demo::simulation())).clone()
}

fn skin() -> Arc<Skin> {
    static SKIN: OnceLock<Arc<Skin>> = OnceLock::new();
    SKIN.get_or_init(|| Arc::new(demo::skin())).clone()
}

fn settings(width: u32, height: u32) -> RenderSettings {
    RenderSettings {
        width,
        height,
        frame_format: FrameFormat::Rgba,
        player_name: Some("view test".into()),
        ..Default::default()
    }
}

/// A video renderer, or `None` (test skipped) without a GPU adapter.
fn renderer(settings: RenderSettings) -> Option<Renderer> {
    match Renderer::new(sim(), skin(), Some(demo::background(320, 180)), settings) {
        Ok(r) => Some(r),
        Err(e) if format!("{e:#}").contains("no GPU adapter") => {
            eprintln!("skipped: {e:#}");
            None
        }
        Err(e) => panic!("{e:#}"),
    }
}

/// A device on the best native adapter with WebGL2's limits (what the
/// browser player asks for), or `None` without an adapter.
fn webgl2_device(adapter: &wgpu::Adapter) -> Option<WgpuContext> {
    let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
    match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("webgl2-limits"),
        required_limits: limits,
        ..Default::default()
    })) {
        Ok((device, queue)) => Some(WgpuContext {
            adapter: adapter.clone(),
            device,
            queue,
        }),
        Err(e) => {
            eprintln!("skipped {:?}: {e}", adapter.get_info().backend);
            None
        }
    }
}

/// A texture to draw into, and its view.
fn target(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

/// Read a 4-byte-per-texel texture back as RGBA (BGRA swizzled).
fn read_rgba(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> RgbaImage {
    let (w, h) = (texture.width(), texture.height());
    let row = (w * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-readback"),
        size: (row * h) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        texture.size(),
    );
    queue.submit(Some(encoder.finish()));
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .unwrap();
    let data = buffer.get_mapped_range(..).unwrap();
    let bgra = matches!(
        texture.format(),
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
    );
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let line = &data[(y * row) as usize..(y * row + w * 4) as usize];
        for px in line.as_chunks::<4>().0 {
            if bgra {
                out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            } else {
                out.extend_from_slice(px);
            }
        }
    }
    RgbaImage::from_raw(w, h, out).unwrap()
}

/// Largest per-channel difference, and the share of channels that differ.
fn diff(a: &RgbaImage, b: &RgbaImage) -> (u8, f64) {
    assert_eq!(a.dimensions(), b.dimensions());
    let mut worst = 0u8;
    let mut differ = 0usize;
    for (x, y) in a.as_raw().iter().zip(b.as_raw()) {
        let d = x.abs_diff(*y);
        worst = worst.max(d);
        differ += (d > 0) as usize;
    }
    (worst, differ as f64 / a.as_raw().len() as f64)
}

/// A few instants with circles, sliders, spinner, HUD and results.
fn instants() -> Vec<f64> {
    let sim = sim();
    let mut t: Vec<f64> = demo::key_instants(&sim).into_iter().map(|k| k.1).collect();
    t.truncate(6);
    t
}

#[test]
fn view_frames_match_video_frames_on_canvas_formats() {
    let (w, h) = (320, 180);
    let Some(mut r) = renderer(settings(w, h)) else {
        return;
    };
    let device = r.device().clone();
    let queue = r.queue().clone();
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let (texture, view) = target(&device, format, w, h);
        for t in instants() {
            let video = r.render_image(t).unwrap();
            r.render_to_view(&view, t);
            let shown = read_rgba(&device, &queue, &texture);
            let (worst, share) = diff(&video, &shown);
            // Unorm targets get the very bytes; sRGB ones a decode the
            // hardware encodes back (exact but for float rounding).
            let tolerance = if format.has_srgb_suffix() { 1 } else { 0 };
            assert!(
                worst <= tolerance,
                "{format:?} at {t}: max difference {worst} ({:.4} % of channels)",
                share * 100.0
            );
        }
    }
}

#[test]
fn view_frames_match_video_frames_with_motion_blur() {
    let (w, h) = (192, 108);
    let Some(mut r) = renderer(RenderSettings {
        motion_blur: 4,
        ..settings(w, h)
    }) else {
        return;
    };
    let device = r.device().clone();
    let queue = r.queue().clone();
    let (texture, view) = target(&device, wgpu::TextureFormat::Bgra8Unorm, w, h);
    let t = sim().objects[10].start_time;
    let video = r.render_image(t).unwrap();
    r.render_to_view(&view, t);
    let shown = read_rgba(&device, &queue, &texture);
    // The float average is rounded by the packing shader on one side, by
    // the colour target's conversion on the other.
    let (worst, _) = diff(&video, &shown);
    assert!(worst <= 1, "max difference {worst}");
}

#[test]
fn views_of_another_size_get_the_nearest_texel() {
    let (w, h) = (128, 72);
    let Some(mut r) = renderer(settings(w, h)) else {
        return;
    };
    let device = r.device().clone();
    let queue = r.queue().clone();
    let t = instants()[1];
    let video = r.render_image(t).unwrap();
    let (texture, view) = target(&device, wgpu::TextureFormat::Rgba8Unorm, w / 2, h / 2);
    r.render_to_view(&view, t);
    let half = read_rgba(&device, &queue, &texture);
    for (x, y, p) in half.enumerate_pixels() {
        assert_eq!(p, video.get_pixel(2 * x + 1, 2 * y + 1), "({x}, {y})");
    }
}

/// The browser path natively: a device with WebGL2's limits only (no
/// storage buffers, no compute) and `SceneRenderer::from_device` draw the
/// video's frames.
#[test]
fn from_device_with_webgl2_limits_draws_the_video_frames() {
    let (w, h) = (256, 144);
    let Some(mut video) = renderer(settings(w, h)) else {
        return;
    };
    let adapter = osu_renderer::native_adapters()
        .first()
        .expect("an adapter (the video renderer has one)");
    let Some(ctx) = webgl2_device(adapter) else {
        return;
    };
    let device = ctx.device.clone();
    let queue = ctx.queue.clone();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let mut r = pollster::block_on(SceneRenderer::from_device(
        ctx,
        format,
        sim(),
        skin(),
        Some(demo::background(320, 180)),
        settings(w, h),
    ))
    .unwrap();
    let (texture, view) = target(&device, format, w, h);
    for t in instants() {
        r.render_to_view(&view, t);
        let shown = read_rgba(&device, &queue, &texture);
        let (worst, share) = diff(&video.render_image(t).unwrap(), &shown);
        assert!(
            worst == 0,
            "at {t}: max difference {worst} ({:.4} % of channels)",
            share * 100.0
        );
    }
}

/// Live changes (size, HUD and playfield scale, motion blur, background
/// blur and parallax, skin, background) give the frames a renderer set up
/// with the new values gives.
#[test]
fn live_changes_match_a_fresh_renderer() {
    let Some(mut probe) = renderer(settings(64, 36)) else {
        return;
    };
    let _ = probe.render_image(0.0);
    let adapter = osu_renderer::native_adapters().first().expect("an adapter");
    let Some(ctx) = webgl2_device(adapter) else {
        return;
    };
    let device = ctx.device.clone();
    let queue = ctx.queue.clone();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let background = demo::background(320, 180);
    let mut live = pollster::block_on(SceneRenderer::from_device(
        ctx,
        format,
        sim(),
        skin(),
        Some(background.clone()),
        settings(160, 90),
    ))
    .unwrap();
    let t = instants()[3];
    let check = |live: &mut SceneRenderer,
                 s: RenderSettings,
                 skin: Arc<Skin>,
                 bg: Option<RgbaImage>,
                 what: &str| {
        let mut fresh = Renderer::new(sim(), skin, bg, s.clone()).unwrap();
        let (texture, view) = target(&device, format, s.width, s.height);
        live.render_to_view(&view, t);
        let shown = read_rgba(&device, &queue, &texture);
        let (worst, share) = diff(&fresh.render_image(t).unwrap(), &shown);
        assert!(
            worst <= 1,
            "{what}: max difference {worst} ({:.4} % of channels)",
            share * 100.0
        );
    };
    let bg = || Some(background.clone());

    live.resize(200, 120).unwrap();
    check(&mut live, settings(200, 120), skin(), bg(), "resize");

    let changed = RenderSettings {
        hud_scale: 1.4,
        playfield_scale: 0.8,
        motion_blur: 3,
        background_blur: 0.7,
        background_parallax: true,
        skin_cursor: false,
        cursor_rainbow: true,
        player_name: Some("ünïcode".into()),
        ..settings(240, 136)
    };
    live.set_settings(changed.clone()).unwrap();
    assert_eq!(live.settings().motion_blur, 3);
    check(&mut live, changed.clone(), skin(), bg(), "settings");

    let builtin = Skin::builtin_arc();
    live.set_skin(builtin.clone());
    check(&mut live, changed.clone(), builtin.clone(), bg(), "skin");

    live.set_background(None);
    check(
        &mut live,
        changed.clone(),
        builtin.clone(),
        None,
        "no background",
    );

    live.set_background(Some(demo::background(640, 360)));
    live.set_settings(settings(160, 90)).unwrap();
    check(
        &mut live,
        settings(160, 90),
        builtin,
        Some(demo::background(640, 360)),
        "back to defaults",
    );

    assert!(live.resize(0, 10).is_err());
    let max = live.max_frame_size();
    assert!(live.resize(max + 1, 10).is_err());
    // A failed change leaves the renderer as it was.
    assert_eq!((live.settings().width, live.settings().height), (160, 90));
}

/// The demo play drawn on `adapter` (WebGL2 limits) through
/// `SceneRenderer::from_device` at the [`instants`], or `None` when the
/// adapter cannot open a device.
fn frames_on(adapter: &wgpu::Adapter, width: u32, height: u32) -> Option<Vec<RgbaImage>> {
    let ctx = webgl2_device(adapter)?;
    let device = ctx.device.clone();
    let queue = ctx.queue.clone();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut r = pollster::block_on(SceneRenderer::from_device(
        ctx,
        format,
        sim(),
        skin(),
        Some(demo::background(320, 180)),
        settings(width, height),
    ))
    .unwrap();
    eprintln!("drawing on {:?}", r.gpu_info());
    let (texture, view) = target(&device, format, width, height);
    Some(
        instants()
            .into_iter()
            .map(|t| {
                r.render_to_view(&view, t);
                read_rgba(&device, &queue, &texture)
            })
            .collect(),
    )
}

/// On a GL adapter (native GLES: the closest to WebGL2 outside a browser,
/// same naga GLSL output, same downlevel code paths in wgpu), the frames are
/// the ones Vulkan / Metal / DX12 draws on the same GPU, within
/// rasterisation differences. Skips without a GL adapter that opens; with
/// NVIDIA's EGL (whose GL device does not open headless), run it on Mesa's:
/// `__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json`.
#[test]
fn gl_backend_draws_like_the_native_backends() {
    let (w, h) = (256, 144);
    let adapters = osu_renderer::native_adapters();
    let Some(gl) = adapters
        .iter()
        .find(|a| a.get_info().backend == wgpu::Backend::Gl)
    else {
        eprintln!("skipped: no GL adapter");
        return;
    };
    let Some(gl_frames) = frames_on(gl, w, h) else {
        return;
    };
    // Same GPU, another backend when there is one (GPUs of different
    // vendors antialias edges differently); else the best adapter.
    let vendor = gl.get_info().vendor;
    let same_gpu = adapters.iter().find(|a| {
        let i = a.get_info();
        i.backend != wgpu::Backend::Gl && vendor != 0 && i.vendor == vendor
    });
    let reference = same_gpu.or(adapters.first()).unwrap();
    let reference_frames = frames_on(reference, w, h).expect("the reference adapter opens");
    for (k, (a, b)) in reference_frames.iter().zip(&gl_frames).enumerate() {
        let (worst, share) = diff(a, b);
        let far = a
            .as_raw()
            .iter()
            .zip(b.as_raw())
            .filter(|(x, y)| x.abs_diff(**y) > 16)
            .count() as f64
            / a.as_raw().len() as f64;
        eprintln!(
            "instant {k}: max difference {worst}, {:.3} % of channels differ, {:.3} % by more than 16",
            share * 100.0,
            far * 100.0
        );
        if same_gpu.is_some() {
            assert!(worst <= 8 && share < 0.02, "instant {k}: GL differs");
        } else {
            assert!(far < 0.005, "instant {k}: GL differs");
        }
    }
}
