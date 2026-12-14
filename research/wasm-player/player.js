import initWasm, { WasmPlayer } from './pkg/osu_wasm_player.js';

const params = new URLSearchParams(window.location.search);
const DEFAULT_OSR = params.get('osr') || '../../testdata/replays/sad-depression-lazer.osr';
const DEFAULT_OSZ = params.get('osz') || '../../testdata/cache/757410.osz';
const INITIAL_BACKEND = params.get('backend') || 'auto';

const canvas = document.getElementById('canvas');
const overlayMsg = document.getElementById('overlay-msg');
const metaStrip = document.getElementById('meta-strip');
const backendBadge = document.getElementById('backend-badge');
const btnPlay = document.getElementById('btn-play');
const btnSkip = document.getElementById('btn-skip');
const seekEl = document.getElementById('seek');
const timeDisplay = document.getElementById('time-display');
const selBackend = document.getElementById('sel-backend');
const selRate = document.getElementById('sel-rate');
const volMusicEl = document.getElementById('vol-music');
const volHsEl = document.getElementById('vol-hs');
const bgDimEl = document.getElementById('bg-dim');
const btnCorsTest = document.getElementById('btn-cors-test');
const fileOsr = document.getElementById('file-osr');
const fileOsz = document.getElementById('file-osz');

const hudHp = document.getElementById('hud-hp');
const hudScore = document.getElementById('hud-score');
const hudAcc = document.getElementById('hud-acc');
const hudPp = document.getElementById('hud-pp');
const hudCombo = document.getElementById('hud-combo');
const hud300 = document.getElementById('hud-300');
const hud100 = document.getElementById('hud-100');
const hud50 = document.getElementById('hud-50');
const hudMiss = document.getElementById('hud-miss');
const keyK1 = document.getElementById('key-k1');
const keyK2 = document.getElementById('key-k2');
const keyM1 = document.getElementById('key-m1');
const keyM2 = document.getElementById('key-m2');

const statsLoad = document.getElementById('stats-load');
const statsGpu = document.getElementById('stats-gpu');
const statsLive = document.getElementById('stats-live');
const statsAudio = document.getElementById('stats-audio');

selBackend.value = INITIAL_BACKEND;

let wasmReadyMs = 0;
let currentOsrBytes = null;
let currentOszBytes = null;
let player = null;
let initInfo = null;
let audioEl = null;
let audioBlobUrl = null;
let audioCtx = null;
let hitsoundBuffers = new Map();
let hitsoundDecodeMs = 0;
let hitsoundVolume = parseFloat(volHsEl.value);

let isPlaying = false;
let rafId = null;
let lastScheduledMapMs = -1e9;
let manualMapMs = 0;

// Smooth high-refresh clock interpolation anchored to <audio>.currentTime.
// HTMLAudioElement.currentTime often updates at 15-60 Hz; interpolating between
// updates avoids micro-stutter on 120-144 Hz displays.
const clock = {
  anchorPerfMs: 0,
  anchorMapMs: 0,
  lastRawAudioSec: -1,
  sync(audio, rate) {
    const now = performance.now();
    const rawSec = audio.currentTime;
    const rawMapMs = rawSec * 1000;
    if (audio.paused) {
      this.anchorPerfMs = now;
      this.anchorMapMs = rawMapMs;
      this.lastRawAudioSec = rawSec;
      return rawMapMs;
    }
    const predicted = this.anchorMapMs + (now - this.anchorPerfMs) * rate;
    if (rawSec !== this.lastRawAudioSec) {
      this.lastRawAudioSec = rawSec;
      const drift = rawMapMs - predicted;
      if (Math.abs(drift) > 35) {
        this.anchorMapMs = rawMapMs;
        this.anchorPerfMs = now;
        return rawMapMs;
      }
      // Gentle PLL correction (20% per audio tick) eliminates jitter without snapping.
      this.anchorMapMs = predicted + drift * 0.2;
      this.anchorPerfMs = now;
      return this.anchorMapMs;
    }
    return predicted;
  },
  reset(mapMs) {
    this.anchorPerfMs = performance.now();
    this.anchorMapMs = mapMs;
    this.lastRawAudioSec = mapMs / 1000;
  },
};

