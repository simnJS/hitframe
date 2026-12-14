use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Parser;
use osu_pipeline::{Progress, RenderJob, RenderOptions, RenderSummary, Stage, VideoSummary};

mod demo;

/// Render an osu! replay to a video.
#[derive(Parser)]
#[command(
    name = "osu-render",
    version,
    after_help = "Environment:\n  OSU_RENDER_CHUNKS=N  render and encode H.264 in N parallel chunks, one GPU \
                  renderer and one encoder session each (default 3; 1 = a single session)"
)]
struct Args {
    /// The replay (.osr).
    #[arg(required_unless_present = "demo")]
    replay: Option<PathBuf>,
    /// Beatmap .osz, folder, or .osu file.
    #[arg(short, long, required_unless_present = "demo")]
    beatmap: Option<PathBuf>,
    /// Skin .osk or folder (default: built-in skin).
    #[arg(short, long)]
    skin: Option<PathBuf>,
    /// Output video.
    #[arg(short, long, default_value = "replay.mp4")]
    output: PathBuf,
    /// Also write a JPEG thumbnail here.
    #[arg(long)]
    thumbnail: Option<PathBuf>,
    /// Render options as JSON (see osu_pipeline::RenderOptions), or @file.json.
    #[arg(long)]
    options: Option<String>,
    /// Video width (default: from --options, else 1920).
    #[arg(long)]
    width: Option<u32>,
    /// Video height (default: from --options, else 1080).
    #[arg(long)]
    height: Option<u32>,
    /// Frames per second (default: from --options, else 60).
    #[arg(long)]
    fps: Option<u32>,
    /// Also publish a live HLS stream (stream.m3u8) in this folder while rendering.
    #[arg(long)]
    stream_dir: Option<PathBuf>,
    /// Scratch folder (default: a new folder in the system temp dir, removed afterwards).
    #[arg(long)]
    work_dir: Option<PathBuf>,
    /// Render the renderer's built-in synthetic play (no replay or beatmap
    /// needed), with the built-in skin unless --skin is given.
    #[arg(long)]
    demo: bool,
    /// Print the summary as JSON.
    #[arg(long)]
    json: bool,
    /// Log what each step does and how long it takes.
    #[arg(short, long)]
    verbose: bool,
}

fn main() {
    let args = Args::parse();
    let default_filter = if args.verbose {
        "info,osu_pipeline=debug"
    } else {
        "warn"
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| default_filter.into()),
        )
        .with_writer(std::io::stderr)
        .init();
    if let Err(error) = run(args) {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run(args: Args) -> Result<()> {
    let mut options: RenderOptions = match &args.options {
        Some(json) => {
            let text = match json.strip_prefix('@') {
                Some(path) => std::fs::read_to_string(path)
                    .with_context(|| format!("reading options file {path}"))?,
                None => json.clone(),
            };
            serde_json::from_str(&text).context("invalid --options JSON")?
        }
        None => RenderOptions::default(),
    };
    if let Some(w) = args.width {
        options.render.width = w;
    }
    if let Some(h) = args.height {
        options.render.height = h;
    }
    if let Some(fps) = args.fps {
        options.render.fps = fps;
    }
    let work_dir = args
        .work_dir
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("osu-render-{}", std::process::id())));

    let cancel = Arc::new(AtomicBool::new(false));
    cancel_on_ctrl_c(&cancel);
    let mut line = ProgressLine::new();
    let mut on_progress = |p: &Progress| line.update(p);

    if args.demo {
        let summary = demo::render(&args, options, work_dir, &mut on_progress, &cancel);
        line.finish();
        let summary = summary?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&summary)?);
        } else {
            print_video(&args.output, &summary);
        }
        return Ok(());
    }

    let (Some(replay), Some(beatmap)) = (args.replay.clone(), args.beatmap.clone()) else {
        bail!("a replay and --beatmap are needed (or --demo)");
    };
    let job = RenderJob {
        replay,
        beatmap,
        skin: args.skin.clone(),
        output: args.output.clone(),
        thumbnail: args.thumbnail.clone(),
        stream_dir: args.stream_dir.clone(),
        work_dir,
        options,
    };
    let summary = osu_pipeline::render(&job, &mut on_progress, &cancel);
    line.finish();
    let summary = summary?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        print_summary(&job, &summary);
    }
    Ok(())
}

