#!/usr/bin/env node
/**
 * Self-contained dev mock server implementing `docs/api.md` for local testing
 * of `web/` without the Rust backend. Not referenced by any front-end page.
 *
 * Usage:
 *   PORT=21140 node web/dev/mock-server.mjs
 *
 * Deterministic error triggers in filename or replay_url:
 *   - "invalid"     -> 400 invalid_replay
 *   - "mania"       -> 400 not_osu_standard
 *   - "no-api"      -> 503 osu_api_not_configured
 *   - "missing-map" -> 404 beatmap_not_found (until a `beatmap` .osz file is attached)
 *   - "fail-render" -> 202, then fails mid-render
 */

import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WEB_DIR = path.resolve(__dirname, '..');
const PORT = Number(process.env.PORT || process.env.HANGAR_PORT_BASE || 8080);
const STEP_MS = Number(process.env.MOCK_STEP_MS || 450);

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.mp4': 'video/mp4',
  '.json': 'application/json; charset=utf-8',
};

/* ───────────────────── Sample media generation ───────────────────── */

const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'osu-replay-mock-'));
process.on('exit', () => {
  try {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  } catch {
    // ignore
  }
});

let sampleMp4 = Buffer.alloc(0);
const thumbCache = new Map();
const skinPreviewCache = new Map();

function generateSampleMedia() {
  const mp4Path = path.join(tmpDir, 'sample.mp4');
  try {
    // Create a clean 3-second dark pink/violet animated MP4 with subtle sine tone audio
    execFileSync(
      'ffmpeg',
      [
        '-y',
        '-f', 'lavfi',
        '-i', 'testsrc2=size=960x540:rate=30:duration=3',
        '-f', 'lavfi',
        '-i', 'sine=frequency=440:duration=3',
        '-vf', 'hue=h=310:s=0.9,eq=brightness=-0.12:contrast=1.15',
        '-c:v', 'libx264',
        '-pix_fmt', 'yuv420p',
        '-preset', 'ultrafast',
        '-c:a', 'aac',
        '-b:a', '96k',
        '-movflags', '+faststart',
        mp4Path,
      ],
      { stdio: 'ignore', timeout: 15000 },
    );
    sampleMp4 = fs.readFileSync(mp4Path);
  } catch {
    sampleMp4 = Buffer.from('');
  }
}

function getThumbnailBuffer(id, hue = 320) {
  if (thumbCache.has(id)) return thumbCache.get(id);
  const jpgPath = path.join(tmpDir, `thumb-${id}.jpg`);
  try {
    execFileSync(
      'ffmpeg',
      [
        '-y',
        '-f', 'lavfi',
        '-i', `color=c=#14111e:s=640x360:d=1`,
        '-vf',
        [
          `geq=r='clip(22+70*exp(-((X-200)*(X-200)+(Y-160)*(Y-160))/14000)+45*exp(-((X-440)*(X-440)+(Y-210)*(Y-210))/18000),0,255)':g='clip(16+22*exp(-((X-200)*(X-200)+(Y-160)*(Y-160))/14000)+30*exp(-((X-440)*(X-440)+(Y-210)*(Y-210))/18000),0,255)':b='clip(34+52*exp(-((X-200)*(X-200)+(Y-160)*(Y-160))/14000)+95*exp(-((X-440)*(X-440)+(Y-210)*(Y-210))/18000),0,255)'`,
          `hue=h=${hue}`,
          `drawbox=x=152:y=112:w=96:h=96:color=#ff569c@0.85:t=5`,
          `drawbox=x=392:y=162:w=96:h=96:color=#56c2ff@0.85:t=5`,
        ].join(','),
        '-frames:v', '1',
        '-q:v', '4',
        jpgPath,
      ],
      { stdio: 'ignore', timeout: 8000 },
    );
    const buf = fs.readFileSync(jpgPath);
    thumbCache.set(id, buf);
    return buf;
  } catch {
    return Buffer.alloc(0);
  }
}

