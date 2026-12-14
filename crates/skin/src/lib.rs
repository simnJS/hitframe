//! osu! skins: load a `.osk` archive or a skin folder, parse `skin.ini`, and
//! look textures and sounds up the way osu!stable does (`name@2x.png` before
//! `name.png`, animation frames `name-0..n` or `name0..n`, case-insensitive
//! file names), falling back to the built-in default skin for anything missing.
//!
//! # Contract
//! The public API in this file is used by `osu-renderer` and `osu-encode`,
//! developed in parallel: add freely, avoid renaming or removing.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use image::RgbaImage;

mod bake;
mod builtin;
mod canvas;
mod ini;
mod loader;
mod par;
mod sounds;

/// A decoded texture.
#[derive(Debug, Clone)]
pub struct Texture {
    pub image: Arc<RgbaImage>,
    /// 2.0 when loaded from an `@2x` file, else 1.0. The texture's size in
    /// osu!'s 640x480 skin coordinate space is `image size / scale`.
    pub scale: f32,
}

impl Texture {
    pub fn new(image: RgbaImage, scale: f32) -> Self {
        Self {
            image: Arc::new(image),
            scale,
        }
    }
    pub fn width(&self) -> u32 {
        self.image.width()
    }
    pub fn height(&self) -> u32 {
        self.image.height()
    }
}

/// Values of `skin.ini` the renderer uses. Defaults are osu!stable's.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinIni {
    pub name: String,
    pub author: String,
    /// `Version:` (1.0 … 2.7; "latest" = 2.7). Defaults to 1.0 for user skins
    /// without the key, 2.7 for the built-in skin.
    pub version: f32,
    pub animation_framerate: Option<f32>,
    pub cursor_centre: bool,
    pub cursor_expand: bool,
    pub cursor_rotate: bool,
    pub cursor_trail_rotate: bool,
    pub hit_circle_overlay_above_number: bool,
    pub slider_ball_flip: bool,
    pub allow_slider_ball_tint: bool,
    pub spinner_fade_playfield: bool,
    pub spinner_no_blink: bool,
    pub layered_hit_sounds: bool,
    pub combo_colors: Vec<[u8; 3]>,
    pub slider_border: [u8; 3],
    pub slider_track_override: Option<[u8; 3]>,
    pub slider_ball: Option<[u8; 3]>,
    pub spinner_background: Option<[u8; 3]>,
    pub star_break_additive: [u8; 3],
    pub input_overlay_text: [u8; 3],
    pub hit_circle_prefix: String,
    pub hit_circle_overlap: i32,
    pub score_prefix: String,
    pub score_overlap: i32,
    pub combo_prefix: String,
    pub combo_overlap: i32,
}

impl Default for SkinIni {
    fn default() -> Self {
        Self {
            name: String::new(),
            author: String::new(),
            version: 1.0,
            animation_framerate: None,
            cursor_centre: true,
            cursor_expand: true,
            cursor_rotate: true,
            cursor_trail_rotate: false,
            hit_circle_overlay_above_number: true,
            slider_ball_flip: false,
            allow_slider_ball_tint: false,
            spinner_fade_playfield: false,
            spinner_no_blink: false,
            layered_hit_sounds: true,
            combo_colors: vec![[255, 192, 0], [0, 202, 0], [18, 124, 255], [242, 24, 57]],
            slider_border: [255, 255, 255],
            slider_track_override: None,
            slider_ball: None,
            spinner_background: None,
            star_break_additive: [255, 182, 193],
            input_overlay_text: [0, 0, 0],
            hit_circle_prefix: "default".into(),
            hit_circle_overlap: -2,
            score_prefix: "score".into(),
            score_overlap: 0,
            combo_prefix: "score".into(),
            combo_overlap: 0,
        }
    }
}

impl SkinIni {
    /// Parse a `skin.ini` document. Missing or malformed entries fall back to
    /// osu!stable defaults (`SkinIni::default()`).
    pub fn parse(input: &str) -> Self {
        ini::parse_skin_ini(input)
    }
}

/// Regeneration of the pre-baked built-in skin (`assets/builtin.bin`); for the
/// `bake_builtin` example and the freshness test only.
#[doc(hidden)]
pub mod internal {
    /// Generate the built-in skin procedurally (slow, ~0.4 s).
    pub fn generate_builtin() -> crate::Skin {
        crate::builtin::generate_builtin_skin()
    }
    /// Serialize a generated skin into the `assets/builtin.bin` format.
    pub fn bake(skin: &crate::Skin) -> Vec<u8> {
        crate::bake::bake(skin)
    }
    /// The embedded `assets/builtin.bin`.
    pub fn baked_blob() -> &'static [u8] {
        crate::bake::BAKED
    }
}

/// Options of [`Skin::load_with`].
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// Decode every texture of the skin. By default only the elements an
    /// osu!standard renderer uses are decoded (no mania / taiko / catch / menu
    /// files, see `loader::Filter`), which is several times faster on big skins.
    pub all_elements: bool,
}

