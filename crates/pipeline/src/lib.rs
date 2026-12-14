//! End-to-end render of a replay to a video file, shared by the CLI and the
//! web server.
//!
//! # Contract
//! The public API in this file is used by `osu-render-cli` and
//! `osu-replay-server`, developed in parallel: add freely, avoid renaming or
//! removing.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail, ensure};
use osu_encode::{AudioOptions, VideoEncoder, VideoOptions, mix_audio};
use osu_renderer::Renderer;
use osu_sim::Simulation;
use osu_skin::{RgbaImage, Skin};
use serde::{Deserialize, Serialize};

mod beatmap;
mod progress;
mod timeline;

use progress::Reporter;

pub use osr;
pub use osu_encode::{Codec, Quality};
pub use osu_renderer::{HudSettings, RenderSettings};
pub use osu_sim::{BeatmapInfo, Grade, Stats};
pub use timeline::Timeline;
/// The building blocks, for callers that assemble a [`Play`] themselves.
pub use {osu_encode, osu_renderer, osu_sim, osu_skin};

/// Everything about how the video looks and sounds. Serializable: the web
/// server takes it as JSON from the upload form.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderOptions {
    /// Resolution, fps, dim, cursor, HUD elements.
    pub render: RenderSettings,
    pub codec: Codec,
    pub quality: Quality,
    /// Use the GPU encoder when available.
    pub hardware_encoding: bool,
    /// 0.0..=1.0
    pub music_volume: f32,
    /// 0.0..=1.0
    pub hitsound_volume: f32,
    /// Start shortly before the first object instead of at the song's start.
    pub skip_intro: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            render: RenderSettings::default(),
            codec: Codec::H264,
            quality: Quality::Standard,
            hardware_encoding: true,
            music_volume: 0.6,
            hitsound_volume: 0.6,
            skip_intro: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderJob {
    /// The `.osr` file.
    pub replay: PathBuf,
    /// The beatmap: a `.osz` archive, or a folder holding the .osu files,
    /// audio and background. The .osu whose MD5 matches the replay is used.
    pub beatmap: PathBuf,
    /// A `.osk` archive or skin folder; `None` = built-in default skin.
    pub skin: Option<PathBuf>,
    /// Output video file (.mp4).
    pub output: PathBuf,
    /// Also write a JPEG thumbnail of the play here.
    pub thumbnail: Option<PathBuf>,
    /// Progressive playback: when set, also publish the video as a live HLS
    /// stream in this folder while it renders (`stream.m3u8`, an EVENT
    /// playlist of fMP4 segments of ~1-2 s, each starting on a keyframe,
    /// listed in timeline order as soon as they are complete, audio included,
    /// `#EXT-X-ENDLIST` once done), so viewers can watch before the MP4 is
    /// finished. The final `output` MP4 is still written.
    #[serde(default)]
    pub stream_dir: Option<PathBuf>,
    /// Scratch folder for extracted archives and the audio track.
    pub work_dir: PathBuf,
    pub options: RenderOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Preparing,
    Simulating,
    Audio,
    Rendering,
    Finalizing,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub stage: Stage,
    /// Overall progress, 0.0..=1.0.
    pub fraction: f32,
    pub frames_done: u64,
    pub frames_total: u64,
    /// Current render speed in frames per second.
    pub render_fps: f32,
}

/// What the play was, for share pages.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaySummary {
    pub player_name: String,
    pub mods: Vec<String>,
    pub beatmap: BeatmapInfo,
    pub stats: Stats,
    pub pp: f64,
    pub grade: Grade,
    /// Header values of the replay file (what the game recorded).
    pub replay_score: i64,
    pub replay_max_combo: u32,
    pub played_at_unix: i64,
    pub online_score_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderSummary {
    pub play: PlaySummary,
    pub video_duration_s: f64,
    pub frames: u64,
    pub elapsed_s: f64,
    pub encoder: String,
    pub output_bytes: u64,
}