function getSkinPreviewBuffer(skin) {
  if (skinPreviewCache.has(skin.id)) return skinPreviewCache.get(skin.id);
  const jpgPath = path.join(tmpDir, `skin-preview-${skin.id}.jpg`);
  const palette = skin._preview || { bg: '#11101b', c1: '#ff569c', c2: '#56c2ff', cursor: '#ffffff', hue: 0 };
  try {
    // 640x360 stylized osu! playfield mock preview with hit circles, slider bar, and cursor glow
    execFileSync(
      'ffmpeg',
      [
        '-y',
        '-f', 'lavfi',
        '-i', `color=c=${palette.bg}:s=640x360:d=1`,
        '-vf',
        [
          `geq=r='clip(18+55*exp(-((X-210)*(X-210)+(Y-155)*(Y-155))/9000)+40*exp(-((X-415)*(X-415)+(Y-205)*(Y-205))/11000)+65*exp(-((X-315)*(X-315)+(Y-120)*(Y-120))/2400),0,255)':g='clip(16+28*exp(-((X-210)*(X-210)+(Y-155)*(Y-155))/9000)+42*exp(-((X-415)*(X-415)+(Y-205)*(Y-205))/11000)+65*exp(-((X-315)*(X-315)+(Y-120)*(Y-120))/2400),0,255)':b='clip(30+48*exp(-((X-210)*(X-210)+(Y-155)*(Y-155))/9000)+78*exp(-((X-415)*(X-415)+(Y-205)*(Y-205))/11000)+75*exp(-((X-315)*(X-315)+(Y-120)*(Y-120))/2400),0,255)'`,
          `hue=h=${palette.hue}:s=1.15`,
          // Approach / hit circle frames + slider body mock + HUD bar mock
          `drawbox=x=18:y=16:w=180:h=8:color=#ffffff@0.22:t=fill`,
          `drawbox=x=18:y=16:w=126:h=8:color=${palette.c1}@0.85:t=fill`,
          `drawbox=x=520:y=16:w=102:h=16:color=#ffffff@0.14:t=fill`,
          `drawbox=x=166:y=111:w=88:h=88:color=${palette.c1}@0.92:t=5`,
          `drawbox=x=154:y=99:w=112:h=112:color=${palette.c1}@0.38:t=2`,
          `drawbox=x=371:y=161:w=88:h=88:color=${palette.c2}@0.92:t=5`,
          `drawbox=x=254:y=168:w=118:h=24:color=${palette.c2}@0.35:t=fill`,
          `drawbox=x=305:y=110:w=20:h=20:color=${palette.cursor}@0.95:t=fill`,
          `drawbox=x=240:y=338:w=160:h=5:color=#56c2ff@0.6:t=fill`,
          `drawbox=x=318:y=332:w=4:h=16:color=#ffffff@0.9:t=fill`,
        ].join(','),
        '-frames:v', '1',
        '-q:v', '4',
        jpgPath,
      ],
      { stdio: 'ignore', timeout: 8000 },
    );
    const buf = fs.readFileSync(jpgPath);
    skinPreviewCache.set(skin.id, buf);
    return buf;
  } catch {
    return Buffer.alloc(0);
  }
}

generateSampleMedia();

/* ───────────────────── Mock state & seed data ───────────────────── */

const skins = [
  {
    id: 'default',
    name: 'Default',
    author: 'osu-replay',
    source: 'builtin',
    preview_url: '/media/skins/default/preview.jpg',
    popularity: null,
    tags: ['clean'],
    _preview: { bg: '#12111d', c1: '#ff569c', c2: '#56c2ff', cursor: '#ff9bc5', hue: 0 },
  },
  {
    id: 'whitecat-2-1',
    name: 'WhiteCat 2.1',
    author: 'cyperdark',
    source: 'catalog',
    preview_url: '/media/skins/whitecat-2-1/preview.jpg',
    popularity: 98962,
    tags: ['popular', 'clean', 'dark'],
    _preview: { bg: '#0c0d14', c1: '#ffffff', c2: '#56c2ff', cursor: '#ffde59', hue: 205 },
  },
  {
    id: 'rafis-hddt',
    name: 'Rafis 2018 HDDT',
    author: 'Rafis',
    source: 'catalog',
    preview_url: '/media/skins/rafis-hddt/preview.jpg',
    popularity: 84210,
    tags: ['popular', 'clean', 'dt'],
    _preview: { bg: '#111019', c1: '#ff6e9c', c2: '#ffe169', cursor: '#ffe169', hue: 340 },
  },
  {
    id: 'aristia-edit',
    name: 'Aristia (Edit)',
    author: 'Aristia',
    source: 'catalog',
    preview_url: '/media/skins/aristia-edit/preview.jpg',
    popularity: 76450,
    tags: ['popular', 'clean', 'minimal'],
    _preview: { bg: '#10121a', c1: '#70e1f5', c2: '#ffd194', cursor: '#ffffff', hue: 175 },
  },
  {
    id: 'mrekk-2023',
    name: 'mrekk 3.0',
    author: 'mrekk',
    source: 'catalog',
    preview_url: '/media/skins/mrekk-2023/preview.jpg',
    popularity: 71800,
    tags: ['popular', 'dt', 'dark'],
    _preview: { bg: '#0d0b16', c1: '#b87cff', c2: '#5ce1e6', cursor: '#ff66aa', hue: 265 },
  },
  {
    id: 'yugen',
    name: 'YUGEN',
    author: 'Garin',
    source: 'catalog',
    preview_url: '/media/skins/yugen/preview.jpg',
    popularity: 68120,
    tags: ['popular', 'clean', 'minimal'],
    _preview: { bg: '#11141c', c1: '#f4f4f9', c2: '#89d4ff', cursor: '#ffffff', hue: 190 },
  },
  {
    id: 'flyingtuna-selyu',
    name: 'FlyingTuna Selyu',
    author: 'FlyingTuna',
    source: 'catalog',
    preview_url: '/media/skins/flyingtuna-selyu/preview.jpg',
    popularity: 62340,
    tags: ['popular', 'anime', 'dt'],
    _preview: { bg: '#170f1d', c1: '#ff5f9e', c2: '#ff9a76', cursor: '#ff569c', hue: 325 },
  },
  {
    id: 'cookiezi-2017',
    name: 'Cookiezi 2017 (Seoul v9)',
    author: 'shigetora',
    source: 'catalog',
    preview_url: '/media/skins/cookiezi-2017/preview.jpg',
    popularity: 59800,
    tags: ['popular', 'anime'],
    _preview: { bg: '#131221', c1: '#7bdff2', c2: '#f2b5d4', cursor: '#7bdff2', hue: 150 },
  },
  {
    id: 'btmc-freedom-dive',
    name: 'BTMC Freedom Dive',
    author: 'BTMC',
    source: 'catalog',
    preview_url: '/media/skins/btmc-freedom-dive/preview.jpg',
    popularity: 51400,
    tags: ['dark', 'anime'],
    _preview: { bg: '#0c111d', c1: '#4fc3f7', c2: '#ff5252', cursor: '#4fc3f7', hue: 215 },
  },
  {
    id: 'vaxei-2019',
    name: 'Vaxei 2019',
    author: 'Vaxei',
    source: 'catalog',
    preview_url: '/media/skins/vaxei-2019/preview.jpg',
    popularity: 47200,
    tags: ['clean', 'minimal'],
    _preview: { bg: '#111116', c1: '#ffca3a', c2: '#8ac926', cursor: '#ffca3a', hue: 55 },
  },
  {
    id: 'mathi-1-0',
    name: 'Mathi 1.0',
    author: 'Mathi',
    source: 'catalog',
    preview_url: '/media/skins/mathi-1-0/preview.jpg',
    popularity: 41950,
    tags: ['dt', 'anime'],
    _preview: { bg: '#160e19', c1: '#ff75c3', c2: '#ffa647', cursor: '#ff75c3', hue: 300 },
  },
  {
    id: 'boop-dark',
    name: 'Boop Dark Minimal',
    author: 'Kablaze',
    source: 'catalog',
    preview_url: '/media/skins/boop-dark/preview.jpg',
    popularity: 36800,
    tags: ['dark', 'clean', 'minimal'],
    _preview: { bg: '#09090f', c1: '#64dfdf', c2: '#7400b8', cursor: '#64dfdf', hue: 165 },
  },
  {
    id: 'azerite-2018',
    name: 'Azerite 2018 (No Preview Demo)',
    author: 'Azerite',
    source: 'catalog',
    preview_url: null,
    popularity: 29400,
    tags: ['dt', 'dark'],
  },
];

