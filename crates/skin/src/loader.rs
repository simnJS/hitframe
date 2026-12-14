//! Load an osu! skin from a `.osk` / `.zip` archive or a directory.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use zip::ZipArchive;

use crate::builtin::builtin_arc;
use crate::ini::parse_skin_ini;
use crate::{Skin, SkinIni, Texture};

struct RawEntry {
    /// Forward-slash separated relative path without leading slash.
    path: String,
    bytes: Vec<u8>,
}

/// Load a skin from a `.osk` / `.zip` file or a directory.
pub fn load_skin(path: &Path) -> Result<Skin> {
    if !path.exists() {
        anyhow::bail!("skin path does not exist: {}", path.display());
    }
    let entries = if path.is_dir() {
        read_dir_entries(path)?
    } else {
        let file = File::open(path)
            .with_context(|| format!("failed to open skin archive: {}", path.display()))?;
        read_zip_entries(file)
            .with_context(|| format!("failed to read skin archive: {}", path.display()))?
    };
    Ok(build_skin(entries))
}

/// Load a skin from any seekable reader containing a `.osk` / `.zip` archive.
pub fn load_skin_from_zip<R: Read + Seek>(reader: R) -> Result<Skin> {
    let entries = read_zip_entries(reader).context("failed to read skin zip archive")?;
    Ok(build_skin(entries))
}

fn read_dir_entries(root: &Path) -> Result<Vec<RawEntry>> {
    let mut entries = Vec::new();
    collect_dir(root, root, &mut entries)?;
    Ok(entries)
}

fn collect_dir(root: &Path, dir: &Path, out: &mut Vec<RawEntry>) -> Result<()> {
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
            collect_dir(root, &path, out)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if should_ignore_path(&rel) {
                continue;
            }
            match fs::read(&path) {
                Ok(bytes) => out.push(RawEntry { path: rel, bytes }),
                Err(err) => {
                    tracing::warn!(
                        "osu-skin: skipping unreadable file {}: {err}",
                        path.display()
                    );
                }
            }
        }
    }
    Ok(())
}

fn read_zip_entries<R: Read + Seek>(reader: R) -> Result<Vec<RawEntry>> {
    let mut archive = ZipArchive::new(reader)?;
    let mut entries = Vec::new();

    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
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
        let mut bytes = Vec::with_capacity(file.size().min(32 * 1024 * 1024) as usize);
        if let Err(err) = file.read_to_end(&mut bytes) {
            tracing::warn!("osu-skin: skipping unreadable zip entry {norm}: {err}");
            continue;
        }
        entries.push(RawEntry { path: norm, bytes });
    }
    Ok(entries)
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
fn strip_single_top_dir(entries: &mut [RawEntry]) {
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

#[derive(Debug)]
struct TextureCandidate {
    /// Higher priority wins: @2x beats 1x; png beats jpg.
    priority: u8,
    scale: f32,
    original_path: String,
    bytes: Vec<u8>,
}

#[derive(Debug)]
struct SoundCandidate {
    /// Higher priority wins: wav > ogg > mp3.
    priority: u8,
    bytes: Vec<u8>,
}

fn build_skin(mut entries: Vec<RawEntry>) -> Skin {
    strip_single_top_dir(&mut entries);

    let mut ini = SkinIni::default();
    let mut texture_candidates: HashMap<String, Vec<TextureCandidate>> = HashMap::new();
    let mut sound_candidates: HashMap<String, SoundCandidate> = HashMap::new();

    for entry in entries {
        let lower = entry.path.to_ascii_lowercase();
        if lower == "skin.ini" {
            let text = String::from_utf8_lossy(&entry.bytes);
            ini = parse_skin_ini(&text);
            continue;
        }

        let Some((stem, ext)) = lower.rsplit_once('.') else {
            continue;
        };

        match ext {
            "png" | "jpg" | "jpeg" => {
                let (base_key, is_2x) = match stem.strip_suffix("@2x") {
                    Some(stripped) => (stripped.to_string(), true),
                    None => (stem.to_string(), false),
                };
                if base_key.is_empty() {
                    continue;
                }
                let is_png = ext == "png";
                let priority = (if is_2x { 2 } else { 0 }) + (if is_png { 1 } else { 0 });
                let scale = if is_2x { 2.0 } else { 1.0 };
                texture_candidates
                    .entry(base_key)
                    .or_default()
                    .push(TextureCandidate {
                        priority,
                        scale,
                        original_path: entry.path,
                        bytes: entry.bytes,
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
                    .map(|prev| priority > prev.priority)
                    .unwrap_or(true);
                if replace {
                    sound_candidates.insert(
                        stem.to_string(),
                        SoundCandidate {
                            priority,
                            bytes: entry.bytes,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    let mut textures = HashMap::with_capacity(texture_candidates.len());
    for (key, mut candidates) in texture_candidates {
        candidates.sort_by_key(|a| std::cmp::Reverse(a.priority));
        for cand in candidates {
            match image::load_from_memory(&cand.bytes) {
                Ok(img) => {
                    textures.insert(key, Texture::new(img.to_rgba8(), cand.scale));
                    break;
                }
                Err(err) => {
                    tracing::warn!(
                        "osu-skin: skipping broken texture {}: {err}",
                        cand.original_path
                    );
                }
            }
        }
    }

    let sounds = sound_candidates
        .into_iter()
        .map(|(k, v)| (k, Arc::new(v.bytes)))
        .collect();

    Skin {
        ini,
        textures,
        sounds,
        fallback: Some(builtin_arc()),
    }
}
