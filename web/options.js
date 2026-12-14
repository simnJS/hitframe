/**
 * RenderOptions schema, presets, defaults, and localStorage persistence.
 * Matches `docs/api.md` and `osu_pipeline::RenderOptions`.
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

export const HUD_KEYS = [
  'score',
  'combo',
  'accuracy',
  'hp_bar',
  'progress',
  'key_overlay',
  'hit_error_meter',
  'pp_counter',
  'judgment_counter',
  'mods',
  'play_info',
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
      cursor_size: 1.0,
      cursor_trail: true,
      beatmap_colors: true,
      hit_judgments: true,
      hide_300s: false,
      follow_points: true,
      hud: defaultHud(),
    },
    codec: 'h264',
    quality: 'standard',
    hardware_encoding: true,
    music_volume: 0.6,
    hitsound_volume: 0.6,
    skip_intro: true,
  };
}

function clamp(v, min, max, fallback) {
  const n = Number(v);
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, n));
}

function boolOr(v, fallback) {
  return typeof v === 'boolean' ? v : fallback;
}

export function normalizeOptions(raw) {
  const def = defaultOptions();
  if (!raw || typeof raw !== 'object') return def;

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
      cursor_size: clamp(r.cursor_size, 0.5, 2.0, def.render.cursor_size),
      cursor_trail: boolOr(r.cursor_trail, def.render.cursor_trail),
      beatmap_colors: boolOr(r.beatmap_colors, def.render.beatmap_colors),
      hit_judgments: boolOr(r.hit_judgments, def.render.hit_judgments),
      hide_300s: boolOr(r.hide_300s, def.render.hide_300s),
      follow_points: boolOr(r.follow_points, def.render.follow_points),
      hud,
    },
    codec: CODEC_OPTIONS.includes(raw.codec) ? raw.codec : def.codec,
    quality: QUALITY_OPTIONS.includes(raw.quality) ? raw.quality : def.quality,
    hardware_encoding: boolOr(raw.hardware_encoding, def.hardware_encoding),
    music_volume: clamp(raw.music_volume, 0, 1, def.music_volume),
    hitsound_volume: clamp(raw.hitsound_volume, 0, 1, def.hitsound_volume),
    skip_intro: boolOr(raw.skip_intro, def.skip_intro),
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

export function resolutionIdFor(width, height) {
  const found = RESOLUTION_PRESETS.find((p) => p.width === width && p.height === height);
  return found ? found.id : '1080p';
}