function publicSkin(skin) {
  return {
    id: skin.id,
    name: skin.name,
    author: skin.author,
    source: skin.source,
    preview_url: skin.preview_url,
    popularity: skin.popularity,
    tags: skin.tags,
  };
}

function orderedSkins() {
  const builtins = skins.filter((s) => s.source === 'builtin');
  const catalog = skins
    .filter((s) => s.source === 'catalog')
    .sort((a, b) => (b.popularity || 0) - (a.popularity || 0));
  const uploads = skins.filter((s) => s.source === 'upload').reverse();
  return [...builtins, ...catalog, ...uploads].map(publicSkin);
}

const nowUnix = Math.floor(Date.now() / 1000);

const renders = new Map();
const sseClients = new Map(); // id -> Set<ServerResponse>

function makeSeedRender({
  id,
  ago,
  artist,
  title,
  version,
  creator,
  beatmap_id,
  beatmapset_id,
  stars,
  player,
  mods,
  grade,
  pp,
  n300,
  n100,
  n50,
  nmiss,
  max_combo,
  score,
  width = 1920,
  height = 1080,
  fps = 60,
  duration = 128.4,
  skin = skins[0],
  encoder = 'h264_nvenc',
  hue = 0,
}) {
  const total = Math.max(1, n300 + n100 + n50 + nmiss);
  const accuracy = (n300 * 300 + n100 * 100 + n50 * 50) / (total * 300);
  const created_at = nowUnix - ago;
  const elapsed_s = Number((duration / 12 + 3.1).toFixed(1));

  getThumbnailBuffer(id, hue);

  return {
    id,
    status: 'done',
    stage: 'done',
    progress: 1.0,
    queue_position: 0,
    render_fps: null,
    eta_s: null,
    error: null,
    created_at,
    finished_at: created_at + Math.round(elapsed_s),
    elapsed_s,
    replay: {
      player_name: player,
      mods,
      n300,
      n100,
      n50,
      nmiss,
      max_combo,
      score,
      accuracy: Number(accuracy.toFixed(4)),
      played_at: created_at - 1800,
      beatmap_md5: crypto.createHash('md5').update(id).digest('hex'),
    },
    beatmap: {
      title,
      artist,
      version,
      creator,
      beatmap_id,
      beatmapset_id,
      stars,
    },
    result: {
      pp,
      grade,
      stats: {
        score,
        combo: max_combo,
        max_combo,
        accuracy: Number(accuracy.toFixed(4)),
        n300,
        n100,
        n50,
        nmiss,
        slider_ticks_hit: 0,
        slider_ends_hit: 0,
        hp: 1.0,
      },
      video_duration_s: duration,
      width,
      height,
      fps,
      size_bytes: Math.round((width * height * fps * duration) / 2800),
      encoder,
    },
    video_url: `/media/${id}.mp4`,
    thumbnail_url: `/media/${id}.jpg`,
    replay_url: `/media/${id}.osr`,
    beatmap_url: `https://osu.ppy.sh/beatmapsets/${beatmapset_id}#osu/${beatmap_id}`,
    share_url: `/v/${id}`,
    skin: { id: skin.id, name: skin.name },
  };
}

