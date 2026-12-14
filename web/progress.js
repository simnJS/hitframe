/**
 * Reusable live render progress card component (shared by home and share pages).
 * Subscribes via SSE (`/api/renders/{id}/events`) with automatic polling fallback.
 */

import { subscribeRender } from '/static/api.js';
import { createLivePlayer } from '/static/live-player.js';
import { t, formatApiError } from '/static/i18n.js';
import {
  clearChildren,
  el,
  formatBeatmapHeading,
  formatEta,
} from '/static/format.js';

const PIPELINE_STAGES = ['preparing', 'simulating', 'audio', 'rendering', 'finalizing'];

function stageIndex(stage) {
  if (stage === 'done') return PIPELINE_STAGES.length;
  return PIPELINE_STAGES.indexOf(stage);
}

function titleForStatus(status) {
  switch (status) {
    case 'queued':
      return t('progress.titleQueued');
    case 'downloading':
      return t('progress.titleDownloading');
    case 'rendering':
      return t('progress.titleRendering');
    case 'done':
      return t('progress.titleDone');
    case 'failed':
      return t('progress.titleFailed');
    default:
      return t('progress.titleRendering');
  }
}

function formatQueuePos(data) {
  if (data.status !== 'queued') return t('progress.dash');
  if (typeof data.queue_position !== 'number' || !Number.isFinite(data.queue_position)) {
    return t('progress.queueNext');
  }
  if (data.queue_position <= 0) return t('progress.queueNext');
  return t('progress.queueAhead', { count: data.queue_position });
}

function formatStageLabel(data) {
  if (data.status === 'rendering' && data.stage) {
    return t(`stage.${data.stage}`);
  }
  if (data.status) {
    return t(`status.${data.status}`);
  }
  return t('progress.dash');
}

/**
 * Mounts a live progress card into `container` and subscribes to `renderId`.
 * With `player`, a live player above the card plays the video while it
 * renders (see live-player.js).
 * Returns `{ update(data), destroy(), player, takePlayer() }`.
 */
