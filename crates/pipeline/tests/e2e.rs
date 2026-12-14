//! End-to-end renders, checked with ffprobe.
//!
//! * `demo_play_to_mp4`: the renderer's synthetic play, one second, at a small
//!   size (skipped without ffmpeg or a GPU adapter).
//! * `chunked_render_matches_a_single_session`: 6 s of it in 3 chunks, frame
//!   by frame against one encoder session; `chunked_render_publishes_a_live_stream`:
//!   the same with a live HLS stream.
//! * The SAD! replay tests are `#[ignore]`d (they need the beatmap set from
//!   `./scripts/fetch-testdata.sh` and take a few seconds):
//!   `cargo test --release -p osu-pipeline -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use osu_pipeline::{
    Play, Progress, RenderJob, RenderOptions, Stage, VideoJob, osu_renderer::demo, osu_skin::Skin,
};
use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn tools_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|out| out.status.success())
    })
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("osu-pipeline-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn probe(path: &Path) -> Value {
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
        .output()
        .expect("running ffprobe");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn stream<'a>(probe: &'a Value, kind: &str) -> &'a Value {
    probe["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["codec_type"] == kind)
        .unwrap_or_else(|| panic!("no {kind} stream: {probe}"))
}

fn num(v: &Value) -> f64 {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or(v.as_f64())
        .unwrap_or(f64::NAN)
}

/// Check the MP4: H.264 `w`x`h` at `fps` with `frames` frames, AAC stereo
/// audio as long as the video.
fn check_video(path: &Path, w: u32, h: u32, fps: u32, frames: u64) {
    let p = probe(path);
    let v = stream(&p, "video");
    assert_eq!(v["codec_name"], "h264", "{v}");
    assert_eq!(
        (v["width"].as_u64(), v["height"].as_u64()),
        (Some(w as u64), Some(h as u64))
    );
    assert_eq!(v["r_frame_rate"], format!("{fps}/1"));
    assert_eq!(v["pix_fmt"], "yuv420p");
    assert_eq!(num(&v["nb_read_frames"]) as u64, frames, "{v}");
    let a = stream(&p, "audio");
    assert_eq!(a["codec_name"], "aac");
    assert_eq!(a["channels"].as_u64(), Some(2));
    let video_s = frames as f64 / fps as f64;
    let audio_s = num(&a["duration"]);
    assert!(
        (audio_s - video_s).abs() < 0.5,
        "audio {audio_s} s, video {video_s} s"
    );
}

fn progress_checker() -> (
    impl FnMut(&Progress),
    std::rc::Rc<std::cell::RefCell<Vec<Progress>>>,
) {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let s = seen.clone();
    (move |p: &Progress| s.borrow_mut().push(p.clone()), seen)
}

#[test]
fn demo_play_to_mp4() {
    if !tools_available() {
        eprintln!("skipped: ffmpeg / ffprobe not found");
        return;
    }
    let dir = scratch("demo");
    let mut sim = demo::simulation();
    let first = sim.first_object_time();
    // A hitsound on the first hit, so the audio track is not silent.
    sim.hitsounds.push(osu_pipeline::osu_sim::HitsoundEvent {
        time: first,
        kind: osu_pipeline::osu_sim::HitsoundKind::Hit,
        samples: sim.objects[0].samples.clone(),
    });
    let play = Play {
        sim: Arc::new(sim),
        skin: Skin::builtin_arc(),
        background: Some(demo::background(320, 180)),
        beatmap_dir: None,
        player_name: Some("e2e".into()),
    };
    let mut options = RenderOptions::default();
    options.render.width = 320;
    options.render.height = 180;
    options.render.fps = 30;
    let job = VideoJob {
        output: dir.join("demo.mp4"),
        thumbnail: Some(dir.join("thumb.jpg")),
        stream_dir: None,
        work_dir: dir.join("work"),
        options,
        map_time_range: Some((first - 500.0, first + 500.0)),
        chunks: None,
    };
    let (mut on_progress, seen) = progress_checker();
    let result = osu_pipeline::render_play(&play, &job, &mut on_progress, &AtomicBool::new(false));
    let summary = match result {
        Err(e) if format!("{e:#}").contains("no GPU adapter") => {
            eprintln!("skipped: {e:#}");
            return;
        }
        r => r.unwrap(),
    };
    assert_eq!(summary.frames, 30);
    check_video(&job.output, 320, 180, 30, 30);
    let thumb = image::open(dir.join("thumb.jpg")).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (320, 180));
    assert!(
        !dir.join("work/audio.wav").exists(),
        "audio track left behind"
    );
    let seen = seen.borrow();
    let rendering: Vec<_> = seen
        .iter()
        .filter(|p| p.stage == Stage::Rendering)
        .collect();
    assert!(rendering.iter().all(|p| p.frames_total == 30));
    assert_eq!(rendering.last().unwrap().frames_done, 30);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The luma planes of every frame of `path` (`w`x`h`).
