/**
 * Progressive playback (docs/api.md, "Progressive playback"): plays the live
 * HLS stream (`stream_url`) of a render while it is still rendering, then
 * switches to the MP4 (`video_url`) once done, keeping the position.
 *
 * - hls.js (vendored, `/static/vendor/hls.js/`) where Media Source Extensions
 *   exist, the browser's own HLS support otherwise (iOS Safari).
 * - Starts only when the render can stay ahead of the playhead to the end:
 *   remaining render time + margin <= video time left after the position,
 *   with a few seconds already encoded ahead. Shows "starting in N s" before.
 * - Never lets the playhead reach the encoder: close to the live edge it
 *   pauses with a "rendering…" badge and resumes when it can play through.
 *
 * `createLivePlayer()` returns `{ element, video, update(status), hasStarted(),
 * isActive(), destroy() }`; feed it every status snapshot (SSE / polling).
 */

import { t } from '/static/i18n.js';
import { el } from '/static/format.js';
import { approachRing } from '/static/icons.js';

const HLS_MODULE = '/static/vendor/hls.js/hls.light.min.mjs';
/** Seconds encoded ahead of the playhead, and of slack on the remaining render time, to (re)start. */
const START_MARGIN_S = 3;
/** Pause when the encoder is less than this ahead of the playhead. */
const EDGE_LEAD_S = 1;
const TICK_MS = 250;
/** Window of encoder progress samples used to measure its speed. */
const RATE_WINDOW_MS = 10000;

let hlsModule = null;

function loadHls() {
  hlsModule ??= import(HLS_MODULE).then((module) => module.default).catch(() => null);
  return hlsModule;
}

function finite(value) {
  return typeof value === 'number' && Number.isFinite(value);
}