const seedList = [
  makeSeedRender({
    id: 'aB3dE9xQ',
    ago: 180,
    artist: 'XXXTENTACION',
    title: 'SAD!',
    version: 'Depression',
    creator: 'Chromoxx',
    beatmap_id: 1593361,
    beatmapset_id: 757410,
    stars: 4.15,
    player: 'simnJS',
    mods: ['HD', 'DT'],
    grade: 'C',
    pp: 41.2,
    n300: 143,
    n100: 39,
    n50: 9,
    nmiss: 43,
    max_combo: 30,
    score: 162513,
    width: 1920,
    height: 1080,
    fps: 60,
    duration: 103.4,
    hue: 0,
  }),
  makeSeedRender({
    id: 'k9LmN2pR',
    ago: 920,
    artist: 'xi',
    title: 'FREEDOM DiVE',
    version: 'FOUR DIMENSIONS',
    creator: 'Nakagawa-Kanon',
    beatmap_id: 129891,
    beatmapset_id: 39804,
    stars: 8.07,
    player: 'Cookiezi',
    mods: ['HD', 'HR'],
    grade: 'SH',
    pp: 894.5,
    n300: 1978,
    n100: 5,
    n50: 0,
    nmiss: 0,
    max_combo: 2385,
    score: 132408001,
    width: 3840,
    height: 2160,
    fps: 240,
    duration: 263.2,
    skin: skins[1],
    hue: 45,
  }),
  makeSeedRender({
    id: 'm4QzT7vW',
    ago: 2600,
    artist: 'Yooh',
    title: 'MariannE',
    version: 'Collab',
    creator: 'Riana',
    beatmap_id: 2145976,
    beatmapset_id: 1025614,
    stars: 9.21,
    player: 'mrekk',
    mods: ['HD', 'DT'],
    grade: 'S',
    pp: 1266.0,
    n300: 1084,
    n100: 17,
    n50: 1,
    nmiss: 0,
    max_combo: 1581,
    score: 88214102,
    width: 2560,
    height: 1440,
    fps: 144,
    duration: 168.0,
    skin: skins[2],
    hue: 110,
  }),
  makeSeedRender({
    id: 'x7YpC3nK',
    ago: 5400,
    artist: 'Kano',
    title: 'Stella-rium',
    version: 'Celestial',
    creator: 'Kowari',
    beatmap_id: 1775210,
    beatmapset_id: 848345,
    stars: 7.42,
    player: 'Vaxei',
    mods: ['DT'],
    grade: 'SS',
    pp: 721.8,
    n300: 912,
    n100: 0,
    n50: 0,
    nmiss: 0,
    max_combo: 1392,
    score: 64102944,
    width: 1920,
    height: 1080,
    fps: 120,
    duration: 184.5,
    skin: skins[3],
    hue: 185,
  }),
  makeSeedRender({
    id: 'q2WdF8sH',
    ago: 11200,
    artist: 'Camellia',
    title: 'Exit This Earth\'s Atomosphere',
    version: 'Evolution',
    creator: 'ProfessionalBox',
    beatmap_id: 1219126,
    beatmapset_id: 574471,
    stars: 6.94,
    player: 'rrtyui',
    mods: [],
    grade: 'A',
    pp: 412.6,
    n300: 1442,
    n100: 54,
    n50: 4,
    nmiss: 3,
    max_combo: 1420,
    score: 52910422,
    width: 1920,
    height: 1080,
    fps: 60,
    duration: 312.0,
    hue: 240,
  }),
  makeSeedRender({
    id: 'z6BnV1jM',
    ago: 22000,
    artist: 'LiSA',
    title: 'Crossing Field',
    version: 'Extra',
    creator: 'Sotarks',
    beatmap_id: 1928374,
    beatmapset_id: 921044,
    stars: 6.18,
    player: 'Akolibed',
    mods: ['HD', 'NC'],
    grade: 'SSH',
    pp: 548.3,
    n300: 512,
    n100: 0,
    n50: 0,
    nmiss: 0,
    max_combo: 745,
    score: 24188210,
    width: 1920,
    height: 1080,
    fps: 120,
    duration: 94.2,
    hue: 290,
  }),
  makeSeedRender({
    id: 'p8RtK5dL',
    ago: 41000,
    artist: 'UNDEAD CORPORATION',
    title: 'Everything will freeze',
    version: 'Time Freeze',
    creator: 'Ekoro',
    beatmap_id: 555797,
    beatmapset_id: 158023,
    stars: 8.04,
    player: 'BTMCRocks',
    mods: ['HR'],
    grade: 'B',
    pp: 512.0,
    n300: 1320,
    n100: 112,
    n50: 14,
    nmiss: 18,
    max_combo: 1094,
    score: 41289401,
    width: 1280,
    height: 720,
    fps: 60,
    duration: 214.0,
    hue: 15,
  }),
  makeSeedRender({
    id: 'w3HxG9cP',
    ago: 84000,
    artist: 'DragonForce',
    title: 'Through the Fire and Flames',
    version: 'Myth',
    creator: 'Lesjuh',
    beatmap_id: 1001682,
    beatmapset_id: 382400,
    stars: 7.12,
    player: 'WhiteCat',
    mods: ['EZ', 'DT'],
    grade: 'S',
    pp: 604.9,
    n300: 1810,
    n100: 29,
    n50: 1,
    nmiss: 0,
    max_combo: 2630,
    score: 118429004,
    width: 1920,
    height: 1080,
    fps: 60,
    duration: 292.6,
    hue: 150,
  }),
];

for (const item of seedList) {
  renders.set(item.id, item);
}

