/**
 * Render settings on the home page, in two layers:
 * - Up front: video quality (resolution + fps), volume (music + hitsounds)
 *   and four style presets. The skin gallery sits above them (skin-gallery.js).
 * - "More settings": one disclosure with every other option, in five groups
 *   (background & objects, cursor, HUD, audio, video & encoding), each with a
 *   short line of help.
 * Every control is described once in `GROUPS` / the quick lists and built
 * from it; `syncUI()` writes the options back into every control.
 * The action bar shows what differs from the defaults, with a reset.
 */

import { t } from '/static/i18n.js';
import { clearChildren, el, formatDecimal, formatPercent } from '/static/format.js';
import { icon } from '/static/icons.js';
import {
  AUDIO_OFFSET_RANGE,
  CODEC_OPTIONS,
  DEFAULT_COMBO_PALETTE,
  FPS_OPTIONS,
  HUD_KEYS,
  MAX_COMBO_COLORS,
  MOTION_BLUR_OPTIONS,
  QUALITY_OPTIONS,
  RESOLUTION_PRESETS,
  RESULTS_SCREEN_OPTIONS,
  STYLE_PRESETS,
  allHud,
  applyPreset,
  defaultHud,
  defaultOptions,
  hexToRgb,
  resolutionIdFor,
  rgbToHex,
  summarizeChanges,
} from '/static/options.js';

const pct = (v) => formatPercent(v * 100);
const times = (v) => `${formatDecimal(Number(v), 2)}×`;
const ms = (v) => `${v > 0 ? '+' : ''}${Math.round(v)} ms`;

function getPath(obj, path) {
  return path.split('.').reduce((o, k) => (o == null ? o : o[k]), obj);
}

function setPath(obj, path, value) {
  const keys = path.split('.');
  const last = keys.pop();
  const target = keys.reduce((o, k) => o[k], obj);
  target[last] = value;
}

const sw = (path, key, extra = {}) => ({ type: 'switch', path, key, ...extra });
const range = (path, key, min, max, step, format, extra = {}) => ({
  type: 'range', path, key, min, max, step, format, ...extra,
});

const trailOff = (o) => !o.render.cursor_trail;

