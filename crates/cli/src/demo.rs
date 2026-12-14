//! `--demo`: the renderer's synthetic play through the real pipeline (audio
//! mix, GPU frames, encoder), to try the chain without a replay.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result};
use osu_pipeline::osu_renderer::demo;
use osu_pipeline::osu_sim::{EventKind, HitsoundEvent, HitsoundKind, Judgment, Simulation};
use osu_pipeline::osu_skin::Skin;
use osu_pipeline::{Play, Progress, RenderOptions, VideoJob, VideoSummary};

use crate::Args;

pub fn render(
    args: &Args,
    options: RenderOptions,
    work_dir: PathBuf,
    on_progress: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> Result<VideoSummary> {
    let mut sim = demo::simulation();
    add_hitsounds(&mut sim);
    let skin = match &args.skin {
        Some(path) => {
            Skin::load(path).with_context(|| format!("loading skin {}", path.display()))?
        }
        None => {
            // The demo skin's look, the built-in skin's sounds.
            let mut skin = demo::skin();
            skin.fallback = Some(Skin::builtin_arc());
            skin
        }
    };
    let (w, h) = (options.render.width, options.render.height);
    let play = Play {
        sim: Arc::new(sim),
        skin: Arc::new(skin),
        background: Some(demo::background(w.max(1), h.max(1))),
        beatmap_dir: None,
        player_name: Some("demo".into()),
    };
    let created = !work_dir.exists();
    let result = osu_pipeline::render_play(
        &play,
        &VideoJob {
            output: args.output.clone(),
            thumbnail: args.thumbnail.clone(),
            stream_dir: args.stream_dir.clone(),
            work_dir: work_dir.clone(),
            options,
            map_time_range: None,
            chunks: None,
        },
        on_progress,
        cancel,
    );
    if created {
        let _ = std::fs::remove_dir_all(&work_dir);
    }
    result
}

/// The demo play has no hitsounds: give it the ones the game would play for
/// its hits (normal set, from the skin).
fn add_hitsounds(sim: &mut Simulation) {
    let mut sounds = Vec::new();
    for e in &sim.events {
        let object = &sim.objects[e.object];
        let node = |n: usize| {
            object
                .slider()
                .and_then(|s| s.node_samples.get(n).cloned())
                .unwrap_or_else(|| object.samples.clone())
        };
        let (kind, samples) = match e.kind {
            EventKind::HeadHit => (HitsoundKind::Hit, node(0)),
            EventKind::SliderRepeat { hit: true } => (HitsoundKind::Hit, node(1)),
            EventKind::SliderEnd { hit: true } => (
                HitsoundKind::Hit,
                node(object.slider().map_or(0, |s| s.spans as usize)),
            ),
            EventKind::SliderTick { hit: true } => {
                (HitsoundKind::SliderTick, object.samples.clone())
            }
            EventKind::SpinnerBonus => (HitsoundKind::SpinnerBonus, object.samples.clone()),
            EventKind::ComboBreak => (HitsoundKind::ComboBreak, object.samples.clone()),
            EventKind::Judgment(j) if object.is_spinner() && j != Judgment::Miss => {
                (HitsoundKind::Hit, object.samples.clone())
            }
            _ => continue,
        };
        sounds.push(HitsoundEvent {
            time: e.time,
            kind,
            samples,
        });
    }
    sounds.sort_by(|a, b| a.time.total_cmp(&b.time));
    sim.hitsounds = sounds;
}