/// Render `job`. Calls `on_progress` regularly; stops early with an error
/// when `cancel` becomes true.
pub fn render(
    job: &RenderJob,
    on_progress: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> anyhow::Result<RenderSummary> {
    let started = Instant::now();
    job.options.validate()?;
    let _work = WorkDir::new(&job.work_dir)?;
    let mut progress = Reporter::new(on_progress);
    let (play, replay) = prepare_play(job, &mut progress, cancel)?;
    let video = render_video(
        &play,
        &VideoJob {
            output: job.output.clone(),
            thumbnail: job.thumbnail.clone(),
            stream_dir: job.stream_dir.clone(),
            work_dir: job.work_dir.clone(),
            options: job.options.clone(),
            map_time_range: None,
        },
        &mut progress,
        cancel,
    )?;
    let summary = RenderSummary {
        play: PlaySummary::new(&play.sim, &replay),
        video_duration_s: video.video_duration_s,
        frames: video.frames,
        elapsed_s: started.elapsed().as_secs_f64(),
        encoder: video.encoder.clone(),
        output_bytes: video.output_bytes,
    };
    tracing::info!(
        elapsed_s = summary.elapsed_s,
        frames = summary.frames,
        encoder = %summary.encoder,
        gpu = %video.gpu,
        timings = ?video.timings,
        "render done"
    );
    progress.stage(Stage::Done);
    Ok(summary)
}

/// Find, in a `.osz` archive or a folder, the `.osu` file whose MD5 is
/// `beatmap_md5`; archives are extracted under `work_dir`. Returns the folder
/// and the .osu path.
pub fn locate_beatmap(
    beatmap: &Path,
    beatmap_md5: &str,
    work_dir: &Path,
) -> anyhow::Result<(PathBuf, PathBuf)> {
    beatmap::locate(beatmap, beatmap_md5, work_dir)
}

/// A play ready to draw: what [`render`] builds from a job's replay, beatmap
/// and skin. Build one by hand to render a simulation from elsewhere (the
/// renderer's demo play, tests).
pub struct Play {
    pub sim: Arc<Simulation>,
    pub skin: Arc<Skin>,
    /// Beatmap background, drawn dimmed behind the playfield.
    pub background: Option<RgbaImage>,
    /// Beatmap folder: music (`BeatmapInfo::audio_file`) and custom hitsound
    /// samples. `None`: hitsounds only, from the skin.
    pub beatmap_dir: Option<PathBuf>,
    /// Shown by the HUD unless `RenderSettings::player_name` is set.
    pub player_name: Option<String>,
}

/// Where and how to write the video of a [`Play`].
#[derive(Debug, Clone)]
pub struct VideoJob {
    pub output: PathBuf,
    pub thumbnail: Option<PathBuf>,
    /// See [`RenderJob::stream_dir`].
    pub stream_dir: Option<PathBuf>,
    /// Scratch folder: the audio track is mixed there (and removed).
    pub work_dir: PathBuf,
    pub options: RenderOptions,
    /// Render only this span (map ms) instead of the whole play (tests,
    /// previews).
    pub map_time_range: Option<(f64, f64)>,
}

/// What [`render_play`] wrote.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoSummary {
    pub timeline: Timeline,
    pub video_duration_s: f64,
    pub frames: u64,
    /// ffmpeg encoder (e.g. "h264_nvenc").
    pub encoder: String,
    /// GPU the frames were drawn on.
    pub gpu: String,
    pub output_bytes: u64,
    /// Wall time of each step, in seconds, for profiling.
    pub timings: Vec<(String, f64)>,
}

