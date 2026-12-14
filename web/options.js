/**
 * RenderOptions schema, style presets, defaults, change summary, and
 * localStorage persistence. Matches `docs/api.md`, `osu_pipeline::RenderOptions`,
 * and `osu_renderer::RenderSettings` / `HudSettings`. The `audio` group is the
 * one task 220ce1 adds server-side; until it lands the server ignores it.
 */

import { formatDecimal } from '/static/format.js';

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

export const AUDIO_OFFSET_RANGE = { min: -200, max: 200, step: 5 };

export const MAX_COMBO_COLORS = 8;

export const DEFAULT_COMBO_PALETTE = [
  [255, 102, 170],
  [92, 184, 240],
  [92, 207, 138],
  [232, 184, 74],
  [193, 140, 240],
  [255, 138, 92],
  [92, 224, 214],
  [237, 237, 237],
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

export function defaultAudio() {
  return {
    master_volume: 1.0,
    use_beatmap_hitsounds: true,
    combo_break_sound: true,
    slider_slide_sounds: false,
    spinner_sounds: true,
    nightcore_beats: true,
    keep_pitch_on_rate_change: true,
    audio_offset_ms: 0,
  };
}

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
    skip_intro: true,
    audio: defaultAudio(),
  };
}

/**
 * Style presets: they set how the play looks (objects, cursor, HUD, effects)
 * and leave video quality, encoding and every sound setting alone.
 */
