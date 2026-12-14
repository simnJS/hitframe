/**
 * Home page (`index.html`) controller:
 * - Replay upload (.osr drag & drop / picker) or link input
 * - Skin library picker + custom .osk upload
 * - Render options with localStorage persistence & collapsed advanced panel
 * - `beatmap_not_found` -> .osz upload and resubmit flow
 * - Live render progress card with the video playing while it renders
 *   (progressive playback) -> redirects to `/v/{id}` when done, unless watching
 * - Recent finished renders grid with pagination
 */

import {
  ApiError,
  MAX_BEATMAP_BYTES,
  MAX_REPLAY_BYTES,
  MAX_SKIN_BYTES,
  createRender,
  fetchRecentRenders,
  fetchSkins,
  fetchStats,
  uploadSkin,
} from '/static/api.js';
import { formatApiError, t } from '/static/i18n.js';
import {
  CODEC_OPTIONS,
  FPS_OPTIONS,
  HUD_KEYS,
  QUALITY_OPTIONS,
  RESOLUTION_PRESETS,
  defaultOptions,
  loadPreferences,
  resolutionIdFor,
  savePreferences,
} from '/static/options.js';
import {
  clearChildren,
  el,
  formatAccuracy,
  formatBeatmapHeading,
  formatBytes,
  formatDuration,
  formatPp,
  formatRelativeTime,
  formatResolutionShort,
  formatStars,
  normalizeGrade,
} from '/static/format.js';
import { mountProgressCard } from '/static/progress.js';

const RECENT_PAGE_SIZE = 24;

const state = {
  prefs: loadPreferences(),
  skins: [],
  replayFile: null,
  beatmapFile: null,
  submitting: false,
  uploadingSkin: false,
  needBeatmap: false,
  activeProgress: null,
  recentItems: [],
  recentExhausted: false,
  recentLoading: false,
};

function qs(selector) {
  return document.querySelector(selector);
}

function applyStaticStrings() {
  for (const node of document.querySelectorAll('[data-i18n]')) {
    node.textContent = t(node.dataset.i18n);
  }
  for (const node of document.querySelectorAll('[data-i18n-placeholder]')) {
    node.placeholder = t(node.dataset.i18nPlaceholder);
  }
  for (const node of document.querySelectorAll('[data-i18n-aria]')) {
    node.setAttribute('aria-label', t(node.dataset.i18nAria));
  }
}

function showFormError(message) {
  const box = qs('#form-error');
  if (!box) return;
  if (!message) {
    box.hidden = true;
    box.textContent = '';
  } else {
    box.textContent = message;
    box.hidden = false;
  }
}

function setSkinFeedback(message, isError = false) {
  const note = qs('#skin-feedback');
  if (!note) return;
  if (!message) {
    note.hidden = true;
    note.textContent = '';
    return;
  }
  note.textContent = message;
  note.className = isError ? 'field-feedback is-error' : 'field-feedback is-success';
  note.hidden = false;
}

/* ─────────────────────────── Header stats ─────────────────────────── */

async function loadHeaderStats() {
  const host = qs('#header-stats');
  if (!host) return;
  try {
    const stats = await fetchStats();
    if (!stats || typeof stats.renders_total !== 'number') return;
    clearChildren(host);
    host.appendChild(el('span', { class: 'stat-chip' }, t('nav.statsTotal', { count: stats.renders_total.toLocaleString('en-US') })));
    if (stats.renders_running > 0) {
      host.appendChild(
        el(
          'span',
          { class: 'stat-chip is-accent' },
          el('span', { class: 'live-dot', 'aria-hidden': 'true' }),
          t('nav.statsRunning', { count: stats.renders_running }),
        ),
      );
    }
    if (stats.renders_queued > 0) {
      host.appendChild(el('span', { class: 'stat-chip' }, t('nav.statsQueued', { count: stats.renders_queued })));
    }
    host.hidden = false;
  } catch {
    // Non-critical; keep hidden if unavailable.
  }
}

/* ─────────────────────────── Replay input ─────────────────────────── */

