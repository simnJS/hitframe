/**
 * Full render customisation panel controller:
 * - Presets row (Classic, Clean, Streamer, Cinematic) + Reset to defaults
 * - 7 organised sections: Video, Audio, Background, Cursor, Hit objects, HUD & Playfield, Effects
 * - Custom combo colour pickers (0..8 RGB triples)
 * - Dependent control dimming (break dim, cursor trail sub-options, hide 300s)
 * - Live summary line on the collapsible panel header showing what changed from defaults
 */

import { t } from '/static/i18n.js';
import { clearChildren, el } from '/static/format.js';
import {
  CODEC_OPTIONS,
  DEFAULT_COMBO_PALETTE,
  FPS_OPTIONS,
  HUD_KEYS,
  MAX_COMBO_COLORS,
  MOTION_BLUR_OPTIONS,
  QUALITY_OPTIONS,
  RESOLUTION_PRESETS,
  RESULTS_SCREEN_OPTIONS,
  SETTINGS_PRESETS,
  allHud,
  applyPreset,
  defaultHud,
  defaultOptions,
  formatAudioOffset,
  hexToRgb,
  resolutionIdFor,
  resolutionLabelFor,
  rgbToHex,
  summarizeChanges,
} from '/static/options.js';

const SECTION_IDS = ['video', 'audio', 'background', 'cursor', 'objects', 'hud', 'effects'];

function buildSegmentedGroup(container, items, getSelectedValue, onPick) {
  clearChildren(container);
  for (const item of items) {
    const active = String(getSelectedValue()) === String(item.value);
    const btn = el(
      'button',
      {
        type: 'button',
        class: active ? 'seg-btn is-active' : 'seg-btn',
        'aria-pressed': active ? 'true' : 'false',
        dataset: { value: String(item.value) },
        onClick: () => onPick(item.value),
      },
      item.label,
    );
    container.appendChild(btn);
  }
}

function syncSegmentedGroup(container, currentValue) {
  if (!container) return;
  for (const btn of container.querySelectorAll('.seg-btn')) {
    const active = btn.dataset.value === String(currentValue);
    btn.classList.toggle('is-active', active);
    btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  }
}

