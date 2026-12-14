/**
 * Formatting helpers and safe DOM construction utilities.
 */

import { getLang, getLocale, t } from '/static/i18n.js';

export function formatDuration(seconds) {
  if (typeof seconds !== 'number' || !Number.isFinite(seconds) || seconds < 0) {
    return '—';
  }
  const total = Math.round(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  }
  return `${m}:${String(s).padStart(2, '0')}`;
}

export function formatEta(seconds) {
  if (typeof seconds !== 'number' || !Number.isFinite(seconds) || seconds < 0) {
    return '—';
  }
  if (seconds < 1) return '<1 s';
  if (seconds < 60) return `${Math.round(seconds)} s`;
  const m = Math.floor(seconds / 60);
  const s = Math.round(seconds % 60);
  return `${m} min ${String(s).padStart(2, '0')} s`;
}

/** `value` with exactly `digits` decimals, in the page's locale. */
export function formatDecimal(value, digits = 2) {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—';
  return value.toLocaleString(getLocale(), { minimumFractionDigits: digits, maximumFractionDigits: digits });
}

export function formatPercent(value, digits = 0) {
  const text = formatDecimal(value, digits);
  return getLang() === 'fr' ? `${text}\u202f%` : `${text}%`;
}

export function formatBytes(bytes) {
  if (typeof bytes !== 'number' || !Number.isFinite(bytes) || bytes < 0) {
    return '—';
  }
  const fr = getLang() === 'fr';
  if (bytes < 1024) return `${bytes} ${fr ? 'o' : 'B'}`;
  const units = fr ? ['Ko', 'Mo', 'Go', 'To'] : ['KB', 'MB', 'GB', 'TB'];
  let val = bytes / 1024;
  let i = 0;
  while (val >= 1024 && i < units.length - 1) {
    val /= 1024;
    i += 1;
  }
  return `${formatDecimal(val, val >= 100 ? 0 : 1)} ${units[i]}`;
}

export function formatAccuracy(acc) {
  if (typeof acc !== 'number' || !Number.isFinite(acc)) return '—';
  return formatPercent(acc <= 1 ? acc * 100 : acc, 2);
}

export function formatNumber(n) {
  if (typeof n !== 'number' || !Number.isFinite(n)) return '—';
  return n.toLocaleString(getLocale());
}

/** One pp format everywhere: one decimal, a space, "pp". */
export function formatPp(pp) {
  if (typeof pp !== 'number' || !Number.isFinite(pp)) return '—';
  return `${formatDecimal(pp, 1)} pp`;
}

export function formatStars(stars) {
  if (typeof stars !== 'number' || !Number.isFinite(stars) || stars <= 0) return null;
  return `${formatDecimal(stars, 2)}★`;
}

export function formatResolutionShort(width, height, fps) {
  if (!height) return '';
  const label = height >= 2160 ? '4K' : `${height}p`;
  return fps ? `${label}${fps}` : label;
}

export function formatRelativeTime(unixSeconds) {
  if (typeof unixSeconds !== 'number' || !Number.isFinite(unixSeconds) || unixSeconds <= 0) {
    return '';
  }
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSeconds);
  if (diff < 60) return t('time.justNow');
  const rtf = new Intl.RelativeTimeFormat(getLocale(), { numeric: 'auto', style: 'short' });
  if (diff < 3600) return rtf.format(-Math.floor(diff / 60), 'minute');
  if (diff < 86400) return rtf.format(-Math.floor(diff / 3600), 'hour');
  if (diff < 86400 * 30) return rtf.format(-Math.floor(diff / 86400), 'day');
  return formatDate(unixSeconds);
}

export function formatDate(unixSeconds) {
  if (typeof unixSeconds !== 'number' || !Number.isFinite(unixSeconds) || unixSeconds <= 0) {
    return '';
  }
  const d = new Date(unixSeconds * 1000);
  return d.toLocaleDateString(getLocale(), { month: 'short', day: 'numeric', year: 'numeric' });
}

export function normalizeGrade(raw) {
  if (!raw || typeof raw !== 'string') return null;
  const g = raw.trim().toUpperCase();
  const map = {
    SSH: { label: 'SS', cls: 'grade-ssh', title: 'Silver SS' },
    XH: { label: 'SS', cls: 'grade-ssh', title: 'Silver SS' },
    SS: { label: 'SS', cls: 'grade-ss', title: 'SS' },
    X: { label: 'SS', cls: 'grade-ss', title: 'SS' },
    SH: { label: 'S', cls: 'grade-sh', title: 'Silver S' },
    S: { label: 'S', cls: 'grade-s', title: 'S' },
    A: { label: 'A', cls: 'grade-a', title: 'A' },
    B: { label: 'B', cls: 'grade-b', title: 'B' },
    C: { label: 'C', cls: 'grade-c', title: 'C' },
    D: { label: 'D', cls: 'grade-d', title: 'D' },
  };
  return map[g] || { label: g, cls: 'grade-d', title: g };
}

export function formatBeatmapHeading(beatmap) {
  if (!beatmap) return null;
  const artist = beatmap.artist || '';
  const title = beatmap.title || '';
  const version = beatmap.version || '';
  if (!artist && !title) return null;
  const main = artist && title ? `${artist} - ${title}` : (title || artist);
  return version ? `${main} [${version}]` : main;
}

/**
 * Safe DOM element builder (never uses innerHTML for untrusted text).
 */
export function el(tag, attrs = null, ...children) {
  const node = document.createElement(tag);
  if (attrs) {
    for (const [key, value] of Object.entries(attrs)) {
      if (value == null || value === false) continue;
      if (key === 'class') {
        node.className = value;
      } else if (key === 'dataset') {
        for (const [dk, dv] of Object.entries(value)) {
          if (dv != null) node.dataset[dk] = String(dv);
        }
      } else if (key.startsWith('on') && typeof value === 'function') {
        node.addEventListener(key.slice(2).toLowerCase(), value);
      } else if (key === 'checked' || key === 'disabled' || key === 'selected' || key === 'hidden') {
        node[key] = Boolean(value);
      } else if (value === true) {
        node.setAttribute(key, '');
      } else {
        node.setAttribute(key, String(value));
      }
    }
  }
  for (const child of children.flat()) {
    if (child == null || child === false) continue;
    if (typeof child === 'string' || typeof child === 'number') {
      node.appendChild(document.createTextNode(String(child)));
    } else {
      node.appendChild(child);
    }
  }
  return node;
}

export function clearChildren(node) {
  while (node.firstChild) {
    node.removeChild(node.firstChild);
  }
}
