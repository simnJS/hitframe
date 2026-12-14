//! Write PNG snapshots for visual checks.
//!
//! ```text
//! cargo run --release -p osu-renderer --example snapshots -- [WIDTHxHEIGHT] [--skin SKIN.osk|DIR]
//! ```
//! Renders the synthetic demo play (see `osu_renderer::demo`) at a few key
//! instants with the demo skin, osu-skin's built-in skin and, when given, a
//! real skin; plus Hidden / Flashlight variants. Output: `target/snapshots/`.

use std::path::PathBuf;
use std::sync::Arc;

use osu_renderer::{RenderSettings, Renderer, demo};
use osu_sim::Mods;
use osu_skin::Skin;

fn main() -> anyhow::Result<()> {
    let mut size = (1920, 1080);
    let mut skin_path = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--skin" {
            skin_path = args.next().map(PathBuf::from);
        } else if let Some((w, h)) = a.split_once('x') {
            size = (w.parse()?, h.parse()?);
        }
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/snapshots");
    std::fs::create_dir_all(&out)?;

    let mut skins: Vec<(&str, Arc<Skin>)> = vec![
        ("demo", Arc::new(demo::skin())),
        ("builtin", Skin::builtin_arc()),
    ];
    if let Some(p) = &skin_path {
        let mut s = Skin::load(p)?;
        if s.fallback.is_none() {
            s.fallback = Some(Skin::builtin_arc());
        }
        skins.push(("custom", Arc::new(s)));
    }
    let variants: [(&str, Mods); 3] = [
        ("nomod", Mods::default()),
        ("hd", Mods(Mods::HIDDEN)),
        ("fl", Mods(Mods::FLASHLIGHT | Mods::HIDDEN)),
    ];
    for (skin_name, skin) in &skins {
        for (mods_name, mods) in variants {
            let sim = Arc::new(demo::simulation_with_mods(mods));
            let settings = RenderSettings {
                width: size.0,
                height: size.1,
                player_name: Some("demo player".into()),
                ..Default::default()
            };
            let bg = demo::background(1600, 900);
            let mut r = Renderer::new(sim.clone(), skin.clone(), Some(bg), settings)?;
            if mods_name == "nomod" && *skin_name == "demo" {
                println!("GPU: {:?}", r.gpu_info());
            }
            for (label, t) in demo::key_instants(&sim) {
                let extra = mods_name != "nomod";
                if extra
                    && !matches!(
                        label,
                        "circles" | "slider-snaking" | "slider-repeat-mid-follow"
                    )
                {
                    continue;
                }
                let path = out.join(format!("{skin_name}-{mods_name}-{label}.png"));
                r.render_image(t)?.save(&path)?;
                println!("{}", path.display());
            }
        }
    }
    Ok(())
}
