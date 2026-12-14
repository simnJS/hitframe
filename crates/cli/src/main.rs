use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use clap::Parser;
use osu_pipeline::{RenderJob, RenderOptions};

/// Render an osu! replay to a video.
#[derive(Parser)]
#[command(name = "osu-render", version)]
struct Args {
    /// The replay (.osr).
    replay: PathBuf,
    /// Beatmap .osz or folder.
    #[arg(short, long)]
    beatmap: PathBuf,
    /// Skin .osk or folder (default: built-in skin).
    #[arg(short, long)]
    skin: Option<PathBuf>,
    /// Output video.
    #[arg(short, long, default_value = "replay.mp4")]
    output: PathBuf,
    /// Render options as JSON (see osu_pipeline::RenderOptions).
    #[arg(long)]
    options: Option<String>,
    #[arg(long, default_value_t = 1920)]
    width: u32,
    #[arg(long, default_value_t = 1080)]
    height: u32,
    #[arg(long, default_value_t = 60)]
    fps: u32,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args = Args::parse();
    let mut options: RenderOptions = match &args.options {
        Some(json) => serde_json::from_str(json)?,
        None => RenderOptions::default(),
    };
    options.render.width = args.width;
    options.render.height = args.height;
    options.render.fps = args.fps;
    let work_dir = std::env::temp_dir().join(format!("osu-render-{}", std::process::id()));
    let job = RenderJob {
        replay: args.replay,
        beatmap: args.beatmap,
        skin: args.skin,
        output: args.output,
        thumbnail: None,
        stream_dir: None,
        work_dir,
        options,
    };
    let cancel = AtomicBool::new(false);
    let summary = osu_pipeline::render(&job, &mut |p| eprintln!("{:?} {:.0}%", p.stage, p.fraction * 100.0), &cancel)?;
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}
