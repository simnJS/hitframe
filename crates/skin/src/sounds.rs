//! Procedurally synthesized built-in hitsounds (16-bit mono PCM WAV, 44.1 kHz).

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::Arc;

const SAMPLE_RATE: u32 = 44_100;

/// Generate all built-in hitsounds as canonical 16-bit PCM WAV byte buffers.
pub fn generate_builtin_sounds() -> HashMap<String, Arc<Vec<u8>>> {
    let mut map = HashMap::with_capacity(20);
    let mut insert = |name: &str, samples: Vec<f32>| {
        map.insert(name.to_string(), Arc::new(encode_wav_pcm16(&samples)));
    };

    // Normal sample set
    insert("normal-hitnormal", synth_normal_hitnormal());
    insert("normal-hitwhistle", synth_normal_hitwhistle());
    insert("normal-hitfinish", synth_normal_hitfinish());
    insert("normal-hitclap", synth_normal_hitclap());
    insert(
        "normal-slidertick",
        synth_slidertick(1280.0, 920.0, 0.032, 0.42),
    );

    // Soft sample set
    insert("soft-hitnormal", synth_soft_hitnormal());
    insert("soft-hitwhistle", synth_soft_hitwhistle());
    insert("soft-hitfinish", synth_soft_hitfinish());
    insert("soft-hitclap", synth_soft_hitclap());
    insert(
        "soft-slidertick",
        synth_slidertick(960.0, 740.0, 0.030, 0.36),
    );

    // Drum sample set
    insert("drum-hitnormal", synth_drum_hitnormal());
    insert("drum-hitwhistle", synth_drum_hitwhistle());
    insert("drum-hitfinish", synth_drum_hitfinish());
    insert("drum-hitclap", synth_drum_hitclap());
    insert(
        "drum-slidertick",
        synth_slidertick(1560.0, 1140.0, 0.028, 0.40),
    );

    // Special gameplay sounds
    insert("combobreak", synth_combobreak());
    insert("spinnerbonus", synth_spinnerbonus());
    insert("spinnerspin", synth_loop(180.0, 0.21, 0.10));
    for (set, slide, whistle) in [
        ("normal", 200.0, 700.0),
        ("soft", 150.0, 600.0),
        ("drum", 100.0, 800.0),
    ] {
        insert(&format!("{set}-sliderslide"), synth_loop(slide, 0.13, 0.25));
        insert(
            &format!("{set}-sliderwhistle"),
            synth_loop(whistle, 0.10, 0.06),
        );
    }

    insert("nightcore-kick", synth_slidertick(150.0, 42.0, 0.13, 0.67));
    insert("nightcore-clap", synth_drum_hitclap());
    insert("nightcore-hat", synth_cymbal(0.055, 7500.0, 70.0, 0.23));
    insert("nightcore-finish", synth_cymbal(0.43, 4800.0, 9.0, 0.42));

    map
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        // Map to [-1.0, 1.0]
        ((x >> 40) as f32 / ((1u64 << 24) as f32)) * 2.0 - 1.0
    }
}

fn len_for_secs(secs: f32) -> usize {
    (secs * SAMPLE_RATE as f32).round() as usize
}

/// Smooth attack + tail fade so no WAV starts or ends with a discontinuity click.
fn apply_edge_fades(samples: &mut [f32], attack_ms: f32, release_ms: f32) {
    let att = ((attack_ms * 0.001) * SAMPLE_RATE as f32) as usize;
    let rel = ((release_ms * 0.001) * SAMPLE_RATE as f32) as usize;
    let n = samples.len();
    for (i, s) in samples.iter_mut().take(att.min(n)).enumerate() {
        *s *= i as f32 / att.max(1) as f32;
    }
    let rel = rel.min(n);
    for i in 0..rel {
        let idx = n - 1 - i;
        samples[idx] *= i as f32 / rel.max(1) as f32;
    }
}

