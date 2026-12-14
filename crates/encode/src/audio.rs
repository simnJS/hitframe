use std::{
    collections::HashMap,
    fs,
    io::{Cursor, ErrorKind, Write},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
};

use anyhow::{Context, Result, ensure};
use osu_sim::{HitsoundEvent, HitsoundKind, SampleSet, Simulation, sound};
use osu_skin::Skin;
use symphonia::core::{
    audio::{AudioBufferRef, SampleBuffer},
    codecs::{CODEC_TYPE_NULL, DecoderOptions},
    errors::Error,
    formats::FormatOptions,
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
};

use crate::{AudioOptions, ffmpeg};

const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
const EXTENSIONS: [&str; 3] = ["wav", "ogg", "mp3"];
#[cfg(target_endian = "little")]
const PCM_FORMAT: &str = "f32le";
#[cfg(target_endian = "big")]
const PCM_FORMAT: &str = "f32be";

/// Mix the play's audio track (music + hitsounds) on the video timeline.
/// DT/HT preserve music pitch. NC/DC shift it with the clock rate.
pub fn mix_audio(sim: &Simulation, skin: &Skin, opts: &AudioOptions) -> Result<PathBuf> {
    let clock_rate = sim.difficulty.clock_rate;
    ensure!(
        clock_rate.is_finite() && clock_rate > 0.0,
        "invalid audio clock rate"
    );
    ensure!(
        opts.start_map_time.is_finite(),
        "invalid audio start map time"
    );
    ensure!(
        (0.0..=1.0).contains(&opts.music_volume) && (0.0..=1.0).contains(&opts.hitsound_volume),
        "audio volumes must be between 0 and 1"
    );
    let frames = (opts.duration * f64::from(RATE)).round();
    ensure!(
        frames >= 1.0 && frames < (isize::MAX as usize / size_of::<[f32; CHANNELS]>()) as f64,
        "invalid audio duration"
    );
    let mut mix = Vec::new();
    mix.try_reserve_exact(frames as usize)
        .context("allocating audio mix")?;
    mix.resize(frames as usize, [0.0; CHANNELS]);

    let timeline = Timeline {
        start: opts.start_map_time,
        clock_rate,
    };
    let shift_pitch = sim.mods.nc()
        || sim
            .mod_acronyms
            .iter()
            .any(|name| matches!(name.as_str(), "NC" | "DC"));
    let delay = timeline.frame(0.0).max(0) as usize;
    if let Some(path) = opts.music.as_deref()
        && opts.music_volume > 0.0
        && delay < mix.len()
    {
        decode_music(
            path,
            timeline,
            shift_pitch,
            opts.music_volume,
            &mut mix[delay..],
        )?;
    }

    if opts.hitsound_volume > 0.0 && !sim.hitsounds.is_empty() {
        let mut samples = Hitsounds::new(skin, opts.beatmap_dir.as_deref())?;
        for event in &sim.hitsounds {
            let frame = timeline.frame(event.time);
            let gain = event.samples.volume.clamp(0.0, 1.0) * opts.hitsound_volume;
            if !event.time.is_finite() || !(gain > 0.0 && frame < mix.len() as i64) {
                continue;
            }
            for (name, filename) in sample_names(event, skin.ini.layered_hit_sounds) {
                if let Some(sample) = samples.resolve(&name, event.samples.custom_index, filename) {
                    let source_offset = frame.saturating_neg().max(0) as usize;
                    let dest_offset = frame.max(0) as usize;
                    if let Some(source) = sample.get(source_offset..) {
                        for (out, input) in mix[dest_offset..].iter_mut().zip(source) {
                            out[0] += input[0] * gain;
                            out[1] += input[1] * gain;
                        }
                    }
                }
            }
        }
    }

    for value in mix.as_flattened_mut() {
        *value = limit(*value);
    }
    write_mix(&opts.output, &mix)?;
    Ok(opts.output.clone())
}

#[derive(Clone, Copy)]
struct Timeline {
    start: f64,
    clock_rate: f64,
}