function updateDropzoneUI() {
  const zone = qs('#replay-dropzone');
  const emptyView = qs('#dropzone-empty');
  const fileView = qs('#dropzone-file');
  const fileNameEl = qs('#dropzone-filename');
  const fileSizeEl = qs('#dropzone-filesize');
  const urlInput = qs('#replay-url');

  if (state.replayFile) {
    zone.classList.add('has-file');
    emptyView.hidden = true;
    fileView.hidden = false;
    fileNameEl.textContent = state.replayFile.name;
    fileSizeEl.textContent = formatBytes(state.replayFile.size);
    if (urlInput.value.trim()) {
      urlInput.value = '';
    }
  } else {
    zone.classList.remove('has-file');
    emptyView.hidden = false;
    fileView.hidden = true;
  }
}

function selectReplayFile(file) {
  showFormError(null);
  hideBeatmapPrompt();
  if (!file) {
    state.replayFile = null;
    updateDropzoneUI();
    return;
  }
  if (file.size > MAX_REPLAY_BYTES) {
    showFormError(t('upload.validationFileTooLarge', { size: formatBytes(file.size) }));
    return;
  }
  state.replayFile = file;
  updateDropzoneUI();
}

function setupDropzone() {
  const zone = qs('#replay-dropzone');
  const input = qs('#replay-file-input');
  const clearBtn = qs('#clear-replay-btn');
  const urlInput = qs('#replay-url');

  const openPicker = () => input.click();

  zone.addEventListener('click', (ev) => {
    if (ev.target.closest('#clear-replay-btn')) return;
    openPicker();
  });

  zone.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      openPicker();
    }
  });

  input.addEventListener('change', () => {
    const file = input.files && input.files[0];
    if (file) selectReplayFile(file);
    input.value = '';
  });

  clearBtn.addEventListener('click', (ev) => {
    ev.stopPropagation();
    selectReplayFile(null);
  });

  let dragDepth = 0;
  zone.addEventListener('dragenter', (ev) => {
    ev.preventDefault();
    dragDepth += 1;
    zone.classList.add('is-dragover');
  });
  zone.addEventListener('dragover', (ev) => {
    ev.preventDefault();
    ev.dataTransfer.dropEffect = 'copy';
  });
  zone.addEventListener('dragleave', () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) zone.classList.remove('is-dragover');
  });
  zone.addEventListener('drop', (ev) => {
    ev.preventDefault();
    dragDepth = 0;
    zone.classList.remove('is-dragover');
    const file = ev.dataTransfer?.files?.[0];
    if (file) selectReplayFile(file);
  });

  urlInput.addEventListener('input', () => {
    if (urlInput.value.trim() && state.replayFile) {
      state.replayFile = null;
      updateDropzoneUI();
    }
    showFormError(null);
    hideBeatmapPrompt();
  });
}

/* ─────────────────────────── .osz prompt ─────────────────────────── */

function showBeatmapPrompt(serverMessage) {
  state.needBeatmap = true;
  state.beatmapFile = null;
  const panel = qs('#osz-panel');
  const desc = qs('#osz-description');
  const nameEl = qs('#osz-filename');
  const retryBtn = qs('#osz-retry-btn');

  desc.textContent = serverMessage || t('osz.description');
  nameEl.hidden = true;
  nameEl.textContent = '';
  retryBtn.disabled = false;
  panel.hidden = false;
  panel.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
}

function hideBeatmapPrompt() {
  state.needBeatmap = false;
  state.beatmapFile = null;
  const panel = qs('#osz-panel');
  if (panel) panel.hidden = true;
}

function selectBeatmapFile(file) {
  showFormError(null);
  const nameEl = qs('#osz-filename');
  if (!file) {
    state.beatmapFile = null;
    nameEl.hidden = true;
    return;
  }
  if (file.size > MAX_BEATMAP_BYTES) {
    showFormError(t('upload.validationOszTooLarge', { size: formatBytes(file.size) }));
    return;
  }
  state.beatmapFile = file;
  nameEl.textContent = `${file.name} (${formatBytes(file.size)})`;
  nameEl.hidden = false;
}

