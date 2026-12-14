//! WASM entrypoint for the instant browser osu! replay player prototype.

#[cfg(any(feature = "webgpu", feature = "webgl"))]
mod atlas;
mod osz;
#[cfg(any(feature = "webgpu", feature = "webgl"))]
mod renderer;
mod sim_bridge;

#[cfg(any(feature = "webgpu", feature = "webgl"))]
use std::collections::HashMap;
#[cfg(any(feature = "webgpu", feature = "webgl"))]
use std::sync::Arc;

#[cfg(any(feature = "webgpu", feature = "webgl"))]
use js_sys::{Object, Reflect, Uint8Array};
#[cfg(any(feature = "webgpu", feature = "webgl"))]
use osu_sim::{HitsoundKind, SampleSet, Simulation, sound};
use osu_skin::Skin;
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[cfg(any(feature = "webgpu", feature = "webgl"))]
use web_sys::HtmlCanvasElement;

#[cfg(any(feature = "webgpu", feature = "webgl"))]
use crate::renderer::{FrameMetrics, GpuInfo, WgpuCanvasRenderer, decode_background};

fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

fn wasm_memory_bytes() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        core::arch::wasm32::memory_size(0) * 65_536
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0
    }
}

#[derive(Serialize)]
struct SimSummary {
    parse_osr_ms: f64,
    unzip_osz_ms: f64,
    sim_ms: f64,
    skin_init_ms: f64,
    used_osu_sim_crate: bool,
    player_name: String,
    mods: Vec<String>,
    clock_rate: f64,
    shift_pitch: bool,
    title: String,
    artist: String,
    version: String,
    creator: String,
    stars: f64,
    final_pp: f64,
    objects: usize,
    hitsounds: usize,
    replay_frames: usize,
    first_object_ms: f64,
    last_object_ms: f64,
    osu_filename: String,
    audio_filename: String,
    background_filename: Option<String>,
    audio_bytes: usize,
    osz_total_entries: usize,
    osz_skipped_entries: usize,
    osz_extracted_bytes: usize,
    skin_texture_count: usize,
    skin_texture_bytes: usize,
    skin_sound_count: usize,
    wasm_memory_bytes: usize,
}

