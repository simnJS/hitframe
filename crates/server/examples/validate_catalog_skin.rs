use std::{env, path::Path};

use anyhow::{Context, ensure};

fn main() -> anyhow::Result<()> {
    let mut invalid = 0;
    for filename in env::args_os().skip(1) {
        let path = Path::new(&filename);
        if let Err(error) = validate(path) {
            eprintln!("{}: {error:#}", path.display());
            invalid += 1;
        }
    }
    ensure!(invalid == 0, "{invalid} catalog archives failed validation");
    Ok(())
}

fn validate(path: &Path) -> anyhow::Result<()> {
    let skin = osu_skin::Skin::load(path).context("could not load .osk")?;
    ensure!(
        skin.textures.contains_key("hitcircle") && skin.textures.contains_key("approachcircle"),
        "missing osu!standard circle sprites"
    );
    Ok(())
}