function setupBeatmapPrompt() {
  const dropzone = qs('#osz-dropzone');
  const input = qs('#osz-file-input');
  const retryBtn = qs('#osz-retry-btn');
  const cancelBtn = qs('#osz-cancel-btn');

  dropzone.addEventListener('click', () => input.click());
  dropzone.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      input.click();
    }
  });
  input.addEventListener('change', () => {
    const file = input.files?.[0];
    if (file) selectBeatmapFile(file);
    input.value = '';
  });

  dropzone.addEventListener('dragover', (ev) => {
    ev.preventDefault();
    dropzone.classList.add('is-dragover');
  });
  dropzone.addEventListener('dragleave', () => {
    dropzone.classList.remove('is-dragover');
  });
  dropzone.addEventListener('drop', (ev) => {
    ev.preventDefault();
    dropzone.classList.remove('is-dragover');
    const file = ev.dataTransfer?.files?.[0];
    if (file) selectBeatmapFile(file);
  });

  retryBtn.addEventListener('click', () => {
    if (!state.beatmapFile) {
      showFormError(t('osz.needFile'));
      return;
    }
    submitRender();
  });

  cancelBtn.addEventListener('click', () => {
    hideBeatmapPrompt();
    showFormError(null);
  });
}

/* ─────────────────────────── Skin picker ─────────────────────────── */

function renderSkinSelect() {
  const select = qs('#skin-select');
  clearChildren(select);

  const list = state.skins.length > 0
    ? state.skins
    : [{ id: 'default', name: t('skin.defaultName'), author: 'osu-replay' }];

  for (const skin of list) {
    const label = skin.author ? `${skin.name} — ${skin.author}` : skin.name;
    const opt = el('option', { value: skin.id }, label);
    select.appendChild(opt);
  }

  const exists = list.some((s) => s.id === state.prefs.skin_id);
  select.value = exists ? state.prefs.skin_id : list[0].id;
  if (!exists) {
    state.prefs.skin_id = list[0].id;
    savePreferences(state.prefs);
  }
}

async function loadSkins() {
  const select = qs('#skin-select');
  try {
    state.skins = await fetchSkins();
    renderSkinSelect();
  } catch {
    state.skins = [{ id: 'default', name: t('skin.defaultName'), author: 'osu-replay' }];
    renderSkinSelect();
  } finally {
    select.disabled = false;
  }
}

function setupSkinControls() {
  const select = qs('#skin-select');
  const uploadBtn = qs('#skin-upload-btn');
  const uploadInput = qs('#skin-file-input');

  select.addEventListener('change', () => {
    state.prefs.skin_id = select.value;
    savePreferences(state.prefs);
  });

  uploadBtn.addEventListener('click', () => {
    if (state.uploadingSkin) return;
    uploadInput.click();
  });

  uploadInput.addEventListener('change', async () => {
    const file = uploadInput.files?.[0];
    uploadInput.value = '';
    if (!file) return;

    if (file.size > MAX_SKIN_BYTES) {
      setSkinFeedback(t('upload.validationOskTooLarge', { size: formatBytes(file.size) }), true);
      return;
    }

    state.uploadingSkin = true;
    uploadBtn.disabled = true;
    uploadBtn.textContent = t('skin.uploading');
    setSkinFeedback(null);

    try {
      const created = await uploadSkin(file);
      if (created && created.id) {
        const idx = state.skins.findIndex((s) => s.id === created.id);
        if (idx >= 0) {
          state.skins[idx] = created;
        } else {
          state.skins.push(created);
        }
        state.prefs.skin_id = created.id;
        savePreferences(state.prefs);
        renderSkinSelect();
        setSkinFeedback(t('skin.uploaded', { name: created.name || file.name }), false);
      }
    } catch (err) {
      setSkinFeedback(t('skin.uploadFailed', { message: formatApiError(err) }), true);
    } finally {
      state.uploadingSkin = false;
      uploadBtn.disabled = false;
      uploadBtn.textContent = t('skin.uploadButton');
    }
  });
}

/* ─────────────────────────── Options panel ─────────────────────────── */

function buildSegmentedGroup(container, name, items, getSelectedValue, onChange) {
  clearChildren(container);
  for (const item of items) {
    const isActive = String(getSelectedValue()) === String(item.value);
    const btn = el(
      'button',
      {
        type: 'button',
        class: isActive ? 'seg-btn is-active' : 'seg-btn',
        'aria-pressed': isActive ? 'true' : 'false',
        dataset: { value: String(item.value) },
        onClick: () => {
          onChange(item.value);
          syncOptionsUI();
          savePreferences(state.prefs);
        },
      },
      item.label,
    );
    container.appendChild(btn);
  }
}