/// Read the replay, find its beatmap, simulate the play, load the skin and
/// the background: everything [`render_play`] needs. Archives are extracted
/// under `job.work_dir` (left there: the caller cleans it).
pub fn prepare(
    job: &RenderJob,
    on_progress: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> anyhow::Result<(Play, osr::Replay)> {
    prepare_play(job, &mut Reporter::new(on_progress), cancel)
}

/// Render `play` to `job.output` (+ thumbnail, + live stream): audio mix,
/// GPU frames streamed into the encoder, thumbnail.
pub fn render_play(
    play: &Play,
    job: &VideoJob,
    on_progress: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> anyhow::Result<VideoSummary> {
    render_video(play, job, &mut Reporter::new(on_progress), cancel)
}

impl PlaySummary {
    /// The play as simulated, with the replay header's values.
    pub fn new(sim: &Simulation, replay: &osr::Replay) -> PlaySummary {
        PlaySummary {
            player_name: replay.player_name.clone(),
            mods: sim.mod_acronyms.clone(),
            beatmap: sim.info.clone(),
            stats: sim.final_stats,
            pp: sim.final_pp,
            grade: sim.grade,
            replay_score: i64::from(replay.score),
            replay_max_combo: u32::from(replay.max_combo),
            played_at_unix: replay.unix_timestamp(),
            online_score_id: replay.online_score_id,
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        bail!("render cancelled");
    }
    Ok(())
}

fn prepare_play(
    job: &RenderJob,
    progress: &mut Reporter,
    cancel: &AtomicBool,
) -> Result<(Play, osr::Replay)> {
    progress.stage(Stage::Preparing);
    let t = Instant::now();
    let bytes = fs::read(&job.replay)
        .with_context(|| format!("reading replay {}", job.replay.display()))?;
    let replay = osr::parse(&bytes)
        .with_context(|| format!("{} is not a valid osu! replay", job.replay.display()))?;
    ensure!(
        replay.mode == osr::GameMode::Osu,
        "only osu!standard replays can be rendered (this one is {:?})",
        replay.mode
    );
    check_cancel(cancel)?;
    fs::create_dir_all(&job.work_dir)
        .with_context(|| format!("creating work folder {}", job.work_dir.display()))?;

    // The skin loads (and the built-in one is generated) while the beatmap is
    // found and the play simulated.
    let (skin, dir, sim) = thread::scope(|s| -> Result<_> {
        let skin = s.spawn(|| load_skin(job.skin.as_deref()));
        let (dir, osu_path) = beatmap::locate(&job.beatmap, &replay.beatmap_md5, &job.work_dir)?;
        let osu = fs::read(&osu_path)
            .with_context(|| format!("reading beatmap {}", osu_path.display()))?;
        tracing::debug!(osu = %osu_path.display(), elapsed_s = t.elapsed().as_secs_f64(), "beatmap located");
        check_cancel(cancel)?;
        progress.stage(Stage::Simulating);
        let t = Instant::now();
        let sim = Simulation::run(&osu, &replay).context("simulating the play")?;
        tracing::debug!(
            elapsed_s = t.elapsed().as_secs_f64(),
            objects = sim.objects.len(),
            "simulated"
        );
        let skin = skin
            .join()
            .map_err(|_| anyhow!("skin loading panicked"))??;
        Ok((skin, dir, sim))
    })?;
    check_cancel(cancel)?;

    let background = sim
        .info
        .background_file
        .as_deref()
        .and_then(|name| load_background(&dir, name));
    let play = Play {
        sim: Arc::new(sim),
        skin,
        background,
        beatmap_dir: Some(dir),
        player_name: Some(replay.player_name.clone()),
    };
    tracing::debug!(elapsed_s = t.elapsed().as_secs_f64(), "prepared");
    Ok((play, replay))
}

fn load_skin(path: Option<&Path>) -> Result<Arc<Skin>> {
    let t = Instant::now();
    let skin = match path {
        Some(path) => {
            Arc::new(Skin::load(path).with_context(|| format!("loading skin {}", path.display()))?)
        }
        None => Skin::builtin_arc(),
    };
    tracing::debug!(elapsed_s = t.elapsed().as_secs_f64(), "skin loaded");
    Ok(skin)
}

fn load_background(dir: &Path, name: &str) -> Option<RgbaImage> {
    let Some(path) = beatmap::find_file(dir, name) else {
        tracing::warn!(
            background = name,
            "background image not found in the beatmap"
        );
        return None;
    };
    let image = image::ImageReader::open(&path)
        .and_then(|r| r.with_guessed_format())
        .map_err(anyhow::Error::from)
        .and_then(|r| Ok(r.decode()?));
    match image {
        Ok(image) => Some(image.into_rgba8()),
        Err(error) => {
            tracing::warn!(background = %path.display(), %error, "background image unreadable");
            None
        }
    }
}

impl RenderOptions {
    /// Check the values the pipeline cannot render (odd or huge sizes, frame
    /// rate out of range, volumes out of 0..=1).
    pub fn validate(&self) -> Result<()> {
        let r = &self.render;
        ensure!(
            r.width >= 2
                && r.height >= 2
                && r.width.is_multiple_of(2)
                && r.height.is_multiple_of(2),
            "the video size must be even (got {}x{})",
            r.width,
            r.height
        );
        ensure!(
            r.width <= 8192 && r.height <= 8192,
            "the video size is too large ({}x{}, 8192 at most)",
            r.width,
            r.height
        );
        ensure!(
            (1..=1000).contains(&r.fps),
            "the frame rate must be between 1 and 1000 (got {})",
            r.fps
        );
        for (name, v) in [
            ("music", self.music_volume),
            ("hitsound", self.hitsound_volume),
        ] {
            ensure!(
                (0.0..=1.0).contains(&v),
                "the {name} volume must be between 0 and 1 (got {v})"
            );
        }
        Ok(())
    }
}

/// Renderer settings for `options`, checked.
fn render_settings(play: &Play, options: &RenderOptions) -> Result<RenderSettings> {
    options.validate()?;
    let mut settings = options.render.clone();
    if settings.player_name.is_none() {
        settings.player_name = play.player_name.clone();
    }
    Ok(settings)
}

fn render_video(
    play: &Play,
    job: &VideoJob,
    progress: &mut Reporter,
    cancel: &AtomicBool,
) -> Result<VideoSummary> {
    let options = &job.options;
    let settings = render_settings(play, options)?;
    let sim = &play.sim;
    let mut timeline = Timeline::for_play(sim, settings.fps, options.skip_intro);
    if let Some((start, end)) = job.map_time_range {
        ensure!(start < end, "empty time range {start}..{end}");
        timeline = Timeline::between(start, end, settings.fps, timeline.clock_rate);
    }
    let mut timings = Vec::new();
    let mut lap = {
        let mut t = Instant::now();
        move |name: &str, timings: &mut Vec<(String, f64)>| {
            timings.push((name.to_owned(), t.elapsed().as_secs_f64()));
            t = Instant::now();
        }
    };

    progress.stage(Stage::Audio);
    fs::create_dir_all(&job.work_dir)
        .with_context(|| format!("creating work folder {}", job.work_dir.display()))?;
    if let Some(parent) = job.output.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating output folder {}", parent.display()))?;
    }
    let audio_path = job.work_dir.join("audio.wav");
    let _audio_file = RemoveOnDrop(audio_path.clone());
    let music = play.beatmap_dir.as_deref().and_then(|dir| {
        let name = &sim.info.audio_file;
        let found = beatmap::find_file(dir, name);
        if found.is_none() && !name.is_empty() {
            tracing::warn!(audio = %name, "music file not found in the beatmap");
        }
        found
    });
    let audio_options = AudioOptions {
        music,
        beatmap_dir: play.beatmap_dir.clone(),
        music_volume: options.music_volume,
        hitsound_volume: options.hitsound_volume,
        start_map_time: timeline.start,
        duration: timeline.duration_s(),
        output: audio_path.clone(),
    };
    // What the renderer will hand out (it falls back to RGBA for odd sizes,
    // which render_settings rejects).
    let frame_format = settings.frame_format;
    let video_options = VideoOptions {
        width: settings.width,
        height: settings.height,
        fps: settings.fps,
        input_pix_fmt: frame_format.ffmpeg_pix_fmt().to_owned(),
        codec: options.codec,
        quality: options.quality,
        hardware: options.hardware_encoding,
        output: job.output.clone(),
        stream_dir: None,
    };
    if job.stream_dir.is_some() {
        // TODO(stream, after 605a9349 lands): osu-encode has no HLS output
        // yet. Once `VideoOptions` gains `stream_dir`, set it in the literal
        // above from `job.stream_dir` (create the folder first) and drop this
        // warning; the contract is `RenderJob::stream_dir` (stream.m3u8, EVENT
        // playlist of fMP4 segments, ENDLIST at the end), which the server
        // serves as /media/{id}/stream/. With chunked encoding (TODO(chunks)
        // below) the playlist must list chunk 0's segments as soon as they
        // exist, the next chunks' in timeline order (discontinuity + map per
        // chunk if their init segments differ).
        tracing::warn!("live HLS stream requested, but this osu-encode cannot publish one yet");
    }

    // The audio is mixed and ffmpeg started (it needs the mixed track) while
    // the GPU is set up and the skin uploaded.
    let (renderer, encoder) = thread::scope(|s| {
        let encoder = s.spawn(|| -> Result<_> {
            let t = Instant::now();
            mix_audio(sim, &play.skin, &audio_options).context("mixing the audio track")?;
            let audio_s = t.elapsed().as_secs_f64();
            check_cancel(cancel)?;
            let encoder = VideoEncoder::start(&video_options, Some(&audio_path))
                .context("starting the video encoder")?;
            Ok((encoder, audio_s, t.elapsed().as_secs_f64() - audio_s))
        });
        let t = Instant::now();
        let renderer = Renderer::new(
            sim.clone(),
            play.skin.clone(),
            play.background.clone(),
            settings.clone(),
        )
        .context("setting up the GPU renderer");
        let renderer_s = t.elapsed().as_secs_f64();
        let encoder = encoder
            .join()
            .map_err(|_| anyhow!("audio mixing panicked"))
            .and_then(|r| r);
        (renderer.map(|r| (r, renderer_s)), encoder)
    });
    let (mut renderer, renderer_s) = renderer?;
    let (mut encoder, audio_s, encoder_start_s) = encoder?;
    timings.push(("audio mix".to_owned(), audio_s));
    timings.push(("encoder start".to_owned(), encoder_start_s));
    timings.push(("renderer setup".to_owned(), renderer_s));
    lap("audio + setup (parallel)", &mut timings);
    ensure!(
        renderer.frame_format() == frame_format,
        "the renderer produces {:?} frames, {frame_format:?} expected",
        renderer.frame_format()
    );
    let gpu = renderer.gpu_info().name.clone();
    let encoder_name = encoder.encoder_name().to_owned();
    tracing::info!(gpu = %gpu, encoder = %encoder_name, frames = timeline.frames, "rendering");

    // TODO(chunks, after 605a9349 lands): this single ffmpeg session is the
    // bottleneck (render alone ~3800 fps at 1080p, render + encode 450-750:
    // see `cargo run --release -p osu-pipeline --example throughput`). With
    // `osu_encode::ChunkedEncoder::start(&video_options, Some(&audio_path),
    // &chunk_frames)` -> (encoder, sinks): split `timeline.map_times()` into
    // consecutive ranges of `chunk_frames`, give each range its own
    // `Renderer::new(..)` (setup ~0.4 s, so few chunks) on its own thread
    // with its sink, chunk 0 started first (it feeds the live stream), report
    // progress as the sum over chunks, check `cancel` in every sink, render
    // the thumbnail with any renderer, then `encoder.finish()` (concat +
    // audio mux). Keep this single-session path for codecs the chunked
    // encoder refuses (it is H.264 only).
    let result = (|| -> Result<()> {
        check_cancel(cancel)?;
        progress.start_frames(timeline.frames);
        renderer.render(&timeline.map_times(), &mut |frame| {
            check_cancel(cancel)?;
            encoder.write_frame(frame)?;
            progress.frame_done();
            Ok(())
        })?;
        lap("render + encode", &mut timings);
        progress.stage(Stage::Finalizing);
        // ffmpeg finishes the last frames meanwhile.
        if let Some(path) = &job.thumbnail {
            write_thumbnail(&mut renderer, sim, &timeline, path)?;
            lap("thumbnail", &mut timings);
        }
        Ok(())
    })();
    if let Err(error) = result {
        drop(encoder);
        let _ = fs::remove_file(&job.output);
        return Err(error);
    }
    drop(renderer);
    if let Err(error) = encoder.finish() {
        let _ = fs::remove_file(&job.output);
        return Err(error.context("encoding the video"));
    }
    lap("encoder finish", &mut timings);
    let output_bytes = fs::metadata(&job.output)
        .with_context(|| format!("reading {}", job.output.display()))?
        .len();
    Ok(VideoSummary {
        timeline,
        video_duration_s: timeline.duration_s(),
        frames: timeline.frames,
        encoder: encoder_name,
        gpu,
        output_bytes,
        timings,
    })
}

/// Width of the thumbnail at most (pixels).
const THUMBNAIL_WIDTH: u32 = 1280;

/// A frame from the middle of the play (objects on screen, HUD filled in), as
/// a JPEG.
fn write_thumbnail(
    renderer: &mut Renderer,
    sim: &Simulation,
    timeline: &Timeline,
    path: &Path,
) -> Result<()> {
    let time = thumbnail_time(sim, timeline);
    let image = renderer
        .render_image(time)
        .context("rendering the thumbnail")?;
    let image = if image.width() > THUMBNAIL_WIDTH {
        let h = (image.height() as u64 * THUMBNAIL_WIDTH as u64 / image.width() as u64) as u32;
        image::imageops::resize(
            &image,
            THUMBNAIL_WIDTH,
            h.max(1),
            image::imageops::FilterType::Triangle,
        )
    } else {
        image
    };
    let rgb = image::DynamicImage::ImageRgba8(image).into_rgb8();
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut out = std::io::BufWriter::new(
        fs::File::create(path).with_context(|| format!("creating {}", path.display()))?,
    );
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&rgb)
        .with_context(|| format!("writing thumbnail {}", path.display()))?;
    std::io::Write::flush(&mut out)?;
    Ok(())
}

/// Map time for the thumbnail: the middle object of the play, as it is
/// about to be hit (approach circle, earlier hits and their bursts on
/// screen), outside breaks, inside the rendered span.
fn thumbnail_time(sim: &Simulation, timeline: &Timeline) -> f64 {
    let in_view = |t: f64| t >= timeline.start && t < timeline.end();
    let in_break = |t: f64| sim.info.breaks.iter().any(|&(s, e)| t > s && t < e);
    let candidates: Vec<f64> = sim
        .objects
        .iter()
        .map(|o| o.start_time - sim.difficulty.preempt.max(0.0) * 0.3)
        .filter(|&t| in_view(t) && !in_break(t))
        .collect();
    candidates
        .get(candidates.len() / 2)
        .copied()
        .unwrap_or_else(|| timeline.map_time(timeline.frames / 2))
}

/// Deletes the file when dropped.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Cleans the work folder when the render ends: what the pipeline put there,
/// and the folder itself if it created it.
struct WorkDir {
    path: PathBuf,
    created: bool,
}

impl WorkDir {
    fn new(path: &Path) -> Result<WorkDir> {
        let created = !path.exists();
        fs::create_dir_all(path)
            .with_context(|| format!("creating work folder {}", path.display()))?;
        Ok(WorkDir {
            path: path.to_path_buf(),
            created,
        })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let result = if self.created {
            fs::remove_dir_all(&self.path)
        } else {
            fs::remove_dir_all(self.path.join(beatmap::EXTRACT_DIR))
        };
        if let Err(error) = result
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %self.path.display(), %error, "could not clean the work folder");
        }
    }
}
