/**
 * RenderOptions schema, presets, defaults, diff summary, and localStorage
 * persistence. Matches `docs/api.md`, `osu_pipeline::RenderOptions`, and
 * `osu_renderer::RenderSettings` / `HudSettings`.
 */

const STORAGE_KEY = 'osu_replay_prefs_v1';

export const RESOLUTION_PRESETS = [
  { id: '720p', label: '720p', width: 1280, height: 720 },
  { id: '1080p', label: '1080p', width: 1920, height: 1080 },
  { id: '1440p', label: '1440p', width: 2560, height: 1440 },
  { id: '4k', label: '4K', width: 3840, height: 2160 },
];

export const FPS_OPTIONS = [30, 60, 120, 144, 240];

export const CODEC_OPTIONS = ['h264', 'hevc', 'av1'];

export const QUALITY_OPTIONS = ['low', 'standard', 'high'];

export const MOTION_BLUR_OPTIONS = [1, 2, 4, 8, 16];

export const RESULTS_SCREEN_OPTIONS = [0, 3, 5, 10];

export const MAX_COMBO_COLORS = 8;

export const DEFAULT_COMBO_PALETTE = [
  [255, 86, 156],
  [86, 194, 255],
  [75, 227, 138],
  [247, 195, 74],
  [180, 120, 255],
  [255, 126, 86],
  [86, 240, 227],
  [255, 86, 210],
];

export const HUD_KEYS = [
  'score',
  'combo',
  'accuracy',
  'hp_bar',
  'progress',
  'key_overlay',
  'hit_error_meter',
  'unstable_rate',
  'pp_counter',
  'judgment_counter',
  'mods',
  'play_info',
  'strain_graph',
  'aim_error_meter',
];

export function defaultHud() {
  return {
    score: true,
    combo: true,
    accuracy: true,
    hp_bar: true,
    progress: true,
    key_overlay: true,
    hit_error_meter: true,
    pp_counter: true,
    judgment_counter: true,
    mods: true,
    play_info: true,
    unstable_rate: true,
    strain_graph: false,
    aim_error_meter: false,
  };
}

export function allHud(value) {
  const hud = {};
  for (const key of HUD_KEYS) {
    hud[key] = Boolean(value);
  }
  return hud;
}

const AUDIO_TOGGLES = {
  use_beatmap_hitsounds: 'options.beatmapHitsounds',
  combo_break_sound: 'options.comboBreakSound',
  slider_slide_sounds: 'options.sliderSlideSounds',
  spinner_sounds: 'options.spinnerSounds',
  nightcore_beats: 'options.nightcoreBeats',
  keep_pitch_on_rate_change: 'options.keepPitch',
};

export function defaultOptions() {
  return {
    render: {
      width: 1920,
      height: 1080,
      fps: 60,
      background_dim: 0.8,
      undim_in_breaks: true,
      break_dim: 0.5,
      background_blur: 0.0,
      background_parallax: false,
      kiai_flash: false,
      cursor_size: 1.0,
      cursor_trail: true,
      cursor_trail_length: 1.0,
      cursor_trail_glow: false,
      cursor_rainbow: false,
      cursor_ripples: false,
      cursor_scale_to_cs: false,
      skin_cursor: true,
      slider_snaking_in: true,
      slider_snaking_out: false,
      approach_circles: true,
      combo_numbers: true,
      follow_points: true,
      hit_lighting: false,
      beatmap_colors: true,
      combo_colors: [],
      objects_rainbow: false,
      objects_flash_to_beat: false,
      hit_judgments: true,
      hide_300s: false,
      show_slider_breaks: false,
      hud: defaultHud(),
      hud_scale: 1.0,
      playfield_scale: 1.0,
      playfield_borders: false,
      motion_blur: 1,
      results_screen_s: 0,
    },
    codec: 'h264',
    quality: 'standard',
    hardware_encoding: true,
    music_volume: 0.6,
    hitsound_volume: 0.6,
    audio: {
      master_volume: 1.0,
      use_beatmap_hitsounds: true,
      combo_break_sound: true,
      slider_slide_sounds: false,
      spinner_sounds: true,
      nightcore_beats: true,
      keep_pitch_on_rate_change: true,
      audio_offset_ms: 0,
    },
    skip_intro: true,
  };
}