impl Timeline {
    fn frame(self, map_ms: f64) -> i64 {
        ((map_ms - self.start) / self.clock_rate * (f64::from(RATE) / 1000.0)).round() as i64
    }

    fn music_filter(self, shift_pitch: bool, volume: f32, frames: usize) -> String {
        let mut filters = Vec::new();
        if self.start > 0.0 {
            filters.push(format!("atrim=start={:.9}", self.start / 1000.0));
            filters.push("asetpts=PTS-STARTPTS".to_owned());
        }
        if self.clock_rate != 1.0 {
            if shift_pitch {
                let rate = (self.clock_rate * f64::from(RATE)).round().max(1.0);
                filters.extend([format!("aresample={RATE}"), format!("asetrate={rate:.0}")]);
            } else {
                // Stay in the range where atempo blends samples in both directions.
                let mut rate = self.clock_rate;
                while rate > 2.0 {
                    filters.push("atempo=2".to_owned());
                    rate /= 2.0;
                }
                while rate < 0.5 {
                    filters.push("atempo=0.5".to_owned());
                    rate *= 2.0;
                }
                filters.push(format!("atempo={rate}"));
            }
        }
        filters.extend([
            format!("volume={volume}"),
            format!("aresample={RATE}"),
            format!("atrim=end_sample={frames}"),
        ]);
        filters.join(",")
    }
}

fn decode_music(
    path: &Path,
    timeline: Timeline,
    shift_pitch: bool,
    volume: f32,
    destination: &mut [[f32; CHANNELS]],
) -> Result<()> {
    let output = ffmpeg::command()
        .arg("-i")
        .arg(std::path::absolute(path)?)
        .args(["-map", "0:a:0", "-af"])
        .arg(timeline.music_filter(shift_pitch, volume, destination.len()))
        .args(["-ac", "2", "-f", PCM_FORMAT, "pipe:1"])
        .output()
        .with_context(|| format!("starting ffmpeg to decode music {}", path.display()))?;
    ensure!(
        output.status.success(),
        "decoding music {}: {}",
        path.display(),
        ffmpeg::stderr_tail(&output.stderr)
    );
    let bytes = bytemuck::cast_slice_mut(destination);
    ensure!(
        output.stdout.len() <= bytes.len(),
        "ffmpeg returned excess music samples"
    );
    bytes[..output.stdout.len()].copy_from_slice(&output.stdout);
    Ok(())
}

fn write_mix(path: &Path, mix: &[[f32; CHANNELS]]) -> Result<()> {
    let mut cmd = ffmpeg::command();
    cmd.args([
        "-y", "-f", PCM_FORMAT, "-ar", "48000", "-ac", "2", "-i", "pipe:0",
    ]);
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        cmd.args(["-c:a", "pcm_f32le"]);
    }
    let mut child = cmd
        .arg(std::path::absolute(path)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting ffmpeg to write audio mix")?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let (output, written) = thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(bytemuck::cast_slice(mix)));
        (child.wait_with_output(), writer.join())
    });
    let output = output.context("waiting for ffmpeg audio writer")?;
    let stderr = ffmpeg::stderr_tail(&output.stderr);
    ensure!(
        output.status.success(),
        "writing audio mix {}: {stderr}",
        path.display()
    );
    written
        .map_err(|_| anyhow::anyhow!("ffmpeg audio writer panicked"))?
        .with_context(|| format!("sending audio mix to ffmpeg: {stderr}"))
}

fn limit(value: f32) -> f32 {
    const KNEE: f32 = 0.85;
    let magnitude = value.abs();
    if !value.is_finite() {
        0.0
    } else if magnitude <= KNEE {
        value
    } else {
        // Continuous value and slope at the knee, asymptotic to full scale.
        let headroom = 1.0 - KNEE;
        (1.0 - headroom * headroom / (headroom + magnitude - KNEE)).copysign(value)
    }
}

