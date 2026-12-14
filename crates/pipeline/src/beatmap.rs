//! Finding the replay's difficulty in a `.osz` archive or a beatmap folder,
//! and looking files up in that folder the way osu! does on Windows
//! (case-insensitively).

use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use zip::ZipArchive;

/// Folder, under the work dir, where archives are extracted.
pub(crate) const EXTRACT_DIR: &str = "beatmap";

/// Total size extracted from one archive at most (zip bombs).
const EXTRACT_LIMIT: u64 = 2 << 30;

/// Storyboard videos are never drawn: not worth extracting.
const SKIPPED_EXTENSIONS: [&str; 10] = [
    "mp4", "avi", "flv", "mkv", "webm", "wmv", "m4v", "mov", "mpg", "mpeg",
];

pub(crate) fn locate(
    beatmap: &Path,
    beatmap_md5: &str,
    work_dir: &Path,
) -> Result<(PathBuf, PathBuf)> {
    let md5 = beatmap_md5.trim().to_ascii_lowercase();
    ensure!(
        md5.len() == 32 && md5.bytes().all(|b| b.is_ascii_hexdigit()),
        "the replay has no valid beatmap MD5 ({beatmap_md5:?})"
    );
    let meta = fs::metadata(beatmap)
        .with_context(|| format!("beatmap not found: {}", beatmap.display()))?;
    if meta.is_dir() {
        return locate_in_dir(beatmap, &md5);
    }
    if has_extension(beatmap, "osu") {
        let bytes = fs::read(beatmap).with_context(|| format!("reading {}", beatmap.display()))?;
        let found = hex(&bytes);
        ensure!(
            found == md5,
            "{} is not the replay's beatmap (MD5 {found}, the replay wants {md5})",
            beatmap.display()
        );
        let dir = beatmap.parent().unwrap_or(Path::new(".")).to_path_buf();
        return Ok((dir, beatmap.to_path_buf()));
    }
    let file = File::open(beatmap).with_context(|| format!("opening {}", beatmap.display()))?;
    let dir = work_dir.join(EXTRACT_DIR);
    let osu = extract_osz(BufReader::new(file), &md5, &dir)
        .with_context(|| format!("beatmap archive {}", beatmap.display()))?;
    Ok((dir, osu))
}

fn locate_in_dir(dir: &Path, md5: &str) -> Result<(PathBuf, PathBuf)> {
    let mut seen = Vec::new();
    // The folder itself, then one level of subfolders (an extracted .osz
    // sometimes nests its files in a folder of its own).
    let mut dirs = vec![dir.to_path_buf()];
    let mut i = 0;
    while i < dirs.len() {
        let current = dirs[i].clone();
        i += 1;
        let mut entries: Vec<_> = fs::read_dir(&current)
            .with_context(|| format!("listing {}", current.display()))?
            .filter_map(|e| e.ok())
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if current == dir {
                    dirs.push(path);
                }
                continue;
            }
            if !has_extension(&path, "osu") {
                continue;
            }
            let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            if hex(&bytes) == md5 {
                return Ok((current, path));
            }
            seen.push(difficulty_label(&path, &bytes));
        }
    }
    bail!(not_found(md5, &seen, &dir.display().to_string()))
}

/// Extract `reader` (a .osz) into `dir` (replaced if it exists), and return
/// the path of the .osu whose MD5 is `md5`. Fails before extracting anything
/// when no difficulty matches.
fn extract_osz<R: Read + io::Seek>(reader: R, md5: &str, dir: &Path) -> Result<PathBuf> {
    let mut zip = ZipArchive::new(reader).context("not a valid .osz (zip) archive")?;
    let mut found = None;
    let mut seen = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        if entry.is_dir() || !has_extension(&name, "osu") {
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size().min(16 << 20) as usize);
        entry
            .by_ref()
            .take(64 << 20)
            .read_to_end(&mut bytes)
            .with_context(|| format!("reading {}", name.display()))?;
        if hex(&bytes) == md5 {
            found = Some(name);
            break;
        }
        seen.push(difficulty_label(&name, &bytes));
    }
    let Some(osu) = found else {
        bail!(not_found(md5, &seen, "the archive"));
    };

    match fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("clearing {}", dir.display())),
    }
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut budget = EXTRACT_LIMIT;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(name) = entry.enclosed_name() else {
            tracing::warn!(index = i, "skipping archive entry with an unsafe path");
            continue;
        };
        if entry.is_dir()
            || entry.is_symlink()
            || SKIPPED_EXTENSIONS
                .iter()
                .any(|ext| has_extension(&name, ext))
        {
            continue;
        }
        let path = dir.join(&name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let mut out =
            File::create(&path).with_context(|| format!("creating {}", path.display()))?;
        let written = io::copy(&mut entry.by_ref().take(budget + 1), &mut out)
            .with_context(|| format!("extracting {}", name.display()))?;
        ensure!(
            written <= budget,
            "the archive expands to more than {} GiB",
            EXTRACT_LIMIT >> 30
        );
        budget -= written;
    }
    Ok(dir.join(osu))
}