/// First Ctrl-C: stop the render cleanly (partial output removed). Second: quit.
fn cancel_on_ctrl_c(cancel: &Arc<AtomicBool>) {
    #[cfg(unix)]
    {
        let cancel = cancel.clone();
        // SAFETY: the handler only touches an atomic and calls `_exit`, both
        // async-signal-safe.
        let registered = unsafe {
            signal_hook_registry::register(libc::SIGINT, move || {
                if cancel.swap(true, Ordering::SeqCst) {
                    libc::_exit(130);
                }
            })
        };
        if let Err(error) = registered {
            tracing::warn!(%error, "Ctrl-C will not cancel cleanly");
        }
    }
    #[cfg(not(unix))]
    let _ = cancel;
}

/// One status line on stderr, rewritten in place on a terminal.
struct ProgressLine {
    tty: bool,
    started: Instant,
    last_print: Option<Instant>,
    last_stage: Option<Stage>,
    width: usize,
}

impl ProgressLine {
    fn new() -> Self {
        Self {
            tty: std::io::stderr().is_terminal(),
            started: Instant::now(),
            last_print: None,
            last_stage: None,
            width: 0,
        }
    }

    fn update(&mut self, p: &Progress) {
        let new_stage = self.last_stage != Some(p.stage);
        // Off a terminal (logs), one line per stage and every 2 s.
        let interval = if self.tty { 0.0 } else { 2.0 };
        if !new_stage
            && self
                .last_print
                .is_some_and(|t| t.elapsed().as_secs_f64() < interval)
        {
            return;
        }
        self.last_print = Some(Instant::now());
        self.last_stage = Some(p.stage);
        let mut text = format!(
            "[{:5.1}s] {:<10} {:5.1}%",
            self.started.elapsed().as_secs_f64(),
            format!("{:?}", p.stage),
            p.fraction * 100.0
        );
        if p.frames_total > 0 && matches!(p.stage, Stage::Rendering) {
            text += &format!("  {}/{} frames", p.frames_done, p.frames_total);
            if p.render_fps > 0.0 {
                let eta = p.frames_total.saturating_sub(p.frames_done) as f32 / p.render_fps;
                text += &format!("  {:.0} fps  ETA {eta:.1}s", p.render_fps);
            }
        }
        let mut err = std::io::stderr().lock();
        if self.tty {
            let pad = self.width.saturating_sub(text.len());
            let _ = write!(err, "\r{text}{}", " ".repeat(pad));
            self.width = text.len();
        } else {
            let _ = writeln!(err, "{text}");
        }
        let _ = err.flush();
    }

    fn finish(&mut self) {
        if self.tty && self.width > 0 {
            eprintln!();
            self.width = 0;
        }
    }
}

fn print_summary(job: &RenderJob, s: &RenderSummary) {
    let play = &s.play;
    let b = &play.beatmap;
    let st = &play.stats;
    let speed = s.video_duration_s / s.elapsed_s.max(1e-9);
    println!(
        "{} by {} [{}] ({:.2}*) played by {}{}",
        b.title,
        b.artist,
        b.version,
        b.stars,
        play.player_name,
        if play.mods.is_empty() {
            String::new()
        } else {
            format!(" +{}", play.mods.join(""))
        }
    );
    println!(
        "  {:?}  {:.2}%  {}x / {}x  {} / {} / {} / {} miss  {:.0}pp  score {}",
        play.grade,
        st.accuracy * 100.0,
        st.max_combo,
        b.max_combo,
        st.n300,
        st.n100,
        st.n50,
        st.nmiss,
        play.pp,
        st.score
    );
    println!(
        "  replay header: score {}, max combo {}x",
        play.replay_score, play.replay_max_combo
    );
    println!(
        "{}: {:.1} s of video, {} frames, {:.1} MB, {} — rendered in {:.2} s ({:.1}x real time, {:.0} fps)",
        job.output.display(),
        s.video_duration_s,
        s.frames,
        s.output_bytes as f64 / 1e6,
        s.encoder,
        s.elapsed_s,
        speed,
        s.frames as f64 / s.elapsed_s.max(1e-9)
    );
}

fn print_video(output: &std::path::Path, s: &VideoSummary) {
    println!(
        "{}: {:.1} s of video, {} frames, {:.1} MB, {} on {}",
        output.display(),
        s.video_duration_s,
        s.frames,
        s.output_bytes as f64 / 1e6,
        s.encoder,
        s.gpu
    );
    for (step, seconds) in &s.timings {
        println!("  {step:<26} {seconds:6.3} s");
    }
}