/// Normalize peak amplitude to `target_peak` (clamped <= 0.85 to leave headroom).
fn normalize_peak(samples: &mut [f32], target_peak: f32) {
    let peak = samples.iter().fold(0.0f32, |acc, &x| acc.max(x.abs()));
    if peak > 1e-6 {
        let gain = target_peak.min(0.85) / peak;
        for s in samples.iter_mut() {
            *s *= gain;
        }
    }
}

fn one_pole_lowpass(samples: &mut [f32], cutoff_hz: f32) {
    let rc = 1.0 / (TAU * cutoff_hz);
    let dt = 1.0 / SAMPLE_RATE as f32;
    let alpha = dt / (rc + dt);
    let mut y = 0.0f32;
    for s in samples.iter_mut() {
        y += alpha * (*s - y);
        *s = y;
    }
}

fn one_pole_highpass(samples: &mut [f32], cutoff_hz: f32) {
    let rc = 1.0 / (TAU * cutoff_hz);
    let dt = 1.0 / SAMPLE_RATE as f32;
    let alpha = rc / (rc + dt);
    let mut prev_x = 0.0f32;
    let mut prev_y = 0.0f32;
    for s in samples.iter_mut() {
        let x = *s;
        let y = alpha * (prev_y + x - prev_x);
        prev_x = x;
        prev_y = y;
        *s = y;
    }
}

fn synth_normal_hitnormal() -> Vec<f32> {
    let n = len_for_secs(0.095);
    let mut out = vec![0.0f32; n];
    let mut rng = Rng::new(0xA101);
    let mut phase = 0.0f32;
    let mut click = vec![0.0f32; n];

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        // Pitch-swept percussive pop
        let freq = 92.0 + 175.0 * (-t * 58.0).exp();
        phase += TAU * freq / SAMPLE_RATE as f32;
        let body = phase.sin() * (-t * 34.0).exp();
        let overtone = (phase * 2.02).sin() * 0.22 * (-t * 75.0).exp();
        out[i] = body + overtone;
        click[i] = rng.next_f32() * (-t * 190.0).exp();
    }
    one_pole_lowpass(&mut click, 3200.0);
    one_pole_highpass(&mut click, 500.0);
    for (o, c) in out.iter_mut().zip(click.iter()) {
        *o += *c * 0.35;
    }
    apply_edge_fades(&mut out, 0.8, 5.0);
    normalize_peak(&mut out, 0.78);
    out
}

fn synth_normal_hitwhistle() -> Vec<f32> {
    let n = len_for_secs(0.135);
    let mut out = vec![0.0f32; n];
    let mut p1 = 0.0f32;
    let mut p2 = 0.0f32;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        let f1 = 1760.0 + 180.0 * (-t * 40.0).exp();
        let f2 = 2637.0 + 120.0 * (-t * 45.0).exp();
        p1 += TAU * f1 / SAMPLE_RATE as f32;
        p2 += TAU * f2 / SAMPLE_RATE as f32;
        let env = (-t * 24.0).exp();
        *sample = (p1.sin() * 0.65 + p2.sin() * 0.35) * env;
    }
    apply_edge_fades(&mut out, 2.0, 12.0);
    normalize_peak(&mut out, 0.65);
    out
}

fn synth_normal_hitfinish() -> Vec<f32> {
    let n = len_for_secs(0.26);
    let mut out = vec![0.0f32; n];
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xA103);
    let mut phase = 0.0f32;

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let freq = 75.0 + 85.0 * (-t * 30.0).exp();
        phase += TAU * freq / SAMPLE_RATE as f32;
        out[i] = phase.sin() * (-t * 16.0).exp() * 0.55;
        noise[i] = rng.next_f32() * (-t * 11.5).exp();
    }
    one_pole_highpass(&mut noise, 2400.0);
    one_pole_lowpass(&mut noise, 9500.0);
    for (o, s) in out.iter_mut().zip(noise.iter()) {
        *o += *s * 0.65;
    }
    apply_edge_fades(&mut out, 1.5, 25.0);
    normalize_peak(&mut out, 0.76);
    out
}

