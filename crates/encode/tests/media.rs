use std::{fs, io::Cursor, path::Path, process::Command, sync::OnceLock, time::Instant};

use anyhow::Result;
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use osu_encode::{
    AudioOptions, AudioSettings, Codec, Quality, VideoEncoder, VideoOptions, mix_audio,
};
use osu_sim::{
    Difficulty, Grade, HitObject, HitsoundEvent, HitsoundKind, Judgment, Mods, ObjectKind,
    ObjectResult, Ruleset, SampleSet, Samples, Simulation, SliderData, SliderResult, SpinnerResult,
    TimingPoint, sound,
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
    let mut opts = AudioOptions {
        music: Some(music),
        beatmap_dir: Some(dir.path().into()),
        music_volume: 0.5,
        hitsound_volume: 0.8,
        settings: Default::default(),
        music_fade_start: None,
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
    skin.sounds
        .insert("normal-hitnormal".to_owned(), sample(0.125, 0.125)?.into());
    opts.settings.use_beatmap_hitsounds = false;
    let skin_only = mix_mono(&sim, &skin, &opts)?;
    assert_eq!(skin_only[24_000], 0.15);
    assert_eq!(skin_only[48_000], frame(48_000)[0]);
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
        settings: Default::default(),
        music_fade_start: None,
        start_map_time: 300.0,
        duration: 0.5,
        output: dir.path().join("mix.wav"),
    };
    for (rate, mods, acronyms, keep_pitch, hz) in [
        (1.5, Mods(Mods::DOUBLE_TIME), &[][..], true, 440),
        (0.75, Mods(Mods::HALF_TIME), &[][..], true, 440),
        (1.5, Mods(Mods::DOUBLE_TIME), &[][..], false, 660),
        (0.75, Mods(Mods::HALF_TIME), &[][..], false, 330),
        (1.5, Mods(Mods::NIGHTCORE), &[][..], true, 660),
        (1.5, Mods::default(), &["NC"][..], true, 660),
        (0.75, Mods::default(), &["DC"][..], true, 330),
    ] {
        let sim = simulation(rate, mods, acronyms, vec![]);
        let opts = AudioOptions {
            settings: AudioSettings {
                keep_pitch_on_rate_change: keep_pitch,
                ..opts.settings
            },
            ..opts.clone()
        };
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
        settings: Default::default(),
        music_fade_start: None,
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

fn mix_mono(sim: &Simulation, skin: &Skin, opts: &AudioOptions) -> Result<Vec<f32>> {
    Ok(WavReader::open(mix_audio(sim, skin, opts)?)?
        .samples::<f32>()
        .step_by(2)
        .collect::<Result<_, _>>()?)
}

fn object(start_time: f64, end_time: f64, kind: ObjectKind) -> HitObject {
    HitObject {
        index: 0,
        start_time,
        end_time,
        pos: Default::default(),
        end_pos: Default::default(),
        stack_height: 0,
        new_combo: true,
        combo_number: 1,
        combo_color_index: 0,
        kind,
        samples: hit(0.0, HitsoundKind::Hit).samples,
    }
}

fn object_result(judged_at: f64) -> ObjectResult {
    ObjectResult {
        judgment: Judgment::Great,
        judged_at,
        hit_time: None,
        hit_error: None,
        head_judgment: Judgment::Great,
        slider: None,
        spinner: None,
    }
}

#[test]
fn master_gain_and_signed_offsets_move_music_and_hits_together() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let music = dir.path().join("song.wav");
    write_tone(&music, RATE as usize * 2)?;
    let mut opts = AudioOptions {
        music: Some(music),
        music_volume: 1.0,
        hitsound_volume: 1.0,
        duration: 1.0,
        output: dir.path().join("mix.wav"),
        ..Default::default()
    };
    let sim = simulation(
        1.5,
        Mods(Mods::DOUBLE_TIME),
        &[],
        vec![hit(300.0, HitsoundKind::Hit)],
    );
    let skin = Skin::empty();
    let reference = mix_mono(&sim, &skin, &opts)?;
    opts.settings.master_volume = 0.5;
    opts.settings.audio_offset_ms = 50;
    let delayed = mix_mono(&sim, &skin, &opts)?;
    let shift = RATE as usize / 20;
    assert!(delayed[..shift].iter().all(|&x| x == 0.0));
    assert!(
        delayed[shift..]
            .iter()
            .zip(&reference)
            .all(|(&x, &y)| (x - 0.5 * y).abs() < 1e-6)
    );
    opts.settings.audio_offset_ms = -50;
    let advanced = mix_mono(&sim, &skin, &opts)?;
    assert!(
        advanced
            .iter()
            .zip(&reference[shift..])
            .all(|(&x, &y)| (x - 0.5 * y).abs() < 1e-6)
    );

    opts.settings.master_volume = 0.0;
    assert!(mix_mono(&sim, &skin, &opts)?.iter().all(|&x| x == 0.0));
    Ok(())
}

#[test]
fn slider_loops_follow_tracking_and_spinner_toggle_controls_spin_and_bonus() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let mut opts = AudioOptions {
        hitsound_volume: 1.0,
        duration: 2.0,
        output: dir.path().join("mix.wav"),
        ..Default::default()
    };
    let mut skin = Skin::empty();
    for (name, value) in [
        ("combobreak", 0.5),
        ("spinnerbonus", 0.5),
        ("normal-sliderslide", 0.2),
        ("soft-sliderwhistle", 0.4),
    ] {
        skin.sounds
            .insert(name.to_owned(), sample(value, value)?.into());
    }
    let mut sim = simulation(
        1.0,
        Mods::default(),
        &[],
        vec![
            hit(50.0, HitsoundKind::ComboBreak),
            hit(1800.0, HitsoundKind::SpinnerBonus),
        ],
    );
    sim.objects.push(object(
        100.0,
        500.0,
        ObjectKind::Slider(SliderData {
            path: vec![],
            spans: 1,
            span_duration: 400.0,
            length: 0.0,
            ticks: vec![],
            node_samples: vec![],
        }),
    ));
    sim.objects.push(object(700.0, 1700.0, ObjectKind::Spinner));
    sim.results.push(ObjectResult {
        slider: Some(SliderResult {
            tracking: vec![(125.0, 250.0), (300.0, 500.0)],
            ..Default::default()
        }),
        ..object_result(500.0)
    });
    sim.results.push(ObjectResult {
        spinner: Some(SpinnerResult {
            rotation: vec![(700.0, 0.0), (1700.0, 4.0 * std::f32::consts::TAU)],
            spins_required: 4.0,
            ..Default::default()
        }),
        ..object_result(1700.0)
    });
    let frame = |ms| ms * (RATE as usize / 1000);
    let baseline = mix_mono(&sim, &skin, &opts)?;
    assert_eq!(baseline[frame(50)], 0.25);
    assert_eq!(baseline[frame(180)], 0.0);
    assert_eq!(baseline[frame(1800)], 0.25);
    let crossings = |start, end| {
        baseline[frame(start)..frame(end)]
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count()
    };
    let early = crossings(750, 850);
    let late = crossings(1550, 1650);
    assert!(
        early > 10 && late > early + 15,
        "crossings: {early} early, {late} late"
    );

    opts.settings.slider_slide_sounds = true;
    opts.settings.combo_break_sound = false;
    opts.settings.spinner_sounds = false;
    let custom = mix_mono(&sim, &skin, &opts)?;
    assert_eq!(custom[frame(50)], 0.0);
    assert_eq!(custom[frame(124)], 0.0);
    assert_eq!(custom[frame(180)], 0.3);
    assert_eq!(custom[frame(275)], 0.0);
    assert_eq!(custom[frame(380)], 0.3);
    assert_eq!(custom[frame(500)], 0.0);
    assert!(custom[frame(700)..].iter().all(|&x| x == 0.0));
    Ok(())
}

