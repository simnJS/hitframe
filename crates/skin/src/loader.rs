//! Load an osu! skin from a `.osk` / `.zip` archive or a directory.
//!
//! Loading is fast on purpose (it is a visible share of a render):
//! * the archive is held in memory and entries are inflated straight from it
//!   (nothing is extracted to disk);
//! * only the elements an osu!standard renderer can use are decoded, see
//!   [`Filter`] (mania / taiko / catch / menu / ranking-screen files are not);
//! * of `name@2x.png` / `name.png` only the winning file is decoded (the other
//!   one only if the first is corrupt);
//! * what is left is read and decoded in parallel (rayon; sequential on wasm32).
//!
//! Skins often ship empty or junk files on purpose, to hide an element or mute
//! a sound: those become a transparent 1x1 texture / a silent WAV, silently.

use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use image::{ImageFormat, Rgba, RgbaImage};
use zip::ZipArchive;

use crate::builtin::builtin_arc;
use crate::ini::parse_skin_ini;
use crate::par::par_map_init;
use crate::{LoadOptions, Skin, SkinIni, Texture};

/// Files shorter than this cannot be a real image or sound (a PNG header alone
/// is 8 bytes + chunks, a WAV header 44): they are deliberate placeholders.
const PLACEHOLDER_MAX_LEN: usize = 16;
const PNG_SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// One file of the skin, not read yet.
struct Entry {
    /// Forward-slash separated relative path without leading slash.
    path: String,
    /// Position in the [`Source`] (zip index, or index into the dir listing).
    loc: usize,
}

/// Where the bytes of the entries come from. `Sync`: shared by the workers.
enum Source {
    Dir(Vec<PathBuf>),
    Zip(Vec<u8>),
}

/// Per-worker reader over a [`Source`].
enum Handle<'a> {
    Dir(&'a [PathBuf]),
    Zip(Option<ZipArchive<Cursor<&'a [u8]>>>),
}

impl Source {
    fn open(&self) -> Handle<'_> {
        match self {
            Source::Dir(paths) => Handle::Dir(paths),
            Source::Zip(bytes) => Handle::Zip(ZipArchive::new(Cursor::new(bytes.as_slice())).ok()),
        }
    }
}

impl Handle<'_> {
    fn read(&mut self, loc: usize) -> std::io::Result<Vec<u8>> {
        match self {
            Handle::Dir(paths) => fs::read(&paths[loc]),
            Handle::Zip(archive) => {
                let archive = archive
                    .as_mut()
                    .ok_or_else(|| std::io::Error::other("zip archive unreadable"))?;
                let mut file = archive.by_index(loc).map_err(std::io::Error::other)?;
                let mut bytes = Vec::with_capacity(file.size().min(64 * 1024 * 1024) as usize);
                file.read_to_end(&mut bytes)?;
                Ok(bytes)
            }
        }
    }
}

/// Load a skin from a `.osk` / `.zip` file or a directory.
pub fn load_skin(path: &Path, opts: &LoadOptions) -> Result<Skin> {
    if !path.exists() {
        anyhow::bail!("skin path does not exist: {}", path.display());
    }
    let (source, entries) = if path.is_dir() {
        list_dir(path)?
    } else {
        let bytes = fs::read(path)
            .with_context(|| format!("failed to open skin archive: {}", path.display()))?;
        list_zip(bytes)
            .with_context(|| format!("failed to read skin archive: {}", path.display()))?
    };
    Ok(build_skin(&source, entries, opts))
}

/// Load a skin from any seekable reader containing a `.osk` / `.zip` archive.
pub fn load_skin_from_zip<R: Read + Seek>(mut reader: R, opts: &LoadOptions) -> Result<Skin> {
    let mut bytes = Vec::new();
    reader.seek(SeekFrom::Start(0))?;
    reader
        .read_to_end(&mut bytes)
        .context("failed to read skin zip archive")?;
    let (source, entries) = list_zip(bytes).context("failed to read skin zip archive")?;
    Ok(build_skin(&source, entries, opts))
}

