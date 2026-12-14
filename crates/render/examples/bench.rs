//! Render + readback throughput (encoding excluded).
//!
//! ```text
//! cargo run --release -p osu-renderer --example bench [FRAMES]
//! ```
//! Renders the demo play at 60 fps (map time) at 1080p and 4K, in YUV 4:2:0
//! (what the encoder gets) and RGBA, and prints frames per second. The sink
//! reads one byte per 4 KiB page of every frame (so the data really reached
//! host memory); a second run copies whole frames into a buffer, as an
//! encoder pipe would. Then 1080p60 YUV with motion blur at 1, 4 and 8
//! sub-frames per frame.

use std::sync::Arc;
use std::time::Instant;

use osu_renderer::{FrameFormat, RenderSettings, Renderer, demo};

fn main() -> anyhow::Result<()> {
    let frames: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1200);
    let sim = Arc::new(demo::simulation());
    let skin = Arc::new(demo::skin());
    let bg = demo::background(1920, 1080);
    let start = sim.first_object_time() - 1000.0;
    let end = sim.last_object_time() + 1000.0;
    // Loop over the play so every frame has content.
    let times: Vec<f64> = (0..frames)
        .map(|i| start + (i as f64 * 1000.0 / 60.0) % (end - start))
        .collect();

    for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
        for format in [FrameFormat::Yuv420p, FrameFormat::Rgba] {
            let settings = RenderSettings {
                width: w,
                height: h,
                frame_format: format,
                player_name: Some("bench".into()),
                ..Default::default()
            };
            let mut r = Renderer::new(sim.clone(), skin.clone(), Some(bg.clone()), settings)?;
            if w == 1920 && format == FrameFormat::Yuv420p {
                let g = r.gpu_info();
                println!(
                    "GPU: {} ({}, {}), MSAA x{}",
                    g.name, g.backend, g.device_type, g.msaa_samples
                );
            }
            // Warm up (pipelines, allocations).
            r.render(&times[..60.min(times.len())], &mut |_| Ok(()))?;

            let mut checksum = 0u64;
            let t0 = Instant::now();
            r.render(&times, &mut |f| {
                for i in (0..f.len()).step_by(4096) {
                    checksum = checksum.wrapping_add(f[i] as u64);
                }
                Ok(())
            })?;
            let touch = frames as f64 / t0.elapsed().as_secs_f64();

            let mut copy = vec![0u8; format.frame_bytes(w, h)];
            let t0 = Instant::now();
            r.render(&times, &mut |f| {
                copy.copy_from_slice(f);
                Ok(())
            })?;
            let full = frames as f64 / t0.elapsed().as_secs_f64();
            println!(
                "{w}x{h} {:<8} {frames} frames: {touch:7.1} fps (render + readback), {full:7.1} fps (with full frame copy)  [{} MB/frame, checksum {checksum}]",
                format.ffmpeg_pix_fmt(),
                format.frame_bytes(w, h) as f64 / 1e6,
            );
        }
    }
    for samples in [1u32, 4, 8] {
        let settings = RenderSettings {
            motion_blur: samples,
            player_name: Some("bench".into()),
            ..Default::default()
        };
        let mut r = Renderer::new(sim.clone(), skin.clone(), Some(bg.clone()), settings)?;
        r.render(&times[..60.min(times.len())], &mut |_| Ok(()))?;
        let mut checksum = 0u64;
        let t0 = Instant::now();
        r.render(&times, &mut |f| {
            for i in (0..f.len()).step_by(4096) {
                checksum = checksum.wrapping_add(f[i] as u64);
            }
            Ok(())
        })?;
        let fps = frames as f64 / t0.elapsed().as_secs_f64();
        println!(
            "1920x1080 yuv420p  motion blur x{samples}: {fps:7.1} fps ({:7.1} sub-frames/s)  [checksum {checksum}]",
            fps * samples as f64
        );
    }
    Ok(())
}