fn synth_normal_hitclap() -> Vec<f32> {
    let n = len_for_secs(0.115);
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xA104);
    let offsets = [0.0f32, 0.008, 0.017];
    let weights = [0.65f32, 0.55, 1.0];

    for (i, sample) in noise.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        let mut env = 0.0f32;
        for (&off, &w) in offsets.iter().zip(weights.iter()) {
            if t >= off {
                let dt = t - off;
                env += w * (-dt * 48.0).exp();
            }
        }
        *sample = rng.next_f32() * env;
    }
    one_pole_highpass(&mut noise, 950.0);
    one_pole_lowpass(&mut noise, 4800.0);
    apply_edge_fades(&mut noise, 0.6, 10.0);
    normalize_peak(&mut noise, 0.74);
    noise
}

fn synth_soft_hitnormal() -> Vec<f32> {
    let n = len_for_secs(0.088);
    let mut out = vec![0.0f32; n];
    let mut rng = Rng::new(0xB201);
    let mut phase = 0.0f32;
    let mut tap = vec![0.0f32; n];

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let freq = 115.0 + 110.0 * (-t * 50.0).exp();
        phase += TAU * freq / SAMPLE_RATE as f32;
        out[i] = phase.sin() * (-t * 38.0).exp();
        tap[i] = rng.next_f32() * (-t * 210.0).exp();
    }
    one_pole_lowpass(&mut tap, 1800.0);
    for (o, c) in out.iter_mut().zip(tap.iter()) {
        *o += *c * 0.25;
    }
    apply_edge_fades(&mut out, 1.8, 6.0);
    normalize_peak(&mut out, 0.72);
    out
}

fn synth_soft_hitwhistle() -> Vec<f32> {
    let n = len_for_secs(0.145);
    let mut out = vec![0.0f32; n];
    let mut p1 = 0.0f32;
    let mut p2 = 0.0f32;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        p1 += TAU * 1318.5 / SAMPLE_RATE as f32;
        p2 += TAU * 1975.5 / SAMPLE_RATE as f32;
        let env = (-t * 21.0).exp();
        *sample = (p1.sin() * 0.7 + p2.sin() * 0.3) * env;
    }
    apply_edge_fades(&mut out, 3.0, 16.0);
    normalize_peak(&mut out, 0.58);
    out
}

fn synth_soft_hitfinish() -> Vec<f32> {
    let n = len_for_secs(0.22);
    let mut out = vec![0.0f32; n];
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xB203);
    let mut phase = 0.0f32;

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let freq = 105.0 + 55.0 * (-t * 28.0).exp();
        phase += TAU * freq / SAMPLE_RATE as f32;
        out[i] = phase.sin() * (-t * 18.0).exp() * 0.5;
        noise[i] = rng.next_f32() * (-t * 14.0).exp();
    }
    one_pole_highpass(&mut noise, 1600.0);
    one_pole_lowpass(&mut noise, 6200.0);
    for (o, s) in out.iter_mut().zip(noise.iter()) {
        *o += *s * 0.55;
    }
    apply_edge_fades(&mut out, 2.5, 22.0);
    normalize_peak(&mut out, 0.70);
    out
}

fn synth_soft_hitclap() -> Vec<f32> {
    let n = len_for_secs(0.095);
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xB204);
    for (i, sample) in noise.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        let e1 = (-t * 60.0).exp();
        let e2 = if t >= 0.009 {
            (-(t - 0.009) * 55.0).exp() * 0.85
        } else {
            0.0
        };
        *sample = rng.next_f32() * (e1 * 0.6 + e2);
    }
    one_pole_highpass(&mut noise, 800.0);
    one_pole_lowpass(&mut noise, 3400.0);
    apply_edge_fades(&mut noise, 1.2, 10.0);
    normalize_peak(&mut noise, 0.68);
    noise
}

