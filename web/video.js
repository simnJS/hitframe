/**
 * Share page (`video.html`, served at `/v/{id}`) controller:
 * - Reads render ID from URL path `/v/{id}`
 * - Handles 404, failed, in-progress (live SSE/polling, video playing while it renders via
 *   live-player.js -> transitions to the share view, keeping the player and position), and done states
 * - Native <video> player with thumbnail poster
 * - Full play metadata, stats, judgment counts, action buttons (download video/replay, osu.ppy.sh, copy absolute share link)
 */

import { ApiError, fetchRender } from '/static/api.js';
import { applyStaticStrings, formatApiError, setupLangSwitch, t } from '/static/i18n.js';
import { approachRing, icon } from '/static/icons.js';
import {
  clearChildren,
  el,
  formatAccuracy,
  formatBeatmapHeading,
  formatBytes,
  formatDate,
  formatDecimal,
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

function loadingRing() {
  const ring = approachRing(40);
  ring.element.classList.add('is-looping');
  return ring.element;
}

function renderNotFound(host) {
  document.title = t('share.pageTitleNotFound');
  clearChildren(host);
  host.appendChild(
    el(
      'section',
      { class: 'state-card' },
      el('p', { class: 'state-code mono' }, '404'),
      el('h1', { class: 'state-title' }, t('share.notFoundTitle')),
      el('p', { class: 'state-body' }, t('share.notFoundBody')),
      el('div', { class: 'state-actions' }, el('a', { class: 'btn btn-primary', href: '/' }, t('share.backHome'))),
    ),
  );
}

function renderFailed(host, data) {
  const beatmapHeading = formatBeatmapHeading(data?.beatmap);
  document.title = beatmapHeading
    ? `${beatmapHeading} · ${t('brand.name')}`
    : `${t('share.failedTitle')} · ${t('brand.name')}`;

  clearChildren(host);
  const summaryParts = [];
  if (beatmapHeading) summaryParts.push(beatmapHeading);
  if (data?.replay?.player_name) summaryParts.push(t('share.playedBy', { player: data.replay.player_name }));

  host.appendChild(
    el(
      'section',
      { class: 'state-card' },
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
    ? `${t('status.rendering')}: ${heading} · ${t('brand.name')}`
    : `${t('status.rendering')} · ${t('brand.name')}`;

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
  const title = beatmap.title || '';
  const version = beatmap.version || '';
  const player = replay.player_name || t('recent.unknownPlayer');

  if (artist && title && version) {
    document.title = t('share.pageTitle', { artist, title, version, player });
  } else {
    document.title = `${formatBeatmapHeading(beatmap) || player} · ${t('brand.name')}`;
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

  // 2. Side panel: the play, the actions, the score
  const copyLabel = el('span', null, t('share.copyLink'));
  const copyBtn = el(
    'button',
    {
      type: 'button',
      class: 'btn btn-quiet',
      id: 'copy-link-btn',
      onClick: async () => {
        try {
          await copyToClipboard(absoluteShareUrl);
          copyLabel.textContent = t('share.copiedLink');
        } catch {
          copyLabel.textContent = t('share.copyFailed');
        }
        setTimeout(() => {
          copyLabel.textContent = t('share.copyLink');
        }, 2200);
      },
    },
    icon('link'),
    copyLabel,
  );

  const grade = normalizeGrade(result.grade);
  const starsText = formatStars(beatmap.stars);
  const mods = Array.isArray(replay.mods) ? replay.mods : [];
  const playedDate = formatDate(replay.played_at || data.created_at);
  const headingText = formatBeatmapHeading(beatmap) || player;

  const mapSub = [];
  if (beatmap.creator) mapSub.push(t('share.mappedBy', { creator: beatmap.creator }));
  if (starsText) mapSub.push(starsText);

  const byLine = [
    t('share.playedBy', { player }),
    mods.length > 0 ? mods.join('') : t('share.noMods'),
    playedDate,
  ].filter(Boolean);

  const accVal = typeof stats.accuracy === 'number' ? stats.accuracy : replay.accuracy;
  const maxComboVal = typeof stats.max_combo === 'number' ? stats.max_combo : replay.max_combo;
  const scoreVal = typeof replay.score === 'number' ? replay.score : stats.score;

  const figure = (label, value, cls = '') => el(
    'div',
    { class: `score-figure ${cls}`.trim() },
    el('dt', null, label),
    el('dd', { class: 'mono' }, value),
  );

  const side = el(
    'section',
    { class: 'side-panel share-side' },
    el(
      'div',
      { class: 'play-head' },
      grade
        ? el('span', { class: `grade grade-lg ${grade.cls}`, title: t('share.grade', { grade: grade.title }), role: 'img', 'aria-label': t('share.grade', { grade: grade.title }) }, grade.label)
        : null,
      el(
        'div',
        { class: 'play-head-text' },
        el('h1', { class: 'play-title' }, headingText),
        mapSub.length > 0 ? el('p', { class: 'play-sub' }, mapSub.join(' · ')) : null,
      ),
    ),
    el('p', { class: 'play-by' }, byLine.join(' · ')),
    el(
      'dl',
      { class: 'score-figures' },
      figure(t('share.statPp'), typeof result.pp === 'number' ? formatPp(result.pp) : '—', 'is-key'),
      figure(t('share.statAccuracy'), formatAccuracy(accVal)),
      figure(t('share.statCombo'), typeof maxComboVal === 'number' ? `${formatNumber(maxComboVal)}×` : '—'),
      figure(t('share.statScore'), formatNumber(scoreVal)),
    ),
    el(
      'div',
      { class: 'share-actions' },
      el(
        'a',
        { class: 'btn btn-primary', href: videoUrl, download: `${data.id}.mp4` },
        icon('download'),
        el('span', null, t('share.downloadVideo')),
      ),
      copyBtn,
    ),
    el(
      'p',
      { class: 'share-links' },
      el('a', { class: 'quiet-link', href: replayUrl, download: true }, icon('file'), el('span', null, t('share.downloadReplay'))),
      data.beatmap_url
        ? el(
          'a',
          { class: 'quiet-link', href: data.beatmap_url, target: '_blank', rel: 'noopener noreferrer' },
          icon('external'),
          el('span', null, t('share.openBeatmap')),
        )
        : null,
    ),
  );

  // 3. Below: hit results and how the video was made
  const n300 = typeof stats.n300 === 'number' ? stats.n300 : (replay.n300 ?? 0);
  const n100 = typeof stats.n100 === 'number' ? stats.n100 : (replay.n100 ?? 0);
  const n50 = typeof stats.n50 === 'number' ? stats.n50 : (replay.n50 ?? 0);
  const nmiss = typeof stats.nmiss === 'number' ? stats.nmiss : (replay.nmiss ?? 0);
  const totalHits = Math.max(1, n300 + n100 + n50 + nmiss);
  const judgments = [
    ['300', t('share.j300'), n300],
    ['100', t('share.j100'), n100],
    ['50', t('share.j50'), n50],
    ['miss', t('share.jMiss'), nmiss],
  ];

  const judgmentBlock = el(
    'section',
    { class: 'judgments', 'aria-label': t('share.judgmentsAria') },
    el(
      'div',
      { class: 'judgment-bar', 'aria-hidden': 'true' },
      ...judgments.filter(([, , n]) => n > 0).map(([k, , n]) => el('span', { class: `j-seg j-${k}`, style: `flex-grow:${n / totalHits}` })),
    ),
    el(
      'dl',
      { class: 'judgment-list' },
      ...judgments.map(([k, label, n]) => el(
        'div',
        { class: 'judgment-item' },
        el('dt', null, el('span', { class: `j-dot j-${k}`, 'aria-hidden': 'true' }), label),
        el('dd', { class: 'mono' }, formatNumber(n)),
      )),
    ),
  );

  const specs = [];
  if (result.width && result.height) {
    specs.push([t('share.detailsVideo'), `${result.width} × ${result.height}${result.fps ? ` · ${t('options.fpsUnit', { fps: result.fps })}` : ''}`]);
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
    specs.push([t('share.detailsRenderTime'), `${formatDecimal(data.elapsed_s, 1)} s`]);
  }

  const below = el(
    'div',
    { class: 'share-below' },
    judgmentBlock,
    el(
      'section',
      { class: 'specs' },
      specs.length > 0
        ? el(
          'dl',
          { class: 'specs-list' },
          ...specs.map(([k, v]) => el('div', { class: 'spec' }, el('dt', null, k), el('dd', { class: 'mono' }, v))),
        )
        : null,
      el('a', { class: 'btn btn-quiet btn-sm', href: '/' }, t('share.renderYourOwn')),
    ),
  );

  if (playerStage.parentNode !== host) host.appendChild(playerStage);
  host.appendChild(side);
  host.appendChild(below);
}

async function init() {
  applyStaticStrings();
  setupLangSwitch(qs('#lang-switch'));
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
      { class: 'state-card' },
      loadingRing(),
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