export function mountProgressCard(
  container,
  {
    renderId,
    initialData = null,
    showShareLink = false,
    player: withPlayer = false,
    onDone = null,
    onFailed = null,
    onReset = null,
    onNotFound = null,
  },
) {
  clearChildren(container);

  let player = withPlayer ? createLivePlayer() : null;
  if (player) container.appendChild(player.element);

  const liveDot = el('span', { class: 'live-dot', 'aria-hidden': 'true' });
  const modeText = el('span', null, t('progress.live'));
  const liveBadge = el('span', { class: 'live-pill' }, liveDot, modeText);

  const statusPill = el('span', { class: 'status-pill status-queued' }, t('status.queued'));
  const heading = el('h2', { class: 'progress-heading' }, t('progress.titleQueued'));
  const subtitle = el('p', { class: 'progress-subtitle', hidden: true });
  const modsWrap = el('div', { class: 'mod-list progress-mods', hidden: true });

  const pctBig = el('div', { class: 'progress-pct mono' }, '0%');
  const barFill = el('div', { class: 'progress-bar-fill' });
  const barTrack = el(
    'div',
    {
      class: 'progress-bar-track is-indeterminate',
      role: 'progressbar',
      'aria-valuemin': '0',
      'aria-valuemax': '100',
      'aria-valuenow': '0',
      'aria-label': t('progress.metricProgress'),
    },
    barFill,
  );

  // Stage pipeline stepper
  const stepNodes = new Map();
  const stepper = el(
    'ol',
    { class: 'stage-stepper', 'aria-label': t('progress.metricStage') },
    ...PIPELINE_STAGES.map((key) => {
      const item = el(
        'li',
        { class: 'stage-step' },
        el('span', { class: 'stage-dot', 'aria-hidden': 'true' }),
        el('span', { class: 'stage-label' }, t(`stage.${key}`)),
      );
      stepNodes.set(key, item);
      return item;
    }),
  );

  // Metrics
  const valQueue = el('dd', { class: 'metric-value mono' }, t('progress.dash'));
  const valStage = el('dd', { class: 'metric-value' }, t('status.queued'));
  const valFps = el('dd', { class: 'metric-value mono' }, t('progress.dash'));
  const valEta = el('dd', { class: 'metric-value mono' }, t('progress.dash'));

  const metrics = el(
    'dl',
    { class: 'progress-metrics' },
    el('div', { class: 'metric-tile' }, el('dt', { class: 'metric-label' }, t('progress.metricQueue')), valQueue),
    el('div', { class: 'metric-tile' }, el('dt', { class: 'metric-label' }, t('progress.metricStage')), valStage),
    el('div', { class: 'metric-tile' }, el('dt', { class: 'metric-label' }, t('progress.metricSpeed')), valFps),
    el('div', { class: 'metric-tile' }, el('dt', { class: 'metric-label' }, t('progress.metricEta')), valEta),
  );

  const errorBox = el('div', { class: 'alert alert-error progress-error', role: 'alert', hidden: true });
  const noteBox = el('p', { class: 'progress-note', hidden: true });

  const actions = el('div', { class: 'progress-actions' });
  const shareHref = `/v/${encodeURIComponent(renderId)}`;
  const shareBtn = showShareLink
    ? el('a', { class: 'btn btn-secondary', href: shareHref }, t('progress.openShare'))
    : null;
  const resetBtn = onReset
    ? el('button', { type: 'button', class: 'btn btn-ghost', hidden: true, onClick: () => onReset() }, t('progress.renderAnother'))
    : el('a', { class: 'btn btn-secondary', href: '/', hidden: true }, t('progress.renderAnother'));

  const downloadBtn = el(
    'a',
    { class: 'btn btn-primary', href: `/media/${encodeURIComponent(renderId)}.mp4`, download: `${renderId}.mp4`, hidden: true },
    t('progress.downloadVideo'),
  );

  actions.appendChild(downloadBtn);
  if (shareBtn) actions.appendChild(shareBtn);
  actions.appendChild(resetBtn);

  const card = el(
    'section',
    { class: 'card progress-card', 'aria-live': 'polite' },
    el(
      'div',
      { class: 'progress-top' },
      el('div', { class: 'progress-badges' }, statusPill, liveBadge),
      pctBig,
    ),
    el('div', { class: 'progress-meta' }, heading, subtitle, modsWrap),
    barTrack,
    stepper,
    metrics,
    errorBox,
    noteBox,
    actions,
  );

  container.appendChild(card);

  let completedNotified = false;
  let failedNotified = false;

  const update = (data) => {
    if (!data) return;
    player?.update(data);
    const status = data.status || 'queued';
    const pct = typeof data.progress === 'number' && Number.isFinite(data.progress)
      ? Math.max(0, Math.min(100, Math.round(data.progress * 100)))
      : status === 'done'
        ? 100
        : 0;

    statusPill.textContent = t(`status.${status}`);
    statusPill.className = `status-pill status-${status}`;
    heading.textContent = titleForStatus(status);

    // Beatmap & player info once available
    const mapHeading = formatBeatmapHeading(data.beatmap);
    const playerName = data.replay?.player_name;
    const parts = [];
    if (mapHeading) parts.push(mapHeading);
    if (playerName) parts.push(t('recent.byPlayer', { player: playerName }));
    if (parts.length > 0) {
      subtitle.textContent = parts.join(' · ');
      subtitle.hidden = false;
    }

    const mods = Array.isArray(data.replay?.mods) ? data.replay.mods : [];
    if (mods.length > 0) {
      clearChildren(modsWrap);
      for (const mod of mods) {
        modsWrap.appendChild(el('span', { class: 'mod-chip' }, mod));
      }
      modsWrap.hidden = false;
    }

    // Progress bar
    pctBig.textContent = `${pct}%`;
    barFill.style.width = `${pct}%`;
    barTrack.setAttribute('aria-valuenow', String(pct));
    const indeterminate = (status === 'queued' || status === 'downloading') && pct === 0;
    barTrack.classList.toggle('is-indeterminate', indeterminate);
    barTrack.classList.toggle('is-failed', status === 'failed');
    barTrack.classList.toggle('is-done', status === 'done');

    // Stepper
    const activeIdx = status === 'done'
      ? PIPELINE_STAGES.length
      : status === 'rendering'
        ? stageIndex(data.stage)
        : -1;
    PIPELINE_STAGES.forEach((key, idx) => {
      const node = stepNodes.get(key);
      if (!node) return;
      node.classList.toggle('is-complete', activeIdx > idx);
      node.classList.toggle('is-active', status === 'rendering' && activeIdx === idx);
    });

    // Metrics
    valQueue.textContent = formatQueuePos(data);
    valStage.textContent = formatStageLabel(data);
    valFps.textContent =
      typeof data.render_fps === 'number' && data.render_fps > 0 && status === 'rendering'
        ? t('progress.fpsValue', { fps: Math.round(data.render_fps) })
        : t('progress.dash');
    valEta.textContent =
      status === 'rendering' && typeof data.eta_s === 'number' && Number.isFinite(data.eta_s)
        ? formatEta(data.eta_s)
        : t('progress.dash');

    if (status === 'done') {
      liveBadge.hidden = true;
      errorBox.hidden = true;
      if (player?.hasStarted()) {
        // The viewer is watching here: stay, and offer the download.
        if (data.video_url) downloadBtn.href = data.video_url;
        downloadBtn.hidden = false;
        resetBtn.hidden = false;
        noteBox.textContent = t('progress.watchingDone');
        noteBox.hidden = false;
      } else if (showShareLink) {
        noteBox.textContent = t('progress.redirecting');
        noteBox.hidden = false;
      }
      if (!completedNotified) {
        completedNotified = true;
        onDone?.(data);
      }
    } else if (status === 'failed') {
      liveBadge.hidden = true;
      errorBox.textContent = formatApiError(data.error) || t('share.failedFallback');
      errorBox.hidden = false;
      resetBtn.hidden = false;
      if (!failedNotified) {
        failedNotified = true;
        onFailed?.(data);
      }
    } else {
      liveBadge.hidden = false;
      errorBox.hidden = true;
      noteBox.hidden = true;
      resetBtn.hidden = true;
    }
  };

  if (initialData) {
    update(initialData);
  }

  let unsubscribe = null;
  if (!initialData || (initialData.status !== 'done' && initialData.status !== 'failed')) {
    unsubscribe = subscribeRender(renderId, {
      onStatus: update,
      onModeChange: (mode) => {
        modeText.textContent = mode === 'polling' ? t('progress.polling') : t('progress.live');
        liveBadge.classList.toggle('is-polling', mode === 'polling');
      },
      onError: (err) => {
        if (err && err.status === 404) {
          onNotFound?.();
        }
      },
    });
  }

  return {
    update,
    get player() {
      return player;
    },
    /** Hand the live player over to the caller (it keeps playing; destroy() leaves it alone). */
    takePlayer() {
      const taken = player;
      player = null;
      return taken;
    },
    destroy() {
      if (unsubscribe) {
        unsubscribe();
        unsubscribe = null;
      }
      if (player) {
        player.destroy();
        player.element.remove();
        player = null;
      }
    },
  };
}
