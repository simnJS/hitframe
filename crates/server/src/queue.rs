use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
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
};

pub async fn dispatch(app: Arc<App>, concurrency: usize) {
    let slots = Arc::new(Semaphore::new(concurrency));
    loop {
        let slot = slots
            .clone()
            .acquire_owned()
            .await
            .expect("render semaphore open");
        match app.store.next() {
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
    let uploaded_beatmap = input.beatmapset_id.is_none();

    let result = async {
        // A restarted render owns this directory again. Discard its partial outputs.
        clean_dir(&work_dir).await?;
        for file in [&output, &thumbnail] {
            match tokio::fs::remove_file(file).await {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(ApiError::internal(error)),
            }
        }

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

        tokio::fs::create_dir(&work_dir)
            .await
            .map_err(ApiError::internal)?;
        let job = RenderJob {
            replay: dir.join("replay.osr"),
            beatmap: beatmap_path,
            skin: (render.skin.id != "default")
                .then(|| app.paths.skins.join(&render.skin.id).join("skin.osk")),
            output: output.clone(),
            thumbnail: Some(thumbnail.clone()),
            stream_dir: None,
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

    if let Err(error) = clean_dir(&work_dir).await {
        tracing::error!(?error, id = %render.id, "could not clean render work directory");
    }
    render.finished_at = Some(now());
    render.render_fps = None;
    render.eta_s = None;
    match result {
        Ok((result, elapsed, beatmap)) => {
            render.status = Status::Done;
            render.stage = Some(Stage::Done);
            render.progress = 1.0;
            render.elapsed_s = Some(elapsed);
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
                render.progress = status.borrow().progress;
                render.stage = status.borrow().stage;
            }
            render.status = Status::Failed;
            render.error = Some(error.1);
            let _ = tokio::fs::remove_file(output).await;
            let _ = tokio::fs::remove_file(thumbnail).await;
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
    mut status: RenderStatus,
) -> anyhow::Result<(RenderResult, f64, Option<Beatmap>)> {
    let started = Instant::now();
    let mut last_update = None;
    let mut update = |p: &Progress| {
        let now = Instant::now();
        if status.stage == Some(p.stage)
            && last_update.is_some_and(|last| now.duration_since(last) < Duration::from_millis(250))
        {
            return;
        }
        last_update = Some(now);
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
        if let Err(error) = app.store.publish(&status) {
            tracing::error!(%error, id = %status.id, "could not persist progress");
        }
    };
    if app.fake_render {
        let result = fake_render(&job, &mut update)?;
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

fn fake_render(job: &RenderJob, update: &mut dyn FnMut(&Progress)) -> anyhow::Result<RenderResult> {
    for (step, stage) in [
        Stage::Preparing,
        Stage::Simulating,
        Stage::Audio,
        Stage::Rendering,
        Stage::Rendering,
        Stage::Finalizing,
    ]
    .into_iter()
    .enumerate()
    {
        update(&Progress {
            stage,
            fraction: step as f32 / 6.0,
            frames_done: 0,
            frames_total: 0,
            render_fps: 0.0,
        });
        thread::sleep(Duration::from_millis(340));
    }
    const DURATION: f64 = 2.0;
    const ENCODER: &str = "libx264";
    let settings = &job.options.render;
    // The sample encodes through the same media delivery path as a real render.
    let video_source = format!(
        "testsrc=size={}x{}:rate={}",
        settings.width, settings.height, settings.fps
    );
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
                "-f",
                "lavfi",
                "-i",
                &video_source,
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100",
                "-t",
                &DURATION.to_string(),
                "-c:v",
                ENCODER,
                "-threads",
                "2",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-movflags",
                "+faststart",
            ])
            .arg(&job.output),
    )?;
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
        video_duration_s: DURATION,
        width: settings.width,
        height: settings.height,
        fps: settings.fps,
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