/**
 * Curated presets that set visual/gameplay/HUD/effects values while leaving
 * the user's video resolution/fps/codec/quality and audio settings intact.
 */
export const SETTINGS_PRESETS = [
  {
    id: 'classic',
    render: {},
    skip_intro: true,
  },
  {
    id: 'clean',
    render: {
      hide_300s: true,
      hud: {
        ...allHud(false),
        hit_error_meter: true,
      },
    },
    skip_intro: true,
  },
  {
    id: 'streamer',
    render: {
      show_slider_breaks: true,
      hud: allHud(true),
      results_screen_s: 5,
    },
    skip_intro: true,
  },
  {
    id: 'cinematic',
    render: {
      background_dim: 0.65,
      background_blur: 0.45,
      background_parallax: true,
      kiai_flash: true,
      cursor_trail_glow: true,
      hit_lighting: true,
      hud: allHud(false),
      motion_blur: 8,
    },
    skip_intro: true,
  },
];

function round2(n) {
  return Math.round(n * 100) / 100;
}

function clamp(v, min, max, fallback) {
  const n = Number(v);
  if (!Number.isFinite(n)) return fallback;
  return round2(Math.min(max, Math.max(min, n)));
}

function boolOr(v, fallback) {
  return typeof v === 'boolean' ? v : fallback;
}

function normalizeComboColors(raw) {
  if (!Array.isArray(raw)) return [];
  const out = [];
  for (const entry of raw) {
    if (out.length >= MAX_COMBO_COLORS) break;
    if (!Array.isArray(entry) || entry.length !== 3) continue;
    const rgb = entry.map((c) => {
      const n = Math.round(Number(c));
      if (!Number.isFinite(n)) return 0;
      return Math.min(255, Math.max(0, n));
    });
    out.push(rgb);
  }
  return out;
}

function normalizeMotionBlur(v, fallback) {
  const n = Math.round(Number(v));
  if (MOTION_BLUR_OPTIONS.includes(n)) return n;
  return fallback;
}

function normalizeResultsScreen(v, fallback) {
  const n = Number(v);
  if (RESULTS_SCREEN_OPTIONS.includes(n)) return n;
  return fallback;
}