export function createLivePlayer() {
  const video = el('video', {
    class: 'share-video',
    // Controls appear once there is something to play (see render()).
    controls: false,
    playsinline: true,
    preload: 'auto',
    'aria-label': t('player.label'),
  });
  const overlayText = el('p', { class: 'live-overlay-text' });
  const waitRing = approachRing(40);
  waitRing.element.classList.add('is-looping');
  const overlay = el('div', { class: 'live-overlay' }, waitRing.element, overlayText);
  const badgeText = el('span', null);
  const badgeSpinner = el('span', { class: 'live-badge-spinner', 'aria-hidden': 'true', hidden: true });
  const badgeDot = el('span', { class: 'live-dot', 'aria-hidden': 'true' });
  const badge = el('div', { class: 'live-badge', hidden: true, role: 'status' }, badgeDot, badgeSpinner, badgeText);
  const unmute = el(
    'button',
    {
      type: 'button',
      class: 'live-unmute',
      hidden: true,
      onClick: () => {
        video.muted = false;
        unmute.hidden = true;
      },
    },
    t('player.unmute'),
  );
  // Shown from the start (with its waiting overlay) so the page does not jump when it starts.
  const element = el('div', { class: 'player-stage live-stage' }, video, overlay, badge, unmute);

  let status = null;
  let statusAt = 0;
  let destroyed = false;
  /** idle | loading | hls | native | mp4 */
  let mode = 'idle';
  let hls = null;
  let encodedEnd = 0;
  let streamEnded = false;
  const samples = [];
  /** waiting (never played) | playing | stalled (paused by us at the live edge) | paused (by the viewer) | switching */
  let phase = 'waiting';
  let started = false;
  let autoPausing = false;
  let blocked = false;
  let mp4Url = null;
  let hlsUnsupported = false;

  const isDone = () => status?.status === 'done';

  function noteEncoded(end, ended) {
    if (ended) streamEnded = true;
    if (!finite(end) || end <= encodedEnd) return;
    encodedEnd = end;
    // Sample the playlist when it grows only: it grows in steps.
    const now = performance.now();
    samples.push({ at: now, end });
    while (samples.length > 2 && now - samples[0].at > RATE_WINDOW_MS) samples.shift();
  }

  /** Video seconds encoded per wall second, measured on the playlist. */
  function observedRate() {
    if (samples.length < 3) return null;
    const first = samples[0];
    const last = samples[samples.length - 1];
    const span = (last.at - first.at) / 1000;
    if (span < 2) return null;
    // Not updated for longer than its usual step: the encoder is slower than that.
    const silent = (performance.now() - last.at) / 1000;
    const rate = (last.end - first.end) / span;
    return silent > (2 * span) / (samples.length - 1) ? Math.min(rate, (last.end - first.end) / (span + silent)) : rate;
  }

  function videoDuration() {
    if (finite(status?.video_duration_s) && status.video_duration_s > 0) return status.video_duration_s;
    return streamEnded ? encodedEnd : null;
  }

  /** Wall seconds until the stream is complete, or null when unknown. */
  function remainingRender() {
    if (streamEnded || isDone()) return 0;
    const duration = videoDuration();
    const estimates = [];
    if (finite(status?.eta_s)) {
      estimates.push(Math.max(0, status.eta_s - (performance.now() - statusAt) / 1000));
    } else if (status?.stage === 'finalizing') {
      estimates.push(0);
    }
    const rate = observedRate();
    if (rate != null && duration != null) {
      estimates.push(rate > 0.01 ? Math.max(0, duration - encodedEnd) / rate : Infinity);
    }
    // The slower estimate: stalling is worse than starting a bit later.
    return estimates.length > 0 ? Math.max(...estimates) : null;
  }

  function complete() {
    return streamEnded || isDone();
  }

  /** Whether playing from `position` reaches the end without catching up with the encoder. */
  function canPlayThrough(position) {
    if (complete()) return encodedEnd - position > 0.25 || isDone();
    const duration = videoDuration();
    const remaining = remainingRender();
    if (duration == null || remaining == null) return false;
    return encodedEnd - position >= START_MARGIN_S && remaining + START_MARGIN_S <= duration - position;
  }

  /** Seconds before `canPlayThrough` holds, or null when it cannot be estimated. */
  function startDelay(position) {
    const duration = videoDuration();
    const remaining = remainingRender();
    if (duration == null || remaining == null || !Number.isFinite(remaining)) return null;
    const slack = remaining + START_MARGIN_S - (duration - position);
    const rate = remaining > 0 ? Math.max(0, duration - encodedEnd) / remaining : Infinity;
    const lead = rate > 0 ? (START_MARGIN_S - (encodedEnd - position)) / rate : Infinity;
    return Math.max(0, slack, lead);
  }

  async function play() {
    blocked = false;
    try {
      await video.play();
    } catch (err) {
      if (err?.name !== 'NotAllowedError' || video.muted) {
        blocked = err?.name === 'NotAllowedError';
        return false;
      }
      // Autoplay with sound is blocked until the viewer interacts with the page: start muted.
      video.muted = true;
      try {
        await video.play();
        unmute.hidden = false;
      } catch {
        blocked = true;
        return false;
      }
    }
    return true;
  }

  function autoPause() {
    if (video.paused) return;
    autoPausing = true;
    video.pause();
  }

  function setOverlay(text) {
    overlay.hidden = text == null;
    if (text != null) overlayText.textContent = text;
  }

  function render() {
    video.controls = mode === 'hls' || mode === 'native' || mode === 'mp4';
    const pct = finite(status?.progress) ? Math.round(Math.max(0, Math.min(1, status.progress)) * 100) : 0;
    const live = mode === 'hls' || mode === 'native';
    if (live && !isDone() && started) {
      const stalled = phase === 'stalled';
      badge.hidden = false;
      badge.classList.toggle('is-stalled', stalled);
      badgeDot.hidden = stalled;
      badgeSpinner.hidden = !stalled;
      badgeText.textContent = stalled ? t('player.stalled', { pct }) : t('player.liveBadge', { pct });
    } else {
      badge.hidden = true;
    }

    if (started || mode === 'mp4') {
      setOverlay(null);
    } else if (blocked) {
      setOverlay(t('player.pressPlay'));
    } else if (mode === 'idle' && hlsUnsupported) {
      setOverlay(t('player.unsupported'));
    } else if (mode === 'idle' || mode === 'loading' || encodedEnd <= 0) {
      setOverlay(t('player.waitingFirst'));
    } else {
      const delay = startDelay(video.currentTime);
      if (delay == null) {
        setOverlay(t('player.startingSoon'));
      } else if (delay >= 1) {
        setOverlay(t('player.startingIn', { seconds: Math.ceil(delay) }));
      } else {
        setOverlay(t('player.starting'));
      }
    }
  }

  function tick() {
    if (destroyed) return;
    if (mode === 'native') {
      const ranges = video.seekable;
      if (ranges.length > 0) noteEncoded(ranges.end(ranges.length - 1), Number.isFinite(video.duration));
    }
    const live = mode === 'hls' || mode === 'native';
    if (live && phase !== 'switching') {
      const position = video.currentTime;
      if (phase === 'waiting' && encodedEnd > 0 && !blocked && canPlayThrough(position)) {
        phase = 'playing';
        started = true;
        play().then((ok) => {
          if (!ok && !destroyed && phase === 'playing' && video.paused) {
            phase = 'waiting';
            started = false;
          }
        });
      } else if (phase === 'playing' && !complete() && encodedEnd - position < EDGE_LEAD_S) {
        phase = 'stalled';
        autoPause();
      } else if (phase === 'stalled' && canPlayThrough(position)) {
        phase = 'playing';
        play();
      }
    }
    if (mp4Url && mode !== 'mp4' && phase !== 'playing' && phase !== 'switching') {
      switchToMp4();
    }
    render();
  }

  /** Replace the stream by the finished MP4 at the same position. */
  function switchToMp4() {
    if (!mp4Url || mode === 'mp4' || destroyed) return;
    const position = video.currentTime || 0;
    const resume = phase === 'stalled' || (phase === 'playing' && !video.paused);
    phase = 'switching';
    if (hls) {
      hls.destroy();
      hls = null;
    }
    mode = 'mp4';
    if (status?.thumbnail_url) video.poster = status.thumbnail_url;
    video.addEventListener(
      'loadedmetadata',
      () => {
        if (position > 0) video.currentTime = Math.min(position, video.duration || position);
        phase = resume ? 'playing' : started ? 'paused' : 'waiting';
        if (resume) play();
        render();
      },
      { once: true },
    );
    video.preload = started ? 'auto' : 'metadata';
    video.src = mp4Url;
    render();
  }

  async function attach(url) {
    mode = 'loading';
    const Hls = await loadHls();
    if (destroyed || mode !== 'loading') return;
    let created = null;
    if (Hls && Hls.isSupported()) {
      try {
        created = new Hls({
          startPosition: 0,
          // Report the encoded length as the duration (it grows), not a live "Infinity".
          liveDurationInfinity: false,
          // Never speed up towards the live edge (nor jump to it: liveMaxLatencyDuration* unset).
          maxLiveSyncPlaybackRate: 1,
          backBufferLength: 90,
        });
      } catch (err) {
        console.warn('hls.js unavailable', err);
      }
    }
    if (created) {
      hls = created;
      const onDetails = (_event, data) => {
        const details = data?.details;
        if (!details) return;
        const end = finite(details.edge) ? details.edge : details.totalduration;
        noteEncoded(end, details.live === false);
        render();
      };
      hls.on(Hls.Events.LEVEL_LOADED, onDetails);
      hls.on(Hls.Events.LEVEL_UPDATED, onDetails);
      hls.on(Hls.Events.ERROR, (_event, data) => {
        if (!data?.fatal || !hls) return;
        if (data.type === Hls.ErrorTypes.NETWORK_ERROR) {
          setTimeout(() => hls?.startLoad(), 1000);
        } else if (data.type === Hls.ErrorTypes.MEDIA_ERROR) {
          hls.recoverMediaError();
        } else {
          hls.destroy();
          hls = null;
          mode = 'idle';
          hlsUnsupported = true;
          render();
        }
      });
      mode = 'hls';
      hls.loadSource(url);
      hls.attachMedia(video);
    } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
      mode = 'native';
      video.addEventListener(
        'loadedmetadata',
        () => {
          // EVENT playlists may open at the live edge: start from the beginning.
          if (video.seekable.length > 0) video.currentTime = video.seekable.start(0);
        },
        { once: true },
      );
      video.src = url;
    } else {
      mode = 'idle';
      hlsUnsupported = true;
    }
    render();
  }

  video.addEventListener('pause', () => {
    if (autoPausing) {
      autoPausing = false;
      return;
    }
    if (phase === 'playing') phase = 'paused';
    if (mp4Url) switchToMp4();
  });
  video.addEventListener('play', () => {
    if (phase === 'switching') return;
    started = true;
    blocked = false;
    phase = 'playing';
    render();
  });
  video.addEventListener('seeking', () => {
    if (mp4Url && mode !== 'mp4' && phase !== 'switching') switchToMp4();
  });
  video.addEventListener('ended', () => {
    if (mp4Url) switchToMp4();
  });

  const timer = setInterval(tick, TICK_MS);

  function update(data) {
    if (!data || destroyed) return;
    status = data;
    statusAt = performance.now();
    // A failed render has nothing to play.
    element.hidden = data.status === 'failed' && mode === 'idle';
    if (data.stream_url && mode === 'idle' && !hlsUnsupported && !mp4Url) {
      attach(data.stream_url);
    }
    if (data.status === 'done' && data.video_url && !mp4Url) {
      mp4Url = data.video_url;
      // Nothing playing from the stream: take the MP4 now.
      if (mode !== 'hls' && mode !== 'native') {
        mode = 'idle';
        switchToMp4();
      }
    }
    tick();
  }

  return {
    element,
    video,
    update,
    /** The viewer has watched (or is watching) the video here. */
    hasStarted: () => started,
    /** Showing something: a stream or the MP4 switched from it. */
    isActive: () => mode !== 'idle' && mode !== 'loading',
    destroy() {
      destroyed = true;
      clearInterval(timer);
      if (hls) {
        hls.destroy();
        hls = null;
      }
      video.pause();
      video.removeAttribute('src');
      video.load();
    },
  };
}