function buildHudGrid() {
  const grid = qs('#hud-toggles');
  clearChildren(grid);

  for (const key of HUD_KEYS) {
    const id = `hud-${key}`;
    const checkbox = el('input', {
      type: 'checkbox',
      id,
      checked: state.prefs.options.render.hud[key],
      onChange: (ev) => {
        state.prefs.options.render.hud[key] = ev.target.checked;
        savePreferences(state.prefs);
      },
    });
    const label = el(
      'label',
      { class: 'toggle-chip', for: id },
      checkbox,
      el('span', { class: 'toggle-chip-text' }, t(`hud.${key}`)),
    );
    grid.appendChild(label);
  }
}

function syncOptionsUI() {
  const opts = state.prefs.options;
  const r = opts.render;

  // Resolution buttons
  const currentRes = resolutionIdFor(r.width, r.height);
  for (const btn of qs('#resolution-group').querySelectorAll('.seg-btn')) {
    const active = btn.dataset.value === currentRes;
    btn.classList.toggle('is-active', active);
    btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  }

  // FPS buttons
  for (const btn of qs('#fps-group').querySelectorAll('.seg-btn')) {
    const active = Number(btn.dataset.value) === r.fps;
    btn.classList.toggle('is-active', active);
    btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  }

  // Sliders
  const setRange = (id, val, displayId, text) => {
    const input = qs(id);
    const out = qs(displayId);
    if (input) input.value = String(val);
    if (out) out.textContent = text;
  };

  setRange('#opt-bg-dim', Math.round(r.background_dim * 100), '#val-bg-dim', `${Math.round(r.background_dim * 100)}%`);
  setRange('#opt-music-vol', Math.round(opts.music_volume * 100), '#val-music-vol', `${Math.round(opts.music_volume * 100)}%`);
  setRange('#opt-hitsound-vol', Math.round(opts.hitsound_volume * 100), '#val-hitsound-vol', `${Math.round(opts.hitsound_volume * 100)}%`);
  setRange('#opt-cursor-size', r.cursor_size.toFixed(2), '#val-cursor-size', `${r.cursor_size.toFixed(2)}×`);

  // Checkboxes
  const setCheck = (id, checked) => {
    const elNode = qs(id);
    if (elNode) elNode.checked = Boolean(checked);
  };
  setCheck('#opt-cursor-trail', r.cursor_trail);
  setCheck('#opt-beatmap-colors', r.beatmap_colors);
  setCheck('#opt-undim-breaks', r.undim_in_breaks);
  setCheck('#opt-hit-judgments', r.hit_judgments);
  setCheck('#opt-hide-300s', r.hide_300s);
  setCheck('#opt-follow-points', r.follow_points);
  setCheck('#opt-skip-intro', opts.skip_intro);
  setCheck('#opt-hw-encoding', opts.hardware_encoding);

  // Selects
  qs('#opt-codec').value = opts.codec;
  qs('#opt-quality').value = opts.quality;

  // HUD
  for (const key of HUD_KEYS) {
    const box = qs(`#hud-${key}`);
    if (box) box.checked = Boolean(r.hud[key]);
  }
}

