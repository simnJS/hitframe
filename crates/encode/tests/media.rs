use std::{fs, io::Cursor, path::Path, process::Command, sync::OnceLock, time::Instant};

use anyhow::Result;
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use osu_encode::{AudioOptions, Codec, Quality, VideoEncoder, VideoOptions, mix_audio};
use osu_sim::{
    Difficulty, Grade, HitsoundEvent, HitsoundKind, Mods, Ruleset, SampleSet, Samples, Simulation,
    sound,
};
use osu_skin::Skin;
use serde_json::Value;

const RATE: u32 = 48_000;

fn available(binary: &str) -> bool {
    Command::new(binary)
        .arg("-version")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn ffmpeg_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| available("ffmpeg"))
}

fn probe(path: &Path) -> Result<Value> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn wav_spec() -> WavSpec {
    WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    }
}

fn write_tone(path: &Path, frames: usize) -> Result<()> {
    let mut wav = WavWriter::create(path, wav_spec())?;
    for i in 0..frames {
        let sample = 0.1 * (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin();
        wav.write_sample(sample)?;
        wav.write_sample(sample)?;
    }
    wav.finalize()?;
    Ok(())
}

#[test]
fn encode_rgba_and_yuv420p_with_audio() -> Result<()> {
    if !ffmpeg_available() || !available("ffprobe") {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    for (format, bytes, audio_frames) in [
        ("rgba", 4 * 160 * 90, 12_000),
        ("yuv420p", 160 * 90 * 3 / 2, 144_000),
    ] {
        let output = dir.path().join(format!("{format}.mp4"));
        let audio = dir.path().join("mux.wav");
        write_tone(&audio, audio_frames)?;
        let mut encoder = VideoEncoder::start(
            &VideoOptions {
                width: 160,
                height: 90,
                fps: 60,
                input_pix_fmt: format.to_owned(),
                codec: Codec::H264,
                quality: Quality::Standard,
                hardware: false,
                stream_dir: None,
                output: output.clone(),
            },
            Some(&audio),
        )?;
        assert_eq!(encoder.encoder_name(), "libx264");
        assert!(encoder.write_frame(&[0]).is_err());
        let mut frame = vec![128; bytes];
        for i in 0..60 {
            frame[..160].fill(i);
            encoder.write_frame(&frame)?;
        }
        encoder.finish()?;
        let info = probe(&output)?;
        let video = &info["streams"][0];
        let audio = &info["streams"][1];
        assert_eq!(video["codec_name"], "h264");
        assert_eq!(video["width"], 160);
        assert_eq!(video["height"], 90);
        assert_eq!(video["avg_frame_rate"], "60/1");
        assert_eq!(video["nb_frames"], "60");
        assert_eq!(video["pix_fmt"], "yuv420p");
        assert_eq!(video["color_space"], "bt709");
        assert_eq!(video["color_transfer"], "bt709");
        assert_eq!(video["color_primaries"], "bt709");
        assert_eq!(video["duration"], "1.000000");
        assert_eq!(audio["codec_name"], "aac");
        let duration: f64 = audio["duration"].as_str().unwrap().parse()?;
        assert!((duration - 1.0).abs() <= 1024.0 / f64::from(RATE), "{info}");
        let bytes = fs::read(output)?;
        let atom = |name| bytes.windows(4).position(|bytes| bytes == name).unwrap();
        assert!(atom(b"moov") < atom(b"mdat"));
    }
    Ok(())
}

#[test]
fn reports_ffmpeg_stderr_on_failure() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let opts = VideoOptions {
        width: 160,
        height: 90,
        fps: 60,
        input_pix_fmt: "rgba".to_owned(),
        codec: Codec::H264,
        quality: Quality::Standard,
        hardware: false,
        stream_dir: None,
        output: dir.path().join("missing/video.mp4"),
    };
    let encoder = VideoEncoder::start(&opts, None)?;
    let error = encoder.finish().unwrap_err().to_string();
    assert!(error.contains("missing/video.mp4"), "{error}");
    Ok(())
}

fn simulation(
    clock_rate: f64,
    mods: Mods,
    acronyms: &[&str],
    hitsounds: Vec<HitsoundEvent>,
) -> Simulation {
    Simulation {
        info: Default::default(),
        mods,
        mod_acronyms: acronyms.iter().map(|s| s.to_string()).collect(),
        ruleset: Ruleset::Stable,
        difficulty: Difficulty {
            clock_rate,
            ..Default::default()
        },
        objects: vec![],
        results: vec![],
        events: vec![],
        hitsounds,
        frames: vec![],
        stats: vec![],
        pp: vec![],
        final_stats: Default::default(),
        final_pp: 0.0,
        grade: Grade::A,
    }
}

fn hit(time: f64, kind: HitsoundKind) -> HitsoundEvent {
    HitsoundEvent {
        time,
        kind,
        samples: Samples {
            sample_set: SampleSet::Normal,
            addition_set: SampleSet::Soft,
            sounds: sound::WHISTLE,
            volume: 0.5,
            custom_index: 0,
            filename: None,
        },
    }
}

fn sample(left: f32, right: f32) -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    let mut wav = WavWriter::new(&mut cursor, wav_spec())?;
    for _ in 0..4 {
        wav.write_sample(left)?;
        wav.write_sample(right)?;
    }
    wav.finalize()?;
    Ok(cursor.into_inner())
}

