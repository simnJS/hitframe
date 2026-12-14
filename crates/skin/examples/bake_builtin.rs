//! Regenerate `crates/skin/assets/builtin.bin`, the pre-baked built-in skin.
//! Run after changing `builtin.rs`, `canvas.rs` or `sounds.rs`:
//!   cargo run --release -p osu-skin --example bake_builtin
//! then rebuild (the blob is embedded with `include_bytes!`).

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/builtin.bin");
    let skin = osu_skin::internal::generate_builtin();
    let blob = osu_skin::internal::bake(&skin);
    std::fs::write(&out, &blob)?;
    println!(
        "wrote {} ({} textures, {} sounds, {} bytes)",
        out.display(),
        skin.textures.len(),
        skin.sounds.len(),
        blob.len()
    );
    Ok(())
}