export const STYLE_PRESETS = [
  {
    id: 'standard',
    render: {},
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
  },
  {
    id: 'full',
    render: {
      show_slider_breaks: true,
      hud: allHud(true),
      results_screen_s: 5,
    },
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

function clampInt(v, min, max, fallback) {
  const n = Math.round(Number(v));
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, n));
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

function oneOf(list, v, fallback) {
  const n = Number(v);
  return list.includes(n) ? n : fallback;
}

function normalizeAudio(raw) {
  const def = defaultAudio();
  const a = raw && typeof raw === 'object' ? raw : {};
  return {
    master_volume: clamp(a.master_volume, 0, 1, def.master_volume),
    use_beatmap_hitsounds: boolOr(a.use_beatmap_hitsounds, def.use_beatmap_hitsounds),
    combo_break_sound: boolOr(a.combo_break_sound, def.combo_break_sound),
    slider_slide_sounds: boolOr(a.slider_slide_sounds, def.slider_slide_sounds),
    spinner_sounds: boolOr(a.spinner_sounds, def.spinner_sounds),
    nightcore_beats: boolOr(a.nightcore_beats, def.nightcore_beats),
    keep_pitch_on_rate_change: boolOr(a.keep_pitch_on_rate_change, def.keep_pitch_on_rate_change),
    audio_offset_ms: clampInt(a.audio_offset_ms, AUDIO_OFFSET_RANGE.min, AUDIO_OFFSET_RANGE.max, def.audio_offset_ms),
  };
}

export function normalizeOptions(raw) {
  const def = defaultOptions();
  if (!raw || typeof raw !== 'object') return def;

  const r = raw.render && typeof raw.render === 'object' ? raw.render : {};
  const dr = def.render;
  const preset = RESOLUTION_PRESETS.find((p) => p.width === r.width && p.height === r.height)
    || RESOLUTION_PRESETS[1];

  const hudRaw = r.hud && typeof r.hud === 'object' ? r.hud : {};
  const hud = defaultHud();
  for (const key of HUD_KEYS) {
    hud[key] = boolOr(hudRaw[key], hud[key]);
  }

  return {
    render: {
      width: preset.width,
      height: preset.height,
      fps: oneOf(FPS_OPTIONS, r.fps, dr.fps),
      background_dim: clamp(r.background_dim, 0, 1, dr.background_dim),
      undim_in_breaks: boolOr(r.undim_in_breaks, dr.undim_in_breaks),
      break_dim: clamp(r.break_dim, 0, 1, dr.break_dim),
      background_blur: clamp(r.background_blur, 0, 1, dr.background_blur),
      background_parallax: boolOr(r.background_parallax, dr.background_parallax),
      kiai_flash: boolOr(r.kiai_flash, dr.kiai_flash),
      cursor_size: clamp(r.cursor_size, 0.5, 2.0, dr.cursor_size),
      cursor_trail: boolOr(r.cursor_trail, dr.cursor_trail),
      cursor_trail_length: clamp(r.cursor_trail_length, 0.25, 4.0, dr.cursor_trail_length),
      cursor_trail_glow: boolOr(r.cursor_trail_glow, dr.cursor_trail_glow),
      cursor_rainbow: boolOr(r.cursor_rainbow, dr.cursor_rainbow),
      cursor_ripples: boolOr(r.cursor_ripples, dr.cursor_ripples),
      cursor_scale_to_cs: boolOr(r.cursor_scale_to_cs, dr.cursor_scale_to_cs),
      skin_cursor: boolOr(r.skin_cursor, dr.skin_cursor),
      slider_snaking_in: boolOr(r.slider_snaking_in, dr.slider_snaking_in),
      slider_snaking_out: boolOr(r.slider_snaking_out, dr.slider_snaking_out),
      approach_circles: boolOr(r.approach_circles, dr.approach_circles),
      combo_numbers: boolOr(r.combo_numbers, dr.combo_numbers),
      follow_points: boolOr(r.follow_points, dr.follow_points),
      hit_lighting: boolOr(r.hit_lighting, dr.hit_lighting),
      beatmap_colors: boolOr(r.beatmap_colors, dr.beatmap_colors),
      combo_colors: normalizeComboColors(r.combo_colors),
      objects_rainbow: boolOr(r.objects_rainbow, dr.objects_rainbow),
      objects_flash_to_beat: boolOr(r.objects_flash_to_beat, dr.objects_flash_to_beat),
      hit_judgments: boolOr(r.hit_judgments, dr.hit_judgments),
      hide_300s: boolOr(r.hide_300s, dr.hide_300s),
      show_slider_breaks: boolOr(r.show_slider_breaks, dr.show_slider_breaks),
      hud,
      hud_scale: clamp(r.hud_scale, 0.5, 2.0, dr.hud_scale),
      playfield_scale: clamp(r.playfield_scale, 0.5, 1.2, dr.playfield_scale),
      playfield_borders: boolOr(r.playfield_borders, dr.playfield_borders),
      motion_blur: oneOf(MOTION_BLUR_OPTIONS, r.motion_blur, dr.motion_blur),
      results_screen_s: oneOf(RESULTS_SCREEN_OPTIONS, r.results_screen_s, dr.results_screen_s),
    },
    codec: CODEC_OPTIONS.includes(raw.codec) ? raw.codec : def.codec,
    quality: QUALITY_OPTIONS.includes(raw.quality) ? raw.quality : def.quality,
    hardware_encoding: boolOr(raw.hardware_encoding, def.hardware_encoding),
    music_volume: clamp(raw.music_volume, 0, 1, def.music_volume),
    hitsound_volume: clamp(raw.hitsound_volume, 0, 1, def.hitsound_volume),
    skip_intro: boolOr(raw.skip_intro, def.skip_intro),
    audio: normalizeAudio(raw.audio),
  };
}

/** Values a style preset controls (everything in `render` except size and fps). */
const STYLE_BOOL_KEYS = [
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

const STYLE_NUM_KEYS = [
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

export function applyPreset(currentOptions, presetId) {
  const preset = STYLE_PRESETS.find((p) => p.id === presetId);
  const cur = normalizeOptions(currentOptions);
  if (!preset) return cur;

  const base = defaultOptions();
  return normalizeOptions({
    ...cur,
    render: {
      ...base.render,
      width: cur.render.width,
      height: cur.render.height,
      fps: cur.render.fps,
      ...preset.render,
      hud: preset.render.hud ? { ...defaultHud(), ...preset.render.hud } : defaultHud(),
      combo_colors: [],
    },
  });
}

function near(a, b) {
  return Math.abs(Number(a) - Number(b)) < 0.001;
}

function sameStyle(a, b) {
  if (a.render.combo_colors.length !== b.render.combo_colors.length) return false;
  for (let i = 0; i < a.render.combo_colors.length; i += 1) {
    const x = a.render.combo_colors[i];
    const y = b.render.combo_colors[i];
    if (x[0] !== y[0] || x[1] !== y[1] || x[2] !== y[2]) return false;
  }
  if (STYLE_BOOL_KEYS.some((k) => a.render[k] !== b.render[k])) return false;
  if (STYLE_NUM_KEYS.some((k) => !near(a.render[k], b.render[k]))) return false;
  return HUD_KEYS.every((k) => a.render.hud[k] === b.render.hud[k]);
}

/** The style preset the options match, or null for a custom mix. */
export function detectActivePreset(options) {
  const cur = normalizeOptions(options);
  for (const preset of STYLE_PRESETS) {
    if (sameStyle(cur, applyPreset(cur, preset.id))) return preset.id;
  }
  return null;
}

export function rgbToHex([r, g, b]) {
  const toHex = (n) => Math.min(255, Math.max(0, Math.round(n))).toString(16).padStart(2, '0');
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

export function hexToRgb(hex) {
  const clean = String(hex || '').replace(/^#/, '');
  if (!/^[0-9a-f]{6}$/i.test(clean)) return [255, 102, 170];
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
 * Every field that differs from `defaultOptions()`, as short localized tokens.
 * Returns `{ total, counts, items, presetId }`:
 * - `counts`: per settings group (quality, volume, objects, cursor, hud, audio, video)
 * - `items`: `{ group, label, style }`, `style` when a style preset sets it
 * - `presetId`: the style preset the options match, or null
 */
export function summarizeChanges(options, t) {
  const cur = normalizeOptions(options);
  const def = defaultOptions();
  const r = cur.render;
  const dr = def.render;
  const a = cur.audio;
  const da = def.audio;
  const pct = (v) => Math.round(v * 100);
  const x2 = (v) => formatDecimal(v, 2);

  const counts = { quality: 0, volume: 0, objects: 0, cursor: 0, hud: 0, audio: 0, video: 0 };
  const items = [];
  const push = (group, label, style = false) => {
    counts[group] += 1;
    items.push({ group, label, style });
  };
  const flag = (group, changed, key, style = true) => {
    if (changed) push(group, t(key), style);
  };

  // Quality and volume (on the first screen)
  if (r.width !== dr.width || r.height !== dr.height) push('quality', resolutionLabelFor(r.width, r.height));
  if (r.fps !== dr.fps) push('quality', t('options.fpsUnit', { fps: r.fps }));
  if (!near(cur.music_volume, def.music_volume)) push('volume', t('summary.musicVol', { pct: pct(cur.music_volume) }));
  if (!near(cur.hitsound_volume, def.hitsound_volume)) push('volume', t('summary.hitsoundVol', { pct: pct(cur.hitsound_volume) }));

  // Background & objects
  if (!near(r.background_dim, dr.background_dim)) push('objects', t('summary.bgDim', { pct: pct(r.background_dim) }), true);
  flag('objects', r.undim_in_breaks !== dr.undim_in_breaks, 'summary.noUndim');
  if (!near(r.break_dim, dr.break_dim)) push('objects', t('summary.breakDim', { pct: pct(r.break_dim) }), true);
  if (!near(r.background_blur, dr.background_blur)) push('objects', t('summary.bgBlur', { pct: pct(r.background_blur) }), true);
  flag('objects', r.background_parallax !== dr.background_parallax, 'summary.parallax');
  flag('objects', r.kiai_flash !== dr.kiai_flash, 'summary.kiaiFlash');
  flag('objects', r.approach_circles !== dr.approach_circles, 'summary.noApproach');
  flag('objects', r.combo_numbers !== dr.combo_numbers, 'summary.noComboNums');
  flag('objects', r.slider_snaking_in !== dr.slider_snaking_in, 'summary.noSnakingIn');
  flag('objects', r.slider_snaking_out !== dr.slider_snaking_out, 'summary.snakingOut');
  flag('objects', r.follow_points !== dr.follow_points, 'summary.noFollow');
  flag('objects', r.hit_lighting !== dr.hit_lighting, 'summary.hitLighting');
  flag('objects', r.beatmap_colors !== dr.beatmap_colors, 'summary.skinColors');
  if (r.combo_colors.length > 0) push('objects', t('summary.customColors', { n: r.combo_colors.length }), true);
  flag('objects', r.objects_rainbow !== dr.objects_rainbow, 'summary.objectsRainbow');
  flag('objects', r.objects_flash_to_beat !== dr.objects_flash_to_beat, 'summary.flashBeat');
  flag('objects', r.hit_judgments !== dr.hit_judgments, 'summary.noJudgments');
  flag('objects', r.hide_300s !== dr.hide_300s, 'summary.hide300s');
  flag('objects', r.show_slider_breaks !== dr.show_slider_breaks, 'summary.sliderBreaks');
  if (!near(r.playfield_scale, dr.playfield_scale)) push('objects', t('summary.playfieldScale', { val: x2(r.playfield_scale) }), true);
  flag('objects', r.playfield_borders !== dr.playfield_borders, 'summary.playfieldBorders');

  // Cursor
  flag('cursor', r.skin_cursor !== dr.skin_cursor, 'summary.builtinCursor');
  if (!near(r.cursor_size, dr.cursor_size)) push('cursor', t('summary.cursorSize', { val: x2(r.cursor_size) }), true);
  flag('cursor', r.cursor_trail !== dr.cursor_trail, 'summary.noCursorTrail');
  if (!near(r.cursor_trail_length, dr.cursor_trail_length)) push('cursor', t('summary.trailLen', { val: x2(r.cursor_trail_length) }), true);
  flag('cursor', r.cursor_trail_glow !== dr.cursor_trail_glow, 'summary.trailGlow');
  flag('cursor', r.cursor_rainbow !== dr.cursor_rainbow, 'summary.cursorRainbow');
  flag('cursor', r.cursor_ripples !== dr.cursor_ripples, 'summary.cursorRipples');
  flag('cursor', r.cursor_scale_to_cs !== dr.cursor_scale_to_cs, 'summary.cursorCs');

  // HUD
  const hudOn = HUD_KEYS.filter((k) => r.hud[k]).length;
  if (HUD_KEYS.some((k) => r.hud[k] !== dr.hud[k])) {
    if (hudOn === 0) push('hud', t('summary.hudHidden'), true);
    else if (hudOn === HUD_KEYS.length) push('hud', t('summary.hudAll'), true);
    else push('hud', t('summary.hudCustom', { on: hudOn, total: HUD_KEYS.length }), true);
  }
  if (!near(r.hud_scale, dr.hud_scale)) push('hud', t('summary.hudScale', { val: x2(r.hud_scale) }), true);

  // Audio
  if (!near(a.master_volume, da.master_volume)) push('audio', t('summary.masterVol', { pct: pct(a.master_volume) }));
  if (a.audio_offset_ms !== da.audio_offset_ms) {
    const ms = a.audio_offset_ms > 0 ? `+${a.audio_offset_ms}` : String(a.audio_offset_ms);
    push('audio', t('summary.audioOffset', { ms }));
  }
  flag('audio', a.use_beatmap_hitsounds !== da.use_beatmap_hitsounds, 'summary.skinHitsounds', false);
  flag('audio', a.combo_break_sound !== da.combo_break_sound, 'summary.noComboBreak', false);
  flag('audio', a.slider_slide_sounds !== da.slider_slide_sounds, 'summary.sliderSlide', false);
  flag('audio', a.spinner_sounds !== da.spinner_sounds, 'summary.noSpinner', false);
  flag('audio', a.nightcore_beats !== da.nightcore_beats, 'summary.noNightcore', false);
  flag('audio', a.keep_pitch_on_rate_change !== da.keep_pitch_on_rate_change, 'summary.pitchShift', false);

  // Video & encoding
  flag('video', cur.skip_intro !== def.skip_intro, 'summary.keepIntro', false);
  if (r.results_screen_s !== dr.results_screen_s) push('video', t('summary.resultsScreen', { s: r.results_screen_s }), true);
  if (r.motion_blur !== dr.motion_blur) push('video', t('summary.motionBlur', { n: r.motion_blur }), true);
  if (cur.codec !== def.codec) push('video', t(`options.codec.${cur.codec}`));
  if (cur.quality !== def.quality) push('video', t(`summary.quality.${cur.quality}`));
  flag('video', cur.hardware_encoding !== def.hardware_encoding, 'summary.swEncode', false);

  return {
    total: items.length,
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