fn synth_drum_hitnormal() -> Vec<f32> {
    let n = len_for_secs(0.105);
    let mut out = vec![0.0f32; n];
    let mut rng = Rng::new(0xC301);
    let mut phase = 0.0f32;
    let mut stick = vec![0.0f32; n];

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let freq = 118.0 + 190.0 * (-t * 52.0).exp();
        phase += TAU * freq / SAMPLE_RATE as f32;
        let body = phase.sin() * (-t * 28.0).exp();
        let harmonic = (phase * 1.58).sin() * 0.25 * (-t * 62.0).exp();
        out[i] = body + harmonic;
        stick[i] = rng.next_f32() * (-t * 240.0).exp();
    }
    one_pole_highpass(&mut stick, 1100.0);
    one_pole_lowpass(&mut stick, 5200.0);
    for (o, s) in out.iter_mut().zip(stick.iter()) {
        *o += *s * 0.45;
    }
    apply_edge_fades(&mut out, 0.6, 7.0);
    normalize_peak(&mut out, 0.80);
    out
}

fn synth_drum_hitwhistle() -> Vec<f32> {
    let n = len_for_secs(0.115);
    let mut out = vec![0.0f32; n];
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xC302);
    let freqs = [1180.0f32, 1840.0, 2910.0];
    let mut phases = [0.0f32; 3];

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 36.0).exp();
        let mut s = 0.0f32;
        for (p, &f) in phases.iter_mut().zip(freqs.iter()) {
            *p += TAU * f / SAMPLE_RATE as f32;
            s += p.sin() * 0.33;
        }
        out[i] = s * env;
        noise[i] = rng.next_f32() * (-t * 85.0).exp();
    }
    one_pole_highpass(&mut noise, 2800.0);
    for (o, s) in out.iter_mut().zip(noise.iter()) {
        *o += *s * 0.4;
    }
    apply_edge_fades(&mut out, 0.8, 10.0);
    normalize_peak(&mut out, 0.70);
    out
}

fn synth_drum_hitfinish() -> Vec<f32> {
    let n = len_for_secs(0.28);
    let mut out = vec![0.0f32; n];
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xC303);
    let mut phase = 0.0f32;

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let freq = 62.0 + 70.0 * (-t * 25.0).exp();
        phase += TAU * freq / SAMPLE_RATE as f32;
        out[i] = phase.sin() * (-t * 12.0).exp() * 0.7;
        noise[i] = rng.next_f32() * (-t * 10.0).exp();
    }
    one_pole_highpass(&mut noise, 2100.0);
    one_pole_lowpass(&mut noise, 8800.0);
    for (o, s) in out.iter_mut().zip(noise.iter()) {
        *o += *s * 0.55;
    }
    apply_edge_fades(&mut out, 1.0, 28.0);
    normalize_peak(&mut out, 0.80);
    out
}

fn synth_drum_hitclap() -> Vec<f32> {
    let n = len_for_secs(0.088);
    let mut out = vec![0.0f32; n];
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xC304);
    let mut p1 = 0.0f32;
    let mut p2 = 0.0f32;

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        p1 += TAU * 860.0 / SAMPLE_RATE as f32;
        p2 += TAU * 1410.0 / SAMPLE_RATE as f32;
        let env = (-t * 58.0).exp();
        out[i] = (p1.sin() * 0.65 + p2.sin() * 0.35) * env;
        noise[i] = rng.next_f32() * (-t * 160.0).exp();
    }
    one_pole_highpass(&mut noise, 1400.0);
    for (o, s) in out.iter_mut().zip(noise.iter()) {
        *o += *s * 0.35;
    }
    apply_edge_fades(&mut out, 0.6, 8.0);
    normalize_peak(&mut out, 0.74);
    out
}

fn synth_slidertick(f_start: f32, f_end: f32, duration_s: f32, peak: f32) -> Vec<f32> {
    let n = len_for_secs(duration_s);
    let mut out = vec![0.0f32; n];
    let mut phase = 0.0f32;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        let u = (t / duration_s).clamp(0.0, 1.0);
        let freq = f_start + (f_end - f_start) * u;
        phase += TAU * freq / SAMPLE_RATE as f32;
        *sample = phase.sin() * (-t * 95.0).exp();
    }
    apply_edge_fades(&mut out, 0.8, 4.0);
    normalize_peak(&mut out, peak);
    out
}

