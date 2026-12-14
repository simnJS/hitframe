//! Where the render + encode time goes.
//!
//! ```text
//! cargo run --release -p osu-pipeline --example throughput [WIDTHxHEIGHT] [FRAMES]
//! ```
//! Renders the renderer's demo play (looped) at 60 fps into: nothing (GPU +
//! readback only), the video encoder (ffmpeg, NVENC when available), and
//! prints frames per second and the time the render loop spent blocked on
//! the encoder.

use std::sync::Arc;
use std::time::{Duration, Instant};

use osu_pipeline::osu_encode::{Codec, Quality, VideoEncoder, VideoOptions};
use osu_pipeline::osu_renderer::{RenderSettings, Renderer, demo};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (w, h) = args
        .next()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1920u32, 1080u32));
    let frames: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(3000);
    let sim = Arc::new(demo::simulation());
    let start = sim.first_object_time() - 1000.0;
    let end = sim.last_object_time() + 1000.0;
    let times: Vec<f64> = (0..frames)
        .map(|i| start + (i as f64 * 1000.0 / 60.0) % (end - start))
        .collect();
    let settings = RenderSettings {
        width: w,
        height: h,
        ..Default::default()
    };
    let mut r = Renderer::new(
        sim.clone(),
        Arc::new(demo::skin()),
        Some(demo::background(w, h)),
        settings,
    )?;
    r.render(&times[..60], &mut |_| Ok(()))?;

    let t0 = Instant::now();
    r.render(&times, &mut |_| Ok(()))?;
    let fps = frames as f64 / t0.elapsed().as_secs_f64();
    println!("{w}x{h}: render + readback only      {fps:7.1} fps");

    let out = std::env::temp_dir().join(format!("osu-throughput-{}.mp4", std::process::id()));
    for hardware in [true, false] {
        let opts = VideoOptions {
            width: w,
            height: h,
            fps: 60,
            input_pix_fmt: r.frame_format().ffmpeg_pix_fmt().into(),
            codec: Codec::H264,
            quality: Quality::Standard,
            hardware,
            output: out.clone(),
            stream_dir: None,
        };
        let mut enc = VideoEncoder::start(&opts, None)?;
        let name = enc.encoder_name().to_owned();
        let mut blocked = Duration::ZERO;
        let t0 = Instant::now();
        r.render(&times, &mut |f| {
            let t = Instant::now();
            enc.write_frame(f)?;
            blocked += t.elapsed();
            Ok(())
        })?;
        let rendered = t0.elapsed();
        enc.finish()?;
        let total = t0.elapsed();
        println!(
            "{w}x{h}: render + encode ({name:<10}) {:7.1} fps  (loop {:.2} s, {:.2} s of it in write_frame; finish {:.2} s)",
            frames as f64 / total.as_secs_f64(),
            rendered.as_secs_f64(),
            blocked.as_secs_f64(),
            (total - rendered).as_secs_f64(),
        );
    }
    let _ = std::fs::remove_file(&out);
    Ok(())
}
