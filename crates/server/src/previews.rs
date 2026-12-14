use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use image::{DynamicImage, ImageFormat};
use osu_renderer::{RenderSettings, Renderer, demo};
use osu_skin::Skin;
use tokio::sync::mpsc;

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;
// The first slider is active, with approach rings for the next objects.
const MAP_TIME_MS: f64 = 3600.0;

#[derive(Clone)]
pub struct Previews {
    root: PathBuf,
    queue: mpsc::UnboundedSender<String>,
}

impl Previews {
    pub fn new(root: PathBuf) -> Self {
        let (queue, mut requests) = mpsc::unbounded_channel::<String>();
        let directory = root.clone();
        tokio::spawn(async move {
            while let Some(id) = requests.recv().await {
                let dir = directory.join(&id);
                if dir.join("preview.jpg").is_file() {
                    continue;
                }
                let builtin = id == "default";
                let generate = tokio::task::spawn_blocking(move || generate(&dir, builtin)).await;
                match generate {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => tracing::warn!(%id, %error, "could not render skin preview"),
                    Err(error) => tracing::warn!(%id, %error, "skin preview worker failed"),
                }
            }
        });
        Self { root, queue }
    }

    pub fn path(&self, id: &str) -> PathBuf {
        self.root.join(id).join("preview.jpg")
    }

    pub fn url(&self, id: &str) -> Option<String> {
        self.path(id)
            .is_file()
            .then(|| format!("/media/skins/{id}/preview.jpg"))
    }

    pub fn schedule(&self, id: &str) {
        if !self.path(id).is_file() {
            let _ = self.queue.send(id.to_owned());
        }
    }
}

fn generate(dir: &Path, builtin: bool) -> anyhow::Result<()> {
    let skin = if builtin {
        Skin::builtin_arc()
    } else {
        Arc::new(Skin::load(&dir.join("skin.osk"))?)
    };
    let settings = RenderSettings {
        width: WIDTH,
        height: HEIGHT,
        beatmap_colors: false,
        ..RenderSettings::default()
    };
    // Reuse the demo inputs across frames. Each renderer owns a skin-specific atlas.
    static SCENE: OnceLock<Arc<osu_sim::Simulation>> = OnceLock::new();
    static BACKGROUND: OnceLock<image::RgbaImage> = OnceLock::new();
    let sim = SCENE.get_or_init(|| Arc::new(demo::simulation()));
    let background = BACKGROUND.get_or_init(|| demo::background(WIDTH, HEIGHT));
    let mut renderer = Renderer::new(Arc::clone(sim), skin, Some(background.clone()), settings)?;
    let frame = DynamicImage::ImageRgba8(renderer.render_image(MAP_TIME_MS)?).into_rgb8();
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    DynamicImage::ImageRgb8(frame).write_to(file.as_file_mut(), ImageFormat::Jpeg)?;
    crate::files::persist(file.into_temp_path(), &dir.join("preview.jpg"))
}