/// Pure sim + skin + unzip benchmark (works even when built with `--no-default-features`
/// without wgpu, for exact `.wasm` size and load-time comparison).
#[wasm_bindgen]
pub fn analyze_replay(osr_bytes: &[u8], osz_bytes: &[u8]) -> Result<JsValue, JsValue> {
    console_error_panic_hook::set_once();

    let t0 = now_ms();
    let replay = osr::parse(osr_bytes).map_err(|e| JsValue::from_str(&format!("osr: {e}")))?;
    let t1 = now_ms();

    let archive = osz::extract_osz(osz_bytes, &replay.beatmap_md5)
        .map_err(|e| JsValue::from_str(&format!("osz: {e:#}")))?;
    let t2 = now_ms();

    let sim_out = sim_bridge::run_simulation(&archive.osu_bytes, &replay)
        .map_err(|e| JsValue::from_str(&format!("sim: {e:#}")))?;
    let t3 = now_ms();

    let skin = Skin::builtin_arc();
    let t4 = now_ms();

    let sim = &sim_out.sim;
    let skin_texture_bytes: usize = skin.textures.values().map(|t| t.image.as_raw().len()).sum();
    let shift_pitch = sim.mods.nc()
        || sim
            .mod_acronyms
            .iter()
            .any(|m| m.eq_ignore_ascii_case("NC") || m.eq_ignore_ascii_case("DC"));

    let summary = SimSummary {
        parse_osr_ms: t1 - t0,
        unzip_osz_ms: t2 - t1,
        sim_ms: t3 - t2,
        skin_init_ms: t4 - t3,
        used_osu_sim_crate: sim_out.used_osu_sim_crate,
        player_name: replay.player_name,
        mods: sim.mod_acronyms.clone(),
        clock_rate: sim.difficulty.clock_rate,
        shift_pitch,
        title: sim.info.title.clone(),
        artist: sim.info.artist.clone(),
        version: sim.info.version.clone(),
        creator: sim.info.creator.clone(),
        stars: sim.info.stars,
        final_pp: sim.final_pp,
        objects: sim.objects.len(),
        hitsounds: sim.hitsounds.len(),
        replay_frames: sim.frames.len(),
        first_object_ms: sim.first_object_time(),
        last_object_ms: sim.last_object_time(),
        osu_filename: archive.osu_filename,
        audio_filename: archive.audio_filename,
        background_filename: archive.background_filename,
        audio_bytes: archive.audio_bytes.len(),
        osz_total_entries: archive.total_entries,
        osz_skipped_entries: archive.skipped_entries,
        osz_extracted_bytes: archive.extracted_bytes,
        skin_texture_count: skin.textures.len(),
        skin_texture_bytes,
        skin_sound_count: skin.sounds.len(),
        wasm_memory_bytes: wasm_memory_bytes(),
    };

    serde_json::to_string(&summary)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

#[cfg(any(feature = "webgpu", feature = "webgl"))]
#[derive(Serialize)]
struct PlayerInitInfo {
    sim: SimSummary,
    bg_decode_ms: f64,
    gpu_init_ms: f64,
    total_init_ms: f64,
    gpu: GpuInfo,
}

#[cfg(any(feature = "webgpu", feature = "webgl"))]
#[derive(Serialize)]
struct FrameHudState {
    cpu_ms: f64,
    metrics: FrameMetrics,
    combo: u32,
    max_combo: u32,
    score: u64,
    accuracy: f64,
    hp: f64,
    pp: f64,
    n300: u32,
    n100: u32,
    n50: u32,
    nmiss: u32,
    k1: bool,
    k2: bool,
    m1: bool,
    m2: bool,
    wasm_memory_bytes: usize,
}

#[cfg(any(feature = "webgpu", feature = "webgl"))]
#[derive(Serialize)]
struct ScheduledSound {
    time_ms: f64,
    sample: String,
    volume: f32,
}

#[cfg(any(feature = "webgpu", feature = "webgl"))]
#[wasm_bindgen]
pub struct WasmPlayer {
    sim: Simulation,
    skin: Arc<Skin>,
    renderer: WgpuCanvasRenderer,
    audio_bytes: Vec<u8>,
    audio_filename: String,
    custom_sounds: HashMap<String, Vec<u8>>,
    init_json: String,
}

#[cfg(any(feature = "webgpu", feature = "webgl"))]
#[wasm_bindgen]
impl WasmPlayer {
    /// Load `.osr` + `.osz`, run the simulation, initialize `osu-skin` + `wgpu` on `canvas`.
    /// `preferred_backend`: `"auto"` (WebGPU -> WebGL2), `"webgpu"`, or `"webgl2"`.
    pub async fn load(
        canvas: HtmlCanvasElement,
        osr_bytes: &[u8],
        osz_bytes: &[u8],
        preferred_backend: &str,
    ) -> Result<WasmPlayer, JsValue> {
        console_error_panic_hook::set_once();

        let t_start = now_ms();
        let replay =
            osr::parse(osr_bytes).map_err(|e| JsValue::from_str(&format!("osr parse: {e}")))?;
        let t_osr = now_ms();

        let archive = osz::extract_osz(osz_bytes, &replay.beatmap_md5)
            .map_err(|e| JsValue::from_str(&format!("osz extract: {e:#}")))?;
        let t_osz = now_ms();

        let sim_out = sim_bridge::run_simulation(&archive.osu_bytes, &replay)
            .map_err(|e| JsValue::from_str(&format!("simulation: {e:#}")))?;
        let t_sim = now_ms();

        let skin = Skin::builtin_arc();
        let t_skin = now_ms();

        let bg_image = archive
            .background_bytes
            .as_deref()
            .and_then(|b| decode_background(b).ok());
        let t_bg = now_ms();

        let renderer = WgpuCanvasRenderer::new(canvas, &skin, bg_image.as_ref(), preferred_backend)
            .await
            .map_err(|e| JsValue::from_str(&format!("wgpu init: {e:#}")))?;
        let t_gpu = now_ms();

        let (skin_texture_count, skin_texture_bytes) = renderer.skin_texture_stats();
        let sim = sim_out.sim;
        let shift_pitch = sim.mods.nc()
            || sim
                .mod_acronyms
                .iter()
                .any(|m| m.eq_ignore_ascii_case("NC") || m.eq_ignore_ascii_case("DC"));

        let init_info = PlayerInitInfo {
            sim: SimSummary {
                parse_osr_ms: t_osr - t_start,
                unzip_osz_ms: t_osz - t_osr,
                sim_ms: t_sim - t_osz,
                skin_init_ms: t_skin - t_sim,
                used_osu_sim_crate: sim_out.used_osu_sim_crate,
                player_name: replay.player_name,
                mods: sim.mod_acronyms.clone(),
                clock_rate: sim.difficulty.clock_rate,
                shift_pitch,
                title: sim.info.title.clone(),
                artist: sim.info.artist.clone(),
                version: sim.info.version.clone(),
                creator: sim.info.creator.clone(),
                stars: sim.info.stars,
                final_pp: sim.final_pp,
                objects: sim.objects.len(),
                hitsounds: sim.hitsounds.len(),
                replay_frames: sim.frames.len(),
                first_object_ms: sim.first_object_time(),
                last_object_ms: sim.last_object_time(),
                osu_filename: archive.osu_filename,
                audio_filename: archive.audio_filename.clone(),
                background_filename: archive.background_filename,
                audio_bytes: archive.audio_bytes.len(),
                osz_total_entries: archive.total_entries,
                osz_skipped_entries: archive.skipped_entries,
                osz_extracted_bytes: archive.extracted_bytes,
                skin_texture_count,
                skin_texture_bytes,
                skin_sound_count: skin.sounds.len(),
                wasm_memory_bytes: wasm_memory_bytes(),
            },
            bg_decode_ms: t_bg - t_skin,
            gpu_init_ms: t_gpu - t_bg,
            total_init_ms: t_gpu - t_start,
            gpu: renderer.gpu_info.clone(),
        };

        let init_json =
            serde_json::to_string(&init_info).map_err(|e| JsValue::from_str(&e.to_string()))?;

        Ok(WasmPlayer {
            sim,
            skin,
            renderer,
            audio_bytes: archive.audio_bytes,
            audio_filename: archive.audio_filename,
            custom_sounds: archive.custom_sounds,
            init_json,
        })
    }

    /// JSON metadata, GPU adapter info, and load-time breakdown.
    pub fn init_info_json(&self) -> String {
        self.init_json.clone()
    }

    /// Extracted beatmap music file bytes (`audio.mp3` / `.ogg`).
    pub fn audio_bytes(&self) -> Uint8Array {
        Uint8Array::from(self.audio_bytes.as_slice())
    }

    pub fn audio_mime(&self) -> String {
        let lower = self.audio_filename.to_ascii_lowercase();
        if lower.ends_with(".ogg") {
            "audio/ogg".to_string()
        } else if lower.ends_with(".wav") {
            "audio/wav".to_string()
        } else {
            "audio/mpeg".to_string()
        }
    }

    /// JS object `{ [sampleName]: Uint8Array }` containing all skin WAVs plus
    /// any beatmap custom hitsounds so JS can decode them into WebAudio buffers.
    pub fn hitsound_samples(&self) -> Result<JsValue, JsValue> {
        let obj = Object::new();
        for (name, bytes) in &self.skin.sounds {
            let arr = Uint8Array::from(bytes.as_slice());
            Reflect::set(&obj, &JsValue::from_str(name), &arr)?;
        }
        for (name, bytes) in &self.custom_sounds {
            let arr = Uint8Array::from(bytes.as_slice());
            Reflect::set(&obj, &JsValue::from_str(name), &arr)?;
        }
        Ok(obj.into())
    }

    /// Return all hitsound triggers in `[from_ms, to_ms)` (map time) as JSON.
    pub fn hitsounds_between_json(&self, from_ms: f64, to_ms: f64) -> String {
        let start = self.sim.hitsounds.partition_point(|h| h.time < from_ms);
        let mut out: Vec<ScheduledSound> = Vec::new();
        for ev in &self.sim.hitsounds[start..] {
            if ev.time >= to_ms {
                break;
            }
            let vol = ev.samples.volume.clamp(0.05, 1.0);
            match ev.kind {
                HitsoundKind::ComboBreak => {
                    out.push(ScheduledSound {
                        time_ms: ev.time,
                        sample: "combobreak".to_string(),
                        volume: vol,
                    });
                }
                HitsoundKind::SpinnerBonus => {
                    out.push(ScheduledSound {
                        time_ms: ev.time,
                        sample: "spinnerbonus".to_string(),
                        volume: vol,
                    });
                }
                HitsoundKind::SliderTick => {
                    let set = set_name(ev.samples.sample_set);
                    out.push(ScheduledSound {
                        time_ms: ev.time,
                        sample: format!("{set}-slidertick"),
                        volume: vol * 0.75,
                    });
                }
                HitsoundKind::Hit => {
                    if let Some(ref f) = ev.samples.filename {
                        let stem = f
                            .rsplit_once('.')
                            .map(|(s, _)| s)
                            .unwrap_or(f)
                            .to_ascii_lowercase();
                        if self.custom_sounds.contains_key(&stem) {
                            out.push(ScheduledSound {
                                time_ms: ev.time,
                                sample: stem,
                                volume: vol,
                            });
                            continue;
                        }
                    }
                    let base = set_name(ev.samples.sample_set);
                    let add = set_name(ev.samples.addition_set);
                    out.push(ScheduledSound {
                        time_ms: ev.time,
                        sample: format!("{base}-hitnormal"),
                        volume: vol,
                    });
                    if ev.samples.sounds & sound::WHISTLE != 0 {
                        out.push(ScheduledSound {
                            time_ms: ev.time,
                            sample: format!("{add}-hitwhistle"),
                            volume: vol * 0.9,
                        });
                    }
                    if ev.samples.sounds & sound::FINISH != 0 {
                        out.push(ScheduledSound {
                            time_ms: ev.time,
                            sample: format!("{add}-hitfinish"),
                            volume: vol * 0.95,
                        });
                    }
                    if ev.samples.sounds & sound::CLAP != 0 {
                        out.push(ScheduledSound {
                            time_ms: ev.time,
                            sample: format!("{add}-hitclap"),
                            volume: vol * 0.9,
                        });
                    }
                }
            }
        }
        serde_json::to_string(&out).unwrap_or_else(|_| "[]".to_string())
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.renderer.resize(width, height);
    }

    pub fn set_background_dim(&mut self, dim: f32) {
        self.renderer.background_dim = dim.clamp(0.0, 1.0);
    }

    pub fn set_cursor_trail(&mut self, enabled: bool) {
        self.renderer.cursor_trail = enabled;
    }

    pub fn seek_reset(&mut self) {
        self.renderer.reset_trail();
    }

    /// Render one frame at `map_time_ms` and return JSON HUD + frame metrics.
    pub fn render_frame_json(&mut self, map_time_ms: f64) -> Result<String, JsValue> {
        let t0 = now_ms();
        let metrics = self
            .renderer
            .render(&self.sim, &self.skin, map_time_ms)
            .map_err(|e| JsValue::from_str(&format!("render: {e:#}")))?;
        let cpu_ms = now_ms() - t0;

        let stats = self.sim.stats_at(map_time_ms);
        let pp = self.sim.pp_at(map_time_ms);
        let cur = self.sim.cursor_at(map_time_ms);

        let hud = FrameHudState {
            cpu_ms,
            metrics,
            combo: stats.combo,
            max_combo: stats.max_combo,
            score: stats.score,
            accuracy: stats.accuracy,
            hp: stats.hp,
            pp,
            n300: stats.n300,
            n100: stats.n100,
            n50: stats.n50,
            nmiss: stats.nmiss,
            k1: cur.keys.k1(),
            k2: cur.keys.k2(),
            m1: cur.keys.m1_only(),
            m2: cur.keys.m2_only(),
            wasm_memory_bytes: wasm_memory_bytes(),
        };

        serde_json::to_string(&hud).map_err(|e| JsValue::from_str(&e.to_string()))
    }
}

#[cfg(any(feature = "webgpu", feature = "webgl"))]
fn set_name(set: SampleSet) -> &'static str {
    match set {
        SampleSet::Normal => "normal",
        SampleSet::Soft => "soft",
        SampleSet::Drum => "drum",
    }
}
