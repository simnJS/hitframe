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
  createRender,
  fetchRecentRenders,
  fetchSkins,
  fetchStats,
} from '/static/api.js';
import { formatApiError, t } from '/static/i18n.js';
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
  skinGallery: null,
  settingsPanel: null,
  replayFile: null,
  beatmapFile: null,
  submitting: false,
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

/* ─────────────────────────── Skin gallery ─────────────────────────── */

function setupSkinGallery() {
  state.skinGallery = createSkinGallery(qs('#skin-gallery'), {
    getSelectedId: () => state.prefs.skin_id,
    onSelect: (skinId) => {
      state.prefs.skin_id = skinId || 'default';
      savePreferences(state.prefs);
    },
    onFeedback: (message, isError) => setSkinFeedback(message, isError),
  });
}

async function loadSkins() {
  try {
    const skins = await fetchSkins();
    state.skinGallery?.setSkins(skins);
  } catch {
    state.skinGallery?.setSkins([
      {
        id: 'default',
        name: t('skin.defaultName'),
        author: 'osu-replay',
        source: 'builtin',
        preview_url: null,
        popularity: null,
        tags: [],
      },
    ]);
  }
}

/* ─────────────────────────── Settings panel ─────────────────────────── */

function setupSettings() {
  state.settingsPanel = createSettingsPanel(qs('#settings-panel'), {
    getOptions: () => state.prefs.options,
    setOptions: (nextOptions) => {
      state.prefs.options = normalizeOptions(nextOptions);
      savePreferences(state.prefs);
    },
  });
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
  setupSkinGallery();
  setupSettings();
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