#[test]
fn mix_places_hits_and_music_on_the_video_timeline() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let music = dir.path().join("song.wav");
    write_tone(&music, RATE as usize * 2)?;
    fs::write(dir.path().join("ACCENT.Wav"), sample(0.5, 0.25)?)?;
    let mut skin = Skin::empty();
    skin.sounds
        .insert("soft-hitwhistle".to_owned(), sample(0.25, 0.5)?.into());
    skin.sounds
        .insert("normal-slidertick".to_owned(), sample(0.25, 0.25)?.into());
    skin.sounds
        .insert("spinnerbonus".to_owned(), sample(0.5, 0.5)?.into());
    let mut layered = hit(0.0, HitsoundKind::Hit);
    layered.samples.filename = Some("accent.wav".into());
    let sim = simulation(
        1.5,
        Mods(Mods::DOUBLE_TIME),
        &[],
        vec![
            hit(-750.03125, HitsoundKind::SliderTick),
            layered,
            hit(750.0, HitsoundKind::SliderTick),
            hit(2100.0, HitsoundKind::SpinnerBonus),
        ],
    );
    let opts = AudioOptions {
        music: Some(music),
        beatmap_dir: Some(dir.path().into()),
        music_volume: 0.5,
        hitsound_volume: 0.8,
        start_map_time: -750.0,
        duration: 2.0,
        output: dir.path().join("mix.wav"),
    };
    let mixed = mix_audio(&sim, &skin, &opts)?;
    let mut wav = WavReader::open(mixed)?;
    assert_eq!(wav.spec(), wav_spec());
    assert_eq!(wav.duration(), RATE * 2);
    let pcm: Vec<_> = wav.samples::<f32>().collect::<Result<_, _>>()?;
    let frame = |i: usize| [pcm[i * 2], pcm[i * 2 + 1]];
    assert_eq!(frame(0), [0.1; 2]);
    assert_eq!(frame(2), [0.1; 2]);
    assert_eq!(frame(3), [0.0; 2]);
    assert_eq!(frame(23_999), [0.0; 2]);
    assert_eq!(frame(24_000), [0.3; 2]);
    assert!(frame(24_003)[0] > 0.29);
    assert!(frame(24_004)[0].abs() < 0.051);
    assert!(frame(47_999)[0].abs() < 0.051);
    assert!(frame(48_000)[0] > 0.049);
    assert_eq!(frame(91_200), [0.2; 2]);
    assert_eq!(frame(95_999), [0.0; 2]);
    Ok(())
}

#[test]
fn music_trim_and_mod_pitch() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let music = dir.path().join("song.wav");
    write_tone(&music, RATE as usize * 2)?;
    let opts = AudioOptions {
        music: Some(music),
        beatmap_dir: None,
        music_volume: 1.0,
        hitsound_volume: 0.0,
        start_map_time: 300.0,
        duration: 0.5,
        output: dir.path().join("mix.wav"),
    };
    for (rate, mods, acronyms, hz) in [
        (1.5, Mods(Mods::DOUBLE_TIME), &[][..], 440),
        (0.75, Mods(Mods::HALF_TIME), &[][..], 440),
        (1.5, Mods(Mods::NIGHTCORE), &[][..], 660),
        (1.5, Mods::default(), &["NC"][..], 660),
        (0.75, Mods::default(), &["DC"][..], 330),
    ] {
        let sim = simulation(rate, mods, acronyms, vec![]);
        let mut wav = WavReader::open(mix_audio(&sim, &Skin::empty(), &opts)?)?;
        assert_eq!(wav.duration(), RATE / 2);
        let samples: Vec<_> = wav.samples::<f32>().step_by(2).collect::<Result<_, _>>()?;
        let crossings = samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count();
        assert!(
            crossings.abs_diff(hz / 2) <= 2,
            "{rate} {acronyms:?}: {crossings}"
        );
    }
    let beyond_end = AudioOptions {
        start_map_time: 3000.0,
        ..opts
    };
    let sim = simulation(1.5, Mods(Mods::DOUBLE_TIME), &[], vec![]);
    let mut wav = WavReader::open(mix_audio(&sim, &Skin::empty(), &beyond_end)?)?;
    assert_eq!(wav.duration(), RATE / 2);
    assert!(wav.samples::<f32>().all(|value| value.unwrap() == 0.0));
    Ok(())
}

#[test]
fn mix_three_minutes() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let music = dir.path().join("song.wav");
    write_tone(&music, RATE as usize * 180)?;
    let mut skin = Skin::empty();
    skin.sounds
        .insert("normal-slidertick".to_owned(), sample(0.25, 0.25)?.into());
    let hits = (0..3000)
        .map(|i| hit(f64::from(i * 60), HitsoundKind::SliderTick))
        .collect();
    let sim = simulation(0.75, Mods(Mods::HALF_TIME), &[], hits);
    let opts = AudioOptions {
        music: Some(music),
        beatmap_dir: None,
        music_volume: 0.5,
        hitsound_volume: 0.8,
        start_map_time: -750.0,
        duration: 180.0,
        output: dir.path().join("mix.wav"),
    };
    let start = Instant::now();
    let mixed = mix_audio(&sim, &skin, &opts)?;
    eprintln!(
        "three-minute HT audio mix: {:.3} s",
        start.elapsed().as_secs_f64()
    );
    assert_eq!(WavReader::open(mixed)?.duration(), RATE * 180);
    Ok(())
}
