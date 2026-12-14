use std::{
    fs,
    io::Write,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use osu_encode::{ChunkSink, ChunkedEncoder, Codec, Quality, VideoEncoder, VideoOptions};
use serde_json::Value;

const W: u32 = 160;
const H: u32 = 128;
const FPS: u32 = 30;

fn available(binary: &str) -> bool {
    Command::new(binary)
        .arg("-version")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn options(root: &Path) -> VideoOptions {
    VideoOptions {
        width: W,
        height: H,
        fps: FPS,
        input_pix_fmt: "yuv420p".into(),
        codec: Codec::H264,
        quality: Quality::Standard,
        hardware: false,
        output: root.join("video.mp4"),
        stream_dir: Some(root.join("stream folder")),
    }
}

fn audio(path: &Path, samples: usize) -> Result<()> {
    let mut wav = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..samples {
        let frequency = 373.0 + 73.0 * (i / 48_000) as f64;
        let sample = (i as f64 * frequency * std::f64::consts::TAU / 48_000.0).sin() * 5000.0;
        wav.write_sample(sample as i16)?;
    }
    wav.finalize()?;
    Ok(())
}

fn write_frames(count: usize, luma: u8, mut write: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let pixels = (W * H) as usize;
    let mut frame = vec![128; pixels * 3 / 2];
    frame[..pixels].fill(luma);
    for _ in 0..count {
        write(&frame)?;
    }
    Ok(())
}

fn finish_chunk(mut sink: ChunkSink, frames: usize, luma: u8) -> Result<()> {
    write_frames(frames, luma, |frame| sink.write_frame(frame))?;
    sink.finish()
}

fn check_playlist_header(playlist: &str) {
    assert!(playlist.starts_with("#EXTM3U\n"));
    assert!(
        playlist.lines().all(|line| line == line.trim_start()),
        "playlist contains leading whitespace:\n{playlist}"
    );
    for tag in [
        "#EXT-X-MEDIA-SEQUENCE:0",
        "#EXT-X-PLAYLIST-TYPE:EVENT",
        "#EXT-X-INDEPENDENT-SEGMENTS",
    ] {
        assert!(playlist.lines().any(|line| line == tag), "missing {tag}");
    }
}

fn wait_for_segments(path: &Path, count: usize) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Ok(playlist) = fs::read_to_string(path)
            && playlist.matches("#EXTINF:").count() >= count
        {
            check_playlist_header(&playlist);
            assert!(!playlist.contains("#EXT-X-ENDLIST"));
            return Ok(playlist);
        }
        ensure!(
            Instant::now() < deadline,
            "timed out waiting for {count} HLS segments"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn probe(path: &Path) -> Result<Value> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn check_outputs(opts: &VideoOptions, frames: usize, durations: &[f64]) -> Result<()> {
    let root = opts.stream_dir.as_deref().unwrap();
    let path = root.join("stream.m3u8");
    let playlist = fs::read_to_string(&path)?;
    check_playlist_header(&playlist);
    assert!(playlist.ends_with("#EXT-X-ENDLIST\n"));
    let expected = frames as f64 / f64::from(opts.fps);
    let lengths: Vec<f64> = playlist
        .lines()
        .filter_map(|line| line.strip_prefix("#EXTINF:"))
        .map(|line| line.trim_end_matches(',').parse::<f64>())
        .collect::<Result<_, _>>()?;
    assert_eq!(lengths.len(), durations.len(), "{playlist}");
    for (actual, target) in lengths.iter().zip(durations) {
        assert!((actual - target).abs() <= 1e-6, "{playlist}");
    }
    assert!((lengths.iter().sum::<f64>() - expected).abs() < 3e-6);
    let maps: Vec<_> = playlist
        .lines()
        .filter_map(|line| line.strip_prefix("#EXT-X-MAP:URI=\""))
        .collect();
    let mut init = Vec::new();
    for line in playlist.lines() {
        if let Some(name) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            init = fs::read(root.join(name.trim_end_matches('"')))?;
        } else if line.ends_with(".m4s") {
            // The init section and each individual media fragment must be
            // decodable from its first video packet, even when sought to directly.
            let mut fragment = tempfile::Builder::new().suffix(".mp4").tempfile()?;
            fragment.write_all(&init)?;
            fragment.write_all(&fs::read(root.join(line))?)?;
            let packets = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_packets",
                    "-show_entries",
                    "packet=codec_type,flags",
                    "-of",
                    "json",
                ])
                .arg(fragment.path())
                .output()?;
            assert!(
                packets.status.success(),
                "{}",
                String::from_utf8_lossy(&packets.stderr)
            );
            let data: Value = serde_json::from_slice(&packets.stdout)?;
            let packets = data["packets"]
                .as_array()
                .context("missing fragment packets")?;
            let first = packets
                .iter()
                .find(|packet| packet["codec_type"] == "video")
                .context("missing video in fragment")?;
            assert!(first["flags"].as_str().unwrap().contains('K'), "{line}");
            assert!(
                packets.iter().any(|packet| packet["codec_type"] == "audio"),
                "{line}"
            );
        }
    }
    assert_eq!(
        playlist.matches("#EXT-X-DISCONTINUITY\n").count(),
        maps.len() - 1
    );

    for path in [&path, &opts.output] {
        let stats = probe(path)?;
        let video = &stats["streams"][0];
        let audio = &stats["streams"][1];
        assert_eq!(video["codec_name"], "h264");
        assert_eq!(
            video["nb_read_frames"],
            frames.to_string(),
            "{}",
            path.display()
        );
        assert_eq!(audio["codec_name"], "aac");
        assert!(
            audio["nb_read_frames"]
                .as_str()
                .context("missing decoded audio")?
                .parse::<u64>()?
                > 0
        );
        let duration = stats["format"]["duration"]
            .as_str()
            .unwrap()
            .parse::<f64>()?;
        assert!((duration - expected).abs() <= 1024.0 / 48_000.0, "{stats}");
    }
    let bytes = fs::read(&opts.output)?;
    let atom = |name| bytes.windows(4).position(|bytes| bytes == name).unwrap();
    assert!(atom(b"moov") < atom(b"mdat"));
    Ok(())
}

