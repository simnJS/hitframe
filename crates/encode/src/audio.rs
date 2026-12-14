use std::{
    collections::HashMap,
    fs,
    io::{Cursor, ErrorKind, Write},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
};

use anyhow::{Context, Result, ensure};
use osu_sim::{HitsoundEvent, HitsoundKind, SampleSet, Samples, Simulation, sound};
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
const FRAMES_PER_MS: f64 = RATE as f64 / 1000.0;
const EXTENSIONS: [&str; 3] = ["wav", "ogg", "mp3"];
#[cfg(target_endian = "little")]
const PCM_FORMAT: &str = "f32le";
#[cfg(target_endian = "big")]
const PCM_FORMAT: &str = "f32be";

/// Mix the play's audio track (music + hitsounds) on the video timeline.
/// NC/DC always shift music pitch. For other mods this is configurable.
pub fn mix_audio(sim: &Simulation, skin: &Skin, opts: &AudioOptions) -> Result<PathBuf> {
    opts.settings.validate()?;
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

    let settings = opts.settings;
    let timeline = Timeline {
        start: opts.start_map_time,
        clock_rate,
        offset: i64::from(settings.audio_offset_ms) * i64::from(RATE / 1000),
    };
    let nightcore = sim.mods.nc() || sim.mod_acronyms.iter().any(|name| name == "NC");
    let shift_pitch = !settings.keep_pitch_on_rate_change
        || nightcore
        || sim.mod_acronyms.iter().any(|name| name == "DC");

    if settings.master_volume > 0.0 {
        // Trim music to the requested map range, then move it in video time,
        // after any playback-rate conversion.
        let music_start = timeline
            .unshifted_frame(0.0)
            .max(0)
            .saturating_add(timeline.offset);
        let delay = music_start.max(0) as usize;
        if let Some(path) = opts.music.as_deref()
            && opts.music_volume > 0.0
            && delay < mix.len()
        {
            let music = &mut mix[delay..];
            let skip = music_start.saturating_neg().max(0) as usize;
            let written =
                decode_music(path, timeline, shift_pitch, opts.music_volume, skip, music)?;
            if let Some(start_s) = opts.music_fade_start {
                let start = ((start_s * f64::from(RATE)).round() as usize).saturating_sub(delay);
                if let Some(tail) = music[..written].get_mut(start..) {
                    let span = tail.len().saturating_sub(1).max(1) as f32;
                    for (i, frame) in tail.iter_mut().enumerate() {
                        let gain = 1.0 - i as f32 / span;
                        frame.iter_mut().for_each(|value| *value *= gain);
                    }
                }
            }
        }

        if opts.hitsound_volume > 0.0 {
            mix_effects(sim, skin, opts, timeline, nightcore, &mut mix)?;
        }
    }

    for value in mix.as_flattened_mut() {
        *value = limit(*value * settings.master_volume);
    }
    write_mix(&opts.output, &mix)?;
    Ok(opts.output.clone())
}

#[derive(Clone, Copy)]
struct Timeline {
    start: f64,
    clock_rate: f64,
    offset: i64,
}

impl Timeline {
    fn frame(self, map_ms: f64) -> i64 {
        self.unshifted_frame(map_ms).saturating_add(self.offset)
    }

    fn unshifted_frame(self, map_ms: f64) -> i64 {
        ((map_ms - self.start) / self.clock_rate * FRAMES_PER_MS).round() as i64
    }

    fn music_filter(self, shift_pitch: bool, volume: f32, skip: usize, frames: usize) -> String {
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
            format!("atrim=start_sample={skip}:end_sample={}", skip + frames),
        ]);
        filters.join(",")
    }
}

