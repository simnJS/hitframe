/**
 * API client for `docs/api.md`.
 */

import { t } from '/static/i18n.js';

export const MAX_REPLAY_BYTES = 10 * 1024 * 1024;
export const MAX_BEATMAP_BYTES = 200 * 1024 * 1024;
export const MAX_SKIN_BYTES = 100 * 1024 * 1024;

export class ApiError extends Error {
  constructor(status, code, message) {
    super(message || code || 'API error');
    this.name = 'ApiError';
    this.status = status;
    this.code = code || 'unknown';
  }
}

async function parseResponse(res) {
  const contentType = res.headers.get('content-type') || '';
  const isJson = contentType.includes('application/json');
  let body = null;
  try {
    body = isJson ? await res.json() : await res.text();
  } catch {
    body = null;
  }

  if (!res.ok) {
    if (body && typeof body === 'object') {
      throw new ApiError(res.status, body.error || (res.status === 404 ? 'not_found' : 'internal'), body.message);
    }
    const fallbackCode = res.status === 404 ? 'not_found' : res.status === 413 ? 'too_large' : 'internal';
    throw new ApiError(res.status, fallbackCode, typeof body === 'string' && body.trim() ? body.trim() : t(`error.${fallbackCode}`));
  }

  return body;
}

async function apiFetch(url, init) {
  let res;
  try {
    res = await fetch(url, init);
  } catch {
    throw new ApiError(0, 'network', t('error.network'));
  }
  return parseResponse(res);
}

export async function fetchSkins() {
  const data = await apiFetch('/api/skins', { headers: { Accept: 'application/json' } });
  return Array.isArray(data?.skins) ? data.skins : [];
}

export async function uploadSkin(file) {
  const form = new FormData();
  form.append('skin', file);
  return apiFetch('/api/skins', {
    method: 'POST',
    body: form,
    headers: { Accept: 'application/json' },
  });
}

export async function createRender({ replayFile, replayUrl, beatmapFile, skinId, options }) {
  const form = new FormData();
  if (replayFile) {
    form.append('replay', replayFile);
  } else if (replayUrl) {
    form.append('replay_url', replayUrl);
  }
  if (beatmapFile) {
    form.append('beatmap', beatmapFile);
  }
  if (skinId) {
    form.append('skin_id', skinId);
  }
  if (options) {
    form.append('options', JSON.stringify(options));
  }
  return apiFetch('/api/renders', {
    method: 'POST',
    body: form,
    headers: { Accept: 'application/json' },
  });
}

export async function fetchRender(id) {
  return apiFetch(`/api/renders/${encodeURIComponent(id)}`, {
    headers: { Accept: 'application/json' },
  });
}

export async function fetchRecentRenders({ limit = 24, before = null } = {}) {
  const params = new URLSearchParams();
  params.set('limit', String(limit));
  if (before != null) {
    params.set('before', String(before));
  }
  const data = await apiFetch(`/api/renders?${params.toString()}`, {
    headers: { Accept: 'application/json' },
  });
  return Array.isArray(data?.renders) ? data.renders : [];
}

export async function fetchStats() {
  return apiFetch('/api/stats', { headers: { Accept: 'application/json' } });
}

/**
 * Subscribe to live status updates via SSE (`/api/renders/{id}/events`) with
 * automatic polling fallback to `GET /api/renders/{id}`.
 * Returns a cleanup function.
 */
export function subscribeRender(id, { onStatus, onError, onModeChange } = {}) {
  let closed = false;
  let eventSource = null;
  let pollTimer = null;
  let sseFailures = 0;

  const isTerminal = (status) => status === 'done' || status === 'failed';

  const stop = () => {
    closed = true;
    if (eventSource) {
      eventSource.close();
      eventSource = null;
    }
    if (pollTimer) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  };

  const handlePayload = (payload) => {
    if (closed || !payload) return;
    onStatus?.(payload);
    if (isTerminal(payload.status)) {
      stop();
    }
  };

  const startPolling = () => {
    if (closed) return;
    if (eventSource) {
      eventSource.close();
      eventSource = null;
    }
    onModeChange?.('polling');

    const tick = async () => {
      if (closed) return;
      try {
        const data = await fetchRender(id);
        handlePayload(data);
        if (!closed) {
          pollTimer = setTimeout(tick, 1500);
        }
      } catch (err) {
        if (closed) return;
        if (err instanceof ApiError && err.status === 404) {
          stop();
          onError?.(err);
          return;
        }
        onError?.(err);
        pollTimer = setTimeout(tick, 3000);
      }
    };

    tick();
  };

  if (typeof window.EventSource === 'function') {
    onModeChange?.('sse');
    try {
      const es = new EventSource(`/api/renders/${encodeURIComponent(id)}/events`);
      eventSource = es;

      const onData = (ev) => {
        sseFailures = 0;
        try {
          const parsed = JSON.parse(ev.data);
          handlePayload(parsed);
        } catch {
          // Ignore malformed frame
        }
      };

      es.addEventListener('status', onData);
      es.onmessage = onData;
      es.onopen = () => {
        sseFailures = 0;
        onModeChange?.('sse');
      };
      es.onerror = () => {
        if (closed) return;
        sseFailures += 1;
        if (sseFailures >= 2 || es.readyState === EventSource.CLOSED) {
          startPolling();
        }
      };
    } catch {
      startPolling();
    }
  } else {
    startPolling();
  }

  return stop;
}
