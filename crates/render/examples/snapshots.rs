//! Write PNG snapshots of the demo play (or a real replay) for visual checks.
//!
//! ```text
//! cargo run --release -p osu-renderer --example snapshots [WIDTHxHEIGHT]
//! ```
//! Output: `target/snapshots/*.png`.

use std::path::PathBuf;
use std::sync::Arc;

use osu_renderer::{RenderSettings, Renderer, demo};
use osu_sim::Mods;

fn main() -> anyhow::Result<()> {
    let size = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "1920x1080".into());
    let (w, h) = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or((1920, 1080));
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/snapshots");
    std::fs::create_dir_all(&out)?;
    let skin = Arc::new(demo::skin());
    let variants: [(&str, Mods); 3] = [
        ("nomod", Mods::default()),
        ("hd", Mods(Mods::HIDDEN)),
        ("fl", Mods(Mods::FLASHLIGHT | Mods::HIDDEN)),
    ];
    for (name, mods) in variants {
        let sim = Arc::new(demo::simulation_with_mods(mods));
        let settings = RenderSettings {
            width: w,
            height: h,
            player_name: Some("demo player".into()),
            ..Default::default()
        };
        let mut r = Renderer::new(
            sim.clone(),
            skin.clone(),
            Some(demo::background(1600, 900)),
            settings,
        )?;
        if name == "nomod" {
            println!("GPU: {:?}", r.gpu_info());
        }
        for (label, t) in demo::key_instants(&sim) {
            if name != "nomod"
                && !matches!(
                    label,
                    "circles" | "slider-snaking" | "slider-repeat-mid-follow"
                )
            {
                continue;
            }
            let path = out.join(format!("{name}-{label}.png"));
            r.render_image(t)?.save(&path)?;
            println!("{}", path.display());
        }
    }
    Ok(())
}