fn list_dir(root: &Path) -> Result<(Source, Vec<Entry>)> {
    let mut paths = Vec::new();
    let mut entries = Vec::new();
    collect_dir(root, root, &mut paths, &mut entries)?;
    Ok((Source::Dir(paths), entries))
}

fn collect_dir(
    root: &Path,
    dir: &Path,
    paths: &mut Vec<PathBuf>,
    out: &mut Vec<Entry>,
) -> Result<()> {
    let mut dir_entries: Vec<_> = fs::read_dir(dir)
        .with_context(|| format!("failed to read directory: {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed to iterate directory: {}", dir.display()))?;
    dir_entries.sort_by_key(|e| e.file_name());

    for entry in dir_entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("failed to stat: {}", path.display()))?;
        if file_type.is_dir() {
            collect_dir(root, &path, paths, out)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if should_ignore_path(&rel) {
                continue;
            }
            out.push(Entry {
                path: rel,
                loc: paths.len(),
            });
            paths.push(path);
        }
    }
    Ok(())
}

fn list_zip(bytes: Vec<u8>) -> Result<(Source, Vec<Entry>)> {
    let mut archive = ZipArchive::new(Cursor::new(bytes.as_slice()))?;
    let mut entries = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        // `by_index_raw`: no decompression, names only.
        let file = archive.by_index_raw(i)?;
        if file.is_dir() {
            continue;
        }
        let raw_name = match file.name() {
            Ok(name) => name.into_owned(),
            Err(_) => String::from_utf8_lossy(file.name_raw()).into_owned(),
        };
        let norm = normalize_rel_path(&raw_name);
        if norm.is_empty() || should_ignore_path(&norm) {
            continue;
        }
        entries.push(Entry { path: norm, loc: i });
    }
    drop(archive);
    Ok((Source::Zip(bytes), entries))
}

fn normalize_rel_path(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn should_ignore_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    for seg in lower.split('/') {
        if seg == "__macosx" || seg == ".ds_store" || seg == "thumbs.db" || seg == ".git" {
            return true;
        }
    }
    false
}

/// If every entry resides inside one single top-level directory, strip that prefix.
fn strip_single_top_dir(entries: &mut [Entry]) {
    if entries.is_empty() {
        return;
    }
    let mut common_dir: Option<String> = None;
    for entry in entries.iter() {
        let Some((first, _rest)) = entry.path.split_once('/') else {
            return;
        };
        let first_lower = first.to_ascii_lowercase();
        match &common_dir {
            None => common_dir = Some(first_lower),
            Some(prev) if *prev == first_lower => {}
            Some(_) => return,
        }
    }

    if common_dir.is_some() {
        for entry in entries.iter_mut() {
            if let Some((_, rest)) = entry.path.split_once('/') {
                entry.path = rest.to_string();
            }
        }
    }
}

/// Which texture elements are decoded: those an osu!standard renderer uses.
///
/// Element names are matched on the lowercase path without extension and
/// without `@2x`. Everything else (mania `mania-*`, taiko `taiko-*`, catch
/// `fruit-*`, `pippidon*`, menu / song-select / pause / fail screens, the
/// hundreds of `play-skip-N` / `menu-back-N` animation frames some skins ship…)
/// is neither read nor decoded. Files in sub-folders are judged on their file
/// name.
///
/// Allowed:
/// * exact: `approachcircle`, `reversearrow`, `lighting`;
/// * prefixes: `hit` (`hitcircle`, `hitcircleoverlay`, `hit0/50/100/300`,
///   `hit100k`…), `slider` (`sliderb`, `sliderstartcircle`,
///   `sliderfollowcircle`, `sliderscorepoint`…), `followpoint`, `cursor`
///   (`cursormiddle`, `cursortrail`, `cursor-smoke`…);
/// * `spinner-`, `scorebar-`, `inputoverlay-`, `selection-mod-` (HUD mod
///   icons), `score-` and `default-` (stable's default digit fonts);
/// * letter grades `ranking-{x,xh,s,sh,a,b,c,d}[-small]`;
/// * the digit fonts named by `skin.ini` (`HitCirclePrefix`, `ScorePrefix`,
///   `ComboPrefix`): `<prefix>-*` (`numbers-0`, `fonts/digits-0`…).
///
/// Sounds are not filtered (they are only copied). [`LoadOptions::all_elements`]
/// disables the filter.
pub struct Filter {
    all: bool,
    ini_prefixes: Vec<String>,
}

