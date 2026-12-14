//! Where the render + encode time goes.
//!
//! ```text
//! cargo run --release -p osu-pipeline --example throughput [WIDTHxHEIGHT] [FRAMES] [CHUNKS]
//! ```
//! Renders the renderer's demo play (looped) at 60 fps into:
//! * nothing (GPU + readback only),
//! * one video encoder (ffmpeg, NVENC when available), then software,
//! * a chunked encoder of CHUNKS sessions (default 3), fed two ways: one
//!   renderer per chunk, each on its own thread (what the pipeline does), and
//!   a single renderer interleaving the chunks' frames into their sinks.
//!
//! and prints frames per second (encoder finish and chunk join included), and
//! the time spent blocked on the encoder.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use osu_pipeline::osu_encode::{ChunkedEncoder, Codec, Quality, VideoEncoder, VideoOptions};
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
    let chunks: usize = args
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3)
        .clamp(1, frames);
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
    let new_renderer = || {
        Renderer::new(
            sim.clone(),
            Arc::new(demo::skin()),
            Some(demo::background(w, h)),
            settings.clone(),
        )
    };
    let t0 = Instant::now();
    let mut r = new_renderer()?;
    println!(
        "{w}x{h}: renderer setup               {:7.2} s",
        t0.elapsed().as_secs_f64()
    );
    r.render(&times[..60], &mut |_| Ok(()))?;

    let t0 = Instant::now();
    r.render(&times, &mut |_| Ok(()))?;
    let fps = frames as f64 / t0.elapsed().as_secs_f64();
    println!("{w}x{h}: render + readback only      {fps:7.1} fps");

    let out = std::env::temp_dir().join(format!("osu-throughput-{}.mp4", std::process::id()));
    let pix_fmt = r.frame_format().ffmpeg_pix_fmt();
    let opts = |hardware| VideoOptions {
        width: w,
        height: h,
        fps: 60,
        input_pix_fmt: pix_fmt.into(),
        codec: Codec::H264,
        quality: Quality::Standard,
        hardware,
        output: out.clone(),
        stream_dir: None,
    };
    for hardware in [true, false] {
        let mut enc = VideoEncoder::start(&opts(hardware), None)?;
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

    let lens: Vec<u64> = (0..chunks)
        .map(|i| (frames / chunks + usize::from(i < frames % chunks)) as u64)
        .collect();
    let ranges: Vec<&[f64]> = {
        let mut rest = &times[..];
        lens.iter()
            .map(|&n| {
                let (a, b) = rest.split_at(n as usize);
                rest = b;
                a
            })
            .collect()
    };

    // One renderer per chunk, each on its own thread.
    let t0 = Instant::now();
    let mut renderers = thread::scope(|s| {
        let others: Vec<_> = (1..chunks).map(|_| s.spawn(new_renderer)).collect();
        let mut all = vec![new_renderer()];
        all.extend(others.into_iter().map(|h| h.join().unwrap()));
        all.into_iter().collect::<anyhow::Result<Vec<_>>>()
    })?;
    let setup = t0.elapsed();
    let (job, sinks) = ChunkedEncoder::start(&opts(true), None, &lens)?;
    let name = sinks[0].encoder_name().to_owned();
    let t0 = Instant::now();
    thread::scope(|s| {
        let handles: Vec<_> = renderers
            .iter_mut()
            .zip(sinks)
            .zip(&ranges)
            .map(|((r, mut sink), times)| {
                s.spawn(move || {
                    r.render(times, &mut |f| sink.write_frame(f))?;
                    sink.finish()
                })
            })
            .collect();
        handles
            .into_iter()
            .try_for_each(|h| h.join().expect("render thread"))
    })?;
    let rendered = t0.elapsed();
    job.finish()?;
    let total = t0.elapsed();
    println!(
        "{w}x{h}: {chunks} renderers -> {chunks} chunks ({name}) {:7.1} fps  (setup {:.2} s in parallel; render {:.2} s, join {:.2} s)",
        frames as f64 / total.as_secs_f64(),
        setup.as_secs_f64(),
        rendered.as_secs_f64(),
        (total - rendered).as_secs_f64(),
    );
    drop(renderers);

    // One renderer, the chunks' frames interleaved.
    let (job, mut sinks) = ChunkedEncoder::start(&opts(true), None, &lens)?;
    let mut order = Vec::with_capacity(frames);
    let mut interleaved = Vec::with_capacity(frames);
    for j in 0..ranges[0].len() {
        for (i, range) in ranges.iter().enumerate() {
            if let Some(&t) = range.get(j) {
                order.push(i);
                interleaved.push(t);
            }
        }
    }
    let mut next = order.iter();
    let mut blocked = Duration::ZERO;
    let t0 = Instant::now();
    r.render(&interleaved, &mut |f| {
        let t = Instant::now();
        sinks[*next.next().expect("one sink per frame")].write_frame(f)?;
        blocked += t.elapsed();
        Ok(())
    })?;
    let rendered = t0.elapsed();
    for sink in sinks {
        sink.finish()?;
    }
    job.finish()?;
    let total = t0.elapsed();
    println!(
        "{w}x{h}: 1 renderer -> {chunks} chunks interleaved {:7.1} fps  (render {:.2} s, {:.2} s of it in write_frame; finish + join {:.2} s)",
        frames as f64 / total.as_secs_f64(),
        rendered.as_secs_f64(),
        blocked.as_secs_f64(),
        (total - rendered).as_secs_f64(),
    );
    let _ = std::fs::remove_file(&out);
    Ok(())
}