#[test]
fn short_high_fps_chapters_keep_exact_frame_counts() -> Result<()> {
    if !available("ffmpeg") || !available("ffprobe") {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let mut opts = options(dir.path());
    opts.fps = 240;
    let sound = dir.path().join("sound.wav");
    audio(&sound, 48_000)?;
    let lengths = [7, 1, 11];
    let (job, sinks) = ChunkedEncoder::start(&opts, Some(&sound), &lengths)?;
    for (sink, frames) in sinks.into_iter().zip(lengths) {
        finish_chunk(sink, frames as usize, 100)?;
    }
    job.finish()?;
    check_outputs(&opts, 19, &[7.0 / 240.0, 1.0 / 240.0, 11.0 / 240.0])
}

#[test]
fn single_hls_grows_before_the_final_mp4_is_written() -> Result<()> {
    if !available("ffmpeg") || !available("ffprobe") {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let opts = options(dir.path());
    let sound = dir.path().join("sound.wav");
    audio(&sound, 12_000)?;
    let path = opts.stream_dir.as_ref().unwrap().join("stream.m3u8");
    let mut encoder = VideoEncoder::start(&opts, Some(&sound))?;
    write_frames(69, 60, |frame| encoder.write_frame(frame))?;
    let first = wait_for_segments(&path, 1)?;
    assert_eq!(first.matches("#EXTINF:").count(), 1);
    write_frames(30, 90, |frame| encoder.write_frame(frame))?;
    assert!(wait_for_segments(&path, 2)?.starts_with(&first));
    assert!(!opts.output.exists());
    write_frames(2, 120, |frame| encoder.write_frame(frame))?;
    encoder.finish()?;
    check_outputs(&opts, 101, &[1.0, 1.0, 1.0, 11.0 / 30.0])
}

#[test]
fn chunked_hls_waits_for_earlier_chunks_and_publishes_during_rendering() -> Result<()> {
    if !available("ffmpeg") || !available("ffprobe") {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let opts = options(dir.path());
    let sound = dir.path().join("sound.wav");
    audio(&sound, 128_000)?;
    let root = opts.stream_dir.as_ref().unwrap();
    let path = root.join("stream.m3u8");
    let (job, sinks) = ChunkedEncoder::start(&opts, Some(&sound), &[77, 29, 48])?;
    let [mut first, second, third]: [ChunkSink; 3] =
        sinks.try_into().ok().context("expected three sinks")?;
    finish_chunk(third, 48, 150)?;
    finish_chunk(second, 29, 100)?;
    assert!(!path.exists(), "later chunks appeared before the first");
    write_frames(68, 60, |frame| first.write_frame(frame))?;
    let partial = wait_for_segments(&path, 1)?;
    assert_eq!(partial.matches("#EXT-X-MAP:").count(), 1);
    assert!(!opts.output.exists());
    finish_chunk(first, 9, 60)?;
    let continued = wait_for_segments(&path, 6)?;
    assert!(continued.starts_with(&partial));
    job.finish()?;
    check_outputs(
        &opts,
        154,
        &[1.0, 1.0, 17.0 / 30.0, 29.0 / 30.0, 1.0, 18.0 / 30.0],
    )?;
    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&path)
        .args([
            "-map",
            "0:v:0",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()?;
    ensure!(
        decoded.status.success(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    let bytes = (W * H) as usize * 3 / 2;
    assert_eq!(decoded.stdout.len(), 154 * bytes);
    for (index, frame) in decoded.stdout.chunks_exact(bytes).enumerate() {
        let expected = if index < 77 {
            60
        } else if index < 106 {
            100
        } else {
            150
        };
        assert!(
            frame[0].abs_diff(expected) <= 3,
            "video order changed at frame {index}"
        );
    }
    Ok(())
}