fn not_found(md5: &str, seen: &[String], place: &str) -> String {
    if seen.is_empty() {
        format!("no .osu file in {place}: the replay's beatmap (MD5 {md5}) is not there")
    } else {
        format!(
            "the replay's beatmap (MD5 {md5}) is not in {place}, which has: {} \
             (wrong map, or a different version of it)",
            seen.join("; ")
        )
    }
}

/// "file.osu [Version]" for error messages.
fn difficulty_label(path: &Path, bytes: &[u8]) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let version = String::from_utf8_lossy(bytes).lines().find_map(|l| {
        l.trim()
            .strip_prefix("Version:")
            .map(|v| v.trim().to_owned())
    });
    match version {
        Some(v) => format!("{name} [{v}]"),
        None => name.into_owned(),
    }
}

fn hex(bytes: &[u8]) -> String {
    format!("{:x}", md5::compute(bytes))
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext))
}

/// `rel` (as written in a .osu: `\` or `/` separators, any case) inside
/// `dir`, matched case-insensitively like osu! on Windows. `None` when it is
/// missing or would leave `dir`.
pub(crate) fn find_file(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().trim_matches('"').replace('\\', "/");
    if rel.is_empty() {
        return None;
    }
    let mut path = dir.to_path_buf();
    for component in Path::new(&rel).components() {
        let Component::Normal(part) = component else {
            if matches!(component, Component::CurDir) {
                continue;
            }
            return None;
        };
        let exact = path.join(part);
        if exact.exists() {
            path = exact;
            continue;
        }
        let wanted = part.to_string_lossy().to_lowercase();
        let found = fs::read_dir(&path)
            .ok()?
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)?;
        path = found.path();
    }
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn osz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, bytes) in files {
                zip.start_file(*name, opts).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        buf.into_inner()
    }

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("osu-pipeline-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const EASY: &[u8] = b"osu file format v14\n[Metadata]\nVersion:Easy\n";
    const HARD: &[u8] = b"osu file format v14\n[Metadata]\nVersion:Hard\n";

    #[test]
    fn picks_the_difficulty_by_md5_and_extracts_the_rest() {
        let work = temp("osz");
        let archive = work.join("set.osz");
        fs::write(
            &archive,
            osz(&[
                ("a (Easy).osu", EASY),
                ("b (Hard).osu", HARD),
                ("Audio.MP3", b"music"),
                ("sb/BG.jpg", b"bg"),
                ("video.mp4", b"skipped"),
            ]),
        )
        .unwrap();
        let (dir, osu) = locate(&archive, &hex(HARD).to_uppercase(), &work).unwrap();
        assert_eq!(dir, work.join(EXTRACT_DIR));
        assert_eq!(fs::read(&osu).unwrap(), HARD);
        assert!(dir.join("Audio.MP3").is_file());
        assert!(!dir.join("video.mp4").exists());
        assert_eq!(find_file(&dir, "audio.mp3"), Some(dir.join("Audio.MP3")));
        assert_eq!(find_file(&dir, "SB\\bg.JPG"), Some(dir.join("sb/BG.jpg")));
        assert_eq!(find_file(&dir, "../set.osz"), None);
        assert_eq!(find_file(&dir, "missing.png"), None);

        let err = format!("{:#}", locate(&archive, &hex(b"other"), &work).unwrap_err());
        assert!(err.contains("[Easy]") && err.contains("[Hard]"), "{err}");
        fs::remove_dir_all(&work).unwrap();
    }

    #[test]
    fn finds_the_difficulty_in_a_folder() {
        let dir = temp("dir");
        fs::create_dir_all(dir.join("nested")).unwrap();
        fs::write(dir.join("a.osu"), EASY).unwrap();
        fs::write(dir.join("nested/b.OSU"), HARD).unwrap();
        let (found_dir, osu) = locate(&dir, &hex(HARD), Path::new("/nonexistent")).unwrap();
        assert_eq!(found_dir, dir.join("nested"));
        assert_eq!(osu, dir.join("nested/b.OSU"));
        let (_, osu) = locate(&dir.join("a.osu"), &hex(EASY), Path::new("/nonexistent")).unwrap();
        assert_eq!(osu, dir.join("a.osu"));
        assert!(locate(&dir, "not-an-md5", Path::new("/nonexistent")).is_err());
        assert!(locate(&dir, &hex(b"x"), Path::new("/nonexistent")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