// Pre-seeded failed render for direct testing at `/v/demo-failed`
renders.set('demo-failed', {
  id: 'demo-failed',
  status: 'failed',
  stage: 'rendering',
  progress: 0.44,
  queue_position: 0,
  render_fps: null,
  eta_s: null,
  error: {
    error: 'internal',
    message: 'GPU encoder returned an unexpected error while encoding frame 2841 (mock failure)',
  },
  created_at: nowUnix - 600,
  finished_at: nowUnix - 590,
  elapsed_s: null,
  replay: {
    player_name: 'TestPlayer',
    mods: ['HD', 'DT'],
    n300: 210,
    n100: 12,
    n50: 1,
    nmiss: 2,
    max_combo: 320,
    score: 14820911,
    accuracy: 0.9556,
    played_at: nowUnix - 3600,
    beatmap_md5: '00000000000000000000000000000000',
  },
  beatmap: {
    title: 'Error Demonstration',
    artist: 'Mock Artist',
    version: 'Insane',
    creator: 'Mapper',
    beatmap_id: 123456,
    beatmapset_id: 654321,
    stars: 5.75,
  },
  result: null,
  video_url: null,
  thumbnail_url: null,
  replay_url: '/media/demo-failed.osr',
  beatmap_url: 'https://osu.ppy.sh/beatmapsets/654321#osu/123456',
  share_url: '/v/demo-failed',
  skin: { id: 'default', name: 'Default' },
});

/* ───────────────────── Live render simulation ───────────────────── */

function broadcastRender(id) {
  const data = renders.get(id);
  const clients = sseClients.get(id);
  if (!data || !clients || clients.size === 0) return;

  const payload = `event: status\ndata: ${JSON.stringify(data)}\n\n`;
  for (const res of [...clients]) {
    try {
      res.write(payload);
      if (data.status === 'done' || data.status === 'failed') {
        res.end();
        clients.delete(res);
      }
    } catch {
      clients.delete(res);
    }
  }
}

function startSimulatedRender({
  id,
  playerName = 'MockPlayer',
  skinId = 'default',
  options = {},
  shouldFail = false,
  stepMs = STEP_MS,
}) {
  const skinObj = skins.find((s) => s.id === skinId) || skins[0];
  const width = options?.render?.width || 1920;
  const height = options?.render?.height || 1080;
  const fps = options?.render?.fps || 60;
  const codec = options?.codec || 'h264';
  const created_at = Math.floor(Date.now() / 1000);

  getThumbnailBuffer(id, Math.floor(Math.random() * 360));

  const job = {
    id,
    status: 'queued',
    stage: 'preparing',
    progress: 0,
    queue_position: 2,
    render_fps: null,
    eta_s: null,
    error: null,
    created_at,
    finished_at: null,
    elapsed_s: null,
    replay: {
      player_name: playerName,
      mods: ['HD', 'DT'],
      n300: 412,
      n100: 14,
      n50: 1,
      nmiss: 0,
      max_combo: 618,
      score: 21490810,
      accuracy: 0.977,
      played_at: created_at - 900,
      beatmap_md5: crypto.createHash('md5').update(id).digest('hex'),
    },
    beatmap: null,
    result: null,
    video_url: null,
    thumbnail_url: null,
    replay_url: `/media/${id}.osr`,
    beatmap_url: 'https://osu.ppy.sh/beatmapsets/1025614#osu/2145976',
    share_url: `/v/${id}`,
    skin: { id: skinObj.id, name: skinObj.name },
  };

  renders.set(id, job);

  const steps = [
    () => {
      job.status = 'queued';
      job.queue_position = 1;
    },
    () => {
      job.status = 'queued';
      job.queue_position = 0;
    },
    () => {
      job.status = 'downloading';
      job.progress = 0.05;
    },
    () => {
      job.status = 'rendering';
      job.stage = 'preparing';
      job.progress = 0.12;
      job.beatmap = {
        title: 'Harumachi Clover (Swing Arrangement)',
        artist: 'Will Stetson',
        version: 'Oh no!',
        creator: 'Sotarks',
        beatmap_id: 2145976,
        beatmapset_id: 1025614,
        stars: 6.48,
      };
    },
    () => {
      job.stage = 'simulating';
      job.progress = 0.22;
      job.eta_s = 11.0;
    },
    () => {
      job.stage = 'audio';
      job.progress = 0.34;
      job.eta_s = 9.2;
    },
    () => {
      job.stage = 'rendering';
      job.progress = 0.52;
      job.render_fps = 742.3;
      job.eta_s = 6.4;
    },
    () => {
      if (shouldFail) {
        job.status = 'failed';
        job.render_fps = null;
        job.eta_s = null;
        job.finished_at = Math.floor(Date.now() / 1000);
        job.error = {
          error: 'internal',
          message: 'ffmpeg exited with code 1 while muxing audio track (simulated failure)',
        };
        return true;
      }
      job.stage = 'rendering';
      job.progress = 0.78;
      job.render_fps = 815.6;
      job.eta_s = 2.8;
      return false;
    },
    () => {
      job.stage = 'finalizing';
      job.progress = 0.94;
      job.render_fps = 610.0;
      job.eta_s = 0.8;
    },
    () => {
      job.status = 'done';
      job.stage = 'done';
      job.progress = 1.0;
      job.render_fps = null;
      job.eta_s = null;
      job.finished_at = Math.floor(Date.now() / 1000);
      job.elapsed_s = Number(((steps.length * stepMs) / 1000).toFixed(1));
      job.video_url = `/media/${id}.mp4`;
      job.thumbnail_url = `/media/${id}.jpg`;
      job.result = {
        pp: 438.6,
        grade: 'SH',
        stats: {
          score: job.replay.score,
          combo: job.replay.max_combo,
          max_combo: job.replay.max_combo,
          accuracy: job.replay.accuracy,
          n300: job.replay.n300,
          n100: job.replay.n100,
          n50: job.replay.n50,
          nmiss: job.replay.nmiss,
          slider_ticks_hit: 0,
          slider_ends_hit: 0,
          hp: 1.0,
        },
        video_duration_s: 3.0,
        width,
        height,
        fps,
        size_bytes: sampleMp4.length || 245000,
        encoder: `${codec}_nvenc`,
      };
    },
  ];

  let idx = 0;
  const runNext = () => {
    if (idx >= steps.length) return;
    const stopEarly = steps[idx]();
    idx += 1;
    broadcastRender(id);
    if (!stopEarly && idx < steps.length) {
      setTimeout(runNext, stepMs);
    }
  };

  setTimeout(runNext, stepMs);
  return job;
}

