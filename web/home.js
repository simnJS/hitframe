/**
 * Home page (`index.html`) controller:
 * - Replay upload (.osr drag & drop / picker) or link input
 * - The hero preview: the frame our renderer draws with the selected skin,
 *   captioned with the output size and fps
 * - Skin gallery + custom .osk upload, render settings (settings-panel.js),
 *   both saved in localStorage
 * - `beatmap_not_found` -> .osz upload and resubmit flow
 * - Live render progress with the video playing while it renders
 *   (progressive playback) -> opens `/v/{id}` when done, unless watching
 * - Recent finished renders with pagination
 */

import {
  ApiError,
  MAX_BEATMAP_BYTES,
  MAX_REPLAY_BYTES,
  createRender,
  fetchRecentRenders,
  fetchSkins,
  fetchStats,
} from '/static/api.js';
import { applyStaticStrings, formatApiError, setupLangSwitch, t } from '/static/i18n.js';
import {
  loadPreferences,
  normalizeOptions,
  savePreferences,
} from '/static/options.js';
import { createSkinGallery } from '/static/skin-gallery.js';
import { createSettingsPanel } from '/static/settings-panel.js';
import {
  clearChildren,
  el,
  formatAccuracy,
  formatBeatmapHeading,
  formatBytes,
  formatDuration,
  formatNumber,
  formatPp,
  formatRelativeTime,
  normalizeGrade,
} from '/static/format.js';
import { mountProgressCard } from '/static/progress.js';

const RECENT_PAGE_SIZE = 24;

const state = {
  prefs: loadPreferences(),
  skinGallery: null,
  settingsPanel: null,
  replayFile: null,
  beatmapFile: null,
  submitting: false,
  needBeatmap: false,
  activeProgress: null,
  activeRenderId: null,
  recentItems: [],
  recentExhausted: false,
  recentLoading: false,
};

function qs(selector) {
  return document.querySelector(selector);
}

function showFormError(message) {
  const box = qs('#form-error');
  if (!box) return;
  box.textContent = message || '';
  box.hidden = !message;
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
  note.className = isError ? 'field-feedback is-error' : 'field-feedback';
  note.hidden = false;
}

/* ─────────────────────────── Header ─────────────────────────── */

async function loadHeaderStats() {
  const host = qs('#header-stats');
  if (!host) return;
  try {
    const stats = await fetchStats();
    if (!stats || typeof stats.renders_total !== 'number') return;
    clearChildren(host);
    const parts = [t('nav.statsTotal', { count: formatNumber(stats.renders_total) })];
    if (stats.renders_queued > 0) parts.push(t('nav.statsQueued', { count: formatNumber(stats.renders_queued) }));
    host.appendChild(el('span', null, parts.join(' · ')));
    if (stats.renders_running > 0) {
      host.appendChild(
        el(
          'span',
          { class: 'header-live' },
          el('span', { class: 'live-dot', 'aria-hidden': 'true' }),
          t('nav.statsRunning', { count: formatNumber(stats.renders_running) }),
        ),
      );
    }
    host.hidden = false;
  } catch {
    // Non-critical; keep hidden if unavailable.
  }
}

/* ─────────────────────────── Hero preview ─────────────────────────── */

function updatePreview() {
  const img = qs('#preview-img');
  const skinEl = qs('#preview-skin');
  const specEl = qs('#preview-spec');
  const r = state.prefs.options.render;
  specEl.textContent = t('preview.spec', { w: r.width, h: r.height, fps: r.fps });

  const gallery = state.skinGallery;
  const skin = gallery?.getSkin(state.prefs.skin_id);
  if (!skin) return;
  const fallback = gallery.getSkin('default');
  const shown = skin.preview_url ? skin : fallback?.preview_url ? fallback : null;
  skinEl.textContent = shown === skin
    ? t('preview.skin', { name: skin.name })
    : t('preview.fallback', { name: skin.name });
  if (!shown) {
    img.hidden = true;
    return;
  }
  if (img.getAttribute('src') !== shown.preview_url) {
    img.src = shown.preview_url;
  }
  img.alt = t('preview.alt', { name: shown.name });
  img.hidden = false;
}

/* ─────────────────────────── Replay input ─────────────────────────── */

