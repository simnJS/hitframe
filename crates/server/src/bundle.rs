//! Stripped beatmap bundles for the instant in-browser player
//! (`GET /media/{id}.osz`, see `README.md`).
//!
//! A bundle is a zip holding only what playing one difficulty needs: its
//! `.osu`, the audio file, the background image and the custom hitsound
//! samples it uses, at the root of the archive. Videos, storyboards and the
//! other difficulties stay out. Entries are copied still compressed, so
//! building one costs a few milliseconds of I/O.

use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::{BufReader, BufWriter, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, bail, ensure};
use tempfile::NamedTempFile;
use zip::{ZipArchive, ZipWriter};

use crate::App;

/// Name of the bundle in a render folder, for renders of an uploaded `.osz`:
/// built at upload, since the upload itself is deleted after the render.
pub const RENDER_BUNDLE: &str = "bundle.osz";

/// Extensions a bundle never holds, even when the map references them.
const VIDEO_EXTENSIONS: [&str; 10] = [
    "mp4", "avi", "flv", "mkv", "webm", "wmv", "m4v", "mov", "mpg", "mpeg",
];
/// Sample formats the hitsound mixer reads (`osu-encode`).
const SAMPLE_EXTENSIONS: [&str; 3] = ["wav", "ogg", "mp3"];
const SAMPLE_SETS: [&str; 3] = ["normal", "soft", "drum"];
const SAMPLE_KINDS: [&str; 7] = [
    "hitnormal",
    "hitwhistle",
    "hitfinish",
    "hitclap",
    "slidertick",
    "sliderslide",
    "sliderwhistle",
];
/// Difficulty files are small; anything bigger is not a map we can play.
const OSU_LIMIT: u64 = 16 * 1024 * 1024;

/// Build the bundle of difficulty `md5` from the `.osz` at `source` into
/// `dest` (atomically replaced). Returns the bundle's entry names.
pub fn build(source: &Path, md5: &str, dest: &Path) -> anyhow::Result<Vec<String>> {
    let mut archive = ZipArchive::new(BufReader::new(File::open(source)?))
        .with_context(|| format!("opening {}", source.display()))?;
    let (osu_index, text) = find_difficulty(&mut archive, md5)?;
    let osu_name = archive.by_index_raw(osu_index)?.name()?.replace('\\', "/");
    // Files are looked up relative to the .osu, like osu! does.
    let prefix = osu_name
        .rsplit_once('/')
        .map_or(String::new(), |(dir, _)| format!("{dir}/"))
        .to_lowercase();

    // Lowercase name relative to the .osu's folder -> (entry index, original name).
    let mut files: HashMap<String, (usize, String)> = HashMap::new();
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        if !entry.is_file() || entry.enclosed_name().is_none() {
            continue;
        }
        let name = entry.name()?.replace('\\', "/");
        let Some(original) = name
            .get(..prefix.len())
            .filter(|head| head.to_lowercase() == prefix)
            .and_then(|_| name.get(prefix.len()..))
        else {
            continue;
        };
        files
            .entry(original.to_lowercase())
            .or_insert((index, original.to_owned()));
    }

    let wanted = Wanted::parse(&text);
    let mut selected = BTreeSet::from([osu_index]);
    let mut pick = |name: &str| {
        let name = normalize(name);
        if name.is_empty()
            || has_extension(&name, &VIDEO_EXTENSIONS)
            || has_extension(&name, &["osu", "osb"])
        {
            return;
        }
        if let Some((index, _)) = files.get(&name) {
            selected.insert(*index);
        }
    };
    if let Some(audio) = &wanted.audio {
        pick(audio);
    }
    if let Some(background) = &wanted.background {
        pick(background);
    }
    for filename in &wanted.sample_files {
        // Like the mixer: the exact name, else the name plus a sample extension.
        pick(filename);
        for extension in SAMPLE_EXTENSIONS {
            pick(&format!("{filename}.{extension}"));
        }
    }
    for (name, (index, _)) in &files {
        if !name.contains('/')
            && sample_index(name).is_some_and(|index| wanted.sample_indices.contains(&index))
        {
            selected.insert(*index);
        }
    }

    let renamed: HashMap<usize, &str> = files
        .values()
        .map(|(index, original)| (*index, original.as_str()))
        .collect();
    let dir = dest.parent().context("bundle path has no folder")?;
    std::fs::create_dir_all(dir)?;
    let temp = NamedTempFile::new_in(dir)?;
    let mut writer = ZipWriter::new(BufWriter::new(temp.as_file()));
    let mut names = Vec::new();
    for index in selected {
        let entry = archive.by_index_raw(index)?;
        let name = renamed.get(&index).copied().unwrap_or(&osu_name);
        names.push(name.to_owned());
        writer.raw_copy_file_rename(entry, name)?;
    }
    writer
        .finish()?
        .into_inner()
        .map_err(std::io::IntoInnerError::into_error)?
        .sync_all()?;
    temp.persist(dest)
        .with_context(|| format!("saving {}", dest.display()))?;
    Ok(names)
}

