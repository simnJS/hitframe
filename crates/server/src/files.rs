use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use axum::{
    extract::multipart::{Field, MultipartError},
    http::StatusCode,
};
use osu_pipeline::{
    RenderOptions,
    osr::{self, GameMode, Replay},
};
use rosu_map::section::metadata::Metadata;
use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, TempPath};
use tokio::io::AsyncWriteExt;
use zip::ZipArchive;

use crate::model::{ApiError, ApiResult, Beatmap};

pub const REPLAY_LIMIT: u64 = 10 * 1024 * 1024;
pub const BEATMAP_LIMIT: u64 = 200 * 1024 * 1024;
pub const SKIN_LIMIT: u64 = 100 * 1024 * 1024;
pub const MULTIPART_OVERHEAD: u64 = 256 * 1024;

#[derive(Clone)]
pub struct Paths {
    pub renders: PathBuf,
    pub beatmaps: PathBuf,
    pub skins: PathBuf,
    pub incoming: PathBuf,
}

impl Paths {
    pub fn new(root: &Path) -> anyhow::Result<Self> {
        let paths = Self {
            renders: root.join("renders"),
            beatmaps: root.join("beatmaps"),
            skins: root.join("skins"),
            incoming: root.join("incoming"),
        };
        for dir in [
            &paths.renders,
            &paths.beatmaps,
            &paths.skins,
            &paths.incoming,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(paths)
    }
}

pub fn multipart_error(error: MultipartError) -> ApiError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::too_large()
    } else {
        ApiError::bad("Invalid multipart request.")
    }
}

pub fn temp_file(dir: &Path) -> ApiResult<(tokio::fs::File, TempPath)> {
    let (file, path) = NamedTempFile::new_in(dir)
        .map_err(ApiError::internal)?
        .into_parts();
    Ok((tokio::fs::File::from_std(file), path))
}

pub async fn read_text(mut field: Field<'_>) -> ApiResult<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
        if bytes.len() + chunk.len() > 16 * 1024 {
            return Err(ApiError::too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| ApiError::bad("Expected UTF-8 form text."))
}

pub async fn save_field(mut field: Field<'_>, dir: &Path, limit: u64) -> ApiResult<TempPath> {
    let (mut output, path) = temp_file(dir)?;
    let mut size = 0;
    while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
        size += chunk.len() as u64;
        if size > limit {
            return Err(ApiError::too_large());
        }
        output.write_all(&chunk).await.map_err(ApiError::internal)?;
    }
    output.flush().await.map_err(ApiError::internal)?;
    Ok(path)
}

pub fn parse_options(input: Option<&str>) -> ApiResult<RenderOptions> {
    let options = input
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| ApiError::bad("Invalid render options."))?
        .unwrap_or_default();
    let RenderOptions {
        render: ref settings,
        ..
    } = options;
    if settings.width == 0
        || settings.height == 0
        || !settings.width.is_multiple_of(2)
        || !settings.height.is_multiple_of(2)
        || u64::from(settings.width) * u64::from(settings.height) > 3840 * 2160
        || !matches!(settings.fps, 30 | 60 | 120 | 144 | 240)
    {
        return Err(ApiError::bad(
            "Use positive even dimensions, at most 3840×2160 pixels, and 30, 60, 120, 144 or 240 fps.",
        ));
    }
    Ok(options)
}

pub fn parse_replay(path: &Path) -> ApiResult<Replay> {
    let bytes = std::fs::read(path).map_err(ApiError::internal)?;
    let invalid = || {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_replay",
            "The file is not a valid .osr replay.",
        )
    };
    check_replay_streams(&bytes).ok_or_else(invalid)?;
    let mut replay = osr::parse(&bytes).map_err(|_| invalid())?;
    if bytes.first().is_none_or(|mode| *mode > 3)
        || replay.beatmap_md5.len() != 32
        || !replay.beatmap_md5.bytes().all(|b| b.is_ascii_hexdigit())
        || replay.timestamp_ticks < 0
    {
        return Err(invalid());
    }
    if replay.mode != GameMode::Osu {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_osu_standard",
            "Only osu!standard replays are supported.",
        ));
    }
    replay.beatmap_md5.make_ascii_lowercase();
    Ok(replay)
}

// The shared parser decompresses into memory. Bound both compressed streams
// before calling it, including legacy streams whose header omits the output size.
fn check_replay_streams(mut data: &[u8]) -> Option<()> {
    let [_, version @ ..] = take_chunk::<5>(&mut data)?;
    let version = i32::from_le_bytes(*version);
    for _ in 0..3 {
        skip_osr_string(&mut data)?;
    }
    let header = take_chunk::<23>(&mut data)?;
    let mods = u32::from_le_bytes(header[19..].try_into().ok()?);
    skip_osr_string(&mut data)?;
    data.split_off(..8)?; // Timestamp
    let length = i32::from_le_bytes(*take_chunk::<4>(&mut data)?).max(0) as usize;
    check_lzma(data.split_off(..length)?)?;
    if version >= 30_000_000 {
        let _ = data.split_off(..8); // Online score ID, optional
        if osr::Mods(mods).contains(osr::Mods::TARGET) {
            let _ = data.split_off(..8);
        }
        if let Some(length) = take_chunk::<4>(&mut data) {
            let length = i32::from_le_bytes(*length).max(0) as usize;
            if let Some(block) = data.get(..length) {
                check_lzma(block)?;
            }
        }
    }
    Some(())
}