/* ───────────────────── Multipart form parser ───────────────────── */

async function readBody(req, maxBytes = 25 * 1024 * 1024) {
  const chunks = [];
  let total = 0;
  for await (const chunk of req) {
    total += chunk.length;
    if (total > maxBytes) {
      throw new Error('too_large');
    }
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

function parseMultipart(body, contentType) {
  const match = /boundary=(?:"([^"]+)"|([^;\s]+))/i.exec(contentType || '');
  if (!match) return { fields: {}, files: {} };
  const boundary = `--${match[1] || match[2]}`;
  const raw = body.toString('latin1');
  const parts = raw.split(boundary).slice(1, -1);

  const fields = {};
  const files = {};

  for (const part of parts) {
    const cleaned = part.startsWith('\r\n') ? part.slice(2) : part;
    const sepIdx = cleaned.indexOf('\r\n\r\n');
    if (sepIdx === -1) continue;
    const headerBlock = cleaned.slice(0, sepIdx);
    let content = cleaned.slice(sepIdx + 4);
    if (content.endsWith('\r\n')) content = content.slice(0, -2);

    const nameMatch = /name="([^"]+)"/i.exec(headerBlock);
    if (!nameMatch) continue;
    const name = nameMatch[1];
    const filenameMatch = /filename="([^"]*)"/i.exec(headerBlock);
    if (filenameMatch) {
      files[name] = {
        filename: filenameMatch[1],
        size: Buffer.byteLength(content, 'latin1'),
      };
    } else {
      fields[name] = Buffer.from(content, 'latin1').toString('utf8');
    }
  }

  return { fields, files };
}

/* ───────────────────── HTTP helpers ───────────────────── */