export function normalizeOptions(raw) {
  const def = defaultOptions();
  if (!raw || typeof raw !== 'object') return def;

  const audioRaw = raw.audio && typeof raw.audio === 'object' ? raw.audio : {};
  const audio = {
    master_volume: clamp(audioRaw.master_volume, 0, 1, def.audio.master_volume),
    audio_offset_ms: Math.round(clamp(audioRaw.audio_offset_ms, -200, 200, def.audio.audio_offset_ms)),
  };
  for (const key of Object.keys(AUDIO_TOGGLES)) {
    audio[key] = boolOr(audioRaw[key], def.audio[key]);
  }

  const r = raw.render && typeof raw.render === 'object' ? raw.render : {};
  const preset = RESOLUTION_PRESETS.find((p) => p.width === r.width && p.height === r.height)
    || RESOLUTION_PRESETS[1];
  const fps = FPS_OPTIONS.includes(Number(r.fps)) ? Number(r.fps) : def.render.fps;

  const hudRaw = r.hud && typeof r.hud === 'object' ? r.hud : {};
  const hud = defaultHud();
  for (const key of HUD_KEYS) {
    hud[key] = boolOr(hudRaw[key], hud[key]);
  }

  return {
    render: {
      width: preset.width,
      height: preset.height,
      fps,
      background_dim: clamp(r.background_dim, 0, 1, def.render.background_dim),
      undim_in_breaks: boolOr(r.undim_in_breaks, def.render.undim_in_breaks),
      break_dim: clamp(r.break_dim, 0, 1, def.render.break_dim),
      background_blur: clamp(r.background_blur, 0, 1, def.render.background_blur),
      background_parallax: boolOr(r.background_parallax, def.render.background_parallax),
      kiai_flash: boolOr(r.kiai_flash, def.render.kiai_flash),
      cursor_size: clamp(r.cursor_size, 0.5, 2.0, def.render.cursor_size),
      cursor_trail: boolOr(r.cursor_trail, def.render.cursor_trail),
      cursor_trail_length: clamp(r.cursor_trail_length, 0.25, 4.0, def.render.cursor_trail_length),
      cursor_trail_glow: boolOr(r.cursor_trail_glow, def.render.cursor_trail_glow),
      cursor_rainbow: boolOr(r.cursor_rainbow, def.render.cursor_rainbow),
      cursor_ripples: boolOr(r.cursor_ripples, def.render.cursor_ripples),
      cursor_scale_to_cs: boolOr(r.cursor_scale_to_cs, def.render.cursor_scale_to_cs),
      skin_cursor: boolOr(r.skin_cursor, def.render.skin_cursor),
      slider_snaking_in: boolOr(r.slider_snaking_in, def.render.slider_snaking_in),
      slider_snaking_out: boolOr(r.slider_snaking_out, def.render.slider_snaking_out),
      approach_circles: boolOr(r.approach_circles, def.render.approach_circles),
      combo_numbers: boolOr(r.combo_numbers, def.render.combo_numbers),
      follow_points: boolOr(r.follow_points, def.render.follow_points),
      hit_lighting: boolOr(r.hit_lighting, def.render.hit_lighting),
      beatmap_colors: boolOr(r.beatmap_colors, def.render.beatmap_colors),
      combo_colors: normalizeComboColors(r.combo_colors),
      objects_rainbow: boolOr(r.objects_rainbow, def.render.objects_rainbow),
      objects_flash_to_beat: boolOr(r.objects_flash_to_beat, def.render.objects_flash_to_beat),
      hit_judgments: boolOr(r.hit_judgments, def.render.hit_judgments),
      hide_300s: boolOr(r.hide_300s, def.render.hide_300s),
      show_slider_breaks: boolOr(r.show_slider_breaks, def.render.show_slider_breaks),
      hud,
      hud_scale: clamp(r.hud_scale, 0.5, 2.0, def.render.hud_scale),
      playfield_scale: clamp(r.playfield_scale, 0.5, 1.2, def.render.playfield_scale),
      playfield_borders: boolOr(r.playfield_borders, def.render.playfield_borders),
      motion_blur: normalizeMotionBlur(r.motion_blur, def.render.motion_blur),
      results_screen_s: normalizeResultsScreen(r.results_screen_s, def.render.results_screen_s),
    },
    codec: CODEC_OPTIONS.includes(raw.codec) ? raw.codec : def.codec,
    quality: QUALITY_OPTIONS.includes(raw.quality) ? raw.quality : def.quality,
    hardware_encoding: boolOr(raw.hardware_encoding, def.hardware_encoding),
    music_volume: clamp(raw.music_volume, 0, 1, def.music_volume),
    hitsound_volume: clamp(raw.hitsound_volume, 0, 1, def.hitsound_volume),
    audio,
    skip_intro: boolOr(raw.skip_intro, def.skip_intro),
  };
}