fn take_chunk<'a, const N: usize>(data: &mut &'a [u8]) -> Option<&'a [u8; N]> {
    let (chunk, rest) = data.split_first_chunk()?;
    *data = rest;
    Some(chunk)
}

fn skip_osr_string(data: &mut &[u8]) -> Option<()> {
    match *data.split_off_first()? {
        0 => Some(()),
        0x0b => {
            let mut length = 0u64;
            for shift in (0..64).step_by(7) {
                let part = *data.split_off_first()?;
                let value = u64::from(part & 0x7f);
                if shift == 63 && value > 1 {
                    return None;
                }
                length |= value << shift;
                if part & 0x80 == 0 {
                    data.split_off(..usize::try_from(length).ok()?)?;
                    return Some(());
                }
            }
            None
        }
        _ => None,
    }
}

fn check_lzma(mut block: &[u8]) -> Option<()> {
    const LIMIT: usize = 64 * 1024 * 1024;
    if block.is_empty() {
        return Some(());
    }
    let header = block.first_chunk::<13>()?;
    let dictionary = u32::from_le_bytes(header[1..5].try_into().ok()?) as usize;
    let size = u64::from_le_bytes(header[5..13].try_into().ok()?);
    if dictionary > LIMIT {
        return None;
    }
    if size != u64::MAX {
        return (size <= LIMIT as u64).then_some(());
    }

    struct OutputBudget(usize);
    impl Write for OutputBudget {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(data.len())
                .ok_or_else(|| io::Error::other("replay stream too large"))?;
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let options = lzma_rs::decompress::Options {
        memlimit: Some(LIMIT),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(&mut block, &mut OutputBudget(LIMIT), &options).ok()
}

pub fn inspect_beatmap(path: &Path, md5: &str, mods: u32) -> anyhow::Result<Beatmap> {
    let mut archive = ZipArchive::new(BufReader::new(File::open(path)?))?;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        if !entry.is_file() || !entry.name()?.to_ascii_lowercase().ends_with(".osu") {
            continue;
        }
        // Only inspect difficulty files here; large media entries remain compressed.
        const MAP_LIMIT: u64 = 16 * 1024 * 1024;
        if entry.size() > MAP_LIMIT {
            continue;
        }
        let mut bytes = Vec::new();
        entry.take(MAP_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAP_LIMIT || format!("{:x}", md5::compute(&bytes)) != md5 {
            continue;
        }
        let meta: Metadata = rosu_map::from_bytes(&bytes)?;
        let stars = rosu_pp::Beatmap::from_bytes(&bytes)
            .ok()
            .filter(|map| map.check_suspicion().is_ok())
            .map(|map| {
                rosu_pp::Difficulty::new()
                    .mods(mods)
                    .calculate(&map)
                    .stars()
            });
        return Ok(Beatmap {
            title: meta.title,
            artist: meta.artist,
            version: meta.version,
            creator: meta.creator,
            beatmap_id: meta.beatmap_id,
            beatmapset_id: meta.beatmap_set_id,
            stars,
        });
    }
    bail!("archive does not contain the replay's difficulty")
}

pub struct SkinMetadata {
    pub hash: String,
    pub name: String,
    pub author: String,
}

pub fn inspect_skin(path: &Path, fallback_name: String) -> anyhow::Result<SkinMetadata> {
    let mut file = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    let hash = format!("{:x}", hasher.finalize());

    let mut archive = ZipArchive::new(BufReader::new(File::open(path)?))?;
    anyhow::ensure!(!archive.is_empty(), "empty skin archive");
    let mut name = fallback_name;
    let mut author = String::new();
    // Prefer a top-level skin.ini, and also support skins packed in one folder.
    let index = archive
        .file_names()
        .filter_map(Result::ok)
        .filter(|path| {
            path.rsplit('/')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("skin.ini"))
        })
        .min_by_key(|path| path.matches('/').count())
        .map(std::borrow::Cow::into_owned);
    if let Some(path) = index {
        let mut bytes = Vec::new();
        archive
            .by_name(&path)?
            .take(256 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() <= 256 * 1024, "skin.ini is too large");
        let text = String::from_utf8_lossy(&bytes);
        let mut general = false;
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                general = section.eq_ignore_ascii_case("General");
            } else if general && let Some((key, value)) = line.split_once(':') {
                let value = value.trim();
                if key.trim().eq_ignore_ascii_case("Name") && !value.is_empty() {
                    name = value.to_owned();
                } else if key.trim().eq_ignore_ascii_case("Author") {
                    author = value.to_owned();
                }
            }
        }
    }
    Ok(SkinMetadata { hash, name, author })
}

pub fn persist(path: TempPath, destination: &Path) -> anyhow::Result<()> {
    path.persist(destination)
        .with_context(|| format!("saving {}", destination.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_stream_with_unknown_size_is_validated() {
        let mut compressed = Vec::new();
        lzma_rs::lzma_compress(&mut &b"0|256|192|0,"[..], &mut compressed).unwrap();
        assert_eq!(&compressed[5..13], &[0xff; 8]);
        assert!(check_lzma(&compressed).is_some());

        let oversized = 65u64 * 1024 * 1024;
        compressed[5..13].copy_from_slice(&oversized.to_le_bytes());
        assert!(check_lzma(&compressed).is_none());
    }
}