fn synth_loop(freq: f32, gain: f32, harmonic: f32) -> Vec<f32> {
    // Frequencies are multiples of 10 Hz, so the 100 ms period joins cleanly.
    (0..len_for_secs(0.1))
        .map(|i| {
            let phase = TAU * freq * i as f32 / SAMPLE_RATE as f32;
            gain * (phase.sin() + harmonic * (3.0 * phase).sin())
        })
        .collect()
}

fn synth_cymbal(duration_s: f32, cutoff_hz: f32, decay: f32, peak: f32) -> Vec<f32> {
    let mut rng = Rng::new(0x5EED);
    let mut out: Vec<_> = (0..len_for_secs(duration_s))
        .map(|i| rng.next_f32() * (-decay * i as f32 / SAMPLE_RATE as f32).exp())
        .collect();
    one_pole_highpass(&mut out, cutoff_hz);
    apply_edge_fades(&mut out, 1.0, 14.0);
    normalize_peak(&mut out, peak);
    out
}

fn synth_combobreak() -> Vec<f32> {
    let n = len_for_secs(0.36);
    let mut out = vec![0.0f32; n];
    let mut noise = vec![0.0f32; n];
    let mut rng = Rng::new(0xD401);
    let mut p1 = 0.0f32;
    let mut p2 = 0.0f32;

    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let u = (t / 0.36).clamp(0.0, 1.0);
        // Descending minor-second/tritone glide
        let f1 = 420.0 * (1.0 - 0.62 * u);
        let f2 = 315.0 * (1.0 - 0.60 * u);
        p1 += TAU * f1 / SAMPLE_RATE as f32;
        p2 += TAU * f2 / SAMPLE_RATE as f32;
        let env = (-t * 6.5).exp();
        out[i] = (p1.sin() * 0.55 + p2.sin() * 0.45) * env;
        noise[i] = rng.next_f32() * (-t * 18.0).exp();
    }
    one_pole_lowpass(&mut noise, 2200.0);
    one_pole_highpass(&mut noise, 350.0);
    for (o, s) in out.iter_mut().zip(noise.iter()) {
        *o += *s * 0.25;
    }
    apply_edge_fades(&mut out, 3.0, 35.0);
    normalize_peak(&mut out, 0.72);
    out
}

fn synth_spinnerbonus() -> Vec<f32> {
    let n = len_for_secs(0.18);
    let mut out = vec![0.0f32; n];
    let notes = [(0.0f32, 1046.5f32), (0.032, 1568.0), (0.064, 2093.0)];
    let mut phases = [0.0f32; 3];

    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        let mut s = 0.0f32;
        for (idx, &(start, freq)) in notes.iter().enumerate() {
            if t >= start {
                let dt = t - start;
                phases[idx] += TAU * freq / SAMPLE_RATE as f32;
                let att = (dt / 0.004).min(1.0);
                s += phases[idx].sin() * att * (-dt * 18.0).exp() * 0.45;
            }
        }
        *sample = s;
    }
    apply_edge_fades(&mut out, 1.5, 22.0);
    normalize_peak(&mut out, 0.70);
    out
}

/// Encode mono f32 samples in `[-1.0, 1.0]` as canonical 16-bit PCM WAV bytes.
pub(crate) fn encode_wav_pcm16(samples: &[f32]) -> Vec<u8> {
    let num_channels: u16 = 1;
    let bits_per_sample: u16 = 16;
    let byte_rate = SAMPLE_RATE * u32::from(num_channels) * u32::from(bits_per_sample / 8);
    let block_align = num_channels * (bits_per_sample / 8);
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;

    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&num_channels.to_le_bytes());
    buf.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());

    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * 32767.0).round() as i16;
        buf.extend_from_slice(&q.to_le_bytes());
    }
    buf
}