function sendJson(res, status, data) {
  const body = JSON.stringify(data);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

function sendError(res, status, code, message) {
  sendJson(res, status, { error: code, message });
}

function escapeAttr(str) {
  return String(str || '')
    .replaceAll('&', '&amp;')
    .replaceAll('"', '&quot;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;');
}

function buildOgMeta(render, origin) {
  if (!render || !render.beatmap) return '';
  const title = `${render.beatmap.artist} - ${render.beatmap.title} [${render.beatmap.version}] · ${render.replay?.player_name || ''}`;
  const desc = render.result
    ? `${render.result.grade} · ${render.result.pp}pp · ${(render.replay.accuracy * 100).toFixed(2)}%`
    : 'Rendered on osu-replay';
  return [
    `<meta property="og:title" content="${escapeAttr(title)}">`,
    `<meta property="og:description" content="${escapeAttr(desc)}">`,
    `<meta property="og:type" content="video.other">`,
    `<meta property="og:image" content="${escapeAttr(origin + (render.thumbnail_url || ''))}">`,
    `<meta property="og:video" content="${escapeAttr(origin + (render.video_url || ''))}">`,
    `<meta name="twitter:card" content="summary_large_image">`,
  ].join('\n  ');
}

function serveStaticFile(res, relPath) {
  const resolved = path.resolve(WEB_DIR, relPath);
  if (!resolved.startsWith(WEB_DIR + path.sep) && resolved !== WEB_DIR) {
    res.writeHead(403);
    res.end('Forbidden');
    return;
  }
  if (!fs.existsSync(resolved) || !fs.statSync(resolved).isFile()) {
    res.writeHead(404);
    res.end('Not Found');
    return;
  }
  const ext = path.extname(resolved).toLowerCase();
  const data = fs.readFileSync(resolved);
  res.writeHead(200, {
    'Content-Type': MIME[ext] || 'application/octet-stream',
    'Content-Length': data.length,
    'Cache-Control': 'no-cache',
  });
  res.end(data);
}

/* ───────────────────── Request router ───────────────────── */

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url || '/', `http://${req.headers.host || 'localhost'}`);
  const pathname = url.pathname;
  const method = req.method || 'GET';

  // Pages
  if (method === 'GET' && pathname === '/') {
    serveStaticFile(res, 'index.html');
    return;
  }

  if (method === 'GET' && pathname.startsWith('/v/')) {
    const id = decodeURIComponent(pathname.slice(3).replace(/\/$/, ''));
    if (id === 'demo-live') {
      const existing = renders.get('demo-live');
      if (!existing || existing.status === 'done' || existing.status === 'failed') {
        startSimulatedRender({ id: 'demo-live', playerName: 'LiveDemo', stepMs: STEP_MS });
      }
    }
    const render = renders.get(id);
    const htmlRaw = fs.readFileSync(path.join(WEB_DIR, 'video.html'), 'utf8');
    const html = htmlRaw.replace('<!--OG_META-->', buildOgMeta(render, url.origin));
    const status = render ? 200 : 404;
    res.writeHead(status, {
      'Content-Type': 'text/html; charset=utf-8',
      'Content-Length': Buffer.byteLength(html),
    });
    res.end(html);
    return;
  }

  if (method === 'GET' && pathname.startsWith('/static/')) {
    const rel = pathname.slice('/static/'.length);
    serveStaticFile(res, rel);
    return;
  }

  // Media endpoints
  if (method === 'GET' && pathname.startsWith('/media/')) {
    const file = pathname.slice('/media/'.length);

    const skinPreviewMatch = file.match(/^skins\/([^/]+)\/preview\.jpg$/);
    if (skinPreviewMatch) {
      const skinId = decodeURIComponent(skinPreviewMatch[1]);
      const skin = skins.find((s) => s.id === skinId);
      if (!skin || !skin.preview_url) {
        res.writeHead(404);
        res.end('Not Found');
        return;
      }
      const buf = getSkinPreviewBuffer(skin);
      res.writeHead(200, {
        'Content-Type': 'image/jpeg',
        'Content-Length': buf.length,
        'Cache-Control': 'public, max-age=300',
      });
      res.end(buf);
      return;
    }

    if (file.endsWith('.mp4')) {
      const total = sampleMp4.length;
      const range = req.headers.range;
      if (range && total > 0) {
        const m = /bytes=(\d+)-(\d*)/.exec(range);
        if (m) {
          const start = Math.min(Number(m[1]), total - 1);
          const end = m[2] ? Math.min(Number(m[2]), total - 1) : total - 1;
          const chunk = sampleMp4.subarray(start, end + 1);
          res.writeHead(206, {
            'Content-Type': 'video/mp4',
            'Content-Range': `bytes ${start}-${end}/${total}`,
            'Accept-Ranges': 'bytes',
            'Content-Length': chunk.length,
          });
          res.end(chunk);
          return;
        }
      }
      res.writeHead(200, {
        'Content-Type': 'video/mp4',
        'Accept-Ranges': 'bytes',
        'Content-Length': total,
      });
      res.end(sampleMp4);
      return;
    }

    if (file.endsWith('.jpg')) {
      const id = file.slice(0, -4);
      const buf = getThumbnailBuffer(id, 30);
      res.writeHead(200, {
        'Content-Type': 'image/jpeg',
        'Content-Length': buf.length,
        'Cache-Control': 'public, max-age=300',
      });
      res.end(buf);
      return;
    }

    if (file.endsWith('.osr')) {
      const id = file.slice(0, -4);
      const render = renders.get(id);
      const filename = render?.beatmap
        ? `${render.replay?.player_name || 'player'} - ${render.beatmap.artist} - ${render.beatmap.title} [${render.beatmap.version}].osr`
        : `${id}.osr`;
      const payload = Buffer.from(`MOCK_OSR_FILE_${id}`);
      res.writeHead(200, {
        'Content-Type': 'application/octet-stream',
        'Content-Disposition': `attachment; filename="${filename.replaceAll('"', '')}"`,
        'Content-Length': payload.length,
      });
      res.end(payload);
      return;
    }
  }

  // API: GET /api/stats
  if (method === 'GET' && pathname === '/api/stats') {
    const all = [...renders.values()];
    const done = all.filter((r) => r.status === 'done').length;
    const queued = all.filter((r) => r.status === 'queued').length;
    const running = all.filter((r) => r.status === 'downloading' || r.status === 'rendering').length;
    sendJson(res, 200, {
      renders_total: 120 + done,
      renders_queued: queued,
      renders_running: running,
    });
    return;
  }

  // API: GET /api/skins
  if (method === 'GET' && pathname === '/api/skins') {
    sendJson(res, 200, { skins: orderedSkins() });
    return;
  }

  // API: POST /api/skins
  if (method === 'POST' && pathname === '/api/skins') {
    try {
      const body = await readBody(req);
      const { files } = parseMultipart(body, req.headers['content-type']);
      const file = files.skin;
      if (!file) {
        sendError(res, 400, 'bad_request', 'Missing skin file field');
        return;
      }
      const cleanName = (file.filename || 'Custom Skin').replace(/\.(osk|zip)$/i, '');
      const id = 'skin-' + crypto.createHash('sha1').update(cleanName).digest('hex').slice(0, 8);
      let existing = skins.find((s) => s.id === id);
      if (!existing) {
        existing = {
          id,
          name: cleanName,
          author: 'Custom upload',
          source: 'upload',
          preview_url: null,
          popularity: null,
          tags: [],
        };
        skins.push(existing);
      }
      console.log(`[POST /api/skins] uploaded id=${existing.id} name="${existing.name}"`);
      sendJson(res, 201, publicSkin(existing));
    } catch (err) {
      if (err.message === 'too_large') {
        sendError(res, 413, 'too_large', 'Skin archive exceeds maximum size');
      } else {
        sendError(res, 500, 'internal', 'Failed to process skin upload');
      }
    }
    return;
  }

  // API: GET /api/renders
  if (method === 'GET' && pathname === '/api/renders') {
    const limit = Math.min(100, Math.max(1, Number(url.searchParams.get('limit') || 24)));
    const before = url.searchParams.get('before') ? Number(url.searchParams.get('before')) : null;
    let list = [...renders.values()]
      .filter((r) => r.status === 'done')
      .sort((a, b) => b.created_at - a.created_at);
    if (before != null && Number.isFinite(before)) {
      list = list.filter((r) => r.created_at < before);
    }
    sendJson(res, 200, { renders: list.slice(0, limit) });
    return;
  }

  // API: POST /api/renders
  if (method === 'POST' && pathname === '/api/renders') {
    try {
      const body = await readBody(req);
      const { fields, files } = parseMultipart(body, req.headers['content-type']);
      const replayFile = files.replay;
      const replayUrl = (fields.replay_url || '').trim();
      const beatmapFile = files.beatmap;
      const skinId = fields.skin_id || 'default';

      if (!replayFile && !replayUrl) {
        sendError(res, 400, 'bad_request', 'Provide either a replay file or a replay_url.');
        return;
      }

      let options = {};
      if (fields.options) {
        try {
          options = JSON.parse(fields.options);
        } catch {
          sendError(res, 400, 'bad_request', 'Invalid JSON in options field.');
          return;
        }
      }

      console.log(`[POST /api/renders] skin_id=${skinId} options=${JSON.stringify(options)}`);

      const marker = `${replayFile?.filename || ''} ${replayUrl}`.toLowerCase();
      if (marker.includes('invalid')) {
        sendError(res, 400, 'invalid_replay', 'Could not parse .osr replay: corrupted LZMA stream.');
        return;
      }
      if (marker.includes('mania') || marker.includes('taiko')) {
        sendError(res, 400, 'not_osu_standard', 'Only osu!standard replays are supported.');
        return;
      }
      if (marker.includes('no-api')) {
        sendError(res, 503, 'osu_api_not_configured', 'osu! API credentials are not configured; upload the .osr file instead.');
        return;
      }
      if (marker.includes('missing-map') && !beatmapFile) {
        sendError(
          res,
          404,
          'beatmap_not_found',
          'Beatmap (md5 9a8b7c6d5e4f) was not found on any mirror. Upload the .osz archive to continue.',
        );
        return;
      }

      const id = crypto.randomBytes(6).toString('base64url').slice(0, 8);
      const shouldFail = marker.includes('fail-render');
      const playerName = replayFile
        ? (replayFile.filename.replace(/\.osr$/i, '').slice(0, 24) || 'Player')
        : 'ScoreLinkPlayer';

      startSimulatedRender({
        id,
        playerName,
        skinId,
        options,
        shouldFail,
      });

      sendJson(res, 202, {
        id,
        share_url: `/v/${id}`,
        status_url: `/api/renders/${id}`,
      });
    } catch (err) {
      if (err.message === 'too_large') {
        sendError(res, 413, 'too_large', 'Upload exceeds maximum file size.');
      } else {
        sendError(res, 500, 'internal', 'Unexpected mock server error.');
      }
    }
    return;
  }

  // API: GET /api/renders/:id/events (SSE)
  const eventsMatch = pathname.match(/^\/api\/renders\/([^/]+)\/events$/);
  if (method === 'GET' && eventsMatch) {
    const id = decodeURIComponent(eventsMatch[1]);
    const render = renders.get(id);
    if (!render) {
      sendError(res, 404, 'not_found', 'Render not found');
      return;
    }

    res.writeHead(200, {
      'Content-Type': 'text/event-stream; charset=utf-8',
      'Cache-Control': 'no-cache',
      Connection: 'keep-alive',
    });
    res.write(`event: status\ndata: ${JSON.stringify(render)}\n\n`);

    if (render.status === 'done' || render.status === 'failed') {
      res.end();
      return;
    }

    if (!sseClients.has(id)) sseClients.set(id, new Set());
    sseClients.get(id).add(res);
    req.on('close', () => {
      sseClients.get(id)?.delete(res);
    });
    return;
  }

  // API: GET /api/renders/:id
  const renderMatch = pathname.match(/^\/api\/renders\/([^/]+)$/);
  if (method === 'GET' && renderMatch) {
    const id = decodeURIComponent(renderMatch[1]);
    const render = renders.get(id);
    if (!render) {
      sendError(res, 404, 'not_found', 'Render not found');
      return;
    }
    sendJson(res, 200, render);
    return;
  }

  res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
  res.end('Not Found');
});

server.listen(PORT, '127.0.0.1', () => {
  console.log(`osu-replay mock server listening on http://127.0.0.1:${PORT}`);
  console.log(`  Home:       http://127.0.0.1:${PORT}/`);
  console.log(`  Share:      http://127.0.0.1:${PORT}/v/aB3dE9xQ`);
  console.log(`  Live demo:  http://127.0.0.1:${PORT}/v/demo-live`);
  console.log(`  Failed:     http://127.0.0.1:${PORT}/v/demo-failed`);
  console.log(`  404 state:  http://127.0.0.1:${PORT}/v/unknown-id`);
});