/** The "More settings" groups, in order. */
const GROUPS = [
  {
    id: 'objects',
    items: [
      { type: 'sub', key: 'background' },
      range('render.background_dim', 'bgDim', 0, 1, 0.05, pct),
      range('render.background_blur', 'bgBlur', 0, 1, 0.05, pct),
      sw('render.undim_in_breaks', 'undimBreaks'),
      range('render.break_dim', 'breakDim', 0, 1, 0.05, pct, { disabledIf: (o) => !o.render.undim_in_breaks }),
      sw('render.background_parallax', 'parallax'),
      sw('render.kiai_flash', 'kiaiFlash'),
      { type: 'sub', key: 'objects' },
      sw('render.approach_circles', 'approachCircles'),
      sw('render.combo_numbers', 'comboNumbers'),
      sw('render.slider_snaking_in', 'snakingIn'),
      sw('render.slider_snaking_out', 'snakingOut'),
      sw('render.follow_points', 'followPoints'),
      sw('render.hit_lighting', 'hitLighting'),
      sw('render.hit_judgments', 'hitJudgments'),
      sw('render.hide_300s', 'hide300s', { disabledIf: (o) => !o.render.hit_judgments }),
      sw('render.show_slider_breaks', 'sliderBreaks'),
      sw('render.objects_flash_to_beat', 'flashBeat'),
      { type: 'sub', key: 'colours' },
      sw('render.beatmap_colors', 'beatmapColors'),
      sw('render.objects_rainbow', 'objectsRainbow'),
      { type: 'combo' },
      { type: 'sub', key: 'playfield' },
      range('render.playfield_scale', 'playfieldScale', 0.5, 1.2, 0.05, times),
      sw('render.playfield_borders', 'playfieldBorders'),
    ],
  },
  {
    id: 'cursor',
    items: [
      sw('render.skin_cursor', 'skinCursor'),
      range('render.cursor_size', 'cursorSize', 0.5, 2, 0.05, times),
      sw('render.cursor_scale_to_cs', 'cursorCs'),
      sw('render.cursor_trail', 'cursorTrail'),
      range('render.cursor_trail_length', 'trailLength', 0.25, 4, 0.25, times, { disabledIf: trailOff }),
      sw('render.cursor_trail_glow', 'trailGlow', { disabledIf: trailOff }),
      sw('render.cursor_rainbow', 'cursorRainbow'),
      sw('render.cursor_ripples', 'cursorRipples'),
    ],
  },
  {
    id: 'hud',
    items: [
      { type: 'hud' },
      range('render.hud_scale', 'hudScale', 0.5, 2, 0.05, times),
    ],
  },
  {
    id: 'audio',
    items: [
      range('audio.master_volume', 'masterVolume', 0, 1, 0.05, pct),
      range('audio.audio_offset_ms', 'audioOffset', AUDIO_OFFSET_RANGE.min, AUDIO_OFFSET_RANGE.max, AUDIO_OFFSET_RANGE.step, ms),
      sw('audio.use_beatmap_hitsounds', 'mapHitsounds'),
      sw('audio.combo_break_sound', 'comboBreak'),
      sw('audio.slider_slide_sounds', 'sliderSlide'),
      sw('audio.spinner_sounds', 'spinnerSounds'),
      sw('audio.nightcore_beats', 'nightcoreBeats'),
      sw('audio.keep_pitch_on_rate_change', 'keepPitch'),
    ],
  },
  {
    id: 'video',
    items: [
      sw('skip_intro', 'skipIntro'),
      {
        type: 'segmented',
        path: 'render.results_screen_s',
        key: 'resultsScreen',
        options: () => RESULTS_SCREEN_OPTIONS.map((s) => ({
          value: s,
          label: s === 0 ? t('options.off') : t('options.seconds', { s }),
        })),
      },
      {
        type: 'segmented',
        path: 'render.motion_blur',
        key: 'motionBlur',
        options: () => MOTION_BLUR_OPTIONS.map((n) => ({
          value: n,
          label: n === 1 ? t('options.off') : `${n}×`,
        })),
        note: (o) => (o.render.motion_blur > 1 ? t('set.motionBlur.slow', { n: o.render.motion_blur }) : null),
      },
      {
        type: 'segmented',
        path: 'codec',
        key: 'codec',
        options: () => CODEC_OPTIONS.map((c) => ({ value: c, label: t(`options.codec.${c}`) })),
      },
      {
        type: 'segmented',
        path: 'quality',
        key: 'quality',
        options: () => QUALITY_OPTIONS.map((q) => ({ value: q, label: t(`options.quality.${q}`) })),
      },
      sw('hardware_encoding', 'hwEncoding'),
    ],
  },
];

const QUICK_QUALITY = [
  {
    type: 'segmented',
    key: 'resolution',
    get: (o) => resolutionIdFor(o.render.width, o.render.height),
    set: (o, id) => {
      const preset = RESOLUTION_PRESETS.find((p) => p.id === id);
      if (preset) {
        o.render.width = preset.width;
        o.render.height = preset.height;
      }
    },
    options: () => RESOLUTION_PRESETS.map((p) => ({ value: p.id, label: p.label })),
  },
  {
    type: 'segmented',
    path: 'render.fps',
    key: 'fps',
    options: () => FPS_OPTIONS.map((fps) => ({ value: fps, label: String(fps) })),
  },
];

const QUICK_VOLUME = [
  range('music_volume', 'musicVolume', 0, 1, 0.05, pct),
  range('hitsound_volume', 'hitsoundVolume', 0, 1, 0.05, pct),
];

let uid = 0;