fn decode_luma(path: &Path, w: usize, h: usize) -> Vec<Vec<u8>> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .output()
        .expect("running ffmpeg");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout.len() % (w * h), 0);
    out.stdout.chunks(w * h).map(<[u8]>::to_vec).collect()
}

/// Mean absolute difference of two frames.
fn mad(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| u64::from(x.abs_diff(y)))
        .sum();
    sum as f64 / a.len() as f64
}

#[test]
fn chunked_render_matches_a_single_session() {
    if !tools_available() {
        eprintln!("skipped: ffmpeg / ffprobe not found");
        return;
    }
    let dir = scratch("chunks");
    let sim = demo::simulation();
    let first = sim.first_object_time();
    let play = Play {
        sim: Arc::new(sim),
        skin: Skin::builtin_arc(),
        background: Some(demo::background(320, 180)),
        beatmap_dir: None,
        player_name: Some("e2e".into()),
    };
    let mut options = RenderOptions::default();
    options.render.width = 320;
    options.render.height = 180;
    options.render.fps = 30;
    // 6 s: 3 chunks of 60 frames.
    let render = |name: &str, chunks: u64| {
        let job = VideoJob {
            output: dir.join(format!("{name}.mp4")),
            thumbnail: Some(dir.join(format!("{name}.jpg"))),
            stream_dir: None,
            work_dir: dir.join(format!("work-{name}")),
            options: options.clone(),
            map_time_range: Some((first - 500.0, first + 5500.0)),
            chunks: Some(chunks),
        };
        let (mut on_progress, seen) = progress_checker();
        let summary =
            osu_pipeline::render_play(&play, &job, &mut on_progress, &AtomicBool::new(false))?;
        let seen = seen.borrow();
        let last = seen.iter().rfind(|p| p.stage == Stage::Rendering).unwrap();
        assert_eq!((last.frames_done, last.frames_total), (180, 180));
        assert!(seen.windows(2).all(|w| w[0].fraction <= w[1].fraction));
        anyhow::Ok((job, summary))
    };
    let (single, summary) = match render("single", 1) {
        Err(e) if format!("{e:#}").contains("no GPU adapter") => {
            eprintln!("skipped: {e:#}");
            return;
        }
        r => r.unwrap(),
    };
    assert!(
        !summary
            .timings
            .iter()
            .any(|(name, _)| name.contains("chunk 1"))
    );
    let (chunked, summary) = render("chunked", 3).unwrap();
    assert_eq!(summary.frames, 180);
    assert!(
        summary
            .timings
            .iter()
            .any(|(name, _)| name == "chunk 2 (render + encode)"),
        "{:?}",
        summary.timings
    );
    for job in [&single, &chunked] {
        check_video(&job.output, 320, 180, 30, 180);
        let duration = num(&probe(&job.output)["format"]["duration"]);
        assert!((duration - 6.0).abs() < 0.05, "{duration}");
        assert!(job.thumbnail.as_ref().unwrap().exists());
    }
    // Every frame of the chunked video is the single session's frame at the
    // same index (lossy encodings: close, and closer than its neighbours
    // around the chunk boundaries).
    let a = decode_luma(&single.output, 320, 180);
    let b = decode_luma(&chunked.output, 320, 180);
    assert_eq!((a.len(), b.len()), (180, 180));
    for i in 0..180 {
        let d = mad(&a[i], &b[i]);
        assert!(d < 1.5, "frame {i} differs by {d}");
    }
    for i in [58, 59, 60, 61, 118, 119, 120, 121] {
        let same = mad(&a[i], &b[i]);
        for j in [i - 1, i + 1] {
            let other = mad(&a[j], &b[i]);
            assert!(
                same < other,
                "chunked frame {i}: {same} vs single frame {j}: {other}"
            );
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Check the finished live stream in `dir`: a complete EVENT playlist
/// (ENDLIST), one chapter per chunk, `frames` video frames and audio.
fn check_stream(dir: &Path, frames: u64, chunks: usize) {
    let playlist = std::fs::read_to_string(dir.join("stream.m3u8")).unwrap();
    let lines: Vec<&str> = playlist.lines().collect();
    assert_eq!(lines.first(), Some(&"#EXTM3U"), "{playlist}");
    assert!(lines.contains(&"#EXT-X-PLAYLIST-TYPE:EVENT"), "{playlist}");
    assert_eq!(lines.last(), Some(&"#EXT-X-ENDLIST"), "{playlist}");
    let count = |tag: &str| lines.iter().filter(|l| l.starts_with(tag)).count();
    assert_eq!(count("#EXT-X-MAP:"), chunks, "{playlist}");
    assert_eq!(count("#EXT-X-DISCONTINUITY"), chunks - 1, "{playlist}");
    assert!(count("#EXTINF:") >= chunks, "{playlist}");
    let p = probe(&dir.join("stream.m3u8"));
    let v = stream(&p, "video");
    assert_eq!(v["codec_name"], "h264", "{v}");
    assert_eq!(num(&v["nb_read_frames"]) as u64, frames, "{v}");
    assert_eq!(stream(&p, "audio")["codec_name"], "aac");
}

#[test]
fn chunked_render_publishes_a_live_stream() {
    if !tools_available() {
        eprintln!("skipped: ffmpeg / ffprobe not found");
        return;
    }
    let dir = scratch("stream");
    let sim = demo::simulation();
    let first = sim.first_object_time();
    let play = Play {
        sim: Arc::new(sim),
        skin: Skin::builtin_arc(),
        background: Some(demo::background(320, 180)),
        beatmap_dir: None,
        player_name: Some("e2e".into()),
    };
    let mut options = RenderOptions::default();
    options.render.width = 320;
    options.render.height = 180;
    options.render.fps = 30;
    let job = VideoJob {
        output: dir.join("video.mp4"),
        thumbnail: None,
        stream_dir: Some(dir.join("stream")),
        work_dir: dir.join("work"),
        options,
        map_time_range: Some((first - 500.0, first + 5500.0)),
        chunks: Some(3),
    };
    match osu_pipeline::render_play(&play, &job, &mut |_| {}, &AtomicBool::new(false)) {
        Err(e) if format!("{e:#}").contains("no GPU adapter") => {
            eprintln!("skipped: {e:#}");
            return;
        }
        r => assert_eq!(r.unwrap().frames, 180),
    }
    check_video(&job.output, 320, 180, 30, 180);
    check_stream(&dir.join("stream"), 180, 3);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Renders at once in one process, as the server runs them: 3 videos of 3
/// chunks each, so 9 renderers set up and drawing on as many threads.
#[test]
fn concurrent_chunked_renders() {
    if !tools_available() {
        eprintln!("skipped: ffmpeg / ffprobe not found");
        return;
    }
    let dir = scratch("concurrent");
    let sim = demo::simulation();
    let first = sim.first_object_time();
    let play = Play {
        sim: Arc::new(sim),
        skin: Skin::builtin_arc(),
        background: Some(demo::background(320, 180)),
        beatmap_dir: None,
        player_name: None,
    };
    let mut options = RenderOptions::default();
    options.render.width = 320;
    options.render.height = 180;
    options.render.fps = 30;
    // The GPU renderers are under test: 9 NVENC sessions at once (plus other
    // tests') can exceed the driver's session limit.
    options.hardware_encoding = false;
    let results: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..3)
            .map(|i| {
                let job = VideoJob {
                    output: dir.join(format!("video-{i}.mp4")),
                    thumbnail: None,
                    stream_dir: Some(dir.join(format!("stream-{i}"))),
                    work_dir: dir.join(format!("work-{i}")),
                    options: options.clone(),
                    map_time_range: Some((first - 500.0, first + 5500.0)),
                    chunks: Some(3),
                };
                let play = &play;
                s.spawn(move || {
                    osu_pipeline::render_play(play, &job, &mut |_| {}, &AtomicBool::new(false))
                        .map(|summary| (job, summary))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for result in results {
        let (job, summary) = match result {
            Err(e) if format!("{e:#}").contains("no GPU adapter") => {
                eprintln!("skipped: {e:#}");
                return;
            }
            r => r.unwrap(),
        };
        assert_eq!(summary.frames, 180);
        check_video(&job.output, 320, 180, 30, 180);
        check_stream(job.stream_dir.as_deref().unwrap(), 180, 3);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cancelled_render_leaves_no_output() {
    if !tools_available() {
        eprintln!("skipped: ffmpeg / ffprobe not found");
        return;
    }
    let dir = scratch("cancel");
    let play = Play {
        sim: Arc::new(demo::simulation()),
        skin: Arc::new(demo::skin()),
        background: None,
        beatmap_dir: None,
        player_name: None,
    };
    let mut options = RenderOptions::default();
    options.render.width = 320;
    options.render.height = 180;
    let job = VideoJob {
        output: dir.join("cancelled.mp4"),
        thumbnail: None,
        stream_dir: None,
        work_dir: dir.join("work"),
        options,
        map_time_range: None,
        chunks: None,
    };
    let cancel = AtomicBool::new(false);
    let mut on_progress = |p: &Progress| {
        if p.frames_done >= 10 {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    };
    match osu_pipeline::render_play(&play, &job, &mut on_progress, &cancel) {
        Err(e) if format!("{e:#}").contains("no GPU adapter") => eprintln!("skipped: {e:#}"),
        Err(e) => {
            assert!(format!("{e:#}").contains("cancelled"), "{e:#}");
            assert!(!job.output.exists());
        }
        Ok(_) => panic!("the render was not cancelled"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The SAD! replay and its beatmap set, or a panic saying how to get them.
fn sad_job(name: &str) -> (RenderJob, PathBuf) {
    let root = root();
    let osz = root.join("testdata/cache/757410.osz");
    assert!(
        osz.is_file(),
        "{} missing: run ./scripts/fetch-testdata.sh",
        osz.display()
    );
    let dir = scratch(name);
    let job = RenderJob {
        replay: root.join("testdata/replays/sad-depression-lazer.osr"),
        beatmap: osz,
        skin: None,
        output: dir.join("sad.mp4"),
        thumbnail: Some(dir.join("thumb.jpg")),
        stream_dir: None,
        work_dir: dir.join("work"),
        options: RenderOptions::default(),
    };
    (job, dir)
}

/// A few seconds from the middle of the SAD! play at 720p60, with music and
/// hitsounds.
#[test]
#[ignore = "needs testdata/cache/757410.osz (./scripts/fetch-testdata.sh); slow"]
fn sad_replay_a_few_seconds() {
    let (mut job, dir) = sad_job("sad-part");
    job.options.render.width = 1280;
    job.options.render.height = 720;
    let cancel = AtomicBool::new(false);
    let (play, replay) = osu_pipeline::prepare(&job, &mut |_| {}, &cancel).unwrap();
    assert_eq!(replay.player_name, play.player_name.clone().unwrap());
    let mid = (play.sim.first_object_time() + play.sim.last_object_time()) / 2.0;
    let video = VideoJob {
        output: job.output.clone(),
        thumbnail: job.thumbnail.clone(),
        stream_dir: None,
        work_dir: job.work_dir.clone(),
        options: job.options.clone(),
        map_time_range: Some((mid, mid + 4000.0 * play.sim.difficulty.clock_rate)),
        chunks: None,
    };
    let summary = osu_pipeline::render_play(&play, &video, &mut |_| {}, &cancel).unwrap();
    assert_eq!(summary.frames, 240);
    check_video(&job.output, 1280, 720, 60, 240);
    // Music: the track is not silence.
    let out = Command::new("ffmpeg")
        .args(["-v", "info", "-nostats", "-i"])
        .arg(&job.output)
        .args(["-map", "0:a", "-af", "volumedetect", "-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    let mean = log
        .lines()
        .find_map(|l| l.split("mean_volume:").nth(1))
        .and_then(|v| v.trim().trim_end_matches("dB").trim().parse::<f64>().ok())
        .unwrap_or_else(|| panic!("no volumedetect output: {log}"));
    assert!(mean > -40.0, "audio too quiet: mean volume {mean} dB");
    let thumb = image::open(job.thumbnail.as_ref().unwrap()).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (1280, 720));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The whole SAD! play at 1080p60 with a live stream: the playlist lists
/// segments while frames are still rendering, and ends complete.
#[test]
#[ignore = "needs testdata/cache/757410.osz (./scripts/fetch-testdata.sh); slow"]
fn sad_replay_streams_while_rendering() {
    let (mut job, dir) = sad_job("sad-stream");
    let stream_dir = dir.join("stream");
    job.stream_dir = Some(stream_dir.clone());
    let playlist = stream_dir.join("stream.m3u8");
    // Frames done when the playlist first listed a segment.
    let mut listed_at = None;
    let mut on_progress = |p: &Progress| {
        if listed_at.is_none()
            && std::fs::read_to_string(&playlist).is_ok_and(|s| s.contains("#EXTINF:"))
        {
            listed_at = Some((p.stage, p.frames_done, p.frames_total));
        }
    };
    let summary = osu_pipeline::render(&job, &mut on_progress, &AtomicBool::new(false)).unwrap();
    let (stage, done, total) = listed_at.expect("the playlist never listed a segment");
    assert_eq!(stage, Stage::Rendering);
    assert!(
        done < total / 2,
        "first segment listed at frame {done} of {total}"
    );
    eprintln!(
        "first segment listed at frame {done} of {total}; render {:.2} s",
        summary.elapsed_s
    );
    check_video(&job.output, 1920, 1080, 60, summary.frames);
    check_stream(&stream_dir, summary.frames, 3);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The whole SAD! play through `render` (small video: fast), summary checked
/// against the replay.
#[test]
#[ignore = "needs testdata/cache/757410.osz (./scripts/fetch-testdata.sh); slow"]
fn sad_replay_whole_render() {
    let (mut job, dir) = sad_job("sad-whole");
    job.options.render.width = 640;
    job.options.render.height = 360;
    job.options.render.fps = 30;
    let (mut on_progress, seen) = progress_checker();
    let summary = osu_pipeline::render(&job, &mut on_progress, &AtomicBool::new(false)).unwrap();
    let play = &summary.play;
    let s = &play.stats;
    assert_eq!((s.n300, s.n100, s.n50, s.nmiss), (143, 39, 9, 43), "{s:?}");
    assert_eq!(s.max_combo, 30);
    assert_eq!(play.replay_max_combo, 30);
    assert!(
        play.beatmap.title.contains("SAD!"),
        "{:?}",
        play.beatmap.title
    );
    // Objects from 25730 to 102530 ms, AR 8.5 (preempt 675 ms): the video
    // starts 1.5 s before the first one fades in and ends 2 s after the last.
    let expected_s = (102_530.0 + 2000.0 - (25_730.0 - 675.0 - 1500.0)) / 1000.0;
    assert!(
        (summary.video_duration_s - expected_s).abs() <= 1.0 / 30.0,
        "{} s, {expected_s} s expected",
        summary.video_duration_s
    );
    check_video(&job.output, 640, 360, 30, summary.frames);
    assert!(summary.output_bytes > 0);
    assert!(!job.work_dir.exists(), "work folder not cleaned");
    let seen = seen.borrow();
    assert!(seen.windows(2).all(|w| w[0].fraction <= w[1].fraction));
    assert_eq!(seen.last().unwrap().stage, Stage::Done);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Mono 48 kHz samples of the MP4's audio track (AAC priming handled by ffmpeg).
fn decode_audio(path: &Path) -> Vec<f32> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-map", "0:a", "-ac", "1", "-ar", "48000", "-f", "f32le", "-",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (samples, _) = out.stdout.as_chunks::<4>();
    samples.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// Render 12 s of `job`'s play from just before its first object with the
/// music muted, and check that every hitsound starts within a few ms of the
/// video time of its hit (what is heard matches the frame shown, DT/HT
/// included). Returns the measured offsets (s).
fn check_hitsound_sync(mut job: RenderJob) -> Vec<f64> {
    job.options.render.width = 320;
    job.options.render.height = 180;
    job.options.music_volume = 0.0;
    job.options.hitsound_volume = 1.0;
    let cancel = AtomicBool::new(false);
    let (play, _) = osu_pipeline::prepare(&job, &mut |_| {}, &cancel).unwrap();
    let sim = &play.sim;
    let rate = sim.difficulty.clock_rate;
    let start = sim.first_object_time() - 1000.0;
    let end = start + 12_000.0 * rate;
    let video = VideoJob {
        output: job.output.clone(),
        thumbnail: None,
        stream_dir: None,
        work_dir: job.work_dir.clone(),
        options: job.options.clone(),
        map_time_range: Some((start, end)),
        chunks: None,
    };
    osu_pipeline::render_play(&play, &video, &mut |_| {}, &cancel).unwrap();
    let p = probe(&job.output);
    for kind in ["video", "audio"] {
        let t = num(&stream(&p, kind)["start_time"]);
        assert!(t.abs() < 0.001, "{kind} stream starts at {t} s");
    }
    let audio = decode_audio(&job.output);
    let rate_hz = 48_000.0;
    let video_s = (end - start) / rate / 1000.0;
    let times: Vec<f64> = sim
        .hitsounds
        .iter()
        .map(|h| (h.time - start) / rate / 1000.0)
        .filter(|&t| t > 0.1 && t < video_s - 0.1)
        .collect();
    // Onset: first sample well above the level before it, around the
    // expected time. Only sounds that start out of (near) silence are
    // measured: not those in the tail of a previous one.
    let level = |a: f64, b: f64| {
        let (a, b) = (
            (a * rate_hz) as usize,
            ((b * rate_hz) as usize).min(audio.len()),
        );
        audio[a.min(b)..b].iter().fold(0f32, |m, x| m.max(x.abs()))
    };
    let mut deltas = Vec::new();
    for (i, &t) in times.iter().enumerate() {
        if i > 0 && t - times[i - 1] < 0.1 {
            continue;
        }
        let peak = level(t - 0.04, t + 0.04);
        let before = level(t - 0.04, t - 0.015);
        if peak < 0.01 || before > peak * 0.1 {
            continue;
        }
        let lo = ((t - 0.04) * rate_hz) as usize;
        let threshold = (peak * 0.2).max(before * 2.0);
        let onset = audio[lo..]
            .iter()
            .position(|x| x.abs() > threshold)
            .unwrap()
            + lo;
        deltas.push(onset as f64 / rate_hz - t);
    }
    eprintln!(
        "{}: onset - hit (ms): {:?}",
        job.replay.display(),
        deltas
            .iter()
            .map(|d| (d * 1000.0).round())
            .collect::<Vec<_>>()
    );
    if deltas.len() >= 5 {
        let mut sorted = deltas.clone();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[sorted.len() / 2];
        assert!(
            median.abs() < 0.005,
            "{}: audio is {:.1} ms off the video",
            job.replay.display(),
            median * 1000.0
        );
    }
    // All hits, dense streams included: the shift of the audio that best
    // lines the sound onsets (rises of the 1 ms envelope) up with the hits.
    let envelope: Vec<f32> = audio
        .chunks(48)
        .map(|c| c.iter().fold(0f32, |m, x| m.max(x.abs())))
        .collect();
    let rise: Vec<f32> = envelope
        .windows(2)
        .map(|w| (w[1] - w[0]).max(0.0))
        .collect();
    let score = |lag: i64| -> f32 {
        times
            .iter()
            .filter_map(|t| usize::try_from((t * 1000.0).round() as i64 + lag - 1).ok())
            .filter_map(|k| rise.get(k.saturating_sub(1)..(k + 2).min(rise.len())))
            .map(|w| w.iter().fold(0f32, |m, x| m.max(*x)))
            .sum()
    };
    let best = (-60..=60)
        .max_by(|a, b| score(*a).total_cmp(&score(*b)))
        .unwrap();
    eprintln!(
        "{}: {} hits, best audio shift {best} ms",
        job.replay.display(),
        times.len()
    );
    assert!(
        best.abs() <= 3,
        "{}: hitsound onsets line up best {best} ms off the hits",
        job.replay.display()
    );
    deltas
}

#[test]
#[ignore = "needs testdata/cache/757410.osz (./scripts/fetch-testdata.sh); slow"]
fn sad_replay_audio_in_sync() {
    let (job, dir) = sad_job("sad-sync");
    check_hitsound_sync(job);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore = "needs testdata/cache/757410.osz (./scripts/fetch-testdata.sh); slow"]
fn sad_replay_custom_audio_delays_wav_onsets() {
    let (mut job, dir) = sad_job("sad-audio-settings");
    job.options.render.width = 320;
    job.options.render.height = 180;
    job.options.render.fps = 30;
    job.options.render.results_screen_s = 3.0;
    job.options.music_volume = 0.0;
    job.options.audio.slider_slide_sounds = true;
    job.options.audio.spinner_sounds = true;
    job.options.audio.combo_break_sound = false;
    job.options.audio.audio_offset_ms = 50;

    let cancel = AtomicBool::new(false);
    let (play, _) = osu_pipeline::prepare(&job, &mut |_| {}, &cancel).unwrap();
    let video = VideoJob {
        output: job.output.clone(),
        thumbnail: job.thumbnail.clone(),
        stream_dir: None,
        work_dir: job.work_dir.clone(),
        options: job.options.clone(),
        map_time_range: None,
        chunks: Some(1),
    };
    let captured = dir.join("delayed.wav");
    let mut copied = false;
    let summary = osu_pipeline::render_play(
        &play,
        &video,
        &mut |progress| {
            if progress.stage == Stage::Rendering && !copied {
                std::fs::copy(job.work_dir.join("audio.wav"), &captured).unwrap();
                copied = true;
            }
        },
        &cancel,
    )
    .unwrap();
    assert!(copied);
    let gameplay = osu_pipeline::Timeline::for_play(&play.sim, 30, job.options.skip_intro);
    assert_eq!(summary.frames, gameplay.frames + 90);
    check_video(&job.output, 320, 180, 30, summary.frames);

    let reference = osu_pipeline::osu_encode::mix_audio(
        &play.sim,
        &play.skin,
        &osu_pipeline::osu_encode::AudioOptions {
            start_map_time: gameplay.start,
            duration: summary.video_duration_s,
            hitsound_volume: job.options.hitsound_volume,
            settings: osu_pipeline::AudioSettings {
                audio_offset_ms: 0,
                ..job.options.audio
            },
            output: dir.join("reference.wav"),
            ..Default::default()
        },
    )
    .unwrap();
    let reference = decode_audio(&reference);
    let delayed = decode_audio(&captured);
    assert_eq!(reference.len(), delayed.len());
    let shift = 2400; // 50 ms at 48 kHz
    assert!(delayed[..shift].iter().all(|&x| x == 0.0));
    assert_eq!(&reference[..reference.len() - shift], &delayed[shift..]);

    let onsets = |samples: &[f32]| -> Vec<usize> {
        let mut quiet_ms = 0;
        samples
            .as_chunks::<48>()
            .0
            .iter()
            .enumerate()
            .filter_map(|(ms, frame)| {
                let was_quiet = quiet_ms >= 20;
                let loud = frame.iter().any(|sample| sample.abs() > 0.01);
                quiet_ms = if loud { 0 } else { quiet_ms + 1 };
                (was_quiet && loud).then_some(ms)
            })
            .collect()
    };
    let unshifted_onsets = onsets(&reference);
    let delayed_onsets = onsets(&delayed);
    assert!(unshifted_onsets.len() >= 10);
    assert_eq!(
        delayed_onsets,
        unshifted_onsets
            .iter()
            .map(|ms| ms + 50)
            .collect::<Vec<_>>()
    );
    eprintln!(
        "{} SAD! WAV onsets moved by exactly 50 ms",
        delayed_onsets.len()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Every replay of testdata/replays whose beatmap set is in testdata/cache
/// (mods, DT/HT clock rates, stable and lazer): renders, in sync.
#[test]
#[ignore = "needs testdata/cache (./scripts/fetch-testdata.sh); slow"]
fn testdata_replays_render_in_sync() {
    let root = root();
    let mut sets: Vec<PathBuf> = std::fs::read_dir(root.join("testdata/cache"))
        .expect("testdata/cache missing: run ./scripts/fetch-testdata.sh")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "osz"))
        .collect();
    sets.sort();
    let mut replays: Vec<PathBuf> = std::fs::read_dir(root.join("testdata/replays"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "osr"))
        .collect();
    replays.sort();
    let mut rendered = 0;
    for replay in replays {
        let parsed = osu_pipeline::osr::parse(&std::fs::read(&replay).unwrap()).unwrap();
        let name = replay.file_stem().unwrap().to_string_lossy().into_owned();
        let dir = scratch(&format!("sync-{name}"));
        let probe_dir = dir.join("probe");
        let Some(set) = sets
            .iter()
            .find(|set| osu_pipeline::locate_beatmap(set, &parsed.beatmap_md5, &probe_dir).is_ok())
        else {
            eprintln!("{name}: beatmap set not in testdata/cache, skipped");
            std::fs::remove_dir_all(&dir).unwrap();
            continue;
        };
        let job = RenderJob {
            replay: replay.clone(),
            beatmap: set.clone(),
            skin: None,
            output: dir.join("out.mp4"),
            thumbnail: None,
            stream_dir: None,
            work_dir: dir.join("work"),
            options: RenderOptions::default(),
        };
        let deltas = check_hitsound_sync(job);
        let mut sorted = deltas.clone();
        sorted.sort_by(f64::total_cmp);
        eprintln!(
            "{name} (+{:?}): {} hitsounds, median onset - hit {:.1} ms",
            parsed.mods,
            deltas.len(),
            sorted[sorted.len() / 2] * 1000.0
        );
        rendered += 1;
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(
        rendered >= 1,
        "no testdata replay has its beatmap set in testdata/cache"
    );
}
