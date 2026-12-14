//! Exercise the public encoder APIs. For the representative clip, quality
//! metrics and configuration sweep, run encoding_matrix.py in this directory.

use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use osu_encode::{ChunkedEncoder, Codec, Quality, VideoEncoder, VideoOptions};

const FRAMES_PER_CHUNK: u64 = 480;

fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Optionally retain the MP4s for playback checks.
    let output_arg = std::env::args_os().nth(1);
    let output_dir = output_arg.as_deref().map_or_else(|| dir.path(), Path::new);

    for (width, height, fps, format) in [
        (1920, 1080, 60, "yuv420p"),
        (1920, 1080, 240, "yuv420p"),
        (3840, 2160, 60, "yuv420p"),
        (3840, 2160, 240, "yuv420p"),
        (1920, 1080, 240, "rgba"),
        (3840, 2160, 240, "rgba"),
    ] {
        let pixels = (width * height) as usize;
        let bytes = if format == "rgba" {
            pixels * 4
        } else {
            pixels * 3 / 2
        };
        let frame: Vec<u8> = (0..bytes)
            .map(|i| ((i / 521 + i / 8191) % 192 + 32) as u8)
            .collect();
        let counts: &[usize] = if format == "rgba" {
            &[1]
        } else {
            &[1, 2, 3, 4]
        };
        for &sessions in counts {
            let options = VideoOptions {
                width,
                height,
                fps,
                input_pix_fmt: format.into(),
                codec: Codec::H264,
                quality: Quality::Standard,
                hardware: true,
                stream_dir: None,
                output: output_dir.join(format!("{height}p-{fps}-{format}-{sessions}.mp4")),
            };
            let mut timings = [
                run(&options, &frame, sessions)?,
                run(&options, &frame, sessions)?,
                run(&options, &frame, sessions)?,
            ];
            timings.sort_unstable();
            let speed = |duration: Duration| {
                (FRAMES_PER_CHUNK * sessions as u64) as f64 / duration.as_secs_f64()
            };
            let [fastest, median, slowest] = timings.map(speed);
            println!(
                "{height}p{fps} {format} {sessions} session(s) | {median:.1} fps | {slowest:.1}–{fastest:.1} fps"
            );
        }
    }
    Ok(())
}

fn run(options: &VideoOptions, frame: &[u8], sessions: usize) -> Result<Duration> {
    let started = Instant::now();
    if sessions == 1 {
        let mut encoder = VideoEncoder::start(options, None)?;
        ensure!(encoder.encoder_name() == "h264_nvenc", "NVENC unavailable");
        write_frames(frame.to_vec(), 0, |frame| encoder.write_frame(frame))?;
        encoder.finish()?;
    } else {
        let (job, sinks) = ChunkedEncoder::start(options, None, &vec![FRAMES_PER_CHUNK; sessions])?;
        thread::scope(|scope| {
            let workers: Vec<_> = sinks
                .into_iter()
                .enumerate()
                .map(|(index, mut sink)| {
                    scope.spawn(move || {
                        ensure!(sink.encoder_name() == "h264_nvenc", "NVENC unavailable");
                        write_frames(frame.to_vec(), index, |frame| sink.write_frame(frame))?;
                        sink.finish()
                    })
                })
                .collect();
            for worker in workers {
                worker.join().expect("benchmark worker panicked")?;
            }
            Ok::<_, anyhow::Error>(())
        })?;
        job.finish()?;
    }
    Ok(started.elapsed())
}

fn write_frames(
    mut frame: Vec<u8>,
    chunk: usize,
    mut write: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let stride = frame.len() / FRAMES_PER_CHUNK as usize;
    for i in 0..FRAMES_PER_CHUNK as usize {
        let offset = i * stride;
        frame[offset..offset + 8].fill((i + chunk * 37) as u8);
        write(&frame)?;
    }
    Ok(())
}