function updateDropzoneUI() {
  const zone = qs('#replay-dropzone');
  const emptyView = qs('#dropzone-empty');
  const fileView = qs('#dropzone-file');
  const urlInput = qs('#replay-url');

  if (state.replayFile) {
    zone.classList.add('has-file');
    emptyView.hidden = true;
    fileView.hidden = false;
    qs('#dropzone-filename').textContent = state.replayFile.name;
    qs('#dropzone-filesize').textContent = formatBytes(state.replayFile.size);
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

/** Drag and drop on `zone`, handing the first file to `onFile`. */
function bindDrop(zone, onFile) {
  let depth = 0;
  zone.addEventListener('dragenter', (ev) => {
    ev.preventDefault();
    depth += 1;
    zone.classList.add('is-dragover');
  });
  zone.addEventListener('dragover', (ev) => {
    ev.preventDefault();
    ev.dataTransfer.dropEffect = 'copy';
  });
  zone.addEventListener('dragleave', () => {
    depth = Math.max(0, depth - 1);
    if (depth === 0) zone.classList.remove('is-dragover');
  });
  zone.addEventListener('drop', (ev) => {
    ev.preventDefault();
    depth = 0;
    zone.classList.remove('is-dragover');
    const file = ev.dataTransfer?.files?.[0];
    if (file) onFile(file);
  });
}

function setupDropzone() {
  const zone = qs('#replay-dropzone');
  const input = qs('#replay-file-input');
  const urlInput = qs('#replay-url');

  zone.addEventListener('click', (ev) => {
    if (ev.target.closest('#clear-replay-btn')) return;
    input.click();
  });
  zone.addEventListener('keydown', (ev) => {
    if (ev.target !== zone) return;
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      input.click();
    }
  });
  input.addEventListener('change', () => {
    const file = input.files && input.files[0];
    if (file) selectReplayFile(file);
    input.value = '';
  });
  qs('#clear-replay-btn').addEventListener('click', (ev) => {
    ev.stopPropagation();
    selectReplayFile(null);
  });
  bindDrop(zone, selectReplayFile);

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

function showBeatmapPrompt() {
  state.needBeatmap = true;
  state.beatmapFile = null;
  const panel = qs('#osz-panel');
  qs('#osz-description').textContent = t('osz.description');
  qs('#osz-filename').textContent = t('osz.dropTitle');
  qs('#osz-dropzone').classList.remove('has-file');
  qs('#osz-retry-btn').disabled = false;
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
  if (!file) return;
  if (file.size > MAX_BEATMAP_BYTES) {
    showFormError(t('upload.validationOszTooLarge', { size: formatBytes(file.size) }));
    return;
  }
  state.beatmapFile = file;
  qs('#osz-filename').textContent = `${file.name} · ${formatBytes(file.size)}`;
  qs('#osz-dropzone').classList.add('has-file');
}

function setupBeatmapPrompt() {
  const dropzone = qs('#osz-dropzone');
  const input = qs('#osz-file-input');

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
  bindDrop(dropzone, selectBeatmapFile);

  qs('#osz-retry-btn').addEventListener('click', () => {
    if (!state.beatmapFile) {
      showFormError(t('osz.needFile'));
      return;
    }
    submitRender();
  });
  qs('#osz-cancel-btn').addEventListener('click', () => {
    hideBeatmapPrompt();
    showFormError(null);
  });
}

/* ─────────────────────────── Skins & settings ─────────────────────────── */

function setupSkinGallery() {
  state.skinGallery = createSkinGallery(qs('#skin-gallery'), {
    getSelectedId: () => state.prefs.skin_id,
    onSelect: (skinId) => {
      state.prefs.skin_id = skinId || 'default';
      savePreferences(state.prefs);
      updatePreview();
    },
    onFeedback: (message, isError) => setSkinFeedback(message, isError),
  });
}

async function loadSkins() {
  let skins = [];
  try {
    skins = await fetchSkins();
  } catch {
    // The gallery falls back to the built-in skin.
  }
  state.skinGallery?.setSkins(skins);
  updatePreview();
}

function setupSettings() {
  state.settingsPanel = createSettingsPanel(qs('#upload-form'), {
    getOptions: () => state.prefs.options,
    setOptions: (nextOptions) => {
      state.prefs.options = normalizeOptions(nextOptions);
      savePreferences(state.prefs);
    },
    onChange: updatePreview,
  });
}

/* ─────────────────────────── Submit & progress ─────────────────────────── */

function setSubmitting(submitting) {
  state.submitting = submitting;
  const submitBtn = qs('#submit-btn');
  submitBtn.disabled = submitting;
  submitBtn.textContent = submitting ? t('upload.submitting') : t('upload.submit');
  const retryBtn = qs('#osz-retry-btn');
  if (retryBtn) retryBtn.disabled = submitting;
}

function showLiveProgress(renderId, shareUrl) {
  const form = qs('#upload-form');
  const progressHost = qs('#progress-host');
  form.hidden = true;
  progressHost.hidden = false;
  state.activeRenderId = renderId;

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
      state.activeRenderId = null;
      clearChildren(progressHost);
      progressHost.hidden = true;
      form.hidden = false;
      hideBeatmapPrompt();
      showFormError(null);
    },
  });

  window.scrollTo({ top: 0, behavior: 'smooth' });
}