/// The bundle of render `id`: its own (uploaded beatmap), else the shared one
/// of its difficulty, built on first use from the `.osz` the renderer cached
/// under `beatmaps/`. `None` while that archive is not downloaded.
/// Blocking.
pub fn for_render(app: &App, id: &str, md5: &str) -> anyhow::Result<Option<PathBuf>> {
    let own = app.paths.renders.join(id).join(RENDER_BUNDLE);
    if own.is_file() {
        return Ok(Some(own));
    }
    let md5 = md5.to_ascii_lowercase();
    ensure!(
        md5.len() == 32 && md5.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid beatmap MD5"
    );
    let shared = app
        .paths
        .beatmaps
        .join("bundles")
        .join(format!("{md5}.osz"));
    if shared.is_file() {
        return Ok(Some(shared));
    }
    let Some(map) = app.store.cached_set(&md5)? else {
        return Ok(None);
    };
    let set = map.beatmapset_id;
    for source in [format!("{set}.osz"), format!("{set}-{md5}.osz")] {
        let source = app.paths.beatmaps.join(source);
        if !source.is_file() {
            continue;
        }
        // The main archive may be another revision of the set: try the next.
        match build(&source, &md5, &shared) {
            Ok(names) => {
                tracing::debug!(%md5, ?names, "built beatmap bundle");
                return Ok(Some(shared));
            }
            Err(error) => {
                tracing::debug!(%md5, source = %source.display(), %error, "no bundle from archive")
            }
        }
    }
    Ok(None)
}