function setupOptionsPanel() {
  buildSegmentedGroup(
    qs('#resolution-group'),
    'resolution',
    RESOLUTION_PRESETS.map((p) => ({ value: p.id, label: p.label })),
    () => resolutionIdFor(state.prefs.options.render.width, state.prefs.options.render.height),
    (resId) => {
      const preset = RESOLUTION_PRESETS.find((p) => p.id === resId);
      if (preset) {
        state.prefs.options.render.width = preset.width;
        state.prefs.options.render.height = preset.height;
      }
    },
  );

  buildSegmentedGroup(
    qs('#fps-group'),
    'fps',
    FPS_OPTIONS.map((fps) => ({ value: fps, label: String(fps) })),
    () => state.prefs.options.render.fps,
    (fps) => {
      state.prefs.options.render.fps = Number(fps);
    },
  );

  // Codec select options
  const codecSelect = qs('#opt-codec');
  clearChildren(codecSelect);
  const codecLabels = {
    h264: t('options.codecH264'),
    hevc: t('options.codecHevc'),
    av1: t('options.codecAv1'),
  };
  for (const c of CODEC_OPTIONS) {
    codecSelect.appendChild(el('option', { value: c }, codecLabels[c]));
  }
  codecSelect.addEventListener('change', () => {
    state.prefs.options.codec = codecSelect.value;
    savePreferences(state.prefs);
  });

  // Quality select options
  const qualitySelect = qs('#opt-quality');
  clearChildren(qualitySelect);
  const qualityLabels = {
    low: t('options.qualityLow'),
    standard: t('options.qualityStandard'),
    high: t('options.qualityHigh'),
  };
  for (const q of QUALITY_OPTIONS) {
    qualitySelect.appendChild(el('option', { value: q }, qualityLabels[q]));
  }
  qualitySelect.addEventListener('change', () => {
    state.prefs.options.quality = qualitySelect.value;
    savePreferences(state.prefs);
  });

  // Sliders
  qs('#opt-bg-dim').addEventListener('input', (ev) => {
    const pct = Number(ev.target.value);
    state.prefs.options.render.background_dim = pct / 100;
    qs('#val-bg-dim').textContent = `${pct}%`;
    savePreferences(state.prefs);
  });

  qs('#opt-music-vol').addEventListener('input', (ev) => {
    const pct = Number(ev.target.value);
    state.prefs.options.music_volume = pct / 100;
    qs('#val-music-vol').textContent = `${pct}%`;
    savePreferences(state.prefs);
  });

  qs('#opt-hitsound-vol').addEventListener('input', (ev) => {
    const pct = Number(ev.target.value);
    state.prefs.options.hitsound_volume = pct / 100;
    qs('#val-hitsound-vol').textContent = `${pct}%`;
    savePreferences(state.prefs);
  });

  qs('#opt-cursor-size').addEventListener('input', (ev) => {
    const val = Number(ev.target.value);
    state.prefs.options.render.cursor_size = val;
    qs('#val-cursor-size').textContent = `${val.toFixed(2)}×`;
    savePreferences(state.prefs);
  });

  // Checkboxes
  const bindBool = (selector, setter) => {
    qs(selector).addEventListener('change', (ev) => {
      setter(ev.target.checked);
      savePreferences(state.prefs);
    });
  };
  bindBool('#opt-cursor-trail', (v) => { state.prefs.options.render.cursor_trail = v; });
  bindBool('#opt-beatmap-colors', (v) => { state.prefs.options.render.beatmap_colors = v; });
  bindBool('#opt-undim-breaks', (v) => { state.prefs.options.render.undim_in_breaks = v; });
  bindBool('#opt-hit-judgments', (v) => { state.prefs.options.render.hit_judgments = v; });
  bindBool('#opt-hide-300s', (v) => { state.prefs.options.render.hide_300s = v; });
  bindBool('#opt-follow-points', (v) => { state.prefs.options.render.follow_points = v; });
  bindBool('#opt-skip-intro', (v) => { state.prefs.options.skip_intro = v; });
  bindBool('#opt-hw-encoding', (v) => { state.prefs.options.hardware_encoding = v; });

  buildHudGrid();

  qs('#hud-all-btn').addEventListener('click', () => {
    for (const key of HUD_KEYS) state.prefs.options.render.hud[key] = true;
    syncOptionsUI();
    savePreferences(state.prefs);
  });

  qs('#hud-minimal-btn').addEventListener('click', () => {
    const keep = new Set(['combo', 'accuracy', 'key_overlay']);
    for (const key of HUD_KEYS) state.prefs.options.render.hud[key] = keep.has(key);
    syncOptionsUI();
    savePreferences(state.prefs);
  });

  qs('#reset-options-btn').addEventListener('click', () => {
    state.prefs.options = defaultOptions();
    syncOptionsUI();
    savePreferences(state.prefs);
  });

  syncOptionsUI();
}

/* ─────────────────────────── Submit & Progress ─────────────────────────── */

function setSubmitting(submitting) {
  state.submitting = submitting;
  const submitBtn = qs('#submit-btn');
  const retryBtn = qs('#osz-retry-btn');
  submitBtn.disabled = submitting;
  submitBtn.textContent = submitting ? t('upload.submitting') : t('upload.submit');
  if (retryBtn) {
    retryBtn.disabled = submitting;
  }
}

