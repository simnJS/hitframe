/**
 * Share page (`video.html`, served at `/v/{id}`) controller:
 * - Reads render ID from URL path `/v/{id}`
 * - Handles 404, failed, in-progress (live SSE/polling, video playing while it renders via
 *   live-player.js -> transitions to the share view, keeping the player and position), and done states
 * - Native <video> player with thumbnail poster
 * - Full play metadata, stats, judgment counts, action buttons (download video/replay, osu.ppy.sh, copy absolute share link)
 */

import { ApiError, fetchRender } from '/static/api.js';
import { formatApiError, t } from '/static/i18n.js';
import {
  clearChildren,
  el,
  formatAccuracy,
  formatBeatmapHeading,
  formatBytes,
  formatDate,
  formatDuration,
  formatNumber,
  formatPp,
  formatStars,
  normalizeGrade,
} from '/static/format.js';
import { mountProgressCard } from '/static/progress.js';

let activeProgress = null;

function qs(selector) {
  return document.querySelector(selector);
}

function applyStaticStrings() {
  for (const node of document.querySelectorAll('[data-i18n]')) {
    node.textContent = t(node.dataset.i18n);
  }
}

function extractRenderId() {
  const match = window.location.pathname.match(/^\/v\/([^/?#]+)\/?$/);
  if (match && match[1]) {
    try {
      return decodeURIComponent(match[1]);
    } catch {
      return match[1];
    }
  }
  const params = new URLSearchParams(window.location.search);
  return params.get('id');
}

function svgIcon(pathD) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 20 20');
  svg.setAttribute('width', '18');
  svg.setAttribute('height', '18');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.8');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('stroke-linejoin', 'round');
  svg.setAttribute('aria-hidden', 'true');
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', pathD);
  svg.appendChild(path);
  return svg;
}

const ICONS = {
  download: 'M10 3v9m0 0l-3.5-3.5M10 12l3.5-3.5M4 15.5h12',
  replay: 'M4.5 10a5.5 5.5 0 1 0 1.4-3.65M4.5 4.5v2.75h2.75',
  external: 'M11 4h5v5m0-5-7 7M8.5 5.5H5a1.5 1.5 0 0 0-1.5 1.5v8A1.5 1.5 0 0 0 5 16.5h8a1.5 1.5 0 0 0 1.5-1.5v-3.5',
  link: 'M8.5 11.5l3-3m-4.8 5.2a3 3 0 0 1 0-4.24l1.4-1.4a3 3 0 0 1 4.24 0m-1.4-2.84a3 3 0 0 1 4.24 0l1.4 1.4a3 3 0 0 1 0 4.24l-1.4 1.4a3 3 0 0 1-4.24 0',
};

async function copyToClipboard(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
    await navigator.clipboard.writeText(text);
    return;
  }
  const ta = document.createElement('textarea');
  ta.value = text;
  ta.setAttribute('readonly', '');
  ta.style.position = 'fixed';
  ta.style.opacity = '0';
  document.body.appendChild(ta);
  ta.select();
  const ok = document.execCommand('copy');
  document.body.removeChild(ta);
  if (!ok) throw new Error('copy failed');
}

function renderNotFound(host) {
  document.title = t('share.pageTitleNotFound');
  clearChildren(host);
  host.appendChild(
    el(
      'section',
      { class: 'card state-card' },
      el('div', { class: 'state-code mono' }, '404'),
      el('h1', { class: 'state-title' }, t('share.notFoundTitle')),
      el('p', { class: 'state-body' }, t('share.notFoundBody')),
      el('div', { class: 'state-actions' }, el('a', { class: 'btn btn-primary', href: '/' }, t('share.backHome'))),
    ),
  );
}

function renderFailed(host, data) {
  const beatmapHeading = formatBeatmapHeading(data?.beatmap);
  document.title = beatmapHeading
    ? `${beatmapHeading} — ${t('brand.name')}`
    : `${t('share.failedTitle')} — ${t('brand.name')}`;

  clearChildren(host);
  const summaryParts = [];
  if (beatmapHeading) summaryParts.push(beatmapHeading);
  if (data?.replay?.player_name) summaryParts.push(t('share.playedBy', { player: data.replay.player_name }));

  host.appendChild(
    el(
      'section',
      { class: 'card state-card' },
      el('span', { class: 'status-pill status-failed' }, t('status.failed')),
      el('h1', { class: 'state-title' }, t('share.failedTitle')),
      summaryParts.length > 0 ? el('p', { class: 'state-subtitle' }, summaryParts.join(' · ')) : null,
      el('div', { class: 'alert alert-error', role: 'alert' }, formatApiError(data?.error) || t('share.failedFallback')),
      el('div', { class: 'state-actions' }, el('a', { class: 'btn btn-primary', href: '/' }, t('share.renderYourOwn'))),
    ),
  );
}

function renderInProgress(host, renderId, initialData) {
  const heading = formatBeatmapHeading(initialData?.beatmap);
  document.title = heading
    ? `${t('status.rendering')}: ${heading} — ${t('brand.name')}`
    : `${t('status.rendering')} — ${t('brand.name')}`;

  clearChildren(host);
  if (activeProgress) {
    activeProgress.destroy();
    activeProgress = null;
  }

  activeProgress = mountProgressCard(host, {
    renderId,
    initialData,
    showShareLink: false,
    player: true,
    onDone: (finalData) => {
      let player = null;
      if (activeProgress) {
        player = activeProgress.takePlayer();
        activeProgress.destroy();
        activeProgress = null;
      }
      // Keep the live player (and the viewer's position) when it shows the video.
      if (player && !player.isActive()) {
        player.destroy();
        player = null;
      }
      renderDone(host, finalData, player);
    },
    onFailed: (failedData) => {
      if (activeProgress) {
        activeProgress.destroy();
        activeProgress = null;
      }
      renderFailed(host, failedData);
    },
    onNotFound: () => {
      if (activeProgress) {
        activeProgress.destroy();
        activeProgress = null;
      }
      renderNotFound(host);
    },
  });
}

function renderDone(host, data, livePlayer = null) {
  if (livePlayer) {
    // Never detach the playing <video>: remove everything else around it.
    for (const child of [...host.children]) {
      if (child !== livePlayer.element) child.remove();
    }
  } else {
    clearChildren(host);
  }

  const beatmap = data.beatmap || {};
  const replay = data.replay || {};
  const result = data.result || {};
  const stats = result.stats || {};

  const artist = beatmap.artist || '';
  const title = beatmap.title || 'Unknown Beatmap';
  const version = beatmap.version || '';
  const player = replay.player_name || 'Unknown';

  if (artist && title && version) {
    document.title = t('share.pageTitle', { artist, title, version, player });
  } else {
    document.title = `${formatBeatmapHeading(beatmap) || player} — ${t('brand.name')}`;
  }

  const videoUrl = data.video_url || `/media/${encodeURIComponent(data.id)}.mp4`;
  const thumbUrl = data.thumbnail_url || `/media/${encodeURIComponent(data.id)}.jpg`;
  const replayUrl = data.replay_url || `/media/${encodeURIComponent(data.id)}.osr`;
  const sharePath = data.share_url || `/v/${encodeURIComponent(data.id)}`;
  const absoluteShareUrl = new URL(sharePath, window.location.origin).href;

  // 1. Native video player (or the live player, already switched to the MP4)
  const videoEl = livePlayer ? null : el(
    'video',
    {
      class: 'share-video',
      controls: true,
      playsinline: true,
      preload: 'metadata',
      poster: thumbUrl,
    },
    el('source', { src: videoUrl, type: 'video/mp4' }),
  );
  const playerStage = livePlayer ? livePlayer.element : el('div', { class: 'player-stage' }, videoEl);

  // 2. Action bar
  const copyLabel = el('span', null, t('share.copyLink'));
  const copyBtn = el(
    'button',
    {
      type: 'button',
      class: 'btn btn-secondary',
      id: 'copy-link-btn',
      onClick: async () => {
        try {
          await copyToClipboard(absoluteShareUrl);
          copyLabel.textContent = t('share.copiedLink');
          copyBtn.classList.add('is-copied');
          setTimeout(() => {
            copyLabel.textContent = t('share.copyLink');
            copyBtn.classList.remove('is-copied');
          }, 2200);
        } catch {
          copyLabel.textContent = t('share.copyFailed');
          setTimeout(() => {
            copyLabel.textContent = t('share.copyLink');
          }, 2200);
        }
      },
    },
    svgIcon(ICONS.link),
    copyLabel,
  );

  const actionButtons = [
    el(
      'a',
      { class: 'btn btn-primary', href: videoUrl, download: `${data.id}.mp4` },
      svgIcon(ICONS.download),
      el('span', null, t('share.downloadVideo')),
    ),
    el(
      'a',
      { class: 'btn btn-secondary', href: replayUrl, download: true },
      svgIcon(ICONS.replay),
      el('span', null, t('share.downloadReplay')),
    ),
  ];

  if (data.beatmap_url) {
    actionButtons.push(
      el(
        'a',
        {
          class: 'btn btn-secondary',
          href: data.beatmap_url,
          target: '_blank',
          rel: 'noopener noreferrer',
        },
        svgIcon(ICONS.external),
        el('span', null, t('share.openBeatmap')),
      ),
    );
  }
  actionButtons.push(copyBtn);

  const actionBar = el('div', { class: 'share-actions' }, ...actionButtons);

  // 3. Play header (beatmap + mapper + stars + player + mods + grade)
  const grade = normalizeGrade(result.grade);
  const starsText = formatStars(beatmap.stars);
  const mods = Array.isArray(replay.mods) ? replay.mods : [];
  const playedDate = formatDate(replay.played_at || data.created_at);

  const headingText = formatBeatmapHeading(beatmap) || title;

  const mapSubItems = [];
  if (beatmap.creator) {
    mapSubItems.push(el('span', null, t('share.mappedBy', { creator: beatmap.creator })));
  }
  if (starsText) {
    mapSubItems.push(el('span', { class: 'star-pill mono' }, starsText));
  }

  const modChips = mods.length > 0
    ? mods.map((m) => el('span', { class: 'mod-chip' }, m))
    : [el('span', { class: 'mod-chip mod-chip-nm' }, t('share.noMods'))];

  const playMetaRow = el(
    'div',
    { class: 'play-player-row' },
    el('span', { class: 'play-player-name' }, t('share.playedBy', { player })),
    el('span', { class: 'mod-list' }, ...modChips),
    playedDate ? el('span', { class: 'play-date' }, playedDate) : null,
  );

  const headerCard = el(
    'section',
    { class: 'card play-header-card' },
    grade
      ? el('div', { class: `grade-badge grade-lg ${grade.cls}`, title: grade.title, 'aria-label': `Grade ${grade.title}` }, grade.label)
      : null,
    el(
      'div',
      { class: 'play-header-main' },
      el('h1', { class: 'play-title' }, headingText),
      mapSubItems.length > 0 ? el('div', { class: 'play-map-sub' }, ...mapSubItems) : null,
      playMetaRow,
    ),
  );

  // 4. Stats & Judgments
  const accVal = typeof stats.accuracy === 'number' ? stats.accuracy : replay.accuracy;
  const maxComboVal = typeof stats.max_combo === 'number' ? stats.max_combo : replay.max_combo;
  const scoreVal = typeof replay.score === 'number' ? replay.score : stats.score;
  const n300 = typeof stats.n300 === 'number' ? stats.n300 : (replay.n300 ?? 0);
  const n100 = typeof stats.n100 === 'number' ? stats.n100 : (replay.n100 ?? 0);
  const n50 = typeof stats.n50 === 'number' ? stats.n50 : (replay.n50 ?? 0);
  const nmiss = typeof stats.nmiss === 'number' ? stats.nmiss : (replay.nmiss ?? 0);

  const statTiles = [
    { label: t('share.statPp'), value: typeof result.pp === 'number' ? formatPp(result.pp) : '—', accent: true },
    { label: t('share.statAccuracy'), value: formatAccuracy(accVal) },
    { label: t('share.statCombo'), value: typeof maxComboVal === 'number' ? `${formatNumber(maxComboVal)}x` : '—' },
    { label: t('share.statScore'), value: formatNumber(scoreVal) },
  ];

  const statsGrid = el(
    'dl',
    { class: 'score-stats-grid' },
    ...statTiles.map((s) =>
      el(
        'div',
        { class: s.accent ? 'score-stat-tile is-accent' : 'score-stat-tile' },
        el('dt', { class: 'metric-label' }, s.label),
        el('dd', { class: 'score-stat-value mono' }, s.value),
      ),
    ),
  );

  const totalHits = Math.max(1, n300 + n100 + n50 + nmiss);
  const jBar = el(
    'div',
    { class: 'judgment-bar', 'aria-hidden': 'true' },
    el('span', { class: 'j-seg j-300', style: `width:${(n300 / totalHits) * 100}%` }),
    el('span', { class: 'j-seg j-100', style: `width:${(n100 / totalHits) * 100}%` }),
    el('span', { class: 'j-seg j-50', style: `width:${(n50 / totalHits) * 100}%` }),
    el('span', { class: 'j-seg j-miss', style: `width:${(nmiss / totalHits) * 100}%` }),
  );

  const judgmentCounts = el(
    'dl',
    { class: 'judgment-grid' },
    el('div', { class: 'judgment-item j-300-text' }, el('dt', null, t('share.j300')), el('dd', { class: 'mono' }, formatNumber(n300))),
    el('div', { class: 'judgment-item j-100-text' }, el('dt', null, t('share.j100')), el('dd', { class: 'mono' }, formatNumber(n100))),
    el('div', { class: 'judgment-item j-50-text' }, el('dt', null, t('share.j50')), el('dd', { class: 'mono' }, formatNumber(n50))),
    el('div', { class: 'judgment-item j-miss-text' }, el('dt', null, t('share.jMiss')), el('dd', { class: 'mono' }, formatNumber(nmiss))),
  );

  const statsCard = el(
    'section',
    { class: 'card score-stats-card' },
    statsGrid,
    el('div', { class: 'judgment-section' }, jBar, judgmentCounts),
  );

  // 5. Render technical specs strip
  const specs = [];
  if (result.width && result.height) {
    specs.push([t('share.detailsVideo'), `${result.width}×${result.height}${result.fps ? ` · ${result.fps} fps` : ''}`]);
  }
  if (typeof result.video_duration_s === 'number') {
    specs.push([t('share.detailsDuration'), formatDuration(result.video_duration_s)]);
  }
  if (typeof result.size_bytes === 'number') {
    specs.push([t('share.detailsSize'), formatBytes(result.size_bytes)]);
  }
  if (data.skin?.name) {
    specs.push([t('share.detailsSkin'), data.skin.name]);
  }
  if (result.encoder) {
    specs.push([t('share.detailsEncoder'), result.encoder]);
  }
  if (typeof data.elapsed_s === 'number') {
    specs.push([t('share.detailsRenderTime'), `${data.elapsed_s.toFixed(1)}s`]);
  }

  const specsCard = el(
    'section',
    { class: 'card specs-card' },
    el(
      'dl',
      { class: 'specs-list' },
      ...specs.map(([k, v]) => el('div', { class: 'spec-item' }, el('dt', null, k), el('dd', { class: 'mono' }, v))),
    ),
    el('a', { class: 'btn btn-ghost btn-sm', href: '/' }, t('share.renderYourOwn')),
  );

  if (playerStage.parentNode !== host) host.appendChild(playerStage);
  host.appendChild(actionBar);
  host.appendChild(headerCard);
  host.appendChild(statsCard);
  if (specs.length > 0) {
    host.appendChild(specsCard);
  }
}

async function init() {
  applyStaticStrings();
  const host = qs('#share-root');
  const renderId = extractRenderId();

  if (!renderId) {
    renderNotFound(host);
    return;
  }

  document.title = t('share.pageTitleLoading');
  clearChildren(host);
  host.appendChild(
    el(
      'section',
      { class: 'card state-card' },
      el('div', { class: 'spinner', 'aria-hidden': 'true' }),
      el('p', { class: 'state-body' }, t('share.loading')),
    ),
  );

  try {
    const data = await fetchRender(renderId);
    if (!data) {
      renderNotFound(host);
      return;
    }
    if (data.status === 'done') {
      renderDone(host, data);
    } else if (data.status === 'failed') {
      renderFailed(host, data);
    } else {
      renderInProgress(host, renderId, data);
    }
  } catch (err) {
    if (err instanceof ApiError && (err.status === 404 || err.code === 'not_found')) {
      renderNotFound(host);
    } else {
      renderFailed(host, { error: err });
    }
  }
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', init);
} else {
  init();
}