export function createSettingsPanel(root, { getOptions, setOptions, onChange }) {
  const qs = (sel) => root.querySelector(sel);
  /** Functions writing the current options into each control. */
  const syncers = [];

  function commit(next) {
    setOptions(next);
    syncUI();
    onChange?.();
  }

  function update(mutator) {
    const opts = structuredClone(getOptions());
    mutator(opts);
    commit(opts);
  }

  const read = (item, o) => (item.get ? item.get(o) : getPath(o, item.path));
  const write = (item, o, v) => (item.set ? item.set(o, v) : setPath(o, item.path, v));

  function textBlock(item, labelFor) {
    const helpKey = `set.${item.key}.help`;
    const help = t(helpKey);
    return el(
      'div',
      { class: 'setting-text' },
      labelFor
        ? el('label', { class: 'setting-label', for: labelFor }, t(`set.${item.key}`))
        : el('span', { class: 'setting-label', id: `${labelFor || ''}lbl-${item.key}` }, t(`set.${item.key}`)),
      help !== helpKey ? el('span', { class: 'setting-help' }, help) : null,
    );
  }

  function buildSwitch(item) {
    const id = `opt-${item.key}-${(uid += 1)}`;
    const input = el('input', {
      type: 'checkbox',
      role: 'switch',
      class: 'switch',
      id,
      onChange: (ev) => update((o) => write(item, o, ev.target.checked)),
    });
    const row = el('div', { class: 'setting setting-switch' }, textBlock(item, id), input);
    syncers.push((o) => {
      input.checked = Boolean(read(item, o));
      const off = item.disabledIf ? item.disabledIf(o) : false;
      input.disabled = off;
      row.classList.toggle('is-disabled', off);
    });
    return row;
  }

  function buildRange(item) {
    const id = `opt-${item.key}-${(uid += 1)}`;
    const output = el('output', { class: 'setting-value mono', for: id });
    const input = el('input', {
      type: 'range',
      class: 'range',
      id,
      min: String(item.min),
      max: String(item.max),
      step: String(item.step),
      onInput: (ev) => update((o) => write(item, o, Number(ev.target.value))),
    });
    const row = el(
      'div',
      { class: 'setting setting-range' },
      el('div', { class: 'setting-head' }, textBlock(item, id), output),
      input,
    );
    syncers.push((o) => {
      const v = Number(read(item, o));
      if (Number(input.value) !== v) input.value = String(v);
      output.textContent = item.format(v);
      const fill = ((v - item.min) / (item.max - item.min)) * 100;
      input.style.setProperty('--fill', `${fill}%`);
      const off = item.disabledIf ? item.disabledIf(o) : false;
      input.disabled = off;
      row.classList.toggle('is-disabled', off);
    });
    return row;
  }

  function buildSegmented(item) {
    const labelId = `lbl-${item.key}-${(uid += 1)}`;
    const group = el('div', { class: 'segmented', role: 'group', 'aria-labelledby': labelId });
    for (const opt of item.options()) {
      group.appendChild(
        el(
          'button',
          {
            type: 'button',
            class: 'seg',
            dataset: { value: String(opt.value) },
            'aria-pressed': 'false',
            onClick: () => update((o) => write(item, o, opt.value)),
          },
          opt.label,
        ),
      );
    }
    const helpKey = `set.${item.key}.help`;
    const help = t(helpKey);
    const note = item.note ? el('p', { class: 'setting-note', hidden: true }) : null;
    const row = el(
      'div',
      { class: 'setting setting-segmented' },
      el(
        'div',
        { class: 'setting-text' },
        el('span', { class: 'setting-label', id: labelId }, t(`set.${item.key}`)),
        help !== helpKey ? el('span', { class: 'setting-help' }, help) : null,
      ),
      group,
      note,
    );
    syncers.push((o) => {
      const current = String(read(item, o));
      for (const btn of group.children) {
        const active = btn.dataset.value === current;
        btn.classList.toggle('is-active', active);
        btn.setAttribute('aria-pressed', active ? 'true' : 'false');
      }
      if (note) {
        const text = item.note(o);
        note.hidden = !text;
        note.textContent = text || '';
      }
    });
    return row;
  }

  function buildHud() {
    const chips = el('div', { class: 'chip-grid' });
    const boxes = new Map();
    for (const key of HUD_KEYS) {
      const id = `hud-${key}`;
      const box = el('input', {
        type: 'checkbox',
        id,
        onChange: (ev) => update((o) => { o.render.hud[key] = ev.target.checked; }),
      });
      boxes.set(key, box);
      chips.appendChild(el('label', { class: 'chip', for: id }, box, el('span', null, t(`hud.${key}`))));
    }
    const quick = (labelKey, hud) => el(
      'button',
      { type: 'button', class: 'text-btn', onClick: () => update((o) => { o.render.hud = hud(); }) },
      t(labelKey),
    );
    syncers.push((o) => {
      for (const [key, box] of boxes) box.checked = Boolean(o.render.hud[key]);
    });
    return el(
      'div',
      { class: 'setting setting-wide' },
      el(
        'div',
        { class: 'setting-head' },
        el(
          'div',
          { class: 'setting-text' },
          el('span', { class: 'setting-label' }, t('set.hudElements')),
          el('span', { class: 'setting-help' }, t('set.hudElements.help')),
        ),
        el(
          'div',
          { class: 'text-btn-row' },
          quick('set.hudAll', () => allHud(true)),
          quick('set.hudDefault', defaultHud),
          quick('set.hudNone', () => allHud(false)),
        ),
      ),
      chips,
    );
  }

  function buildCombo() {
    const list = el('div', { class: 'swatches' });
    const empty = el('span', { class: 'setting-help' }, t('set.comboColors.empty'));
    const addBtn = el(
      'button',
      {
        type: 'button',
        class: 'btn btn-quiet btn-sm',
        onClick: () => update((o) => {
          const colors = o.render.combo_colors;
          if (colors.length < MAX_COMBO_COLORS) colors.push([...DEFAULT_COMBO_PALETTE[colors.length % DEFAULT_COMBO_PALETTE.length]]);
        }),
      },
      icon('plus'),
      el('span', null, t('set.comboColors.add')),
    );
    const clearBtn = el(
      'button',
      { type: 'button', class: 'text-btn', onClick: () => update((o) => { o.render.combo_colors = []; }) },
      t('set.comboColors.clear'),
    );

    function rebuild(colors) {
      clearChildren(list);
      colors.forEach((rgb, index) => {
        const input = el('input', {
          type: 'color',
          class: 'swatch-input',
          value: rgbToHex(rgb),
          'aria-label': t('set.comboColors.picker', { index: index + 1 }),
          onInput: (ev) => update((o) => { o.render.combo_colors[index] = hexToRgb(ev.target.value); }),
        });
        list.appendChild(
          el(
            'div',
            { class: 'swatch' },
            input,
            el(
              'button',
              {
                type: 'button',
                class: 'icon-btn',
                'aria-label': t('set.comboColors.remove', { index: index + 1 }),
                onClick: () => update((o) => { o.render.combo_colors.splice(index, 1); }),
              },
              icon('x', 14),
            ),
          ),
        );
      });
    }

    syncers.push((o) => {
      const colors = o.render.combo_colors;
      const inputs = [...list.querySelectorAll('.swatch-input')];
      // Rebuild only on a count change, so a picker stays open while dragging.
      if (inputs.length !== colors.length) rebuild(colors);
      else inputs.forEach((inp, i) => { if (inp.value.toLowerCase() !== rgbToHex(colors[i])) inp.value = rgbToHex(colors[i]); });
      empty.hidden = colors.length > 0;
      clearBtn.hidden = colors.length === 0;
      addBtn.disabled = colors.length >= MAX_COMBO_COLORS;
    });

    return el(
      'div',
      { class: 'setting setting-wide' },
      el(
        'div',
        { class: 'setting-head' },
        el(
          'div',
          { class: 'setting-text' },
          el('span', { class: 'setting-label' }, t('set.comboColors')),
          el('span', { class: 'setting-help' }, t('set.comboColors.help')),
        ),
        clearBtn,
      ),
      el('div', { class: 'swatch-row' }, list, empty, addBtn),
    );
  }

  function buildItem(item) {
    switch (item.type) {
      case 'switch': return buildSwitch(item);
      case 'range': return buildRange(item);
      case 'segmented': return buildSegmented(item);
      case 'hud': return buildHud();
      case 'combo': return buildCombo();
      case 'sub': return el('h4', { class: 'settings-sub' }, t(`sub.${item.key}`));
      default: return null;
    }
  }

  // Style presets
  const presetsRow = qs('#style-presets');
  const presetNote = qs('#style-custom-note');
  const presetButtons = STYLE_PRESETS.map((preset) => el(
    'button',
    {
      type: 'button',
      class: 'preset',
      'aria-pressed': 'false',
      dataset: { preset: preset.id },
      onClick: () => commit(applyPreset(getOptions(), preset.id)),
    },
    el('span', { class: 'preset-name' }, t(`style.${preset.id}`)),
    el('span', { class: 'preset-desc' }, t(`style.${preset.id}.desc`)),
  ));
  clearChildren(presetsRow);
  presetsRow.append(...presetButtons);

  // Up-front quality + volume
  const qualityHost = qs('#quality-controls');
  clearChildren(qualityHost);
  qualityHost.append(...QUICK_QUALITY.map(buildItem));
  const volumeHost = qs('#volume-controls');
  clearChildren(volumeHost);
  volumeHost.append(...QUICK_VOLUME.map(buildItem));

  // More settings
  const moreBody = qs('#more-settings-body');
  const groupCounts = new Map();
  clearChildren(moreBody);
  for (const group of GROUPS) {
    const count = el('span', { class: 'group-count mono', hidden: true });
    groupCounts.set(group.id, count);
    moreBody.appendChild(
      el(
        'section',
        { class: 'settings-group', 'aria-labelledby': `group-${group.id}` },
        el(
          'header',
          { class: 'settings-group-head' },
          el('h3', { class: 'settings-group-title', id: `group-${group.id}` }, t(`group.${group.id}`), count),
          el('p', { class: 'settings-group-sub' }, t(`group.${group.id}.sub`)),
        ),
        el('div', { class: 'settings-list' }, ...group.items.map(buildItem)),
      ),
    );
  }

  // Summary + reset (action bar)
  const summaryMain = document.querySelector('#summary-main');
  const summaryChanges = document.querySelector('#summary-changes');
  const resetBtn = document.querySelector('#reset-options-btn');
  const moreCount = qs('#more-settings-count');

  resetBtn?.addEventListener('click', () => commit(defaultOptions()));

  function syncSummary() {
    const opts = getOptions();
    const { counts, items, presetId, total } = summarizeChanges(opts, t);

    for (const btn of presetButtons) {
      const active = btn.dataset.preset === presetId;
      btn.classList.toggle('is-active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    }
    if (presetNote) presetNote.hidden = presetId !== null;

    let hidden = 0;
    for (const [id, node] of groupCounts) {
      hidden += counts[id];
      node.hidden = counts[id] === 0;
      node.textContent = t('settings.changedCount', { count: counts[id] });
    }
    if (moreCount) {
      moreCount.hidden = hidden === 0;
      moreCount.textContent = t('settings.changedCount', { count: hidden });
    }

    if (summaryMain) {
      summaryMain.textContent = t('summary.main', {
        res: RESOLUTION_PRESETS.find((p) => p.width === opts.render.width)?.label || '',
        fps: opts.render.fps,
      });
    }
    if (summaryChanges) {
      // A style preset reads better as its name than as the list of what it sets.
      const parts = [];
      if (presetId && presetId !== 'standard') parts.push(t(`style.${presetId}`));
      for (const item of items) {
        if (item.group === 'quality') continue;
        if (presetId && item.style) continue;
        parts.push(item.label);
      }
      const max = 4;
      const shown = parts.slice(0, max);
      if (parts.length > max) shown.push(t('summary.more', { count: parts.length - max }));
      summaryChanges.textContent = total === 0 ? t('summary.defaults') : shown.join(' · ') || t('summary.defaults');
      summaryChanges.title = parts.join(' · ');
    }
    if (resetBtn) resetBtn.hidden = total === 0;
  }

  function syncUI() {
    const opts = getOptions();
    for (const sync of syncers) sync(opts);
    syncSummary();
  }

  syncUI();
  return { syncUI };
}
