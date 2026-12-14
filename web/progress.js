/**
 * Live render progress panel (shared by the home and share pages).
 * Subscribes via SSE (`/api/renders/{id}/events`) with automatic polling
 * fallback. Progress is drawn as an approach circle closing in on a hit
 * circle (icons.js `approachRing`).
 */

import { subscribeRender } from '/static/api.js';
import { createLivePlayer } from '/static/live-player.js';
import { formatApiError, t } from '/static/i18n.js';
import { approachRing, icon } from '/static/icons.js';
import {
  clearChildren,
  el,
  formatBeatmapHeading,
  formatEta,
  formatNumber,
  formatPercent,
} from '/static/format.js';

const PIPELINE_STAGES = ['preparing', 'simulating', 'audio', 'rendering', 'finalizing'];

function titleForStatus(status) {
  switch (status) {
    case 'queued':
      return t('progress.titleQueued');
    case 'downloading':
      return t('progress.titleDownloading');
    case 'done':
      return t('progress.titleDone');
    case 'failed':
      return t('progress.titleFailed');
    default:
      return t('progress.titleRendering');
  }
}

function queueText(data) {
  if (data.status !== 'queued') return null;
  if (typeof data.queue_position !== 'number' || !Number.isFinite(data.queue_position) || data.queue_position <= 0) {
    return t('progress.queueNext');
  }
  return t('progress.queueAhead', { count: data.queue_position });
}

/**
 * Mounts the progress panel into `container` (a `.stage-layout`) and
 * subscribes to `renderId`. With `player`, a live player next to it plays the
 * video while it renders (see live-player.js).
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

  const ring = approachRing(56);
  ring.set(null);
  const pctText = el('span', { class: 'progress-pct mono' }, formatPercent(0));
  const meter = el(
    'div',
    {
      class: 'progress-meter',
      role: 'progressbar',
      'aria-valuemin': '0',
      'aria-valuemax': '100',
      'aria-valuenow': '0',
      'aria-label': t('progress.aria'),
    },
    ring.element,
  );
  const heading = el('h2', { class: 'progress-heading' }, t('progress.titleQueued'));
  const mapLine = el('p', { class: 'progress-map', hidden: true });
  const playerLine = el('p', { class: 'progress-player', hidden: true });

  const stepNodes = new Map();
  const stepper = el(
    'ol',
    { class: 'stage-list', 'aria-label': t('progress.stagesAria') },
    ...PIPELINE_STAGES.map((key) => {
      const item = el(
        'li',
        { class: 'stage' },
        el('span', { class: 'stage-mark', 'aria-hidden': 'true' }, icon('check', 14)),
        el('span', null, t(`stage.${key}`)),
      );
      stepNodes.set(key, item);
      return item;
    }),
  );

  const facts = el('p', { class: 'progress-facts mono', hidden: true });
  const modeText = el('span', { class: 'progress-mode' }, t('progress.live'));
  const errorBox = el('div', { class: 'alert alert-error', role: 'alert', hidden: true });
  const noteBox = el('p', { class: 'progress-note', hidden: true });

  const shareHref = `/v/${encodeURIComponent(renderId)}`;
  const downloadBtn = el(
    'a',
    { class: 'btn btn-primary', href: `/media/${encodeURIComponent(renderId)}.mp4`, download: `${renderId}.mp4`, hidden: true },
    icon('download'),
    el('span', null, t('progress.downloadVideo')),
  );
  const shareBtn = showShareLink
    ? el('a', { class: 'btn btn-quiet', href: shareHref }, t('progress.openShare'))
    : null;
  const resetBtn = onReset
    ? el('button', { type: 'button', class: 'text-btn', hidden: true, onClick: () => onReset() }, t('progress.renderAnother'))
    : el('a', { class: 'text-btn', href: '/', hidden: true }, t('progress.renderAnother'));
  const actions = el('div', { class: 'progress-actions' }, downloadBtn, shareBtn, resetBtn);

  const card = el(
    'section',
    { class: 'side-panel progress-card', 'aria-live': 'polite' },
    el(
      'div',
      { class: 'progress-top' },
      meter,
      el('div', { class: 'progress-headline' }, heading, el('div', { class: 'progress-sub' }, pctText, modeText)),
    ),
    el('div', { class: 'progress-play' }, mapLine, playerLine),
    stepper,
    facts,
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

    heading.textContent = titleForStatus(status);
    card.dataset.status = status;

    const mapHeading = formatBeatmapHeading(data.beatmap);
    if (mapHeading) {
      mapLine.textContent = mapHeading;
      mapLine.hidden = false;
    }
    const playerName = data.replay?.player_name;
    if (playerName) {
      const mods = Array.isArray(data.replay?.mods) ? data.replay.mods : [];
      playerLine.textContent = [t('share.playedBy', { player: playerName }), mods.join('')].filter(Boolean).join(' · ');
      playerLine.hidden = false;
    }

    pctText.textContent = formatPercent(pct);
    meter.setAttribute('aria-valuenow', String(pct));
    const waiting = (status === 'queued' || status === 'downloading') && pct === 0;
    ring.set(waiting ? null : pct / 100);

    const activeIdx = status === 'done'
      ? PIPELINE_STAGES.length
      : status === 'rendering'
        ? PIPELINE_STAGES.indexOf(data.stage)
        : -1;
    PIPELINE_STAGES.forEach((key, idx) => {
      const node = stepNodes.get(key);
      node.classList.toggle('is-complete', activeIdx > idx);
      node.classList.toggle('is-active', status === 'rendering' && activeIdx === idx);
    });

    const factParts = [];
    const queue = queueText(data);
    if (queue) factParts.push(queue);
    if (status === 'rendering' && typeof data.render_fps === 'number' && data.render_fps > 0) {
      factParts.push(t('progress.speed', { fps: formatNumber(Math.round(data.render_fps)) }));
    }
    if (status === 'rendering' && typeof data.eta_s === 'number' && Number.isFinite(data.eta_s)) {
      factParts.push(t('progress.eta', { eta: formatEta(data.eta_s) }));
    }
    facts.textContent = factParts.join(' · ');
    facts.hidden = factParts.length === 0;

    if (status === 'done') {
      modeText.hidden = true;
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
      modeText.hidden = true;
      errorBox.textContent = formatApiError(data.error) || t('share.failedFallback');
      errorBox.hidden = false;
      resetBtn.hidden = false;
      if (shareBtn) shareBtn.hidden = true;
      if (!failedNotified) {
        failedNotified = true;
        onFailed?.(data);
      }
    } else {
      modeText.hidden = false;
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
