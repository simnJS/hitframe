//! Compare the same NVENC workload with and without progressive playback.
//! cargo run --release -p osu-encode --example live_throughput

use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use osu_encode::{ChunkedEncoder, Codec, Quality, VideoEncoder, VideoOptions};

const FRAMES: u64 = 480;
const TRIALS: usize = 3;

struct Timing {
    elapsed: Duration,
    tail: Duration,
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let height_filter: Option<u32> = args.next().map(|arg| arg.parse()).transpose()?;
    let session_filter: Option<usize> = args.next().map(|arg| arg.parse()).transpose()?;
    ensure!(
        height_filter.is_none_or(|height| matches!(height, 1080 | 2160))
            && session_filter.is_none_or(|sessions| matches!(sessions, 1 | 3))
            && args.next().is_none(),
        "usage: live_throughput [1080|2160] [1|3]"
    );
    let dir = tempfile::tempdir()?;
    let audio = dir.path().join("audio.wav");
    let mut wav = hound::WavWriter::create(
        &audio,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..48_000 * 24 {
        let phase = i as f32 * std::f32::consts::TAU / 48_000.0;
        wav.write_sample((5000.0 * (phase * 373.0).sin()) as i16)?;
        wav.write_sample((4000.0 * (phase * 541.0).sin()) as i16)?;
    }
    wav.finalize()?;

    for (width, height) in [(1920, 1080), (3840, 2160)] {
        if height_filter.is_some_and(|filter| height != filter) {
            continue;
        }
        let bytes = (width * height) as usize * 3 / 2;
        let frame: Vec<u8> = (0..bytes)
            .map(|i| ((i / 521 + i / 8191) % 192 + 32) as u8)
            .collect();
        for sessions in [1, 3] {
            if session_filter.is_some_and(|filter| sessions != filter) {
                continue;
            }
            let mut plain = Vec::new();
            let mut live = Vec::new();
            for _ in 0..TRIALS {
                for (enabled, trials) in [(false, &mut plain), (true, &mut live)] {
                    let scratch = tempfile::tempdir_in(dir.path())?;
                    let opts = VideoOptions {
                        width,
                        height,
                        fps: 60,
                        input_pix_fmt: "yuv420p".into(),
                        codec: Codec::H264,
                        quality: Quality::Standard,
                        hardware: true,
                        output: scratch.path().join("replay.mp4"),
                        stream_dir: enabled.then(|| scratch.path().join("stream")),
                    };
                    trials.push(run(&opts, &audio, &frame, sessions)?);
                }
            }
            for (enabled, trials) in [(false, plain), (true, live)] {
                let mut fps = trials
                    .iter()
                    .map(|t| (FRAMES * sessions as u64) as f64 / t.elapsed.as_secs_f64())
                    .collect::<Vec<_>>();
                let mut tails = trials
                    .iter()
                    .map(|t| t.tail.as_secs_f64())
                    .collect::<Vec<_>>();
                fps.sort_by(f64::total_cmp);
                tails.sort_by(f64::total_cmp);
                println!(
                    "{height}p60 {sessions} session(s) HLS={enabled} | {:.1} fps | {:.1}–{:.1} fps | {:.3} s tail",
                    fps[1], fps[0], fps[2], tails[1]
                );
            }
        }
    }
    Ok(())
}

fn run(opts: &VideoOptions, audio: &Path, frame: &[u8], sessions: usize) -> Result<Timing> {
    let started = Instant::now();
    let fed = if sessions == 1 {
        let mut encoder = VideoEncoder::start(opts, Some(audio))?;
        ensure!(encoder.encoder_name() == "h264_nvenc", "NVENC unavailable");
        feed(frame, 0, |frame| encoder.write_frame(frame))?;
        let fed = Instant::now();
        encoder.finish()?;
        fed
    } else {
        let (job, sinks) = ChunkedEncoder::start(opts, Some(audio), &vec![FRAMES; sessions])?;
        let fed = thread::scope(|scope| {
            let workers: Vec<_> = sinks
                .into_iter()
                .enumerate()
                .map(|(index, mut sink)| {
                    scope.spawn(move || {
                        ensure!(sink.encoder_name() == "h264_nvenc", "NVENC unavailable");
                        feed(frame, index, |frame| sink.write_frame(frame))?;
                        let fed = Instant::now();
                        sink.finish()?;
                        Ok(fed)
                    })
                })
                .collect();
            workers
                .into_iter()
                .try_fold(started, |latest, worker| -> Result<_> {
                    Ok(latest.max(worker.join().expect("benchmark worker panicked")?))
                })
        })?;
        job.finish()?;
        fed
    };
    let finished = Instant::now();
    Ok(Timing {
        elapsed: finished.duration_since(started),
        tail: finished.duration_since(fed),
    })
}

fn feed(frame: &[u8], chunk: usize, mut write: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut frame = frame.to_vec();
    let stride = frame.len() / FRAMES as usize;
    for i in 0..FRAMES as usize {
        let offset = i * stride;
        frame[offset..offset + 8].fill((i + chunk * 37) as u8);
        write(&frame)?;
    }
    Ok(())
}