impl Filter {
    pub fn new(ini: &SkinIni, opts: &LoadOptions) -> Self {
        let ini_prefixes = [&ini.hit_circle_prefix, &ini.score_prefix, &ini.combo_prefix]
            .iter()
            .map(|p| format!("{}-", p.replace('\\', "/").to_ascii_lowercase()))
            .collect();
        Self {
            all: opts.all_elements,
            ini_prefixes,
        }
    }

    /// Whether the texture element `key` (lowercase, no extension, no `@2x`) is decoded.
    pub fn allows(&self, key: &str) -> bool {
        const EXACT: &[&str] = &["approachcircle", "reversearrow", "lighting"];
        const PREFIXES: &[&str] = &[
            "hit",
            "slider",
            "followpoint",
            "cursor",
            "spinner-",
            "scorebar-",
            "inputoverlay-",
            "selection-mod-",
            "score-",
            "default-",
        ];
        const GRADES: &[&str] = &["x", "xh", "s", "sh", "a", "b", "c", "d"];

        if self.all
            || self
                .ini_prefixes
                .iter()
                .any(|p| key.starts_with(p.as_str()))
        {
            return true;
        }
        // Sub-folders (`fonts/score-0`, `slider/glow/sliderb`): judged on the file name.
        let key = key.rsplit('/').next().unwrap_or(key);
        if EXACT.contains(&key) || PREFIXES.iter().any(|p| key.starts_with(p)) {
            return true;
        }
        key.strip_prefix("ranking-").is_some_and(|rest| {
            let grade = rest.strip_suffix("-small").unwrap_or(rest);
            GRADES.contains(&grade)
        })
    }
}

struct TextureCandidate {
    /// Higher priority wins: @2x beats 1x; png beats jpg.
    priority: u8,
    scale: f32,
    original_path: String,
    loc: usize,
}

enum Job {
    Texture(String, Vec<TextureCandidate>),
    Sound(String, usize),
}

enum Output {
    Texture(String, Texture),
    Sound(String, Arc<Vec<u8>>),
    Skipped,
}