#[test]
fn nightcore_drum_pattern_uses_timing_points_and_only_plays_with_nc() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let mut opts = AudioOptions {
        hitsound_volume: 1.0,
        duration: 5.0,
        output: dir.path().join("mix.wav"),
        ..Default::default()
    };
    let mut skin = Skin::empty();
    for (name, value) in [("kick", 0.4), ("clap", 0.6), ("hat", 0.2), ("finish", 0.8)] {
        skin.sounds
            .insert(format!("nightcore-{name}"), sample(value, value)?.into());
    }
    let mut sim = simulation(1.5, Mods::default(), &["NC"], vec![]);
    sim.objects.push(object(0.0, 7200.0, ObjectKind::Circle));
    sim.info.timing_points = vec![TimingPoint {
        time: 0.0,
        beat_length: 375.0,
        meter: 4,
    }];
    let mixed = mix_mono(&sim, &skin, &opts)?;
    for (ms, amplitude) in [
        (0, 0.6),
        (125, 0.1),
        (250, 0.3),
        (500, 0.2),
        (750, 0.3),
        (4000, 0.6),
    ] {
        assert_eq!(mixed[ms * (RATE as usize / 1000)], amplitude);
    }
    opts.settings.nightcore_beats = false;
    assert!(mix_mono(&sim, &skin, &opts)?.iter().all(|&x| x == 0.0));
    opts.settings.nightcore_beats = true;
    sim.mod_acronyms = vec!["DT".into()];
    assert!(mix_mono(&sim, &skin, &opts)?.iter().all(|&x| x == 0.0));
    Ok(())
}

#[test]
fn results_fade_applies_to_music_only() -> Result<()> {
    if !ffmpeg_available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let music = dir.path().join("song.wav");
    write_tone(&music, RATE as usize)?;
    let mut opts = AudioOptions {
        music: Some(music),
        music_volume: 1.0,
        hitsound_volume: 1.0,
        duration: 1.25,
        output: dir.path().join("mix.wav"),
        ..Default::default()
    };
    let mut skin = Skin::empty();
    skin.sounds
        .insert("combobreak".into(), sample(0.5, 0.5)?.into());
    let sim = simulation(
        1.0,
        Mods::default(),
        &[],
        vec![hit(1100.0, HitsoundKind::ComboBreak)],
    );
    let original = mix_mono(&sim, &skin, &opts)?;
    opts.music_fade_start = Some(0.5);
    let faded = mix_mono(&sim, &skin, &opts)?;
    assert_eq!(faded[..24000], original[..24000]);
    assert!((faded[36015] / original[36015] - 0.5).abs() < 0.01);
    assert_eq!(faded[47999], 0.0);
    assert_eq!(faded[52800], 0.25);
    Ok(())
}