fn find_difficulty<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    md5: &str,
) -> anyhow::Result<(usize, String)> {
    let md5 = md5.to_ascii_lowercase();
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        if !entry.is_file()
            || entry.enclosed_name().is_none()
            || !entry.name()?.to_ascii_lowercase().ends_with(".osu")
            || entry.size() > OSU_LIMIT
        {
            continue;
        }
        let mut bytes = Vec::new();
        entry.take(OSU_LIMIT + 1).read_to_end(&mut bytes)?;
        if format!("{:x}", md5::compute(&bytes)) == md5 {
            return Ok((index, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
    bail!("archive does not contain difficulty {md5}")
}

/// What a difficulty references, from its `.osu` text.
#[derive(Debug, Default, PartialEq)]
struct Wanted {
    audio: Option<String>,
    background: Option<String>,
    /// Custom sample bank indices (timing points and hit objects), > 0.
    sample_indices: BTreeSet<u32>,
    /// Per-object sample files (`hitSample` filename), lowercase.
    sample_files: BTreeSet<String>,
}

impl Wanted {
    fn parse(text: &str) -> Self {
        let mut wanted = Self::default();
        let mut section = "";
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = name;
                continue;
            }
            match section {
                "General" => {
                    if let Some((key, value)) = line.split_once(':')
                        && key.trim() == "AudioFilename"
                    {
                        wanted.audio = Some(value.trim().to_owned());
                    }
                }
                "Events" => {
                    let mut fields = line.split(',');
                    let kind = fields.next().unwrap_or_default().trim();
                    if wanted.background.is_none() && matches!(kind, "0" | "Background") {
                        // `0,0,"file",x,y`
                        wanted.background = fields.nth(1).map(|file| file.trim().to_owned());
                    }
                }
                "TimingPoints" => {
                    if let Some(index) = line
                        .split(',')
                        .nth(4)
                        .and_then(|index| index.trim().parse().ok())
                        .filter(|&index| index > 0)
                    {
                        wanted.sample_indices.insert(index);
                    }
                }
                "HitObjects" => {
                    // `hitSample` (`normalSet:additionSet:index:volume:filename`)
                    // is the last field of circles, sliders and spinners.
                    let fields: Vec<&str> = line.split(',').collect();
                    let Some(sample) = fields.last().filter(|_| fields.len() > 5) else {
                        continue;
                    };
                    let parts: Vec<&str> = sample.split(':').collect();
                    if parts.len() < 4 {
                        continue;
                    }
                    if let Some(index) = parts[2].trim().parse().ok().filter(|&i: &u32| i > 0) {
                        wanted.sample_indices.insert(index);
                    }
                    if let Some(file) = parts.get(4).map(|file| normalize(file))
                        && !file.is_empty()
                    {
                        wanted.sample_files.insert(file);
                    }
                }
                _ => {}
            }
        }
        wanted
    }
}

/// `normal-hitclap2.wav` -> `Some(2)`, `soft-hitnormal.ogg` -> `Some(1)`.
fn sample_index(name: &str) -> Option<u32> {
    let (stem, extension) = name.rsplit_once('.')?;
    if !SAMPLE_EXTENSIONS.contains(&extension) {
        return None;
    }
    let (set, rest) = stem.split_once('-')?;
    if !SAMPLE_SETS.contains(&set) {
        return None;
    }
    let kind = SAMPLE_KINDS.iter().find(|kind| rest.starts_with(*kind))?;
    match &rest[kind.len()..] {
        "" => Some(1),
        digits if digits.bytes().all(|b| b.is_ascii_digit()) => digits.parse().ok(),
        _ => None,
    }
}

/// A file name as written in a `.osu`, as a lowercase path relative to the map.
fn normalize(name: &str) -> String {
    name.trim()
        .trim_matches('"')
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_lowercase()
}

fn has_extension(name: &str, extensions: &[&str]) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extensions.contains(&extension))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use zip::write::SimpleFileOptions;

    use super::*;

    const OSU: &str = "osu file format v14\n\n[General]\nAudioFilename: Song.MP3\n\n\
        [Events]\n//Background and Video events\n0,0,\"BG.jpg\",0,0\nVideo,0,\"clip.mp4\"\n\
        //Storyboard Sound Samples\n5,0,0,\"sb\\boom.wav\",70\n\n\
        [TimingPoints]\n0,500,4,2,0,60,1,0\n1000,-100,4,2,3,60,0,0\n\n\
        [HitObjects]\n256,192,500,1,0,0:0:0:0:\n100,100,800,1,2,0:0:0:0:Custom\\Clap.wav\n\
        300,100,900,2,0,B|200:200,1,100,0|0,0:0|0:0,0:0:2:0:\n";

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn parses_references() {
        let wanted = Wanted::parse(OSU);
        assert_eq!(wanted.audio.as_deref(), Some("Song.MP3"));
        assert_eq!(wanted.background.as_deref(), Some("\"BG.jpg\""));
        assert_eq!(wanted.sample_indices, BTreeSet::from([2, 3]));
        assert_eq!(
            wanted.sample_files,
            BTreeSet::from(["custom/clap.wav".into()])
        );
        assert_eq!(sample_index("normal-hitclap2.wav"), Some(2));
        assert_eq!(sample_index("soft-sliderslide.ogg"), Some(1));
        assert_eq!(sample_index("drum-hitwhistle12.mp3"), Some(12));
        assert_eq!(sample_index("normal-hitclap2.png"), None);
        assert_eq!(sample_index("combobreak.wav"), None);
        assert_eq!(sample_index("normal-hitclapx.wav"), None);
    }

    #[test]
    fn bundle_keeps_only_what_the_difficulty_plays() {
        let other = "osu file format v14\n\n[General]\nAudioFilename: other.mp3\n";
        let md5 = format!("{:x}", md5::compute(OSU));
        let source = archive(&[
            ("Map [Hard].osu", OSU.as_bytes()),
            ("Map [Easy].osu", other.as_bytes()),
            ("song.mp3", b"music"),
            ("other.mp3", b"other music"),
            ("bg.jpg", b"jpeg"),
            ("clip.mp4", b"video"),
            ("Map.osb", b"[Events]"),
            ("sb/boom.wav", b"storyboard sound"),
            ("sb/sprite.png", b"storyboard sprite"),
            ("custom/CLAP.wav", b"custom sample"),
            ("soft-hitclap2.wav", b"index 2"),
            ("normal-hitnormal3.ogg", b"index 3"),
            ("normal-hitnormal.wav", b"index 1, unused"),
            ("drum-hitfinish4.wav", b"index 4, unused"),
        ]);
        let dir = tempfile::TempDir::new().unwrap();
        let source_path = dir.path().join("set.osz");
        std::fs::write(&source_path, source).unwrap();
        let dest = dir.path().join("out/bundle.osz");
        let mut names = build(&source_path, &md5, &dest).unwrap();
        names.sort();
        assert_eq!(
            names,
            [
                "Map [Hard].osu",
                "bg.jpg",
                "custom/CLAP.wav",
                "normal-hitnormal3.ogg",
                "soft-hitclap2.wav",
                "song.mp3"
            ]
        );
        let mut bundle = ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        assert_eq!(bundle.len(), 6);
        assert!(bundle.by_name("clip.mp4").is_err());
        let mut music = String::new();
        bundle
            .by_name("song.mp3")
            .unwrap()
            .read_to_string(&mut music)
            .unwrap();
        assert_eq!(music, "music");
        let mut osu = Vec::new();
        bundle
            .by_name("Map [Hard].osu")
            .unwrap()
            .read_to_end(&mut osu)
            .unwrap();
        assert_eq!(format!("{:x}", md5::compute(&osu)), md5);

        let missing = format!("{:x}", md5::compute("nothing"));
        assert!(build(&source_path, &missing, &dest).is_err());
    }

    #[test]
    fn nested_maps_are_bundled_at_the_root() {
        let md5 = format!("{:x}", md5::compute(OSU));
        let source = archive(&[
            ("Folder/Map.osu", OSU.as_bytes()),
            ("Folder/Song.mp3", b"music"),
            ("Folder/bg.JPG", b"jpeg"),
            ("bg.jpg", b"outside the map folder"),
        ]);
        let dir = tempfile::TempDir::new().unwrap();
        let source_path = dir.path().join("set.osz");
        std::fs::write(&source_path, source).unwrap();
        let mut names = build(&source_path, &md5, &dir.path().join("b.osz")).unwrap();
        names.sort();
        assert_eq!(names, ["Map.osu", "Song.mp3", "bg.JPG"]);
    }
}