/// A loaded skin. Lookups fall back to the built-in default skin.
#[derive(Debug, Clone)]
pub struct Skin {
    pub ini: SkinIni,
    /// Textures by lowercase element name without extension or `@2x`
    /// (e.g. "hitcircle", "hit300-0", "default-5", "score-comma").
    pub textures: HashMap<String, Texture>,
    /// Raw sound files (wav / ogg / mp3) by lowercase name without extension
    /// (e.g. "soft-hitwhistle", "combobreak").
    pub sounds: HashMap<String, Arc<Vec<u8>>>,
    /// Built-in default skin, consulted when this skin lacks an element.
    /// `None` for the default skin itself.
    pub fallback: Option<Arc<Skin>>,
}

impl Skin {
    /// Load a skin from a `.osk` / `.zip` archive or a folder.
    ///
    /// Only the elements an osu!standard renderer uses are decoded (see
    /// [`LoadOptions`]); use [`Skin::load_with`] to decode everything.
    pub fn load(path: &Path) -> anyhow::Result<Skin> {
        loader::load_skin(path, &LoadOptions::default())
    }

    /// [`Skin::load`] with explicit [`LoadOptions`].
    pub fn load_with(path: &Path, opts: &LoadOptions) -> anyhow::Result<Skin> {
        loader::load_skin(path, opts)
    }

    /// Load a skin from any seekable `.osk` / `.zip` archive reader.
    pub fn load_zip<R: Read + Seek>(reader: R) -> anyhow::Result<Skin> {
        loader::load_skin_from_zip(reader, &LoadOptions::default())
    }

    /// [`Skin::load_zip`] with explicit [`LoadOptions`].
    pub fn load_zip_with<R: Read + Seek>(reader: R, opts: &LoadOptions) -> anyhow::Result<Skin> {
        loader::load_skin_from_zip(reader, opts)
    }

    /// The built-in default skin (generated at `@2x`, cached, no third-party assets).
    pub fn builtin() -> Skin {
        builtin::builtin_skin()
    }

    /// Shared handle to the cached built-in default skin.
    pub fn builtin_arc() -> Arc<Skin> {
        builtin::builtin_arc()
    }

    /// A skin with no elements and default ini values (tests, placeholders).
    pub fn empty() -> Skin {
        Skin {
            ini: SkinIni::default(),
            textures: HashMap::new(),
            sounds: HashMap::new(),
            fallback: None,
        }
    }

    /// Add or replace a texture (tests, beatmap-provided skin elements).
    pub fn insert_texture(&mut self, name: &str, texture: Texture) {
        self.textures.insert(normalize_key(name), texture);
    }

    /// Texture `name` (e.g. "hitcircle"), from this skin or the fallback.
    pub fn texture(&self, name: &str) -> Option<&Texture> {
        let key = normalize_key(name);
        self.textures
            .get(&key)
            .or_else(|| self.fallback.as_deref().and_then(|f| f.texture(&key)))
    }

    /// Animation frames: `name{-}0`, `name{-}1`… if present (with `dash`,
    /// "hit300-0"; without, "sliderb0"), else the single texture `name`.
    /// Empty when neither exists. Frames all come from the same skin.
    pub fn animation(&self, name: &str, dash: bool) -> Vec<&Texture> {
        let key = normalize_key(name);
        let sep = if dash { "-" } else { "" };
        let frames: Vec<&Texture> = (0..)
            .map_while(|i| self.textures.get(&format!("{key}{sep}{i}")))
            .collect();
        if !frames.is_empty() {
            return frames;
        }
        if let Some(t) = self.textures.get(&key) {
            return vec![t];
        }
        self.fallback
            .as_deref()
            .map(|f| f.animation(&key, dash))
            .unwrap_or_default()
    }

    /// Sound file bytes for `name` (e.g. "normal-hitnormal"), from this skin or the fallback.
    pub fn sound(&self, name: &str) -> Option<&[u8]> {
        let key = normalize_key(name);
        self.sounds
            .get(&key)
            .map(|v| v.as_slice())
            .or_else(|| self.fallback.as_deref().and_then(|f| f.sound(&key)))
    }

    /// Combo colours to use (skin.ini, else defaults).
    pub fn combo_colors(&self) -> &[[u8; 3]] {
        &self.ini.combo_colors
    }
}

fn normalize_key(name: &str) -> String {
    name.replace('\\', "/").to_ascii_lowercase()
}

/// UI font (Exo 2, SIL Open Font License, see `assets/fonts/OFL.txt`) for
/// text that skins don't provide: player name, map title, pp counter…
pub mod fonts {
    pub const REGULAR: &[u8] = include_bytes!("../assets/fonts/Exo2-Regular.ttf");
    pub const BOLD: &[u8] = include_bytes!("../assets/fonts/Exo2-Bold.ttf");
}