export function applyPreset(currentOptions, presetId) {
  const preset = SETTINGS_PRESETS.find((p) => p.id === presetId);
  if (!preset) return normalizeOptions(currentOptions);

  const cur = normalizeOptions(currentOptions);
  const base = defaultOptions();
  const nextRender = {
    ...base.render,
    width: cur.render.width,
    height: cur.render.height,
    fps: cur.render.fps,
    ...preset.render,
    hud: preset.render.hud ? { ...defaultHud(), ...preset.render.hud } : defaultHud(),
    combo_colors: Array.isArray(preset.render.combo_colors)
      ? preset.render.combo_colors.map((c) => [...c])
      : [],
  };

  return normalizeOptions({
    render: nextRender,
    codec: cur.codec,
    quality: cur.quality,
    hardware_encoding: cur.hardware_encoding,
    music_volume: cur.music_volume,
    hitsound_volume: cur.hitsound_volume,
    audio: cur.audio,
    skip_intro: preset.skip_intro ?? base.skip_intro,
  });
}

export function formatAudioOffset(ms) {
  return `${ms > 0 ? '+' : ''}${ms}`;
}

function near(a, b) {
  return Math.abs(Number(a) - Number(b)) < 0.001;
}

function comboColorsEqual(a, b) {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i][0] !== b[i][0] || a[i][1] !== b[i][1] || a[i][2] !== b[i][2]) return false;
  }
  return true;
}

const VISUAL_BOOL_KEYS = [
  'undim_in_breaks',
  'background_parallax',
  'kiai_flash',
  'cursor_trail',
  'cursor_trail_glow',
  'cursor_rainbow',
  'cursor_ripples',
  'cursor_scale_to_cs',
  'skin_cursor',
  'slider_snaking_in',
  'slider_snaking_out',
  'approach_circles',
  'combo_numbers',
  'follow_points',
  'hit_lighting',
  'beatmap_colors',
  'objects_rainbow',
  'objects_flash_to_beat',
  'hit_judgments',
  'hide_300s',
  'show_slider_breaks',
  'playfield_borders',
];

const VISUAL_NUM_KEYS = [
  'background_dim',
  'break_dim',
  'background_blur',
  'cursor_size',
  'cursor_trail_length',
  'hud_scale',
  'playfield_scale',
  'motion_blur',
  'results_screen_s',
];

export function detectActivePreset(options) {
  const cur = normalizeOptions(options);
  for (const preset of SETTINGS_PRESETS) {
    const target = applyPreset(cur, preset.id);
    let matches = cur.skip_intro === target.skip_intro
      && comboColorsEqual(cur.render.combo_colors, target.render.combo_colors);

    if (matches) {
      for (const k of VISUAL_BOOL_KEYS) {
        if (cur.render[k] !== target.render[k]) {
          matches = false;
          break;
        }
      }
    }
    if (matches) {
      for (const k of VISUAL_NUM_KEYS) {
        if (!near(cur.render[k], target.render[k])) {
          matches = false;
          break;
        }
      }
    }
    if (matches) {
      for (const hk of HUD_KEYS) {
        if (cur.render.hud[hk] !== target.render.hud[hk]) {
          matches = false;
          break;
        }
      }
    }
    if (matches) return preset.id;
  }
  return null;
}

