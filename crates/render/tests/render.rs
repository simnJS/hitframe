//! Headless rendering tests on the synthetic demo play. GPU tests skip (with
//! a message) when no wgpu adapter exists, software ones included.

use std::sync::{Arc, OnceLock};

use osu_renderer::{FrameFormat, RenderSettings, Renderer, demo};
use osu_sim::Simulation;
use osu_skin::Skin;

fn sim() -> Arc<Simulation> {
    static SIM: OnceLock<Arc<Simulation>> = OnceLock::new();
    SIM.get_or_init(|| Arc::new(demo::simulation())).clone()
}

fn skin() -> Arc<Skin> {
    static SKIN: OnceLock<Arc<Skin>> = OnceLock::new();
    SKIN.get_or_init(|| Arc::new(demo::skin())).clone()
}

/// A renderer, or `None` (test skipped) when the machine has no GPU adapter.
fn renderer(width: u32, height: u32, format: FrameFormat) -> Option<Renderer> {
    let settings = RenderSettings {
        width,
        height,
        frame_format: format,
        ..Default::default()
    };
    match Renderer::new(sim(), skin(), Some(demo::background(320, 180)), settings) {
        Ok(r) => Some(r),
        Err(e) if format!("{e:#}").contains("no GPU adapter") => {
            eprintln!("skipped: {e:#}");
            None
        }
        Err(e) => panic!("{e:#}"),
    }
}

#[test]
fn frame_format_sizes() {
    assert_eq!(FrameFormat::Rgba.frame_bytes(1920, 1080), 1920 * 1080 * 4);
    assert_eq!(
        FrameFormat::Yuv420p.frame_bytes(1920, 1080),
        1920 * 1080 * 3 / 2
    );
    assert_eq!(FrameFormat::Yuv420p.frame_bytes(2, 2), 6);
    assert_eq!(FrameFormat::Rgba.ffmpeg_pix_fmt(), "rgba");
    assert_eq!(FrameFormat::Yuv420p.ffmpeg_pix_fmt(), "yuv420p");
    assert_eq!(RenderSettings::default().frame_format, FrameFormat::Yuv420p);
}

#[test]
fn smoke_renders_a_frame() {
    let Some(mut r) = renderer(640, 360, FrameFormat::Yuv420p) else {
        return;
    };
    assert_eq!(r.frame_format(), FrameFormat::Yuv420p);
    let sim = sim();
    // First circle fully faded in, approach circle still far out.
    let first = &sim.objects[0];
    let img = r.render_image(first.start_time - 150.0).unwrap();
    assert_eq!(img.dimensions(), (640, 360));
    // Its disc (below the number) is tinted with the first combo colour (orange).
    let c = r
        .layout()
        .osu_to_screen(first.pos + glam::Vec2::new(-sim.difficulty.radius * 0.6, 0.0));
    let p = img.get_pixel(c.x as u32, c.y as u32).0.map(i32::from);
    assert!(
        p[0] > 180 && p[0] > p[1] + 40 && p[1] > p[2],
        "circle centre {p:?}"
    );
    // The background is drawn, dimmed.
    let corner = img.get_pixel(320, 200).0;
    assert!(
        corner[0] < 120 && corner.iter().take(3).any(|v| *v > 0),
        "background {corner:?}"
    );
    // Frames are opaque.
    assert!(img.pixels().all(|p| p.0[3] == 255));
}

#[test]
fn streamed_frames_match_single_images_in_order() {
    let Some(mut r) = renderer(256, 144, FrameFormat::Rgba) else {
        return;
    };
    let sim = sim();
    let t0 = sim.first_object_time();
    let times: Vec<f64> = (0..15).map(|i| t0 + i as f64 * 97.0).collect();
    let mut frames = Vec::new();
    r.render(&times, &mut |f| {
        frames.push(f.to_vec());
        Ok(())
    })
    .unwrap();
    assert_eq!(frames.len(), times.len());
    for (t, f) in times.iter().zip(&frames) {
        assert_eq!(f.len(), 256 * 144 * 4);
        let img = r.render_image(*t).unwrap();
        assert!(img.as_raw() == f, "frame at {t} differs from render_image");
    }
    assert!(
        frames.windows(2).any(|w| w[0] != w[1]),
        "frames should change over time"
    );
}