function showLiveProgress(renderId, shareUrl) {
  const formCard = qs('#workbench-card');
  const progressHost = qs('#progress-host');
  formCard.hidden = true;
  progressHost.hidden = false;

  if (state.activeProgress) {
    state.activeProgress.destroy();
    state.activeProgress = null;
  }

  state.activeProgress = mountProgressCard(progressHost, {
    renderId,
    showShareLink: true,
    player: true,
    onDone: (data) => {
      // Watching the render as it plays: stay here, the player switches to the MP4.
      if (state.activeProgress?.player?.hasStarted()) return;
      const target = data.share_url || shareUrl || `/v/${encodeURIComponent(renderId)}`;
      setTimeout(() => {
        window.location.assign(target);
      }, 350);
    },
    onReset: () => {
      if (state.activeProgress) {
        state.activeProgress.destroy();
        state.activeProgress = null;
      }
      clearChildren(progressHost);
      progressHost.hidden = true;
      formCard.hidden = false;
      hideBeatmapPrompt();
      showFormError(null);
    },
  });

  progressHost.scrollIntoView({ behavior: 'smooth', block: 'start' });
}

async function submitRender() {
  if (state.submitting) return;
  showFormError(null);

  const replayUrl = qs('#replay-url').value.trim();
  if (!state.replayFile && !replayUrl) {
    showFormError(t('upload.validationNeedInput'));
    return;
  }

  if (!state.replayFile && replayUrl) {
    if (!/^https?:\/\/\S+/i.test(replayUrl)) {
      showFormError(t('upload.validationBadUrl'));
      return;
    }
  }

  setSubmitting(true);
  try {
    const res = await createRender({
      replayFile: state.replayFile,
      replayUrl: state.replayFile ? null : replayUrl,
      beatmapFile: state.beatmapFile,
      skinId: state.prefs.skin_id || 'default',
      options: state.prefs.options,
    });
    hideBeatmapPrompt();
    showLiveProgress(res.id, res.share_url);
  } catch (err) {
    if (err instanceof ApiError && err.code === 'beatmap_not_found') {
      showBeatmapPrompt(err.message);
    } else {
      showFormError(formatApiError(err));
    }
  } finally {
    setSubmitting(false);
  }
}

function setupFormSubmit() {
  qs('#upload-form').addEventListener('submit', (ev) => {
    ev.preventDefault();
    submitRender();
  });
}

/* ─────────────────────────── Recent renders ─────────────────────────── */

function buildRenderCard(item) {
  const href = item.share_url || `/v/${encodeURIComponent(item.id)}`;
  const beatmap = item.beatmap || {};
  const replay = item.replay || {};
  const result = item.result || {};
  const grade = normalizeGrade(result.grade);
  const starsText = formatStars(beatmap.stars);
  const resText = formatResolutionShort(result.width, result.height, result.fps);
  const durText = typeof result.video_duration_s === 'number' ? formatDuration(result.video_duration_s) : '';

  const img = el('img', {
    class: 'recent-thumb-img',
    src: item.thumbnail_url || `/media/${encodeURIComponent(item.id)}.jpg`,
    alt: formatBeatmapHeading(beatmap) || 'Rendered replay thumbnail',
    loading: 'lazy',
    decoding: 'async',
  });
  img.addEventListener('error', () => {
    img.hidden = true;
  });

  const thumbBadgesTop = el(
    'div',
    { class: 'thumb-overlay-top' },
    resText ? el('span', { class: 'thumb-pill mono' }, resText) : null,
    grade ? el('span', { class: `grade-badge grade-sm ${grade.cls}`, title: grade.title }, grade.label) : null,
  );

  const thumbBadgesBottom = el(
    'div',
    { class: 'thumb-overlay-bottom' },
    starsText ? el('span', { class: 'thumb-pill thumb-pill-star mono' }, starsText) : null,
    durText ? el('span', { class: 'thumb-pill mono' }, durText) : null,
  );

  const thumb = el(
    'div',
    { class: 'recent-thumb' },
    img,
    el('div', { class: 'thumb-scrim', 'aria-hidden': 'true' }),
    thumbBadgesTop,
    thumbBadgesBottom,
  );

  const mods = Array.isArray(replay.mods) ? replay.mods : [];
  const accuracy = typeof result.stats?.accuracy === 'number' ? result.stats.accuracy : replay.accuracy;

  const titleLine = beatmap.title
    ? (beatmap.version ? `${beatmap.title} [${beatmap.version}]` : beatmap.title)
    : (replay.player_name || item.id);

  const artistLine = beatmap.artist || '';

  const metaStats = el(
    'div',
    { class: 'recent-stats mono' },
    typeof result.pp === 'number' ? el('span', { class: 'recent-pp' }, formatPp(result.pp)) : null,
    typeof accuracy === 'number' ? el('span', null, formatAccuracy(accuracy)) : null,
    item.created_at ? el('span', { class: 'recent-time' }, formatRelativeTime(item.created_at)) : null,
  );

  const playerRow = el(
    'div',
    { class: 'recent-player-row' },
    el('span', { class: 'recent-player' }, replay.player_name || 'Unknown'),
    mods.length > 0
      ? el('span', { class: 'mod-list mod-list-compact' }, ...mods.slice(0, 4).map((m) => el('span', { class: 'mod-chip mod-chip-xs' }, m)))
      : null,
  );

  const body = el(
    'div',
    { class: 'recent-body' },
    el('h3', { class: 'recent-title', title: formatBeatmapHeading(beatmap) || titleLine }, titleLine),
    artistLine ? el('p', { class: 'recent-artist' }, artistLine) : null,
    playerRow,
    metaStats,
  );

  return el('a', { class: 'recent-card', href }, thumb, body);
}