async function submitRender() {
  if (state.submitting) return;
  showFormError(null);

  const replayUrl = qs('#replay-url').value.trim();
  if (!state.replayFile && !replayUrl) {
    showFormError(t('upload.validationNeedInput'));
    return;
  }
  if (!state.replayFile && !/^https?:\/\/\S+/i.test(replayUrl)) {
    showFormError(t('upload.validationBadUrl'));
    return;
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
      showBeatmapPrompt();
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
  const heading = formatBeatmapHeading(beatmap);
  const durText = typeof result.video_duration_s === 'number' ? formatDuration(result.video_duration_s) : '';

  const img = el('img', {
    class: 'recent-thumb-img',
    src: item.thumbnail_url || `/media/${encodeURIComponent(item.id)}.jpg`,
    alt: heading ? t('recent.thumbAlt', { map: heading }) : '',
    loading: 'lazy',
    decoding: 'async',
    width: '640',
    height: '360',
  });
  img.addEventListener('error', () => {
    img.hidden = true;
  });

  const thumb = el(
    'div',
    { class: 'recent-thumb' },
    img,
    durText ? el('span', { class: 'thumb-time mono' }, durText) : null,
  );

  const mods = Array.isArray(replay.mods) ? replay.mods : [];
  const accuracy = typeof result.stats?.accuracy === 'number' ? result.stats.accuracy : replay.accuracy;
  const titleLine = beatmap.title
    ? (beatmap.version ? `${beatmap.title} [${beatmap.version}]` : beatmap.title)
    : (replay.player_name || item.id);

  const who = [replay.player_name || t('recent.unknownPlayer')];
  if (mods.length > 0) who.push(mods.join(''));

  const figures = [];
  if (typeof result.pp === 'number') figures.push(el('span', { class: 'recent-pp' }, formatPp(result.pp)));
  if (typeof accuracy === 'number') figures.push(el('span', null, formatAccuracy(accuracy)));

  return el(
    'a',
    { class: 'recent-card', href },
    thumb,
    el(
      'div',
      { class: 'recent-body' },
      el(
        'div',
        { class: 'recent-title-row' },
        el('h3', { class: 'recent-title', title: heading || titleLine }, titleLine),
        grade ? el('span', { class: `grade grade-sm ${grade.cls}`, title: t('share.grade', { grade: grade.title }) }, grade.label) : null,
      ),
      beatmap.artist ? el('p', { class: 'recent-artist' }, beatmap.artist) : null,
      el(
        'p',
        { class: 'recent-meta' },
        el('span', { class: 'recent-player' }, who.join(' · ')),
        item.created_at ? el('span', { class: 'recent-time' }, formatRelativeTime(item.created_at)) : null,
      ),
      figures.length > 0 ? el('p', { class: 'recent-figures mono' }, ...figures) : null,
    ),
  );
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
    clearChildren(statusEl);
    statusEl.appendChild(el('p', { class: 'empty-state' }, t('recent.loading')));
    statusEl.hidden = false;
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
          el('button', { type: 'button', class: 'btn btn-quiet btn-sm', onClick: () => loadRecentRenders({ append: false }) }, t('recent.retry')),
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
  // Switching language reloads the page; a render in progress goes on on its share page.
  setupLangSwitch(qs('#lang-switch'), () => (
    state.activeRenderId ? `/v/${encodeURIComponent(state.activeRenderId)}` : null
  ));
  setupDropzone();
  setupBeatmapPrompt();
  setupSkinGallery();
  setupSettings();
  setupFormSubmit();
  setupRecentSection();
  updatePreview();
  loadSkins();
  loadHeaderStats();
  loadRecentRenders({ append: false });
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', init);
} else {
  init();
}
