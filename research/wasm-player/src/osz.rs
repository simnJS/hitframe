//! Selective `.osz` extraction in WASM using the `zip` crate.
//!
//! Only extracts the `.osu` matching the replay's MD5, the beatmap's audio file,
//! its background image (if present), and custom hitsound files (skipping video
//! and storyboard assets to keep memory bounded).

use std::collections::HashMap;
use std::io::{Cursor, Read};

use anyhow::{Context, Result, bail};
use zip::ZipArchive;

/// Extracted beatmap assets from an `.osz` archive.
pub struct BeatmapArchive {
    pub osu_filename: String,
    pub osu_bytes: Vec<u8>,
    pub audio_filename: String,
    pub audio_bytes: Vec<u8>,
    pub background_filename: Option<String>,
    #[cfg_attr(not(any(feature = "webgpu", feature = "webgl")), allow(dead_code))]
    pub background_bytes: Option<Vec<u8>>,
    /// Beatmap custom hitsounds keyed by lowercase stem (e.g. `"soft-hitnormal"`).
    #[cfg_attr(not(any(feature = "webgpu", feature = "webgl")), allow(dead_code))]
    pub custom_sounds: HashMap<String, Vec<u8>>,
    /// Archive statistics for telemetry.
    pub total_entries: usize,
    pub skipped_entries: usize,
    pub extracted_bytes: usize,
}

/// Extract the beatmap matching `beatmap_md5` (or the first `.osu` if `beatmap_md5`
/// is empty) plus its referenced audio, background, and custom hitsounds.
pub fn extract_osz(osz_bytes: &[u8], beatmap_md5: &str) -> Result<BeatmapArchive> {
    let mut archive =
        ZipArchive::new(Cursor::new(osz_bytes)).context("invalid .osz zip archive")?;
    let total_entries = archive.len();

    let target_md5 = beatmap_md5.trim().to_ascii_lowercase();
    let mut matched_osu: Option<(String, Vec<u8>)> = None;
    let mut first_osu: Option<(String, Vec<u8>)> = None;
    let mut index_by_lower: HashMap<String, usize> = HashMap::with_capacity(total_entries);

    for i in 0..total_entries {
        let mut file = archive.by_index(i)?;
        if file.is_dir() {
            continue;
        }
        let name = file
            .name()
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(file.name_raw()).into_owned());
        let norm = normalize_zip_path(&name);
        if norm.is_empty() {
            continue;
        }
        let lower = norm.to_ascii_lowercase();
        index_by_lower.insert(lower.clone(), i);

        if lower.ends_with(".osu") {
            let mut buf = Vec::with_capacity(file.size().min(4 * 1024 * 1024) as usize);
            file.read_to_end(&mut buf)?;
            let digest = format!("{:x}", md5::compute(&buf));
            if !target_md5.is_empty() && digest == target_md5 {
                matched_osu = Some((norm, buf));
            } else if first_osu.is_none() {
                first_osu = Some((norm, buf));
            }
        }
    }

    let (osu_filename, osu_bytes) = matched_osu
        .or(first_osu)
        .ok_or_else(|| anyhow::anyhow!("no .osu file found inside .osz archive"))?;

    // Quick header scan for AudioFilename and background image so we only decompress
    // the exact files needed (ignoring huge video/storyboard files).
    let (audio_ref, bg_ref) = scan_osu_references(&osu_bytes);

    let mut extracted_bytes = osu_bytes.len();
    let mut extracted_count = 1usize;

    let audio_lower = normalize_zip_path(&audio_ref).to_ascii_lowercase();
    let (audio_filename, audio_bytes) = if let Some(&idx) = index_by_lower.get(&audio_lower) {
        let mut f = archive.by_index(idx)?;
        let mut buf = Vec::with_capacity(f.size().min(64 * 1024 * 1024) as usize);
        f.read_to_end(&mut buf)?;
        extracted_bytes += buf.len();
        extracted_count += 1;
        (audio_ref.clone(), buf)
    } else {
        // Fallback: first .mp3 or .ogg at root.
        let fallback = index_by_lower
            .iter()
            .find(|(k, _)| !k.contains('/') && (k.ends_with(".mp3") || k.ends_with(".ogg")))
            .map(|(k, &idx)| (k.clone(), idx));
        match fallback {
            Some((k, idx)) => {
                let mut f = archive.by_index(idx)?;
                let mut buf = Vec::with_capacity(f.size().min(64 * 1024 * 1024) as usize);
                f.read_to_end(&mut buf)?;
                extracted_bytes += buf.len();
                extracted_count += 1;
                (k, buf)
            }
            None => bail!("audio file `{audio_ref}` not found in .osz"),
        }
    };

    let (background_filename, background_bytes) = match bg_ref {
        Some(ref bg_name) => {
            let key = normalize_zip_path(bg_name).to_ascii_lowercase();
            if let Some(&idx) = index_by_lower.get(&key) {
                let mut f = archive.by_index(idx)?;
                if f.size() <= 16 * 1024 * 1024 {
                    let mut buf = Vec::with_capacity(f.size() as usize);
                    f.read_to_end(&mut buf)?;
                    extracted_bytes += buf.len();
                    extracted_count += 1;
                    (Some(bg_name.clone()), Some(buf))
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            }
        }
        None => (None, None),
    };

    // Extract custom beatmap hitsounds (small wav/ogg/mp3 files != main music).
    let mut custom_sounds = HashMap::new();
    for (lower, &idx) in &index_by_lower {
        if lower == &audio_lower || lower.contains('/') {
            continue;
        }
        let stem = lower
            .strip_suffix(".wav")
            .or_else(|| lower.strip_suffix(".ogg"))
            .or_else(|| lower.strip_suffix(".mp3"));
        let Some(stem) = stem else {
            continue;
        };
        let mut f = archive.by_index(idx)?;
        // Skip large files (e.g. alternate audio tracks > 2 MB).
        if f.size() == 0 || f.size() > 2 * 1024 * 1024 {
            continue;
        }
        let mut buf = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut buf)?;
        extracted_bytes += buf.len();
        extracted_count += 1;
        custom_sounds.insert(stem.to_string(), buf);
    }

    Ok(BeatmapArchive {
        osu_filename,
        osu_bytes,
        audio_filename,
        audio_bytes,
        background_filename,
        background_bytes,
        custom_sounds,
        total_entries,
        skipped_entries: total_entries.saturating_sub(extracted_count),
        extracted_bytes,
    })
}

fn normalize_zip_path(raw: &str) -> String {
    raw.replace('\\', "/")
        .trim_start_matches('/')
        .trim_start_matches("./")
        .to_string()
}

fn scan_osu_references(osu_bytes: &[u8]) -> (String, Option<String>) {
    let text = String::from_utf8_lossy(osu_bytes);
    let mut section = "";
    let mut audio = String::from("audio.mp3");
    let mut bg = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = &line[1..line.len() - 1];
            continue;
        }
        match section {
            "General" => {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("AudioFilename")
                {
                    let v = v.trim();
                    if !v.is_empty() {
                        audio = v.to_string();
                    }
                }
            }
            "Events" if bg.is_none() => {
                // Background format: 0,0,"filename.jpg",0,0
                let mut parts = line.splitn(4, ',');
                let (Some(kind), Some(_), Some(file)) = (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if kind.trim() == "0" {
                    let cleaned = file.trim().trim_matches('"');
                    if !cleaned.is_empty() {
                        bg = Some(cleaned.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    (audio, bg)
}