export function rgbToHex([r, g, b]) {
  const toHex = (n) => Math.min(255, Math.max(0, Math.round(n))).toString(16).padStart(2, '0');
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

export function hexToRgb(hex) {
  const clean = String(hex || '').replace(/^#/, '');
  if (!/^[0-9a-f]{6}$/i.test(clean)) return [255, 86, 156];
  return [
    parseInt(clean.slice(0, 2), 16),
    parseInt(clean.slice(2, 4), 16),
    parseInt(clean.slice(4, 6), 16),
  ];
}

export function resolutionIdFor(width, height) {
  const found = RESOLUTION_PRESETS.find((p) => p.width === width && p.height === height);
  return found ? found.id : '1080p';
}

export function resolutionLabelFor(width, height) {
  const found = RESOLUTION_PRESETS.find((p) => p.width === width && p.height === height);
  return found ? found.label : `${width}×${height}`;
}

/**
 * Inspects every field against `defaultOptions()` and returns:
 * - `counts`: per-section change counts + `total`
 * - `items`: concise human-readable diff tokens (localized via `t`)
 * - `presetId`: active preset id if visual settings match a preset
 */
export function summarizeChanges(options, t) {
  const cur = normalizeOptions(options);
  const def = defaultOptions();
  const r = cur.render;
  const dr = def.render;

  const counts = {
    video: 0,
    audio: 0,
    background: 0,
    cursor: 0,
    objects: 0,
    hud: 0,
    effects: 0,
    total: 0,
  };
  const items = [];

  const push = (section, label) => {
    counts[section] += 1;
    counts.total += 1;
    if (label) items.push(label);
  };

  // Video
  if (r.width !== dr.width || r.height !== dr.height) {
    push('video', resolutionLabelFor(r.width, r.height));
  }
  if (r.fps !== dr.fps) {
    push('video', t('options.fpsUnit', { fps: r.fps }));
  }
  if (cur.codec !== def.codec) {
    push('video', cur.codec.toUpperCase());
  }
  if (cur.quality !== def.quality) {
    push('video', t(`summary.quality.${cur.quality}`));
  }
  if (cur.hardware_encoding !== def.hardware_encoding) {
    push('video', t('summary.swEncode'));
  }

  // Audio
  if (!near(cur.audio.master_volume, def.audio.master_volume)) {
    push('audio', t('summary.masterVol', { pct: Math.round(cur.audio.master_volume * 100) }));
  }
  if (cur.audio.audio_offset_ms !== def.audio.audio_offset_ms) {
    push('audio', t('summary.audioOffset', { ms: formatAudioOffset(cur.audio.audio_offset_ms) }));
  }
  for (const [key, label] of Object.entries(AUDIO_TOGGLES)) {
    if (cur.audio[key] !== def.audio[key]) {
      push('audio', t(cur.audio[key] ? 'summary.audioOn' : 'summary.audioOff', { label: t(label) }));
    }
  }
  if (!near(cur.music_volume, def.music_volume)) {
    push('audio', t('summary.musicVol', { pct: Math.round(cur.music_volume * 100) }));
  }
  if (!near(cur.hitsound_volume, def.hitsound_volume)) {
    push('audio', t('summary.hitsoundVol', { pct: Math.round(cur.hitsound_volume * 100) }));
  }

  // Background
  if (!near(r.background_dim, dr.background_dim)) {
    push('background', t('summary.bgDim', { pct: Math.round(r.background_dim * 100) }));
  }
  if (r.undim_in_breaks !== dr.undim_in_breaks) {
    push('background', t('summary.noUndim'));
  }
  if (!near(r.break_dim, dr.break_dim)) {
    push('background', t('summary.breakDim', { pct: Math.round(r.break_dim * 100) }));
  }
  if (!near(r.background_blur, dr.background_blur)) {
    push('background', t('summary.bgBlur', { pct: Math.round(r.background_blur * 100) }));
  }
  if (r.background_parallax !== dr.background_parallax) {
    push('background', t('summary.parallax'));
  }
  if (r.kiai_flash !== dr.kiai_flash) {
    push('background', t('summary.kiaiFlash'));
  }

  // Cursor
  if (!near(r.cursor_size, dr.cursor_size)) {
    push('cursor', t('summary.cursorSize', { val: r.cursor_size.toFixed(2) }));
  }
  if (r.cursor_trail !== dr.cursor_trail) {
    push('cursor', t('summary.noCursorTrail'));
  }
  if (!near(r.cursor_trail_length, dr.cursor_trail_length)) {
    push('cursor', t('summary.trailLen', { val: r.cursor_trail_length.toFixed(2) }));
  }
  if (r.cursor_trail_glow !== dr.cursor_trail_glow) {
    push('cursor', t('summary.trailGlow'));
  }
  if (r.cursor_rainbow !== dr.cursor_rainbow) {
    push('cursor', t('summary.cursorRainbow'));
  }
  if (r.cursor_ripples !== dr.cursor_ripples) {
    push('cursor', t('summary.cursorRipples'));
  }
  if (r.cursor_scale_to_cs !== dr.cursor_scale_to_cs) {
    push('cursor', t('summary.cursorCs'));
  }
  if (r.skin_cursor !== dr.skin_cursor) {
    push('cursor', t('summary.builtinCursor'));
  }

  // Hit objects
  if (r.approach_circles !== dr.approach_circles) push('objects', t('summary.noApproach'));
  if (r.combo_numbers !== dr.combo_numbers) push('objects', t('summary.noComboNums'));
  if (r.slider_snaking_in !== dr.slider_snaking_in) push('objects', t('summary.noSnakingIn'));
  if (r.slider_snaking_out !== dr.slider_snaking_out) push('objects', t('summary.snakingOut'));
  if (r.follow_points !== dr.follow_points) push('objects', t('summary.noFollow'));
  if (r.hit_lighting !== dr.hit_lighting) push('objects', t('summary.hitLighting'));
  if (r.beatmap_colors !== dr.beatmap_colors) push('objects', t('summary.skinColors'));
  if (r.combo_colors.length > 0) push('objects', t('summary.customColors', { n: r.combo_colors.length }));
  if (r.objects_rainbow !== dr.objects_rainbow) push('objects', t('summary.objectsRainbow'));
  if (r.objects_flash_to_beat !== dr.objects_flash_to_beat) push('objects', t('summary.flashBeat'));
  if (r.hit_judgments !== dr.hit_judgments) push('objects', t('summary.noJudgments'));
  if (r.hide_300s !== dr.hide_300s) push('objects', t('summary.hide300s'));
  if (r.show_slider_breaks !== dr.show_slider_breaks) push('objects', t('summary.sliderBreaks'));

  // HUD
  let hudDiffCount = 0;
  let hudOnCount = 0;
  for (const key of HUD_KEYS) {
    if (r.hud[key]) hudOnCount += 1;
    if (r.hud[key] !== dr.hud[key]) hudDiffCount += 1;
  }
  if (hudDiffCount > 0) {
    counts.hud += 1;
    counts.total += 1;
    if (hudOnCount === 0) {
      items.push(t('summary.hudHidden'));
    } else if (hudOnCount === HUD_KEYS.length) {
      items.push(t('summary.hudAll'));
    } else {
      items.push(t('summary.hudCustom', { on: hudOnCount, total: HUD_KEYS.length }));
    }
  }
  if (!near(r.hud_scale, dr.hud_scale)) {
    push('hud', t('summary.hudScale', { val: r.hud_scale.toFixed(2) }));
  }
  if (!near(r.playfield_scale, dr.playfield_scale)) {
    push('hud', t('summary.playfieldScale', { val: r.playfield_scale.toFixed(2) }));
  }
  if (r.playfield_borders !== dr.playfield_borders) {
    push('hud', t('summary.playfieldBorders'));
  }

  // Effects
  if (r.motion_blur !== dr.motion_blur) {
    push('effects', t('summary.motionBlur', { n: r.motion_blur }));
  }
  if (!near(r.results_screen_s, dr.results_screen_s)) {
    push('effects', t('summary.resultsScreen', { s: r.results_screen_s }));
  }
  if (cur.skip_intro !== def.skip_intro) {
    push('effects', t('summary.keepIntro'));
  }

  return {
    counts,
    items,
    presetId: detectActivePreset(cur),
  };
}

export function loadPreferences() {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) {
      return { skin_id: 'default', options: defaultOptions() };
    }
    const parsed = JSON.parse(raw);
    return {
      skin_id: typeof parsed.skin_id === 'string' && parsed.skin_id ? parsed.skin_id : 'default',
      options: normalizeOptions(parsed.options),
    };
  } catch {
    return { skin_id: 'default', options: defaultOptions() };
  }
}

export function savePreferences(prefs) {
  try {
    window.localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({
        skin_id: prefs.skin_id || 'default',
        options: normalizeOptions(prefs.options),
      }),
    );
  } catch {
    // Ignore storage quota or private mode failures.
  }
}
