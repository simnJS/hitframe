use std::{fs, path::Path, process::Command, thread};

use anyhow::{Result, ensure};
use osu_encode::{ChunkedEncoder, Codec, Quality, VideoOptions};
use serde_json::Value;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 128;
const FPS: u32 = 240;

fn available(binary: &str) -> bool {
    Command::new(binary)
        .arg("-version")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn nvenc_available() -> bool {
    Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=160x128",
            "-frames:v",
            "1",
            "-c:v",
            "h264_nvenc",
            "-f",
            "null",
            "-",
        ])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn options(output: &Path, hardware: bool) -> VideoOptions {
    VideoOptions {
        width: WIDTH,
        height: HEIGHT,
        fps: FPS,
        input_pix_fmt: "yuv420p".into(),
        codec: Codec::H264,
        quality: Quality::Standard,
        hardware,
        stream_dir: None,
        output: output.into(),
    }
}

fn probe(output: &Path) -> Result<Value> {
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-show_packets",
            "-of",
            "json",
        ])
        .arg(output)
        .output()?;
    ensure!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    Ok(serde_json::from_slice(&probe.stdout)?)
}

fn check_join(hardware: bool, width: u32, height: u32, audio_samples: usize) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let output = dir.path().join("joined video.mp4");
    let audio = dir.path().join("audio.wav");
    let mut wav = hound::WavWriter::create(
        &audio,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..audio_samples {
        wav.write_sample((i % 80) as i16 * 200 - 8000)?;
    }
    wav.finalize()?;

    // Each chunk has a duration that the default MP4 movie timescale (ms)
    // cannot represent exactly. The final length must still be 19/240 s.
    let lengths = [7, 1, 11];
    let opts = VideoOptions {
        width,
        height,
        ..options(&output, hardware)
    };
    let (job, sinks) = ChunkedEncoder::start(&opts, Some(&audio), &lengths)?;
    let pixels = (width * height) as usize;
    thread::scope(|scope| {
        let mut start = 0;
        let mut workers = Vec::new();
        for (mut sink, count) in sinks.into_iter().zip(lengths) {
            let from = start;
            start += count;
            workers.push(scope.spawn(move || -> Result<()> {
                assert_eq!(
                    sink.encoder_name(),
                    if hardware { "h264_nvenc" } else { "libx264" }
                );
                let mut frame = vec![128; pixels * 3 / 2];
                for index in from..from + count {
                    frame[..pixels].fill(24 + index as u8 * 10);
                    sink.write_frame(&frame)?;
                }
                assert!(sink.write_frame(&frame).is_err());
                sink.finish()
            }));
        }
        for worker in workers {
            worker.join().unwrap()?;
        }
        Ok::<_, anyhow::Error>(())
    })?;
    job.finish()?;

    let info = probe(&output)?;
    let video = &info["streams"][0];
    assert_eq!(video["codec_name"], "h264");
    assert_eq!(video["codec_tag_string"], "avc1");
    assert_eq!(video["pix_fmt"], "yuv420p");
    assert_eq!(video["color_space"], "bt709");
    assert_eq!(video["nb_frames"], "19");
    assert_eq!(video["time_base"], "1/240");
    assert_eq!(video["duration_ts"], 19);
    assert_eq!(video["avg_frame_rate"], "240/1");
    let audio = &info["streams"][1];
    assert_eq!(audio["codec_name"], "aac");
    assert_eq!(audio["start_pts"], 0);
    assert_eq!(audio["time_base"], "1/48000");
    assert_eq!(audio["duration_ts"], 19 * 48_000 / FPS, "{info}");
    let video_time = 19.0 / f64::from(FPS);
    let movie_time: f64 = info["format"]["duration"].as_str().unwrap().parse()?;
    assert!((movie_time - video_time).abs() < 1e-6, "{info}");

    let packets: Vec<_> = info["packets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|packet| packet["codec_type"] == "video")
        .collect();
    assert_eq!(packets.len(), 19);
    for (i, packet) in packets.into_iter().enumerate() {
        assert_eq!(packet["pts"], i);
        assert_eq!(packet["dts"], i);
        assert_eq!(packet["duration"], 1);
        assert_eq!(
            packet["flags"].as_str().unwrap().contains('K'),
            [0, 7, 8].contains(&i),
            "{packet}"
        );
    }

    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-i"])
        .arg(&output)
        .args([
            "-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-",
        ])
        .output()?;
    assert!(
        decoded.status.success(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    let frame_bytes = pixels * 3 / 2;
    assert_eq!(decoded.stdout.len(), frame_bytes * 19);
    for (i, frame) in decoded.stdout.chunks_exact(frame_bytes).enumerate() {
        let expected = 24 + i as u8 * 10;
        assert!(
            frame[..pixels]
                .iter()
                .all(|&luma| luma.abs_diff(expected) <= 3),
            "decoded content changed at frame {i}"
        );
    }

    let bytes = fs::read(output)?;
    let atom = |name| bytes.windows(4).position(|bytes| bytes == name).unwrap();
    assert!(atom(b"moov") < atom(b"mdat"));
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

#[test]
fn joins_cpu_chunks_without_gaps_or_reordered_frames() -> Result<()> {
    if available("ffmpeg") && available("ffprobe") {
        // Check a padded track and a track trimmed to the last video frame.
        check_join(false, 1280, 720, 800)?;
        check_join(false, WIDTH, HEIGHT, 8000)?;
    }
    Ok(())
}

#[test]
fn joins_nvenc_chunks_without_gaps_or_reordered_frames() -> Result<()> {
    if available("ffmpeg") && available("ffprobe") && nvenc_available() {
        check_join(true, WIDTH, HEIGHT, 8000)?;
    }
    Ok(())
}

#[test]
fn incomplete_chunk_cannot_publish_or_replace_output() -> Result<()> {
    if !available("ffmpeg") {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let output = dir.path().join("replay.mp4");
    fs::write(&output, "existing file")?;
    let (job, mut sinks) = ChunkedEncoder::start(&options(&output, false), None, &[2])?;
    assert!(
        sinks
            .pop()
            .unwrap()
            .finish()
            .unwrap_err()
            .to_string()
            .contains("missing 2 frames")
    );
    assert!(job.finish().is_err());
    assert_eq!(fs::read_to_string(output)?, "existing file");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn failed_background_audio_cannot_replace_output() -> Result<()> {
    if !available("ffmpeg") {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let output = dir.path().join("replay.mp4");
    let missing = dir.path().join("missing.wav");
    fs::write(&output, "existing file")?;
    let (job, mut sinks) = ChunkedEncoder::start(&options(&output, false), Some(&missing), &[1])?;
    let mut sink = sinks.pop().unwrap();
    sink.write_frame(&[128; (WIDTH * HEIGHT * 3 / 2) as usize])?;
    sink.finish()?;

    let error = job.finish().unwrap_err().to_string();
    assert!(
        error.contains("encoding audio for the final MP4"),
        "{error}"
    );
    assert!(error.contains("missing.wav"), "{error}");
    assert_eq!(fs::read_to_string(output)?, "existing file");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}
