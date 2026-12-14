//! End-to-end renders, checked with ffprobe.
//!
//! * `demo_play_to_mp4`: the renderer's synthetic play, one second, at a small
//!   size (skipped without ffmpeg or a GPU adapter).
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
    out.stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

/// Hitsounds only (music muted): every sound starts within a couple of ms of
/// the video time of its hit, so what is heard matches the frame shown.
#[test]
#[ignore = "needs testdata/cache/757410.osz (./scripts/fetch-testdata.sh); slow"]
fn sad_replay_audio_in_sync() {
    let (mut job, dir) = sad_job("sad-sync");
    job.options.render.width = 640;
    job.options.render.height = 360;
    job.options.music_volume = 0.0;
    job.options.hitsound_volume = 1.0;
    let cancel = AtomicBool::new(false);
    let (play, _) = osu_pipeline::prepare(&job, &mut |_| {}, &cancel).unwrap();
    let sim = &play.sim;
    let rate = sim.difficulty.clock_rate;
    let start = sim.first_object_time() - 1000.0;
    let end = start + 12_000.0;
    let video = VideoJob {
        output: job.output.clone(),
        thumbnail: None,
        stream_dir: None,
        work_dir: job.work_dir.clone(),
        options: job.options.clone(),
        map_time_range: Some((start, end)),
    };
    osu_pipeline::render_play(&play, &video, &mut |_| {}, &cancel).unwrap();
    let p = probe(&job.output);
    for kind in ["video", "audio"] {
        let t = num(&stream(&p, kind)["start_time"]);
        assert!(t.abs() < 0.001, "{kind} stream starts at {t} s");
    }
    let audio = decode_audio(&job.output);
    let rate_hz = 48_000.0;
    // Onset: first sample above a fraction of the loudest one around the
    // expected time; only sounds with silence before them are measured.
    let times: Vec<f64> = sim
        .hitsounds
        .iter()
        .map(|h| (h.time - start) / rate / 1000.0)
        .filter(|&t| t > 0.1 && t < (end - start) / rate / 1000.0 - 0.1)
        .collect();
    let mut deltas = Vec::new();
    for (i, &t) in times.iter().enumerate() {
        if i > 0 && t - times[i - 1] < 0.12 {
            continue;
        }
        let lo = ((t - 0.05) * rate_hz) as usize;
        let hi = (((t + 0.05) * rate_hz) as usize).min(audio.len());
        let peak = audio[lo..hi].iter().fold(0f32, |m, x| m.max(x.abs()));
        if peak < 0.01 {
            continue;
        }
        let onset = audio[lo..hi]
            .iter()
            .position(|x| x.abs() > peak * 0.2)
            .unwrap()
            + lo;
        deltas.push(onset as f64 / rate_hz - t);
    }
    eprintln!(
        "{} hitsounds measured, onset - hit (ms): {:?}",
        deltas.len(),
        deltas
            .iter()
            .map(|d| (d * 1000.0).round())
            .collect::<Vec<_>>()
    );
    assert!(
        deltas.len() >= 10,
        "only {} hitsounds measured",
        deltas.len()
    );
    let mut sorted = deltas.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    assert!(
        median.abs() < 0.005,
        "audio is {:.1} ms off the video",
        median * 1000.0
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
