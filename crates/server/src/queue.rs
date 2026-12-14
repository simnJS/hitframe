use std::{
    io::{BufRead, BufReader, ErrorKind, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

use anyhow::Context;
use osu_pipeline::{Progress, RenderJob, Stage, Stats};
use tokio::sync::Semaphore;

use crate::{
    App,
    download::BEATMAP_MIRRORS,
    files::{inspect_beatmap, persist},
    model::{ApiError, ApiResult, Beatmap, RenderResult, RenderStatus, Status, now},
    store::JobInput,
    stream,
};

pub async fn dispatch(app: Arc<App>, concurrency: usize) {
    let slots = Arc::new(Semaphore::new(concurrency));
    loop {
        let slot = slots
            .clone()
            .acquire_owned()
            .await
            .expect("render semaphore open");
        match app.store.next(|id| app.catalog.needs_download(id)) {
            Ok(Some((render, input))) => {
                let app = app.clone();
                tokio::spawn(async move {
                    run_job(app, render, input).await;
                    drop(slot);
                });
            }
            Ok(None) => {
                drop(slot);
                app.store.ready.notified().await;
            }
            Err(error) => {
                tracing::error!(%error, "could not start next render");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn run_job(app: Arc<App>, mut render: RenderStatus, input: JobInput) {
    let dir = app.paths.renders.join(&render.id);
    let work_dir = dir.join("work");
    let output = dir.join("video.mp4");
    let thumbnail = dir.join("thumb.jpg");
    let stream_dir = dir.join(stream::DIR);
    let uploaded_beatmap = input.beatmapset_id.is_none();
    let mut announce = None;

    let result = async {
        // A restarted render owns this directory again. Discard its partial outputs.
        clean_dir(&work_dir).await?;
        clean_dir(&stream_dir).await?;
        for file in [&output, &thumbnail] {
            match tokio::fs::remove_file(file).await {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(ApiError::internal(error)),
            }
        }

        let skin = if let Some(entry) = app.catalog.entry(&render.skin.id) {
            Some(app.catalog.ensure(entry).await.map_err(|error| {
                tracing::warn!(id = entry.id(), %error, "catalog skin download failed");
                ApiError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "skin_download_failed",
                    "The catalog skin could not be downloaded. Try again later.",
                )
            })?)
        } else {
            (render.skin.id != "default")
                .then(|| app.paths.skins.join(&render.skin.id).join("skin.osk"))
        };
        let beatmap_path = if let Some(set) = input.beatmapset_id {
            let (path, beatmap) =
                cached_beatmap(&app, set, &render.replay.beatmap_md5, &input).await?;
            render.beatmap_url = beatmap.url();
            render.beatmap = Some(beatmap);
            path
        } else {
            dir.join("beatmap.osz")
        };
        if render.status == Status::Downloading {
            render.status = Status::Rendering;
            render.stage = Some(Stage::Preparing);
            app.store.publish(&render).map_err(ApiError::internal)?;
        }

        for folder in [&work_dir, &stream_dir] {
            tokio::fs::create_dir(folder)
                .await
                .map_err(ApiError::internal)?;
        }
        announce = Some(tokio::spawn(stream::announce(
            app.clone(),
            render.id.clone(),
        )));
        let job = RenderJob {
            replay: dir.join("replay.osr"),
            beatmap: beatmap_path,
            skin,
            output: output.clone(),
            thumbnail: Some(thumbnail.clone()),
            stream_dir: Some(stream_dir.clone()),
            work_dir: work_dir.clone(),
            options: input.options,
        };
        let running_status = render.clone();
        let worker_app = app.clone();
        tokio::task::spawn_blocking(move || run_blocking(worker_app, job, running_status))
            .await
            .map_err(ApiError::internal)?
            .map_err(|error| {
                tracing::error!(id = %render.id, ?error, "render failed");
                ApiError::new(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "Rendering failed. Check that the replay, beatmap and skin are valid.",
                )
            })
    }
    .await;

    if let Some(task) = announce {
        task.abort();
        let _ = task.await;
    }
    if let Err(error) = clean_dir(&work_dir).await {
        tracing::error!(?error, id = %render.id, "could not clean render work directory");
    }
    render.finished_at = Some(now());
    render.render_fps = None;
    render.eta_s = None;
    // The MP4 is the reference once finished; the stream files stay served
    // for viewers still on them until the janitor removes them.
    render.stream_url = None;
    match result {
        Ok((result, elapsed, beatmap)) => {
            render.status = Status::Done;
            render.stage = Some(Stage::Done);
            render.progress = 1.0;
            render.elapsed_s = Some(elapsed);
            render.video_duration_s = Some(result.video_duration_s);
            render.result = Some(result);
            if let Some(beatmap) = beatmap {
                render.beatmap_url = beatmap.url();
                render.beatmap = Some(beatmap);
            }
            render.video_url = Some(format!("/media/{}.mp4", render.id));
            render.thumbnail_url = Some(format!("/media/{}.jpg", render.id));
        }
        Err(error) => {
            if let Ok(Some(status)) = app.store.subscribe(&render.id) {
                let status = status.borrow();
                render.progress = status.progress;
                render.stage = status.stage;
                render.video_duration_s = status.video_duration_s;
            }
            render.status = Status::Failed;
            render.error = Some(error.1);
            let _ = tokio::fs::remove_file(output).await;
            let _ = tokio::fs::remove_file(thumbnail).await;
            let _ = clean_dir(&stream_dir).await;
        }
    }
    while let Err(error) = app.store.publish(&render) {
        tracing::error!(%error, id = %render.id, "could not persist render result");
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    if uploaded_beatmap && let Err(error) = tokio::fs::remove_file(dir.join("beatmap.osz")).await {
        tracing::warn!(%error, id = %render.id, "could not remove uploaded beatmap");
    }
}

async fn clean_dir(path: &Path) -> ApiResult<()> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ApiError::internal(error)),
    }
}

async fn cached_beatmap(
    app: &App,
    set: i32,
    md5: &str,
    input: &JobInput,
) -> ApiResult<(PathBuf, Beatmap)> {
    // A renderer keeps using an archive path until it finishes. Store different
    // versions by checksum if a previous revision of this set is already cached.
    let standard = app.paths.beatmaps.join(format!("{set}.osz"));
    let revision = app.paths.beatmaps.join(format!("{set}-{md5}.osz"));
    let mut dest = standard.clone();
    for path in [standard, revision.clone()] {
        if tokio::fs::try_exists(&path)
            .await
            .map_err(ApiError::internal)?
        {
            let candidate = path.clone();
            let hash = md5.to_owned();
            let mods = input.mods;
            if let Ok(mut beatmap) =
                tokio::task::spawn_blocking(move || inspect_beatmap(&candidate, &hash, mods))
                    .await
                    .map_err(ApiError::internal)?
            {
                beatmap.beatmapset_id = set;
                beatmap.stars = beatmap.stars.or(input.mirror_stars);
                app.store
                    .remember_set(md5, set, input.mirror_stars)
                    .map_err(ApiError::internal)?;
                return Ok((path, beatmap));
            }
            dest = revision.clone();
        }
    }
    for mirror in BEATMAP_MIRRORS {
        let temp = match app
            .downloads
            .beatmap_mirror(mirror, set, &app.paths.incoming)
            .await
        {
            Ok(temp) => temp,
            Err(error) => {
                tracing::debug!(mirror, set, ?error, "beatmap download missed");
                continue;
            }
        };
        let hash = md5.to_owned();
        let mods = input.mods;
        let (temp, beatmap) = tokio::task::spawn_blocking(move || {
            let beatmap = inspect_beatmap(&temp, &hash, mods);
            (temp, beatmap)
        })
        .await
        .map_err(ApiError::internal)?;
        match beatmap {
            Ok(mut beatmap) => {
                beatmap.beatmapset_id = set;
                beatmap.stars = beatmap.stars.or(input.mirror_stars);
                // Install atomically. If a simultaneous request filled the main
                // path, keep this version alongside it without replacing it.
                if let Err(error) = std::fs::hard_link(&temp, &dest) {
                    if error.kind() != ErrorKind::AlreadyExists {
                        return Err(ApiError::internal(error));
                    }
                    dest = revision;
                    persist(temp, &dest).map_err(ApiError::internal)?;
                }
                app.store
                    .remember_set(md5, set, input.mirror_stars)
                    .map_err(ApiError::internal)?;
                return Ok((dest, beatmap));
            }
            Err(error) => tracing::debug!(mirror, set, %error, "mirror archive did not match"),
        }
    }
    Err(ApiError::beatmap_missing())
}

fn run_blocking(
    app: Arc<App>,
    job: RenderJob,
    status: RenderStatus,
) -> anyhow::Result<(RenderResult, f64, Option<Beatmap>)> {
    let started = Instant::now();
    let fps = f64::from(job.options.render.fps.max(1));
    let mut stage = status.stage;
    let mut last_update = None;
    let mut update = |p: &Progress| {
        let now = Instant::now();
        if stage == Some(p.stage)
            && last_update.is_some_and(|last| now.duration_since(last) < Duration::from_millis(250))
        {
            return;
        }
        last_update = Some(now);
        stage = Some(p.stage);
        let changed = app.store.modify(&status.id, |status| {
            // Keep the terminal stage aligned with the published media URLs.
            if p.stage != Stage::Done {
                status.stage = Some(p.stage);
            }
            if p.fraction.is_finite() {
                status.progress = p.fraction.clamp(status.progress, 1.0);
            }
            status.render_fps =
                (p.render_fps.is_finite() && p.render_fps > 0.0).then_some(p.render_fps);
            status.eta_s = status
                .render_fps
                .map(|fps| p.frames_total.saturating_sub(p.frames_done) as f64 / f64::from(fps));
            if p.frames_total > 0 {
                status.video_duration_s = Some(p.frames_total as f64 / fps);
            }
        });
        if let Err(error) = changed {
            tracing::error!(%error, id = %status.id, "could not persist progress");
        }
    };
    if let Some(fake) = &app.fake_render {
        let result = fake_render(&job, fake, &mut update)?;
        Ok((result, started.elapsed().as_secs_f64(), None))
    } else {
        let summary = osu_pipeline::render(&job, &mut update, &AtomicBool::new(false))?;
        let size_bytes = job.output.metadata()?.len();
        anyhow::ensure!(
            size_bytes > 0 && job.thumbnail.as_ref().unwrap().metadata()?.len() > 0,
            "render output or thumbnail is empty"
        );
        let settings = &job.options.render;
        Ok((
            RenderResult {
                pp: Some(summary.play.pp),
                grade: Some(summary.play.grade),
                stats: summary.play.stats,
                video_duration_s: summary.video_duration_s,
                width: settings.width,
                height: settings.height,
                fps: settings.fps,
                size_bytes,
                encoder: summary.encoder,
            },
            summary.elapsed_s,
            Some(summary.play.beatmap.into()),
        ))
    }
}

/// Settings of the fake render mode (`OSU_REPLAY_FAKE_RENDER=1`), which
/// exercises the whole flow without the pipeline: a test pattern with a tone,
/// encoded `speed` times faster than real time into the live stream like a
/// real render, then remuxed to the MP4.
#[derive(Debug, Clone, Copy)]
pub struct FakeRender {
    pub duration_s: f64,
    pub speed: f64,
}

fn fake_render(
    job: &RenderJob,
    fake: &FakeRender,
    update: &mut dyn FnMut(&Progress),
) -> anyhow::Result<RenderResult> {
    const ENCODER: &str = "libx264";
    const RENDER_START: f32 = 0.06;
    const RENDER_END: f32 = 0.95;
    let settings = &job.options.render;
    let fps = settings.fps;
    let frames_total = (fake.duration_s * f64::from(fps)).round() as u64;
    let progress = |stage, fraction, frames_done, render_fps| Progress {
        stage,
        fraction,
        frames_done,
        frames_total,
        render_fps,
    };
    for (step, stage) in [Stage::Preparing, Stage::Simulating, Stage::Audio]
        .into_iter()
        .enumerate()
    {
        update(&progress(stage, step as f32 * 0.02, 0, 0.0));
        thread::sleep(Duration::from_millis(150));
    }
    update(&progress(Stage::Rendering, RENDER_START, 0, 0.0));

    let readrate = fake.speed.to_string();
    let video_source = format!(
        "testsrc=size={}x{}:rate={fps}",
        settings.width, settings.height
    );
    let mut encode = Command::new("ffmpeg");
    encode.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    // Paced like a renderer that runs `speed` times faster than real time.
    encode.args(["-readrate", &readrate, "-f", "lavfi", "-i", &video_source]);
    encode.args([
        "-readrate",
        &readrate,
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=44100",
    ]);
    encode.args(["-t", &fake.duration_s.to_string()]);
    encode.args([
        "-c:v",
        ENCODER,
        "-threads",
        "2",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-force_key_frames",
        "expr:gte(t,n_forced*1)",
        "-c:a",
        "aac",
        "-progress",
        "pipe:1",
        "-stats_period",
        "0.25",
    ]);
    match &job.stream_dir {
        Some(stream) => {
            encode
                .args([
                    "-f",
                    "hls",
                    "-hls_time",
                    "1",
                    "-hls_playlist_type",
                    "event",
                    "-hls_segment_type",
                    "fmp4",
                    "-hls_fmp4_init_filename",
                    "init.mp4",
                    "-hls_flags",
                    "temp_file+independent_segments",
                    "-hls_segment_filename",
                ])
                .arg(stream.join("seg%05d.m4s"))
                .arg(stream.join(stream::PLAYLIST));
        }
        None => {
            encode.args(["-movflags", "+faststart"]).arg(&job.output);
        }
    }
    let mut child = encode
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting ffmpeg")?;
    let stderr = child.stderr.take().expect("piped stderr");
    let errors = thread::spawn(move || {
        let mut text = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut text);
        text
    });
    let started = Instant::now();
    let mut out_time = 0.0;
    for line in BufReader::new(child.stdout.take().expect("piped stdout")).lines() {
        let line = line?;
        if let Some(value) = line.strip_prefix("out_time_us=") {
            out_time = value
                .parse::<f64>()
                .map_or(out_time, |us| us.max(0.0) / 1e6);
        } else if line.starts_with("progress=") {
            let frames_done = ((out_time * f64::from(fps)).round() as u64).min(frames_total);
            let elapsed = started.elapsed().as_secs_f64();
            let render_fps = if elapsed > 0.0 {
                frames_done as f64 / elapsed
            } else {
                0.0
            };
            let fraction = RENDER_START
                + (RENDER_END - RENDER_START) * (frames_done as f32 / frames_total.max(1) as f32);
            update(&progress(
                Stage::Rendering,
                fraction,
                frames_done,
                render_fps as f32,
            ));
        }
    }
    let status = child.wait().context("waiting for ffmpeg")?;
    let errors = errors.join().unwrap_or_default();
    anyhow::ensure!(status.success(), "ffmpeg: {errors}");

    update(&progress(Stage::Finalizing, RENDER_END, frames_total, 0.0));
    if let Some(stream) = &job.stream_dir {
        ffmpeg(
            Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
                .arg(stream.join(stream::PLAYLIST))
                .args(["-c", "copy", "-movflags", "+faststart"])
                .arg(&job.output),
        )?;
    }
    ffmpeg(
        Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-y",
                "-filter_threads",
                "1",
                "-i",
            ])
            .arg(&job.output)
            .args(["-frames:v", "1", "-threads", "1"])
            .arg(job.thumbnail.as_ref().unwrap()),
    )?;

    let replay =
        crate::files::parse_replay(&job.replay).map_err(|e| anyhow::anyhow!(e.1.message))?;
    Ok(RenderResult {
        pp: None,
        grade: replay.lazer.as_ref().and_then(|lazer| {
            serde_json::from_value(serde_json::Value::String(lazer.rank.clone()?)).ok()
        }),
        stats: Stats {
            score: replay.score.max(0) as u64,
            max_combo: replay.max_combo.into(),
            accuracy: replay.accuracy(),
            n300: replay.n300.into(),
            n100: replay.n100.into(),
            n50: replay.n50.into(),
            nmiss: replay.nmiss.into(),
            ..Stats::default()
        },
        video_duration_s: frames_total as f64 / f64::from(fps),
        width: settings.width,
        height: settings.height,
        fps,
        size_bytes: job.output.metadata()?.len(),
        encoder: ENCODER.into(),
    })
}

fn ffmpeg(command: &mut Command) -> anyhow::Result<()> {
    let result = command.output().context("starting ffmpeg")?;
    anyhow::ensure!(
        result.status.success(),
        "ffmpeg: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}