/// BT.709 limited range, as the GPU pass computes it.
fn rgba_to_yuv420p(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let px = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        [
            rgba[i] as f32 / 255.0,
            rgba[i + 1] as f32 / 255.0,
            rgba[i + 2] as f32 / 255.0,
        ]
    };
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let mut out = Vec::with_capacity(w * h * 3 / 2);
    for y in 0..h {
        for x in 0..w {
            out.push((16.0 + 219.0 * luma(px(x, y))).round() as u8);
        }
    }
    let mut u = Vec::new();
    let mut v = Vec::new();
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let mut c = [0.0f32; 3];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = px(x + dx, y + dy);
                for k in 0..3 {
                    c[k] += p[k] / 4.0;
                }
            }
            let l = luma(c);
            u.push(
                (128.0 + 224.0 * (c[2] - l) / 1.8556)
                    .round()
                    .clamp(0.0, 255.0) as u8,
            );
            v.push(
                (128.0 + 224.0 * (c[0] - l) / 1.5748)
                    .round()
                    .clamp(0.0, 255.0) as u8,
            );
        }
    }
    out.extend(u);
    out.extend(v);
    out
}

#[test]
fn yuv420p_matches_rgba_conversion() {
    let (w, h) = (322, 182);
    let Some(mut rgba) = renderer(w, h, FrameFormat::Rgba) else {
        return;
    };
    let mut yuv = renderer(w, h, FrameFormat::Yuv420p).unwrap();
    let sim = sim();
    let t = sim.objects[4].start_time + 100.0;
    let mut a = Vec::new();
    rgba.render(&[t], &mut |f| {
        a = f.to_vec();
        Ok(())
    })
    .unwrap();
    let mut b = Vec::new();
    yuv.render(&[t], &mut |f| {
        b = f.to_vec();
        Ok(())
    })
    .unwrap();
    assert_eq!(b.len(), FrameFormat::Yuv420p.frame_bytes(w, h));
    let expected = rgba_to_yuv420p(&a, w as usize, h as usize);
    let worst = expected
        .iter()
        .zip(&b)
        .map(|(x, y)| (*x as i32 - *y as i32).abs())
        .max()
        .unwrap();
    assert!(worst <= 1, "max difference {worst}");
    // Not a uniform frame.
    assert!(b[..(w * h) as usize].iter().any(|v| *v > 40));
}

#[test]
fn odd_sizes_fall_back_to_rgba() {
    let Some(mut r) = renderer(321, 181, FrameFormat::Yuv420p) else {
        return;
    };
    assert_eq!(r.frame_format(), FrameFormat::Rgba);
    let mut n = 0;
    r.render(&[0.0, 1000.0], &mut |f| {
        assert_eq!(f.len(), 321 * 181 * 4);
        n += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(n, 2);
}

#[test]
fn sink_errors_stop_rendering_and_renderer_recovers() {
    let Some(mut r) = renderer(128, 72, FrameFormat::Yuv420p) else {
        return;
    };
    let times: Vec<f64> = (0..20).map(|i| i as f64 * 100.0).collect();
    let mut seen = 0;
    let err = r
        .render(&times, &mut |_| {
            seen += 1;
            if seen == 3 {
                anyhow::bail!("encoder closed")
            } else {
                Ok(())
            }
        })
        .unwrap_err();
    assert!(err.to_string().contains("encoder closed"));
    assert_eq!(seen, 3);
    // Still usable.
    let mut n = 0;
    r.render(&times[..4], &mut |_| {
        n += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(n, 4);
    assert_eq!(r.render_image(500.0).unwrap().dimensions(), (128, 72));
}

#[test]
fn empty_skin_and_no_background_still_render() {
    let settings = RenderSettings {
        width: 160,
        height: 120,
        ..Default::default()
    };
    let r = match Renderer::new(sim(), Arc::new(Skin::empty()), None, settings) {
        Ok(r) => Some(r),
        Err(e) if format!("{e:#}").contains("no GPU adapter") => None,
        Err(e) => panic!("{e:#}"),
    };
    let Some(mut r) = r else { return };
    let sim = sim();
    // Slider bodies and text-based HUD need no skin textures.
    let img = r.render_image(sim.objects[4].start_time + 100.0).unwrap();
    assert!(img.pixels().any(|p| p.0[0] > 100));
}