fn build_skin(source: &Source, mut entries: Vec<Entry>, opts: &LoadOptions) -> Skin {
    strip_single_top_dir(&mut entries);

    // skin.ini first: its digit-font prefixes extend the element filter.
    let mut handle = source.open();
    let mut ini = SkinIni::default();
    if let Some(entry) = entries
        .iter()
        .find(|e| e.path.eq_ignore_ascii_case("skin.ini"))
        && let Ok(bytes) = handle.read(entry.loc)
    {
        ini = parse_skin_ini(&String::from_utf8_lossy(&bytes));
    }
    drop(handle);
    let filter = Filter::new(&ini, opts);

    let mut texture_candidates: HashMap<String, Vec<TextureCandidate>> = HashMap::new();
    let mut sound_candidates: HashMap<String, (u8, usize)> = HashMap::new();

    for entry in entries {
        let lower = entry.path.to_ascii_lowercase();
        let Some((stem, ext)) = lower.rsplit_once('.') else {
            continue;
        };

        match ext {
            "png" | "jpg" | "jpeg" => {
                let (base_key, is_2x) = match stem.strip_suffix("@2x") {
                    Some(stripped) => (stripped, true),
                    None => (stem, false),
                };
                if base_key.is_empty() || !filter.allows(base_key) {
                    continue;
                }
                let is_png = ext == "png";
                let priority = (if is_2x { 2 } else { 0 }) + (if is_png { 1 } else { 0 });
                let scale = if is_2x { 2.0 } else { 1.0 };
                texture_candidates
                    .entry(base_key.to_string())
                    .or_default()
                    .push(TextureCandidate {
                        priority,
                        scale,
                        original_path: entry.path,
                        loc: entry.loc,
                    });
            }
            "wav" | "ogg" | "mp3" => {
                if stem.is_empty() {
                    continue;
                }
                let priority = match ext {
                    "wav" => 3,
                    "ogg" => 2,
                    "mp3" => 1,
                    _ => 0,
                };
                let replace = sound_candidates
                    .get(stem)
                    .map(|prev| priority > prev.0)
                    .unwrap_or(true);
                if replace {
                    sound_candidates.insert(stem.to_string(), (priority, entry.loc));
                }
            }
            _ => {}
        }
    }

    let mut jobs: Vec<Job> = Vec::with_capacity(texture_candidates.len() + sound_candidates.len());
    for (key, mut cands) in texture_candidates {
        cands.sort_by_key(|c| std::cmp::Reverse(c.priority));
        jobs.push(Job::Texture(key, cands));
    }
    for (key, (_, loc)) in sound_candidates {
        jobs.push(Job::Sound(key, loc));
    }

    let outputs = par_map_init(
        &jobs,
        || source.open(),
        |handle, job| match job {
            Job::Texture(key, cands) => match load_texture(handle, cands) {
                Some(tex) => Output::Texture(key.clone(), tex),
                None => Output::Skipped,
            },
            Job::Sound(key, loc) => match handle.read(*loc) {
                Ok(bytes) if bytes.len() < PLACEHOLDER_MAX_LEN => {
                    Output::Sound(key.clone(), Arc::new(silent_wav()))
                }
                Ok(bytes) => Output::Sound(key.clone(), Arc::new(bytes)),
                Err(err) => {
                    tracing::warn!("osu-skin: skipping unreadable sound {key}: {err}");
                    Output::Skipped
                }
            },
        },
    );

    let mut textures = HashMap::new();
    let mut sounds = HashMap::new();
    for output in outputs {
        match output {
            Output::Texture(key, tex) => {
                textures.insert(key, tex);
            }
            Output::Sound(key, bytes) => {
                sounds.insert(key, bytes);
            }
            Output::Skipped => {}
        }
    }

    Skin {
        ini,
        textures,
        sounds,
        fallback: Some(builtin_arc()),
    }
}

/// Decode the best of `cands` (sorted best first); the next one only if the
/// previous is broken. A placeholder file (empty / a few bytes) hides the
/// element: when nothing better decodes, it becomes a transparent 1x1 texture.
fn load_texture(handle: &mut Handle<'_>, cands: &[TextureCandidate]) -> Option<Texture> {
    let mut placeholder_scale = None;
    for cand in cands {
        let bytes = match handle.read(cand.loc) {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(
                    "osu-skin: skipping unreadable texture {}: {err}",
                    cand.original_path
                );
                continue;
            }
        };
        if bytes.len() < PLACEHOLDER_MAX_LEN {
            placeholder_scale.get_or_insert(cand.scale);
            continue;
        }
        match decode_image(&bytes) {
            Ok(img) => return Some(Texture::new(img, cand.scale)),
            Err(err) => {
                tracing::warn!(
                    "osu-skin: skipping broken texture {}: {err}",
                    cand.original_path
                );
            }
        }
    }
    placeholder_scale.map(|scale| Texture::new(RgbaImage::from_pixel(1, 1, Rgba([0; 4])), scale))
}

fn decode_image(bytes: &[u8]) -> image::ImageResult<RgbaImage> {
    let img = if bytes.starts_with(PNG_SIGNATURE) {
        image::load_from_memory_with_format(bytes, ImageFormat::Png)?
    } else {
        image::load_from_memory(bytes)?
    };
    Ok(img.into_rgba8())
}

/// A valid 16-bit mono 44.1 kHz WAV with one silent sample: the stand-in for a
/// deliberately empty sound file (the skin mutes the sound; no fallback).
fn silent_wav() -> Vec<u8> {
    const RATE: u32 = 44_100;
    let mut wav = Vec::with_capacity(46);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&38u32.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&2u32.to_le_bytes());
    wav.extend_from_slice(&[0, 0]);
    wav
}