fn set_name(set: SampleSet) -> &'static str {
    match set {
        SampleSet::Normal => "normal",
        SampleSet::Soft => "soft",
        SampleSet::Drum => "drum",
    }
}

fn sample_names(event: &HitsoundEvent, layered: bool) -> Vec<(String, Option<&str>)> {
    const ADDITIONS: [(u8, &str); 3] = [
        (sound::WHISTLE, "hitwhistle"),
        (sound::FINISH, "hitfinish"),
        (sound::CLAP, "hitclap"),
    ];
    let samples = &event.samples;
    let filename = samples.filename.as_deref().filter(|name| !name.is_empty());
    let set = set_name(samples.sample_set);
    match event.kind {
        HitsoundKind::Hit => {
            let mut names = Vec::with_capacity(4);
            let added = samples.sounds & (sound::WHISTLE | sound::FINISH | sound::CLAP);
            if layered || added == 0 || samples.sounds & sound::NORMAL != 0 || filename.is_some() {
                names.push((format!("{set}-hitnormal"), filename));
            }
            let addition = set_name(samples.addition_set);
            names.extend(
                ADDITIONS
                    .into_iter()
                    .filter(|(flag, _)| added & flag != 0)
                    .map(|(_, suffix)| (format!("{addition}-{suffix}"), None)),
            );
            names
        }
        HitsoundKind::SliderTick => vec![(format!("{set}-slidertick"), filename)],
        HitsoundKind::ComboBreak => vec![("combobreak".to_owned(), filename)],
        HitsoundKind::SpinnerBonus => vec![("spinnerbonus".to_owned(), filename)],
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Source {
    Beatmap(PathBuf),
    Skin(String),
}

struct Hitsounds<'a> {
    skin: &'a Skin,
    beatmap: HashMap<String, PathBuf>,
    decoded: HashMap<Source, Option<Vec<[f32; CHANNELS]>>>,
}

impl<'a> Hitsounds<'a> {
    fn new(skin: &'a Skin, dir: Option<&Path>) -> Result<Self> {
        let mut beatmap = HashMap::new();
        if let Some(dir) = dir {
            let mut paths = Vec::new();
            let mut pending = vec![dir.to_path_buf()];
            while let Some(folder) = pending.pop() {
                let entries = fs::read_dir(&folder)
                    .with_context(|| format!("reading beatmap samples in {}", folder.display()))?;
                for entry in entries {
                    let entry = entry?;
                    let kind = entry.file_type()?;
                    let path = entry.path();
                    if kind.is_dir() {
                        pending.push(path);
                    } else if kind.is_file()
                        && path.extension().is_some_and(|ext| {
                            EXTENSIONS
                                .iter()
                                .any(|supported| ext.eq_ignore_ascii_case(supported))
                        })
                    {
                        paths.push(path);
                    }
                }
            }
            paths.sort();
            for path in paths {
                let relative = path
                    .strip_prefix(dir)
                    .expect("indexed under beatmap directory");
                let name = relative.to_string_lossy().replace('\\', "/").to_lowercase();
                beatmap.entry(name).or_insert(path);
            }
        }
        Ok(Self {
            skin,
            beatmap,
            decoded: HashMap::new(),
        })
    }

    fn resolve(
        &mut self,
        name: &str,
        index: u32,
        filename: Option<&str>,
    ) -> Option<&[[f32; CHANNELS]]> {
        let mut sources = Vec::with_capacity(3);
        if let Some(path) = filename.and_then(|filename| {
            let filename = filename.replace('\\', "/").to_lowercase();
            self.beatmap.get(&filename).or_else(|| {
                EXTENSIONS
                    .iter()
                    .find_map(|ext| self.beatmap.get(&format!("{filename}.{ext}")))
            })
        }) {
            sources.push(Source::Beatmap(path.clone()));
        }
        if index > 0 {
            let stem = if index == 1 {
                name.to_owned()
            } else {
                format!("{name}{index}")
            };
            if let Some(path) = EXTENSIONS
                .iter()
                .find_map(|ext| self.beatmap.get(&format!("{stem}.{ext}")))
            {
                sources.push(Source::Beatmap(path.clone()));
            }
        }
        sources.push(Source::Skin(name.to_owned()));
        let source = sources.into_iter().find(|source| {
            self.decoded
                .entry(source.clone())
                .or_insert_with_key(|source| {
                    let result = match source {
                        Source::Beatmap(path) => fs::read(path)
                            .context("reading sample")
                            .and_then(decode_sample),
                        Source::Skin(name) => {
                            // Skin::sound chooses the supplied file before the
                            // fallback. An empty override is an intentional mute.
                            let bytes = self.skin.sound(name)?;
                            if bytes.is_empty() {
                                return None;
                            }
                            decode_sample(bytes.to_vec())
                        }
                    };
                    match result {
                        Ok(sample) if !sample.is_empty() => Some(sample),
                        Ok(_) => None,
                        Err(error) => {
                            match source {
                                Source::Beatmap(_) => {
                                    tracing::warn!(name, %error, "could not decode hitsound");
                                }
                                Source::Skin(_) => {
                                    tracing::debug!(name, %error, "muting undecodable skin hitsound");
                                }
                            }
                            None
                        }
                    }
                })
                .is_some()
        })?;
        self.decoded.get(&source)?.as_deref()
    }
}

fn decode_sample(bytes: Vec<u8>) -> Result<Vec<[f32; CHANNELS]>> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            stream,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .context("hitsound has no audio track")?;
    let track_id = track.id;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let mut frames = Vec::new();
    let mut sample_rate = None;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(error.into()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded: AudioBufferRef<'_> = decoder.decode(&packet)?;
        let spec = *decoded.spec();
        let channels = spec.channels.count();
        let rate = *sample_rate.get_or_insert(spec.rate);
        ensure!(
            spec.rate == rate && rate > 0 && channels > 0,
            "invalid hitsound audio format"
        );
        let mut samples = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        samples.copy_interleaved_ref(decoded);
        frames.extend(
            samples
                .samples()
                .chunks_exact(channels)
                .map(|values| [values[0], values[usize::from(channels > 1)]]),
        );
    }
    match sample_rate {
        Some(rate) if rate != RATE && !frames.is_empty() => Ok(resample(&frames, rate)),
        _ => Ok(frames),
    }
}

