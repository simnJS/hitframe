//! Timing of skin preparation: `cargo run --release -p osu-skin --example bench_load [skin.osk]`.

use std::path::PathBuf;
use std::time::Instant;

use osu_skin::Skin;

fn main() -> anyhow::Result<()> {
    let t = Instant::now();
    let b = Skin::builtin();
    println!(
        "Skin::builtin()  {:>8.1} ms ({} textures, {} sounds)",
        t.elapsed().as_secs_f64() * 1e3,
        b.textures.len(),
        b.sounds.len()
    );
    let px: usize = b.textures.values().map(|t| t.image.as_raw().len()).sum();
    let snd: usize = b.sounds.values().map(|s| s.len()).sum();
    println!("builtin raw RGBA {px} bytes, sounds {snd} bytes");
    if let Some(path) = std::env::args().nth(1) {
        let t = Instant::now();
        let s = Skin::load(&PathBuf::from(&path))?;
        println!(
            "Skin::load({path}) {:>8.1} ms ({} textures, {} sounds)",
            t.elapsed().as_secs_f64() * 1e3,
            s.textures.len(),
            s.sounds.len()
        );
    }
    Ok(())
}
