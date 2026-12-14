//! Run with `cargo run --release -p osu-encode --example nvenc_throughput`.

use std::time::Instant;

use anyhow::{Result, ensure};
use osu_encode::{Codec, Quality, VideoEncoder, VideoOptions};

fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (width, height) in [(1920, 1080), (3840, 2160)] {
        for format in ["yuv420p", "rgba"] {
            let output = dir.path().join(format!("{width}-{format}.mp4"));
            let options = VideoOptions {
                width,
                height,
                fps: 240,
                input_pix_fmt: format.into(),
                codec: Codec::H264,
                quality: Quality::Standard,
                hardware: true,
                output,
            };
            let pixels = (width * height) as usize;
            let bytes = if format == "rgba" {
                pixels * 4
            } else {
                pixels * 3 / 2
            };
            let mut frame: Vec<u8> = (0..bytes)
                .map(|i| ((i / 521 + i / 8191) % 192 + 32) as u8)
                .collect();
            let mut encoder = VideoEncoder::start(&options, None)?;
            ensure!(
                encoder.encoder_name() == "h264_nvenc",
                "NVENC unavailable, selected {}",
                encoder.encoder_name()
            );
            let frames = 480;
            let started = Instant::now();
            for i in 0..frames {
                let offset = i * (bytes / frames);
                frame[offset..offset + 8].fill(i as u8);
                encoder.write_frame(&frame)?;
            }
            encoder.finish()?;
            let elapsed = started.elapsed().as_secs_f64();
            let fps = frames as f64 / elapsed;
            println!(
                "{width}x{height} {format}: {fps:.1} fps, {:.1} MB/s",
                fps * bytes as f64 / 1e6
            );
        }
    }
    Ok(())
}