export function createSettingsPanel(root, { getOptions, setOptions }) {
  const qs = (sel) => root.querySelector(sel);

  const summaryLineEl = qs('#settings-summary-line');
  const summaryCountEl = qs('#settings-summary-count');
  const presetsRow = qs('#settings-presets');
  const comboListEl = qs('#combo-colors-list');
  const comboEmptyEl = qs('#combo-colors-empty');
  const comboAddBtn = qs('#combo-colors-add');
  const comboClearBtn = qs('#combo-colors-clear');
  const audioToggles = root.querySelectorAll('[data-audio-option]');
  const motionBlurNoteEl = qs('#motion-blur-slow-note');

  function update(mutator) {
    const opts = getOptions();
    mutator(opts);
    setOptions(opts);
    syncUI();
  }

  function buildPresetsRow() {
    clearChildren(presetsRow);
    for (const preset of SETTINGS_PRESETS) {
      const btn = el(
        'button',
        {
          type: 'button',
          class: 'preset-btn',
          dataset: { preset: preset.id },
          'aria-pressed': 'false',
          onClick: () => {
            const next = applyPreset(getOptions(), preset.id);
            setOptions(next);
            syncUI();
          },
        },
        el('span', { class: 'preset-btn-name' }, t(`settings.preset.${preset.id}`)),
        el('span', { class: 'preset-btn-desc' }, t(`settings.preset.${preset.id}Desc`)),
      );
      presetsRow.appendChild(btn);
    }
  }

  function buildHudGrid() {
    const grid = qs('#hud-toggles');
    clearChildren(grid);
    for (const key of HUD_KEYS) {
      const id = `hud-${key}`;
      const checkbox = el('input', {
        type: 'checkbox',
        id,
        onChange: (ev) => {
          update((opts) => {
            opts.render.hud[key] = ev.target.checked;
          });
        },
      });
      const label = el(
        'label',
        { class: 'toggle-chip', for: id },
        checkbox,
        el('span', { class: 'toggle-chip-text' }, t(`hud.${key}`)),
      );
      grid.appendChild(label);
    }
  }

  function renderComboColors() {
    const colors = getOptions().render.combo_colors;
    clearChildren(comboListEl);

    if (comboEmptyEl) {
      comboEmptyEl.hidden = colors.length > 0;
    }
    if (comboClearBtn) {
      comboClearBtn.hidden = colors.length === 0;
    }
    if (comboAddBtn) {
      comboAddBtn.disabled = colors.length >= MAX_COMBO_COLORS;
    }

    colors.forEach((rgb, index) => {
      const hex = rgbToHex(rgb);
      const swatchInput = el('input', {
        type: 'color',
        class: 'combo-color-input',
        value: hex,
        'aria-label': t('options.comboColorsPicker', { index: index + 1 }),
        onInput: (ev) => {
          update((opts) => {
            opts.render.combo_colors[index] = hexToRgb(ev.target.value);
          });
        },
      });
      const hexText = el('span', { class: 'combo-color-hex mono' }, hex.toUpperCase());
      const removeBtn = el(
        'button',
        {
          type: 'button',
          class: 'combo-color-remove',
          'aria-label': t('options.comboColorsRemove', { index: index + 1 }),
          onClick: () => {
            update((opts) => {
              opts.render.combo_colors.splice(index, 1);
            });
          },
        },
        '×',
      );
      const chip = el(
        'div',
        { class: 'combo-color-chip' },
        swatchInput,
        hexText,
        removeBtn,
      );
      comboListEl.appendChild(chip);
    });
  }

  function syncSummary() {
    const opts = getOptions();
    const { counts, items, presetId } = summarizeChanges(opts, t);

    // Preset highlight
    for (const btn of presetsRow.querySelectorAll('.preset-btn')) {
      const active = btn.dataset.preset === presetId;
      btn.classList.toggle('is-active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    }

    // Per-section modified pill
    for (const sec of SECTION_IDS) {
      const badge = qs(`#section-badge-${sec}`);
      if (!badge) continue;
      const n = counts[sec];
      if (n > 0) {
        badge.textContent = t('settings.sectionModified', { count: n });
        badge.hidden = false;
      } else {
        badge.hidden = true;
      }
    }

    // Collapsible header summary line
    if (counts.total === 0) {
      const res = resolutionLabelFor(opts.render.width, opts.render.height);
      const dim = Math.round(opts.render.background_dim * 100);
      if (summaryLineEl) {
        summaryLineEl.textContent = t('settings.summaryDefault', {
          res,
          fps: opts.render.fps,
          dim,
        });
        summaryLineEl.classList.remove('is-custom');
      }
      if (summaryCountEl) {
        summaryCountEl.hidden = true;
      }
      return;
    }

    const parts = [];
    if (presetId && presetId !== 'classic') {
      parts.push(t(`settings.preset.${presetId}`));
    }
    const maxPreview = 4;
    for (const item of items.slice(0, maxPreview)) {
      parts.push(item);
    }
    if (items.length > maxPreview) {
      parts.push(t('settings.summaryMore', { count: items.length - maxPreview }));
    }

    if (summaryLineEl) {
      summaryLineEl.textContent = parts.join(' · ');
      summaryLineEl.classList.add('is-custom');
    }
    if (summaryCountEl) {
      summaryCountEl.textContent = counts.total === 1
        ? t('settings.summaryCountOne')
        : t('settings.summaryCountMany', { count: counts.total });
      summaryCountEl.hidden = false;
    }
  }

  function syncUI() {
    const opts = getOptions();
    const r = opts.render;

    // Segmented controls
    syncSegmentedGroup(qs('#resolution-group'), resolutionIdFor(r.width, r.height));
    syncSegmentedGroup(qs('#fps-group'), r.fps);
    syncSegmentedGroup(qs('#motion-blur-group'), r.motion_blur);
    syncSegmentedGroup(qs('#results-screen-group'), r.results_screen_s);

    // Selects
    const codecSel = qs('#opt-codec');
    if (codecSel) codecSel.value = opts.codec;
    const qualitySel = qs('#opt-quality');
    if (qualitySel) qualitySel.value = opts.quality;

    // Ranges
    const setRange = (inputSel, val, outSel, text) => {
      const inp = qs(inputSel);
      const out = qs(outSel);
      if (inp) inp.value = String(val);
      if (out) out.textContent = text;
    };

    const pct = (v) => Math.round(v * 100);
    setRange('#opt-master-vol', pct(opts.audio.master_volume), '#val-master-vol', `${pct(opts.audio.master_volume)}%`);
    setRange('#opt-audio-offset', opts.audio.audio_offset_ms, '#val-audio-offset',
      t('options.audioOffsetMs', { ms: formatAudioOffset(opts.audio.audio_offset_ms) }));
    setRange('#opt-music-vol', pct(opts.music_volume), '#val-music-vol', `${pct(opts.music_volume)}%`);
    setRange('#opt-hitsound-vol', pct(opts.hitsound_volume), '#val-hitsound-vol', `${pct(opts.hitsound_volume)}%`);
    setRange('#opt-bg-dim', pct(r.background_dim), '#val-bg-dim', `${pct(r.background_dim)}%`);
    setRange('#opt-break-dim', pct(r.break_dim), '#val-break-dim', `${pct(r.break_dim)}%`);
    setRange('#opt-bg-blur', pct(r.background_blur), '#val-bg-blur', `${pct(r.background_blur)}%`);
    setRange('#opt-cursor-size', r.cursor_size.toFixed(2), '#val-cursor-size', `${r.cursor_size.toFixed(2)}×`);
    setRange('#opt-cursor-trail-len', r.cursor_trail_length.toFixed(2), '#val-cursor-trail-len', `${r.cursor_trail_length.toFixed(2)}×`);
    setRange('#opt-hud-scale', r.hud_scale.toFixed(2), '#val-hud-scale', `${r.hud_scale.toFixed(2)}×`);
    setRange('#opt-playfield-scale', r.playfield_scale.toFixed(2), '#val-playfield-scale', `${r.playfield_scale.toFixed(2)}×`);

    // Checkboxes
    const setCheck = (sel, val) => {
      const elNode = qs(sel);
      if (elNode) elNode.checked = Boolean(val);
    };
    for (const input of audioToggles) {
      input.checked = opts.audio[input.dataset.audioOption];
    }
    setCheck('#opt-hw-encoding', opts.hardware_encoding);
    setCheck('#opt-undim-breaks', r.undim_in_breaks);
    setCheck('#opt-bg-parallax', r.background_parallax);
    setCheck('#opt-kiai-flash', r.kiai_flash);
    setCheck('#opt-cursor-trail', r.cursor_trail);
    setCheck('#opt-cursor-trail-glow', r.cursor_trail_glow);
    setCheck('#opt-cursor-rainbow', r.cursor_rainbow);
    setCheck('#opt-cursor-ripples', r.cursor_ripples);
    setCheck('#opt-cursor-scale-cs', r.cursor_scale_to_cs);
    setCheck('#opt-skin-cursor', r.skin_cursor);
    setCheck('#opt-approach-circles', r.approach_circles);
    setCheck('#opt-combo-numbers', r.combo_numbers);
    setCheck('#opt-snaking-in', r.slider_snaking_in);
    setCheck('#opt-snaking-out', r.slider_snaking_out);
    setCheck('#opt-follow-points', r.follow_points);
    setCheck('#opt-hit-lighting', r.hit_lighting);
    setCheck('#opt-beatmap-colors', r.beatmap_colors);
    setCheck('#opt-objects-rainbow', r.objects_rainbow);
    setCheck('#opt-objects-flash', r.objects_flash_to_beat);
    setCheck('#opt-hit-judgments', r.hit_judgments);
    setCheck('#opt-hide-300s', r.hide_300s);
    setCheck('#opt-slider-breaks', r.show_slider_breaks);
    setCheck('#opt-playfield-borders', r.playfield_borders);
    setCheck('#opt-skip-intro', opts.skip_intro);

    // Dependent control states (keep values, gently dim when parent toggle is off)
    const setDisabledGroup = (wrapSel, inputSel, disabled) => {
      const wrap = qs(wrapSel);
      const inp = qs(inputSel);
      if (wrap) wrap.classList.toggle('is-disabled', disabled);
      if (inp) inp.disabled = disabled;
    };
    setDisabledGroup('#field-break-dim', '#opt-break-dim', !r.undim_in_breaks);
    setDisabledGroup('#field-cursor-trail-len', '#opt-cursor-trail-len', !r.cursor_trail);
    setDisabledGroup('#field-cursor-trail-glow', '#opt-cursor-trail-glow', !r.cursor_trail);
    setDisabledGroup('#field-hide-300s', '#opt-hide-300s', !r.hit_judgments);

    // Motion blur slow warning
    if (motionBlurNoteEl) {
      if (r.motion_blur > 1) {
        motionBlurNoteEl.textContent = t('options.motionBlurSlowNote', { n: r.motion_blur });
        motionBlurNoteEl.hidden = false;
      } else {
        motionBlurNoteEl.hidden = true;
      }
    }

    // HUD toggles
    for (const key of HUD_KEYS) {
      const box = qs(`#hud-${key}`);
      if (box) box.checked = Boolean(r.hud[key]);
    }

    // Custom combo colours (only rebuild if length or values changed so colour picker stays open while dragging)
    const existingInputs = comboListEl ? [...comboListEl.querySelectorAll('.combo-color-input')] : [];
    const needRebuild = existingInputs.length !== r.combo_colors.length
      || existingInputs.some((inp, i) => inp.value.toLowerCase() !== rgbToHex(r.combo_colors[i]).toLowerCase());
    if (needRebuild) {
      renderComboColors();
    } else if (comboEmptyEl && comboClearBtn && comboAddBtn) {
      comboEmptyEl.hidden = r.combo_colors.length > 0;
      comboClearBtn.hidden = r.combo_colors.length === 0;
      comboAddBtn.disabled = r.combo_colors.length >= MAX_COMBO_COLORS;
      existingInputs.forEach((inp, i) => {
        const hexSpan = inp.parentElement?.querySelector('.combo-color-hex');
        if (hexSpan) hexSpan.textContent = rgbToHex(r.combo_colors[i]).toUpperCase();
      });
    }

    syncSummary();
  }

  // Initial DOM population & event wiring
  buildPresetsRow();
  buildHudGrid();

  buildSegmentedGroup(
    qs('#resolution-group'),
    RESOLUTION_PRESETS.map((p) => ({ value: p.id, label: p.label })),
    () => resolutionIdFor(getOptions().render.width, getOptions().render.height),
    (resId) => {
      const preset = RESOLUTION_PRESETS.find((p) => p.id === resId);
      if (!preset) return;
      update((opts) => {
        opts.render.width = preset.width;
        opts.render.height = preset.height;
      });
    },
  );

  buildSegmentedGroup(
    qs('#fps-group'),
    FPS_OPTIONS.map((fps) => ({ value: fps, label: String(fps) })),
    () => getOptions().render.fps,
    (fps) => {
      update((opts) => {
        opts.render.fps = Number(fps);
      });
    },
  );

  buildSegmentedGroup(
    qs('#motion-blur-group'),
    MOTION_BLUR_OPTIONS.map((n) => ({
      value: n,
      label: n === 1 ? t('options.motionBlurOff') : t('options.motionBlurFactor', { n }),
    })),
    () => getOptions().render.motion_blur,
    (n) => {
      update((opts) => {
        opts.render.motion_blur = Number(n);
      });
    },
  );

  buildSegmentedGroup(
    qs('#results-screen-group'),
    RESULTS_SCREEN_OPTIONS.map((s) => ({
      value: s,
      label: s === 0 ? t('options.resultsScreenOff') : t('options.resultsScreenSec', { s }),
    })),
    () => getOptions().render.results_screen_s,
    (s) => {
      update((opts) => {
        opts.render.results_screen_s = Number(s);
      });
    },
  );

  // Codec & Quality selects
  const codecSelect = qs('#opt-codec');
  clearChildren(codecSelect);
  const codecLabels = {
    h264: t('options.codecH264'),
    hevc: t('options.codecHevc'),
    av1: t('options.codecAv1'),
  };
  for (const c of CODEC_OPTIONS) {
    codecSelect.appendChild(el('option', { value: c }, codecLabels[c]));
  }
  codecSelect.addEventListener('change', () => {
    update((opts) => {
      opts.codec = codecSelect.value;
    });
  });

  const qualitySelect = qs('#opt-quality');
  clearChildren(qualitySelect);
  const qualityLabels = {
    low: t('options.qualityLow'),
    standard: t('options.qualityStandard'),
    high: t('options.qualityHigh'),
  };
  for (const q of QUALITY_OPTIONS) {
    qualitySelect.appendChild(el('option', { value: q }, qualityLabels[q]));
  }
  qualitySelect.addEventListener('change', () => {
    update((opts) => {
      opts.quality = qualitySelect.value;
    });
  });

  // Ranges
  const bindPctRange = (sel, setter) => {
    qs(sel)?.addEventListener('input', (ev) => {
      const pctVal = Number(ev.target.value);
      update((opts) => setter(opts, pctVal / 100));
    });
  };
  const bindFloatRange = (sel, setter) => {
    qs(sel)?.addEventListener('input', (ev) => {
      const val = Number(ev.target.value);
      update((opts) => setter(opts, val));
    });
  };

  bindPctRange('#opt-master-vol', (o, v) => { o.audio.master_volume = v; });
  bindFloatRange('#opt-audio-offset', (o, v) => { o.audio.audio_offset_ms = v; });
  bindPctRange('#opt-music-vol', (o, v) => { o.music_volume = v; });
  bindPctRange('#opt-hitsound-vol', (o, v) => { o.hitsound_volume = v; });
  bindPctRange('#opt-bg-dim', (o, v) => { o.render.background_dim = v; });
  bindPctRange('#opt-break-dim', (o, v) => { o.render.break_dim = v; });
  bindPctRange('#opt-bg-blur', (o, v) => { o.render.background_blur = v; });
  bindFloatRange('#opt-cursor-size', (o, v) => { o.render.cursor_size = v; });
  bindFloatRange('#opt-cursor-trail-len', (o, v) => { o.render.cursor_trail_length = v; });
  bindFloatRange('#opt-hud-scale', (o, v) => { o.render.hud_scale = v; });
  bindFloatRange('#opt-playfield-scale', (o, v) => { o.render.playfield_scale = v; });

  // Booleans
  const bindBool = (sel, setter) => {
    qs(sel)?.addEventListener('change', (ev) => {
      update((opts) => setter(opts, ev.target.checked));
    });
  };

  for (const input of audioToggles) {
    input.addEventListener('change', () => {
      update((opts) => { opts.audio[input.dataset.audioOption] = input.checked; });
    });
  }
  bindBool('#opt-hw-encoding', (o, v) => { o.hardware_encoding = v; });
  bindBool('#opt-undim-breaks', (o, v) => { o.render.undim_in_breaks = v; });
  bindBool('#opt-bg-parallax', (o, v) => { o.render.background_parallax = v; });
  bindBool('#opt-kiai-flash', (o, v) => { o.render.kiai_flash = v; });
  bindBool('#opt-cursor-trail', (o, v) => { o.render.cursor_trail = v; });
  bindBool('#opt-cursor-trail-glow', (o, v) => { o.render.cursor_trail_glow = v; });
  bindBool('#opt-cursor-rainbow', (o, v) => { o.render.cursor_rainbow = v; });
  bindBool('#opt-cursor-ripples', (o, v) => { o.render.cursor_ripples = v; });
  bindBool('#opt-cursor-scale-cs', (o, v) => { o.render.cursor_scale_to_cs = v; });
  bindBool('#opt-skin-cursor', (o, v) => { o.render.skin_cursor = v; });
  bindBool('#opt-approach-circles', (o, v) => { o.render.approach_circles = v; });
  bindBool('#opt-combo-numbers', (o, v) => { o.render.combo_numbers = v; });
  bindBool('#opt-snaking-in', (o, v) => { o.render.slider_snaking_in = v; });
  bindBool('#opt-snaking-out', (o, v) => { o.render.slider_snaking_out = v; });
  bindBool('#opt-follow-points', (o, v) => { o.render.follow_points = v; });
  bindBool('#opt-hit-lighting', (o, v) => { o.render.hit_lighting = v; });
  bindBool('#opt-beatmap-colors', (o, v) => { o.render.beatmap_colors = v; });
  bindBool('#opt-objects-rainbow', (o, v) => { o.render.objects_rainbow = v; });
  bindBool('#opt-objects-flash', (o, v) => { o.render.objects_flash_to_beat = v; });
  bindBool('#opt-hit-judgments', (o, v) => { o.render.hit_judgments = v; });
  bindBool('#opt-hide-300s', (o, v) => { o.render.hide_300s = v; });
  bindBool('#opt-slider-breaks', (o, v) => { o.render.show_slider_breaks = v; });
  bindBool('#opt-playfield-borders', (o, v) => { o.render.playfield_borders = v; });
  bindBool('#opt-skip-intro', (o, v) => { o.skip_intro = v; });

  // Custom combo colours
  comboAddBtn?.addEventListener('click', () => {
    update((opts) => {
      if (opts.render.combo_colors.length >= MAX_COMBO_COLORS) return;
      const nextColor = DEFAULT_COMBO_PALETTE[opts.render.combo_colors.length % DEFAULT_COMBO_PALETTE.length];
      opts.render.combo_colors.push([...nextColor]);
    });
  });

  comboClearBtn?.addEventListener('click', () => {
    update((opts) => {
      opts.render.combo_colors = [];
    });
  });

  // HUD quick actions
  qs('#hud-all-btn')?.addEventListener('click', () => {
    update((opts) => {
      opts.render.hud = allHud(true);
    });
  });

  qs('#hud-defaults-btn')?.addEventListener('click', () => {
    update((opts) => {
      opts.render.hud = defaultHud();
    });
  });

  qs('#hud-minimal-btn')?.addEventListener('click', () => {
    update((opts) => {
      opts.render.hud = {
        ...allHud(false),
        combo: true,
        accuracy: true,
        hit_error_meter: true,
      };
    });
  });

  qs('#hud-none-btn')?.addEventListener('click', () => {
    update((opts) => {
      opts.render.hud = allHud(false);
    });
  });

  // Reset to defaults
  qs('#reset-options-btn')?.addEventListener('click', () => {
    setOptions(defaultOptions());
    syncUI();
  });

  syncUI();

  return { syncUI };
}