async function loadRecentRenders({ append = false } = {}) {
  if (state.recentLoading) return;
  const grid = qs('#recent-grid');
  const statusEl = qs('#recent-status');
  const loadMoreBtn = qs('#recent-load-more');

  state.recentLoading = true;
  if (!append) {
    state.recentItems = [];
    state.recentExhausted = false;
    clearChildren(grid);
    statusEl.hidden = false;
    clearChildren(statusEl);
    statusEl.appendChild(el('span', { class: 'muted' }, t('recent.loading')));
    loadMoreBtn.hidden = true;
  } else {
    loadMoreBtn.disabled = true;
    loadMoreBtn.textContent = t('recent.loadingMore');
  }

  try {
    const oldest = append && state.recentItems.length > 0
      ? state.recentItems[state.recentItems.length - 1].created_at
      : null;

    const batch = await fetchRecentRenders({ limit: RECENT_PAGE_SIZE, before: oldest });

    if (batch.length < RECENT_PAGE_SIZE) {
      state.recentExhausted = true;
    }

    const seen = new Set(state.recentItems.map((r) => r.id));
    let added = 0;
    for (const item of batch) {
      if (seen.has(item.id)) continue;
      seen.add(item.id);
      state.recentItems.push(item);
      grid.appendChild(buildRenderCard(item));
      added += 1;
    }

    if (state.recentItems.length === 0) {
      clearChildren(statusEl);
      statusEl.appendChild(el('p', { class: 'empty-state' }, t('recent.empty')));
      statusEl.hidden = false;
    } else {
      statusEl.hidden = true;
    }

    loadMoreBtn.hidden = state.recentExhausted || added === 0;
  } catch {
    if (!append) {
      clearChildren(statusEl);
      statusEl.appendChild(
        el(
          'div',
          { class: 'empty-state' },
          el('p', null, t('recent.error')),
          el('button', { type: 'button', class: 'btn btn-secondary btn-sm', onClick: () => loadRecentRenders({ append: false }) }, t('recent.retry')),
        ),
      );
      statusEl.hidden = false;
    }
  } finally {
    state.recentLoading = false;
    loadMoreBtn.disabled = false;
    loadMoreBtn.textContent = t('recent.loadMore');
  }
}

function setupRecentSection() {
  qs('#recent-load-more').addEventListener('click', () => {
    loadRecentRenders({ append: true });
  });
}

/* ─────────────────────────── Boot ─────────────────────────── */

function init() {
  applyStaticStrings();
  setupDropzone();
  setupBeatmapPrompt();
  setupSkinControls();
  setupOptionsPanel();
  setupFormSubmit();
  setupRecentSection();
  loadSkins();
  loadHeaderStats();
  loadRecentRenders({ append: false });
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', init);
} else {
  init();
}