fn resample(frames: &[[f32; CHANNELS]], source_rate: u32) -> Vec<[f32; CHANNELS]> {
    let stride = f64::from(source_rate) / f64::from(RATE);
    let len = (frames.len() as f64 / stride).round() as usize;
    (0..len)
        .map(|i| {
            let position = i as f64 * stride;
            let index = position as usize;
            let first = frames[index];
            let next = frames[(index + 1).min(frames.len() - 1)];
            let fraction = position.fract() as f32;
            [
                first[0] + (next[0] - first[0]) * fraction,
                first[1] + (next[1] - first[1]) * fraction,
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use osu_sim::Samples;

    fn wav(value: f32) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(
            &mut cursor,
            hound::WavSpec {
                channels: 1,
                sample_rate: RATE,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        writer.write_sample(value).unwrap();
        writer.finalize().unwrap();
        cursor.into_inner()
    }

    #[test]
    fn normal_and_added_layers_use_separate_sets() {
        let mut event = HitsoundEvent {
            time: 0.0,
            kind: HitsoundKind::Hit,
            samples: Samples {
                sample_set: SampleSet::Drum,
                addition_set: SampleSet::Soft,
                sounds: sound::WHISTLE | sound::FINISH | sound::CLAP,
                volume: 1.0,
                custom_index: 2,
                filename: None,
            },
        };
        let layers = sample_names(&event, true);
        let names: Vec<_> = layers.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "drum-hitnormal",
                "soft-hitwhistle",
                "soft-hitfinish",
                "soft-hitclap"
            ]
        );
        assert_eq!(sample_names(&event, false), layers[1..]);
        event.samples.sounds = 0;
        assert_eq!(
            sample_names(&event, false),
            [("drum-hitnormal".to_owned(), None)]
        );
        for (kind, expected) in [
            (HitsoundKind::SliderTick, "drum-slidertick"),
            (HitsoundKind::ComboBreak, "combobreak"),
            (HitsoundKind::SpinnerBonus, "spinnerbonus"),
        ] {
            event.kind = kind;
            assert_eq!(sample_names(&event, true), [(expected.to_owned(), None)]);
        }
    }

    #[test]
    fn custom_samples_use_case_insensitive_names_and_fall_back_to_skin() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("SOFT-hitwhistle.WAV"), wav(0.25))?;
        fs::write(dir.path().join("Soft-HitWhistle2.Wav"), wav(0.5))?;
        fs::create_dir(dir.path().join("Sample Pack"))?;
        fs::write(dir.path().join("Sample Pack/Accent.WAV"), wav(0.75))?;
        let mut fallback = Skin::empty();
        fallback
            .sounds
            .insert("soft-hitwhistle".to_owned(), wav(0.125).into());
        let mut skin = Skin::empty();
        skin.fallback = Some(fallback.into());
        let mut hitsounds = Hitsounds::new(&skin, Some(dir.path()))?;
        for (index, filename, value) in [
            (0, None, 0.125),
            (1, None, 0.25),
            (2, None, 0.5),
            (3, None, 0.125),
            (2, Some("sample pack\\ACCENT.wav"), 0.75),
            (2, Some("Missing.wav"), 0.5),
        ] {
            assert_eq!(
                hitsounds.resolve("soft-hitwhistle", index, filename),
                Some(&[[value; 2]][..])
            );
        }
        assert_eq!(hitsounds.decoded.len(), 4);
        Ok(())
    }

    #[test]
    fn empty_and_truncated_skin_samples_mute_the_fallback() -> Result<()> {
        let mut fallback = Skin::empty();
        for name in ["drum-hitfinish", "normal-hitclap", "soft-slidertick"] {
            fallback.sounds.insert(name.to_owned(), wav(0.25).into());
        }
        let mut skin = Skin::empty();
        skin.fallback = Some(fallback.into());
        skin.sounds
            .insert("drum-hitfinish".into(), Vec::new().into());
        let mut truncated = wav(0.5);
        truncated.truncate(12);
        skin.sounds
            .insert("normal-hitclap".into(), truncated.into());

        let mut hitsounds = Hitsounds::new(&skin, None)?;
        for _ in 0..2 {
            assert!(hitsounds.resolve("drum-hitfinish", 0, None).is_none());
            assert!(hitsounds.resolve("normal-hitclap", 0, None).is_none());
        }
        assert_eq!(
            hitsounds.resolve("soft-slidertick", 0, None),
            Some(&[[0.25; 2]][..])
        );
        Ok(())
    }

    #[test]
    fn map_time_and_music_rate() {
        let dt = Timeline {
            start: -750.0,
            clock_rate: 1.5,
        };
        assert_eq!(dt.frame(0.0), 24_000);
        assert_eq!(dt.frame(750.0), 48_000);
        assert_eq!(dt.frame(-900.0), -4_800);
        assert!(
            dt.music_filter(false, 0.5, 48_000)
                .starts_with("atempo=1.5,")
        );
        assert!(
            dt.music_filter(true, 0.5, 48_000)
                .starts_with("aresample=48000,asetrate=72000,")
        );

        let ht = Timeline {
            start: 300.0,
            clock_rate: 0.75,
        };
        assert_eq!(ht.frame(0.0), -19_200);
        assert_eq!(ht.frame(1050.0), 48_000);
        assert!(
            ht.music_filter(false, 1.0, 48_000)
                .starts_with("atrim=start=0.300000000,asetpts=PTS-STARTPTS,atempo=0.75,")
        );
        assert!(
            ht.music_filter(true, 1.0, 48_000)
                .contains("asetrate=36000,")
        );
    }
}