fn decode_music(
    path: &Path,
    timeline: Timeline,
    shift_pitch: bool,
    volume: f32,
    skip: usize,
    destination: &mut [[f32; CHANNELS]],
) -> Result<usize> {
    let output = ffmpeg::command()
        .arg("-i")
        .arg(std::path::absolute(path)?)
        .args(["-map", "0:a:0", "-af"])
        .arg(timeline.music_filter(shift_pitch, volume, skip, destination.len()))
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
    Ok(output.stdout.len() / size_of::<[f32; CHANNELS]>())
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

fn mix_effects(
    sim: &Simulation,
    skin: &Skin,
    opts: &AudioOptions,
    timeline: Timeline,
    nightcore: bool,
    mix: &mut [[f32; CHANNELS]],
) -> Result<()> {
    let settings = opts.settings;
    let beatmap_dir = opts
        .beatmap_dir
        .as_deref()
        .filter(|_| settings.use_beatmap_hitsounds);
    let mut samples = Hitsounds::new(skin, beatmap_dir)?;
    let volume = opts.hitsound_volume;
    for event in &sim.hitsounds {
        let frame = timeline.frame(event.time);
        let gain = event.samples.volume.clamp(0.0, 1.0) * volume;
        if !event.time.is_finite() || !(gain > 0.0 && frame < mix.len() as i64) {
            continue;
        }
        match event.kind {
            HitsoundKind::ComboBreak if !settings.combo_break_sound => continue,
            HitsoundKind::SpinnerBonus if !settings.spinner_sounds => continue,
            _ => {}
        }
        for (name, filename) in sample_names(
            event,
            skin.ini.layered_hit_sounds,
            settings.use_beatmap_hitsounds,
        ) {
            if let Some(sample) = samples.resolve(&name, event.samples.custom_index, filename) {
                mix_sample(mix, sample, frame, gain);
            }
        }
    }

    for (object, result) in sim.objects.iter().zip(&sim.results) {
        if settings.slider_slide_sounds
            && let (Some(slider), Some(result)) = (object.slider(), &result.slider)
        {
            let info = slider.node_samples.first().unwrap_or(&object.samples);
            let layers = slider_loop_names(info);
            let gain = info.volume.clamp(0.0, 1.0) * volume;
            for name in layers.into_iter().flatten() {
                if let Some(sample) = samples.resolve(&name, 0, None) {
                    for &(start, end) in &result.tracking {
                        let start = timeline.frame(start.max(object.start_time));
                        let end = timeline.frame(end.min(object.end_time));
                        mix_loop(mix, sample, start..end, gain, |_| 1.0);
                    }
                }
            }
        }
        if settings.spinner_sounds
            && let Some(spinner) = &result.spinner
            && let Some(first) = spinner.rotation.windows(2).position(|p| p[0].1 != p[1].1)
            && let Some(sample) = samples.resolve("spinnerspin", 0, None)
        {
            let rotation = &spinner.rotation;
            let start_time = object.start_time.max(rotation[first].0);
            let start = timeline.frame(start_time);
            let end = timeline.frame(object.end_time);
            let required = f64::from(spinner.spins_required.max(1.0)) * std::f64::consts::TAU;
            let mut cursor = first;
            let mut progress = 0.0f64;
            mix_loop(mix, sample, start..end, volume, |frame| {
                let t = start_time + (frame - start) as f64 / FRAMES_PER_MS * timeline.clock_rate;
                while cursor + 1 < rotation.len() && rotation[cursor + 1].0 <= t {
                    cursor += 1;
                }
                let (from, angle) = rotation[cursor];
                let angle = if let Some(&(to, next)) = rotation.get(cursor + 1) {
                    f64::from(angle)
                        + f64::from(next - angle) * ((t - from) / (to - from)).clamp(0.0, 1.0)
                } else {
                    f64::from(angle)
                };
                progress = progress.max((angle.abs() / required).min(1.0));
                1.0 + 1.5 * progress
            });
        }
    }

    if settings.nightcore_beats && nightcore {
        mix_nightcore(sim, timeline, volume, &mut samples, mix);
    }
    Ok(())
}

fn slider_loop_names(info: &Samples) -> [Option<String>; 2] {
    [
        Some(format!("{}-sliderslide", set_name(info.sample_set))),
        (info.sounds & sound::WHISTLE != 0)
            .then(|| format!("{}-sliderwhistle", set_name(info.addition_set))),
    ]
}

fn mix_sample(mix: &mut [[f32; CHANNELS]], sample: &[[f32; CHANNELS]], frame: i64, gain: f32) {
    let source = frame.saturating_neg().max(0) as usize;
    let dest = frame.max(0) as usize;
    if let (Some(out), Some(input)) = (mix.get_mut(dest..), sample.get(source..)) {
        for (out, input) in out.iter_mut().zip(input) {
            out[0] += input[0] * gain;
            out[1] += input[1] * gain;
        }
    }
}

fn mix_loop(
    mix: &mut [[f32; CHANNELS]],
    sample: &[[f32; CHANNELS]],
    frames: std::ops::Range<i64>,
    gain: f32,
    mut pitch: impl FnMut(i64) -> f64,
) {
    const FADE_FRAMES: f32 = RATE as f32 * 0.005;
    let end = frames.end.min(mix.len() as i64);
    if frames.start.max(0) >= end || gain == 0.0 {
        return;
    }
    let mut phase = 0.0;
    for frame in frames.start..end {
        let index = phase as usize;
        let fraction = (phase - index as f64) as f32;
        if let Ok(frame_index) = usize::try_from(frame) {
            let first = sample[index];
            let next = sample[(index + 1) % sample.len()];
            let edge = (frame - frames.start).min(frames.end - frame - 1) as f32;
            let amplitude = gain * (edge / FADE_FRAMES).min(1.0);
            for (ch, out) in mix[frame_index].iter_mut().enumerate() {
                *out += (first[ch] + (next[ch] - first[ch]) * fraction) * amplitude;
            }
        }
        phase = (phase + pitch(frame)) % sample.len() as f64;
    }
}

fn mix_nightcore(
    sim: &Simulation,
    timeline: Timeline,
    volume: f32,
    samples: &mut Hitsounds<'_>,
    mix: &mut [[f32; CHANNELS]],
) {
    // Kick and clap on the beat, hats on subdivisions, crash every four bars.
    // https://github.com/ppy/osu/blob/master/osu.Game/Rulesets/Mods/ModNightcore.cs
    let points = &sim.info.timing_points;
    let play_end = sim.last_object_time();
    for (i, point) in points.iter().enumerate() {
        let step = point.beat_length / 2.0;
        let end = points
            .get(i + 1)
            .map_or(play_end, |next| next.time.min(play_end));
        if !point.time.is_finite() || !step.is_finite() || step < 1.0 {
            continue;
        }
        let bar = u64::from(point.meter.max(1)) * 2;
        let first = ((-point.time / step).ceil().max(0.0)) as u64;
        for index in first.. {
            let time = point.time + index as f64 * step;
            let frame = timeline.frame(time);
            if time >= end || frame >= mix.len() as i64 {
                break;
            }
            let beat = index % bar;
            let name = match (point.meter, beat) {
                (3, 0) => "nightcore-kick",
                (3, 3) => "nightcore-clap",
                (3, _) => "nightcore-hat",
                (_, n) if n % 4 == 0 => "nightcore-kick",
                (_, n) if n % 4 == 2 => "nightcore-clap",
                _ => "nightcore-hat",
            };
            if let Some(sample) = samples.resolve(name, 0, None) {
                mix_sample(mix, sample, frame, volume * 0.5);
            }
            if index % (bar * 4) == 0
                && let Some(sample) = samples.resolve("nightcore-finish", 0, None)
            {
                mix_sample(mix, sample, frame, volume * 0.5);
            }
        }
    }
}

fn sample_names(
    event: &HitsoundEvent,
    layered: bool,
    beatmap: bool,
) -> Vec<(String, Option<&str>)> {
    const ADDITIONS: [(u8, &str); 3] = [
        (sound::WHISTLE, "hitwhistle"),
        (sound::FINISH, "hitfinish"),
        (sound::CLAP, "hitclap"),
    ];
    let samples = &event.samples;
    let filename = samples
        .filename
        .as_deref()
        .filter(|name| beatmap && !name.is_empty());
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
    fallback: std::sync::Arc<Skin>,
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
            fallback: Skin::builtin_arc(),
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
                            let bytes = self
                                .skin
                                .sound(name)
                                .or_else(|| self.fallback.sound(name))?;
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
        let layers = sample_names(&event, true, true);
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
        assert_eq!(sample_names(&event, false, true), layers[1..]);
        event.samples.sounds = 0;
        assert_eq!(
            sample_names(&event, false, true),
            [("drum-hitnormal".to_owned(), None)]
        );
        for (kind, expected) in [
            (HitsoundKind::SliderTick, "drum-slidertick"),
            (HitsoundKind::ComboBreak, "combobreak"),
            (HitsoundKind::SpinnerBonus, "spinnerbonus"),
        ] {
            event.kind = kind;
            assert_eq!(
                sample_names(&event, true, true),
                [(expected.to_owned(), None)]
            );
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
            offset: 0,
        };
        assert_eq!(dt.frame(0.0), 24_000);
        assert_eq!(dt.frame(750.0), 48_000);
        assert_eq!(dt.frame(-900.0), -4_800);
        assert!(
            dt.music_filter(false, 0.5, 0, 48_000)
                .starts_with("atempo=1.5,")
        );
        assert!(
            dt.music_filter(true, 0.5, 0, 48_000)
                .starts_with("aresample=48000,asetrate=72000,")
        );

        let ht = Timeline {
            start: 300.0,
            clock_rate: 0.75,
            offset: 0,
        };
        assert_eq!(ht.frame(0.0), -19_200);
        assert_eq!(ht.frame(1050.0), 48_000);
        assert!(
            ht.music_filter(false, 1.0, 0, 48_000)
                .starts_with("atrim=start=0.300000000,asetpts=PTS-STARTPTS,atempo=0.75,")
        );
        assert!(
            ht.music_filter(true, 1.0, 0, 48_000)
                .contains("asetrate=36000,")
        );
    }
}