// Rolling frame stats for telemetry panel.
const liveStats = {
  frames: 0,
  lastFpsTs: performance.now(),
  fps: 0,
  cpuSamples: [],
  lastHud: null,
};

function setKv(dl, rows) {
  dl.innerHTML = rows
    .map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`)
    .join('');
}

function fmtTime(ms) {
  const s = Math.max(0, ms / 1000);
  const m = Math.floor(s / 60);
  const rem = (s % 60).toFixed(1).padStart(4, '0');
  return `${m}:${rem}`;
}

function fmtBytes(n) {
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(2)} MB`;
  if (n >= 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${n} B`;
}

function getEffectiveRateAndPitch() {
  const mode = selRate.value;
  if (mode === 'nm') return { rate: 1.0, shiftPitch: false };
  if (mode === 'dt') return { rate: 1.5, shiftPitch: false };
  if (mode === 'nc') return { rate: 1.5, shiftPitch: true };
  if (mode === 'ht') return { rate: 0.75, shiftPitch: false };
  return {
    rate: initInfo?.sim?.clock_rate || 1.0,
    shiftPitch: Boolean(initInfo?.sim?.shift_pitch),
  };
}

function applyAudioRateAndPitch() {
  if (!audioEl) return;
  const { rate, shiftPitch } = getEffectiveRateAndPitch();
  audioEl.playbackRate = rate;
  const preserve = !shiftPitch;
  audioEl.preservesPitch = preserve;
  if ('mozPreservesPitch' in audioEl) audioEl.mozPreservesPitch = preserve;
  if ('webkitPreservesPitch' in audioEl) audioEl.webkitPreservesPitch = preserve;
  updateAudioTelemetry();
}

function updateAudioTelemetry() {
  if (!initInfo) return;
  const { rate, shiftPitch } = getEffectiveRateAndPitch();
  setKv(statsAudio, [
    ['Player', initInfo.sim.player_name],
    ['Mods', initInfo.sim.mods.length ? initInfo.sim.mods.join('') : 'NM'],
    ['Sim engine', initInfo.sim.used_osu_sim_crate ? 'osu-sim' : 'rosu-map + rosu-pp bridge'],
    ['playbackRate', `${rate.toFixed(2)}x`],
    ['preservesPitch', `${!shiftPitch} (${shiftPitch ? 'NC/DC pitch shift' : 'DT/HT keep pitch'})`],
    ['Hitsound events', `${initInfo.sim.hitsounds}`],
    ['Decoded samples', `${hitsoundBuffers.size} (${hitsoundDecodeMs.toFixed(1)} ms)`],
    ['Music file', `${initInfo.sim.audio_filename} (${fmtBytes(initInfo.sim.audio_bytes)})`],
  ]);
}

async function decodeHitsounds(rawMap) {
  const t0 = performance.now();
  hitsoundBuffers.clear();
  if (!audioCtx) {
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtx) return;
    audioCtx = new AudioCtx();
  }
  const entries = Object.entries(rawMap || {});
  await Promise.all(
    entries.map(async ([name, u8]) => {
      try {
        const copy = u8.buffer.slice(u8.byteOffset, u8.byteOffset + u8.byteLength);
        const decoded = await audioCtx.decodeAudioData(copy);
        hitsoundBuffers.set(name, decoded);
      } catch {
        // Ignore un-decodable custom samples (e.g. empty 0-byte silent overrides in skins).
      }
    }),
  );
  hitsoundDecodeMs = performance.now() - t0;
}

function scheduleHitsounds(mapTimeMs) {
  if (!player || !audioCtx || audioCtx.state !== 'running' || !isPlaying) return;
  const { rate } = getEffectiveRateAndPitch();
  const LOOKAHEAD_WALL_MS = 85;
  const windowEndMs = mapTimeMs + LOOKAHEAD_WALL_MS * rate;
  const windowStartMs = Math.max(lastScheduledMapMs, mapTimeMs - 20);
  if (windowEndMs <= windowStartMs) return;

  const events = JSON.parse(player.hitsounds_between_json(windowStartMs, windowEndMs));
  const nowCtx = audioCtx.currentTime;
  for (const ev of events) {
    const buf = hitsoundBuffers.get(ev.sample);
    if (!buf) continue;
    const delaySec = Math.max(0, (ev.time_ms - mapTimeMs) / (1000 * rate));
    const src = audioCtx.createBufferSource();
    src.buffer = buf;
    const gain = audioCtx.createGain();
    gain.gain.value = Math.min(1, Math.max(0, ev.volume * hitsoundVolume));
    src.connect(gain);
    gain.connect(audioCtx.destination);
    src.start(nowCtx + delaySec);
  }
  lastScheduledMapMs = windowEndMs;
}

function updateHud(hud) {
  hudHp.style.width = `${(hud.hp * 100).toFixed(1)}%`;
  hudScore.textContent = String(hud.score).padStart(8, '0');
  hudAcc.textContent = `${(hud.accuracy * 100).toFixed(2)}%`;
  hudPp.textContent = `${hud.pp.toFixed(1)} pp`;
  hudCombo.textContent = `${hud.combo}x`;
  hud300.textContent = `${hud.n300}`;
  hud100.textContent = `${hud.n100}`;
  hud50.textContent = `${hud.n50}`;
  hudMiss.textContent = `${hud.nmiss}`;
  keyK1.classList.toggle('active', hud.k1);
  keyK2.classList.toggle('active', hud.k2);
  keyM1.classList.toggle('active', hud.m1);
  keyM2.classList.toggle('active', hud.m2);
}

function syncCanvasResolution() {
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const rect = canvas.getBoundingClientRect();
  const w = Math.max(320, Math.round(rect.width * dpr));
  const h = Math.max(180, Math.round(rect.height * dpr));
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
    if (player) player.resize(w, h);
  }
}

function renderAt(mapTimeMs) {
  if (!player) return null;
  const hud = JSON.parse(player.render_frame_json(mapTimeMs));
  updateHud(hud);
  liveStats.lastHud = hud;

  liveStats.frames += 1;
  liveStats.cpuSamples.push(hud.cpu_ms);
  if (liveStats.cpuSamples.length > 120) liveStats.cpuSamples.shift();

  const now = performance.now();
  if (now - liveStats.lastFpsTs >= 400) {
    liveStats.fps = (liveStats.frames * 1000) / (now - liveStats.lastFpsTs);
    liveStats.frames = 0;
    liveStats.lastFpsTs = now;

    const sorted = [...liveStats.cpuSamples].sort((a, b) => a - b);
    const avg = sorted.reduce((a, b) => a + b, 0) / Math.max(1, sorted.length);
    const p95 = sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))] || 0;
    setKv(statsLive, [
      ['rAF FPS', `${liveStats.fps.toFixed(1)} fps`],
      ['Frame CPU avg', `${avg.toFixed(2)} ms`],
      ['Frame CPU p95', `${p95.toFixed(2)} ms`],
      ['Draw calls', `${hud.metrics.draw_calls}`],
      ['Visible objects', `${hud.metrics.visible_objects}`],
      ['Slider segs / Sprites', `${hud.metrics.slider_instances} / ${hud.metrics.sprite_instances}`],
      ['WASM linear mem', fmtBytes(hud.wasm_memory_bytes)],
    ]);
  }
  return hud;
}

function tick() {
  if (!player || !audioEl) return;
  const { rate } = getEffectiveRateAndPitch();
  const mapMs = isPlaying ? clock.sync(audioEl, rate) : manualMapMs;

  scheduleHitsounds(mapMs);
  renderAt(mapMs);

  const durMs = Math.max(initInfo.sim.last_object_ms + 1500, (audioEl.duration || 0) * 1000);
  seekEl.max = Math.round(durMs);
  seekEl.value = Math.round(mapMs);
  timeDisplay.textContent = `${fmtTime(mapMs)} / ${fmtTime(durMs)}`;

  if (isPlaying) {
    rafId = requestAnimationFrame(tick);
  }
}

function setPlaying(play) {
  if (!audioEl || !player) return;
  isPlaying = play;
  btnPlay.textContent = play ? 'Pause' : 'Play';
  if (play) {
    if (audioCtx && audioCtx.state === 'suspended') {
      audioCtx.resume().catch(() => {});
    }
    applyAudioRateAndPitch();
    clock.reset(audioEl.currentTime * 1000);
    lastScheduledMapMs = audioEl.currentTime * 1000;
    audioEl.play().catch((err) => {
      console.warn('audio.play blocked:', err);
    });
    cancelAnimationFrame(rafId);
    rafId = requestAnimationFrame(tick);
  } else {
    audioEl.pause();
    manualMapMs = audioEl.currentTime * 1000;
    cancelAnimationFrame(rafId);
  }
}

async function mountPlayer(osrBytes, oszBytes, preferredBackend, fetchMs = 0) {
  overlayMsg.textContent = `Initializing (${preferredBackend})…`;
  overlayMsg.classList.remove('hidden');
  setPlaying(false);

  if (player) {
    player.free();
    player = null;
  }
  if (audioBlobUrl) {
    URL.revokeObjectURL(audioBlobUrl);
    audioBlobUrl = null;
  }

  // Fresh canvas replacement avoids WebGPU <-> WebGL2 context lock on the same element.
  const stage = document.getElementById('stage');
  const freshCanvas = document.createElement('canvas');
  freshCanvas.id = 'canvas';
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const rect = stage.getBoundingClientRect();
  freshCanvas.width = Math.max(640, Math.round((rect.width || 1280) * dpr));
  freshCanvas.height = Math.max(360, Math.round((rect.height || 720) * dpr));
  stage.replaceChild(freshCanvas, document.getElementById('canvas'));

  player = await WasmPlayer.load(freshCanvas, osrBytes, oszBytes, preferredBackend);
  initInfo = JSON.parse(player.init_info_json());
  player.set_background_dim(parseFloat(bgDimEl.value));

  // Setup <audio> element from extracted beatmap audio.
  const audioBytes = player.audio_bytes();
  const audioBlob = new Blob([audioBytes], { type: player.audio_mime() });
  audioBlobUrl = URL.createObjectURL(audioBlob);
  audioEl = new Audio(audioBlobUrl);
  audioEl.preload = 'auto';
  audioEl.volume = parseFloat(volMusicEl.value);
  audioEl.addEventListener('ended', () => setPlaying(false));
  applyAudioRateAndPitch();

  // Decode hitsounds into WebAudio AudioBuffers.
  await decodeHitsounds(player.hitsound_samples());

  // Render an initial preview frame during active gameplay so the canvas isn't blank.
  const previewMs = Math.max(0, initInfo.sim.first_object_ms + 3500);
  manualMapMs = Math.max(0, initInfo.sim.first_object_ms - 1200);
  audioEl.currentTime = manualMapMs / 1000;
  renderAt(previewMs);

  // Populate UI metadata & telemetry.
  const s = initInfo.sim;
  const g = initInfo.gpu;
  metaStrip.textContent = `${s.artist} - ${s.title} [${s.version}] (${s.stars.toFixed(2)}★) · played by ${s.player_name} · ${s.final_pp.toFixed(1)} pp`;
  backendBadge.textContent = `${g.backend} · ${g.surface_format}`;

  setKv(statsLoad, [
    ['WASM instantiate', `${wasmReadyMs.toFixed(1)} ms`],
    ['Fetch .osr + .osz', `${fetchMs.toFixed(1)} ms`],
    ['Parse .osr (osr)', `${s.parse_osr_ms.toFixed(2)} ms`],
    ['Unzip .osz (zip)', `${s.unzip_osz_ms.toFixed(2)} ms (${s.osz_total_entries - s.osz_skipped_entries}/${s.osz_total_entries} files)`],
    ['Simulate (sim+pp)', `${s.sim_ms.toFixed(2)} ms (${s.objects} objs)`],
    ['Skin::builtin()', `${s.skin_init_ms.toFixed(2)} ms`],
    ['BG decode + GPU init', `${(initInfo.bg_decode_ms + initInfo.gpu_init_ms).toFixed(2)} ms`],
    ['Total WASM init', `${initInfo.total_init_ms.toFixed(1)} ms`],
  ]);

  setKv(statsGpu, [
    ['Backend', g.backend],
    ['Adapter', g.adapter_name || '(hidden by browser)'],
    ['Device type', g.adapter_device_type],
    ['Surface format', g.surface_format],
    ['Max 2D texture', `${g.max_texture_dimension_2d}px`],
    ['Skin CPU textures', `${s.skin_texture_count} (${fmtBytes(s.skin_texture_bytes)})`],
    ['GPU atlas + BG', fmtBytes(g.atlas_bytes + g.background_bytes)],
    ['WASM linear mem', fmtBytes(s.wasm_memory_bytes)],
  ]);

  updateAudioTelemetry();

  btnPlay.disabled = false;
  btnSkip.disabled = false;
  seekEl.disabled = false;
  overlayMsg.classList.add('hidden');
}

async function fetchBytes(url) {
  const resp = await fetch(url);
  if (!resp.ok) throw new Error(`HTTP ${resp.status} for ${url}`);
  return new Uint8Array(await resp.arrayBuffer());
}

// Wire controls.
btnPlay.addEventListener('click', () => setPlaying(!isPlaying));
btnSkip.addEventListener('click', () => {
  if (!initInfo || !audioEl) return;
  const targetMs = Math.max(0, initInfo.sim.first_object_ms - 1200);
  audioEl.currentTime = targetMs / 1000;
  manualMapMs = targetMs;
  clock.reset(targetMs);
  lastScheduledMapMs = targetMs;
  player.seek_reset();
  renderAt(targetMs);
});

seekEl.addEventListener('input', () => {
  if (!audioEl || !player) return;
  const targetMs = parseFloat(seekEl.value);
  audioEl.currentTime = targetMs / 1000;
  manualMapMs = targetMs;
  clock.reset(targetMs);
  lastScheduledMapMs = targetMs;
  player.seek_reset();
  renderAt(targetMs);
});

selBackend.addEventListener('change', async () => {
  if (!currentOsrBytes || !currentOszBytes) return;
  try {
    await mountPlayer(currentOsrBytes, currentOszBytes, selBackend.value);
  } catch (err) {
    overlayMsg.textContent = `Backend ${selBackend.value} failed: ${err}`;
    overlayMsg.classList.remove('hidden');
  }
});

selRate.addEventListener('change', () => applyAudioRateAndPitch());
volMusicEl.addEventListener('input', () => {
  if (audioEl) audioEl.volume = parseFloat(volMusicEl.value);
});
volHsEl.addEventListener('input', () => {
  hitsoundVolume = parseFloat(volHsEl.value);
});
bgDimEl.addEventListener('input', () => {
  if (player) {
    player.set_background_dim(parseFloat(bgDimEl.value));
    if (!isPlaying) renderAt(manualMapMs);
  }
});

fileOsr.addEventListener('change', async (e) => {
  const file = e.target.files?.[0];
  if (!file) return;
  currentOsrBytes = new Uint8Array(await file.arrayBuffer());
  if (currentOszBytes) await mountPlayer(currentOsrBytes, currentOszBytes, selBackend.value);
});

fileOsz.addEventListener('change', async (e) => {
  const file = e.target.files?.[0];
  if (!file) return;
  currentOszBytes = new Uint8Array(await file.arrayBuffer());
  if (currentOsrBytes) await mountPlayer(currentOsrBytes, currentOszBytes, selBackend.value);
});

btnCorsTest.addEventListener('click', async () => {
  btnCorsTest.disabled = true;
  btnCorsTest.textContent = 'Fetching osu.direct…';
  try {
    const t0 = performance.now();
    const bytes = await fetchBytes('https://osu.direct/api/d/757410');
    const ms = performance.now() - t0;
    currentOszBytes = bytes;
    await mountPlayer(currentOsrBytes, currentOszBytes, selBackend.value, ms);
    btnCorsTest.textContent = `CORS OK (${fmtBytes(bytes.length)} in ${ms.toFixed(0)} ms)`;
  } catch (err) {
    btnCorsTest.textContent = `CORS failed: ${err.message}`;
  } finally {
    btnCorsTest.disabled = false;
  }
});

window.addEventListener('keydown', (e) => {
  if (e.code === 'Space' && !e.repeat && document.activeElement?.tagName !== 'INPUT') {
    e.preventDefault();
    setPlaying(!isPlaying);
  }
});

window.addEventListener('resize', () => {
  if (player) {
    const el = document.getElementById('canvas');
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const rect = el.getBoundingClientRect();
    const w = Math.max(320, Math.round(rect.width * dpr));
    const h = Math.max(180, Math.round(rect.height * dpr));
    el.width = w;
    el.height = h;
    player.resize(w, h);
    if (!isPlaying) renderAt(manualMapMs);
  }
});

// Automated headless Chrome verification & benchmark harness.
let resolveReady;
let rejectReady;
const readyPromise = new Promise((res, rej) => {
  resolveReady = res;
  rejectReady = rej;
});

window.__osuWasmTest = {
  ready: readyPromise,
  getInfo: () => ({ wasmReadyMs, initInfo, hitsoundCount: hitsoundBuffers.size, hitsoundDecodeMs }),
  runBenchmark: async (numFrames = 180, startMs = null, stepMs = 16.666) => {
    if (!player || !initInfo) throw new Error('player not loaded');
    const tStart = startMs ?? (initInfo.sim.first_object_ms + 2000);
    const cpuTimes = [];
    let drawCalls = 0;
    let maxSprites = 0;
    let maxSliders = 0;
    let maxVisible = 0;
    let lastMem = 0;
    const wall0 = performance.now();

    for (let i = 0; i < numFrames; i++) {
      await new Promise((r) => requestAnimationFrame(r));
      const t = tStart + i * stepMs;
      const hud = JSON.parse(player.render_frame_json(t));
      cpuTimes.push(hud.cpu_ms);
      drawCalls = hud.metrics.draw_calls;
      maxSprites = Math.max(maxSprites, hud.metrics.sprite_instances);
      maxSliders = Math.max(maxSliders, hud.metrics.slider_instances);
      maxVisible = Math.max(maxVisible, hud.metrics.visible_objects);
      lastMem = hud.wasm_memory_bytes;
    }

    const wallMs = performance.now() - wall0;
    const sorted = [...cpuTimes].sort((a, b) => a - b);
    const avgCpu = sorted.reduce((a, b) => a + b, 0) / sorted.length;
    const pct = (p) => sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))];

    // Verify rendered canvas has non-trivial colored pixels (for WebGL2/readback-safe check,
    // also works when canvas is captured via screenshot or drawImage).
    const activeCanvas = document.getElementById('canvas');
    let sampleNonZero = null;
    try {
      const probe = document.createElement('canvas');
      probe.width = 64;
      probe.height = 36;
      const ctx = probe.getContext('2d');
      ctx.drawImage(activeCanvas, 0, 0, 64, 36);
      const data = ctx.getImageData(0, 0, 64, 36).data;
      let nonDark = 0;
      for (let i = 0; i < data.length; i += 4) {
        if (data[i] + data[i + 1] + data[i + 2] > 45) nonDark++;
      }
      sampleNonZero = nonDark;
    } catch {
      sampleNonZero = -1;
    }

    return {
      backend: initInfo.gpu.backend,
      adapter: initInfo.gpu.adapter_name,
      surfaceFormat: initInfo.gpu.surface_format,
      canvasSize: [activeCanvas.width, activeCanvas.height],
      numFrames,
      wallMs,
      rafFps: (numFrames * 1000) / wallMs,
      cpuAvgMs: avgCpu,
      cpuP50Ms: pct(0.5),
      cpuP95Ms: pct(0.95),
      cpuP99Ms: pct(0.99),
      cpuMaxMs: sorted[sorted.length - 1],
      theoreticalMaxFps: 1000 / Math.max(avgCpu, 0.001),
      drawCalls,
      maxSprites,
      maxSliders,
      maxVisible,
      wasmMemoryBytes: lastMem,
      jsHeapUsedBytes: performance.memory?.usedJSHeapSize ?? null,
      nonDarkSamplePixels: sampleNonZero,
    };
  },
  testAudioProps: () => {
    if (!audioEl) return null;
    // Test switching DT / NC / HT properties on HTMLAudioElement.
    audioEl.playbackRate = 1.5;
    audioEl.preservesPitch = true;
    const dt = { rate: audioEl.playbackRate, preservesPitch: audioEl.preservesPitch };
    audioEl.preservesPitch = false;
    const nc = { rate: audioEl.playbackRate, preservesPitch: audioEl.preservesPitch };
    audioEl.playbackRate = 0.75;
    audioEl.preservesPitch = true;
    const ht = { rate: audioEl.playbackRate, preservesPitch: audioEl.preservesPitch };
    applyAudioRateAndPitch();
    return {
      dt,
      nc,
      ht,
      decodedHitsounds: hitsoundBuffers.size,
      hitsoundDecodeMs,
      audioReadyState: audioEl.readyState,
      audioDurationSec: Number.isFinite(audioEl.duration) ? audioEl.duration : null,
    };
  },
  testCorsFetch: async (url = 'https://osu.direct/api/d/757410') => {
    const t0 = performance.now();
    const bytes = await fetchBytes(url);
    return { ok: true, bytes: bytes.length, ms: performance.now() - t0 };
  },
  runUncapped1080p: (numFrames = 300, startMs = null, stepMs = 7.0) => {
    if (!player || !initInfo) throw new Error('player not loaded');
    const activeCanvas = document.getElementById('canvas');
    activeCanvas.width = 1920;
    activeCanvas.height = 1080;
    player.resize(1920, 1080);
    const tStart = startMs ?? (initInfo.sim.first_object_ms + 2000);
    const t0 = performance.now();
    let maxSprites = 0;
    let maxSliders = 0;
    for (let i = 0; i < numFrames; i++) {
      const hud = JSON.parse(player.render_frame_json(tStart + i * stepMs));
      maxSprites = Math.max(maxSprites, hud.metrics.sprite_instances);
      maxSliders = Math.max(maxSliders, hud.metrics.slider_instances);
    }
    const wallMs = performance.now() - t0;
    return {
      backend: initInfo.gpu.backend,
      resolution: [1920, 1080],
      numFrames,
      wallMs,
      uncappedFps: (numFrames * 1000) / wallMs,
      avgFrameMs: wallMs / numFrames,
      maxSprites,
      maxSliders,
    };
  },
};

async function boot() {
  try {
    const tWasm0 = performance.now();
    await initWasm();
    wasmReadyMs = performance.now() - tWasm0;

    overlayMsg.textContent = 'Fetching testdata .osr and .osz…';
    const tFetch0 = performance.now();
    const [osrBytes, oszBytes] = await Promise.all([
      fetchBytes(DEFAULT_OSR),
      fetchBytes(DEFAULT_OSZ),
    ]);
    const fetchMs = performance.now() - tFetch0;
    currentOsrBytes = osrBytes;
    currentOszBytes = oszBytes;

    await mountPlayer(osrBytes, oszBytes, INITIAL_BACKEND, fetchMs);
    resolveReady({ wasmReadyMs, fetchMs, initInfo });
  } catch (err) {
    console.error(err);
    overlayMsg.textContent = `Error: ${err}`;
    overlayMsg.classList.remove('hidden');
    rejectReady(err);
  }
}

boot();
