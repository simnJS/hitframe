/**
 * Skin gallery component for the home page:
 * - Lazy-loaded 16:9 skin previews (frames our renderer draws), a plain placeholder without one
 * - Built-in first, then catalog by popularity, then uploads
 * - Live search + tag filters
 * - "Upload .osk" card (click or drag & drop -> POST /api/skins -> auto-select)
 * - Selected state persisted via caller's `onSelect(id, skin)` (localStorage)
 * - `getSkin(id)` lets the page show the selected skin's preview elsewhere
 */

import { MAX_SKIN_BYTES, uploadSkin } from '/static/api.js';
import { formatApiError, t } from '/static/i18n.js';
import { clearChildren, el, formatBytes } from '/static/format.js';
import { icon } from '/static/icons.js';

const PREFERRED_TAG_ORDER = ['popular', 'clean', 'anime', 'dark', 'dt', 'minimal'];
const COLLAPSED_SKIN_COUNT = 7; // 7 skins + 1 Upload card = 8 cards (2 rows of 4 on desktop)

function sourceRank(skin) {
  if (skin.source === 'builtin' || skin.id === 'default') return 0;
  if (skin.source === 'upload') return 2;
  return 1;
}

function sortSkins(list) {
  return [...list].sort((a, b) => {
    const ra = sourceRank(a);
    const rb = sourceRank(b);
    if (ra !== rb) return ra - rb;
    if (ra === 1) {
      const pa = typeof a.popularity === 'number' ? a.popularity : -1;
      const pb = typeof b.popularity === 'number' ? b.popularity : -1;
      if (pa !== pb) return pb - pa;
    }
    return 0;
  });
}

function tagLabel(tag) {
  const key = `skin.tag.${tag}`;
  const translated = t(key);
  if (translated !== key) return translated;
  return tag.charAt(0).toUpperCase() + tag.slice(1);
}

function createPlaceholder() {
  return el('div', { class: 'skin-placeholder' }, el('span', null, t('skin.noPreview')));
}

export function createSkinGallery(root, { getSelectedId, onSelect, onFeedback }) {
  const local = {
    skins: [],
    loading: true,
    query: '',
    activeTag: 'all',
    expanded: false,
    uploading: false,
  };

  const selectedBadgeEl = root.querySelector('#skin-selected-badge');
  const searchInput = root.querySelector('#skin-search');
  const clearSearchBtn = root.querySelector('#skin-search-clear');
  const tagsRow = root.querySelector('#skin-tags');
  const grid = root.querySelector('#skin-grid');
  const emptyWrap = root.querySelector('#skin-empty');
  const footerWrap = root.querySelector('#skin-gallery-footer');
  const fileInput = root.querySelector('#skin-file-input');

  function collectTags() {
    const counts = new Map();
    for (const skin of local.skins) {
      if (Array.isArray(skin.tags)) {
        for (const raw of skin.tags) {
          const tag = String(raw || '').trim().toLowerCase();
          if (!tag) continue;
          counts.set(tag, (counts.get(tag) || 0) + 1);
        }
      }
    }
    const ordered = [];
    for (const pref of PREFERRED_TAG_ORDER) {
      if (counts.has(pref)) {
        ordered.push(pref);
        counts.delete(pref);
      }
    }
    const rest = [...counts.keys()].sort();
    return [...ordered, ...rest];
  }

  function updateSelectedBadge() {
    if (!selectedBadgeEl) return;
    const selectedId = getSelectedId();
    const found = local.skins.find((s) => s.id === selectedId);
    if (!found) {
      selectedBadgeEl.hidden = true;
      return;
    }
    selectedBadgeEl.textContent = t('skin.selected', { name: found.name });
    selectedBadgeEl.hidden = false;
  }

  function renderTags() {
    if (!tagsRow) return;
    clearChildren(tagsRow);
    const tags = collectTags();
    const hasUploads = local.skins.some((s) => s.source === 'upload');

    const pills = [{ id: 'all', label: t('skin.tagAll') }];
    for (const tag of tags) {
      pills.push({ id: tag, label: tagLabel(tag) });
    }
    if (hasUploads) {
      pills.push({ id: '__upload__', label: t('skin.sourceUpload') });
    }

    if (!pills.some((p) => p.id === local.activeTag)) {
      local.activeTag = 'all';
    }

    for (const pill of pills) {
      const active = local.activeTag === pill.id;
      const btn = el(
        'button',
        {
          type: 'button',
          class: active ? 'tag is-active' : 'tag',
          'aria-pressed': active ? 'true' : 'false',
          dataset: { tag: pill.id },
          onClick: () => {
            local.activeTag = pill.id;
            renderTags();
            renderGrid();
          },
        },
        pill.label,
      );
      tagsRow.appendChild(btn);
    }
  }

  function filteredSkins() {
    const q = local.query.trim().toLowerCase();
    return local.skins.filter((skin) => {
      if (local.activeTag === '__upload__') {
        if (skin.source !== 'upload') return false;
      } else if (local.activeTag !== 'all') {
        const tags = Array.isArray(skin.tags) ? skin.tags.map((x) => String(x).toLowerCase()) : [];
        if (!tags.includes(local.activeTag)) return false;
      }

      if (!q) return true;
      const haystack = [
        skin.name || '',
        skin.author || '',
        ...(Array.isArray(skin.tags) ? skin.tags : []),
        skin.source === 'builtin' ? 'default builtin built-in' : '',
      ]
        .join(' ')
        .toLowerCase();
      return haystack.includes(q);
    });
  }

  async function handleSkinFile(file) {
    if (!file || local.uploading) return;
    if (file.size > MAX_SKIN_BYTES) {
      onFeedback?.(t('upload.validationOskTooLarge', { size: formatBytes(file.size) }), true);
      return;
    }

    local.uploading = true;
    onFeedback?.(null, false);
    renderGrid();

    try {
      const created = await uploadSkin(file);
      if (created && created.id) {
        const normalized = {
          id: created.id,
          name: created.name || file.name.replace(/\.(osk|zip)$/i, ''),
          author: created.author || '',
          source: created.source || 'upload',
          preview_url: created.preview_url ?? null,
          popularity: created.popularity ?? null,
          tags: Array.isArray(created.tags) ? created.tags : [],
        };
        const idx = local.skins.findIndex((s) => s.id === normalized.id);
        if (idx >= 0) {
          local.skins[idx] = normalized;
        } else {
          // Insert newest upload at start of uploads section (before older uploads)
          const firstUploadIdx = local.skins.findIndex((s) => s.source === 'upload');
          if (firstUploadIdx >= 0) {
            local.skins.splice(firstUploadIdx, 0, normalized);
          } else {
            local.skins.push(normalized);
          }
        }
        local.skins = sortSkins(local.skins);
        local.query = '';
        local.activeTag = 'all';
        if (searchInput) searchInput.value = '';
        if (clearSearchBtn) clearSearchBtn.hidden = true;
        onSelect?.(normalized.id, normalized);
        renderTags();
        updateSelectedBadge();
        onFeedback?.(t('skin.uploaded', { name: normalized.name }), false);
      }
    } catch (err) {
      onFeedback?.(t('skin.uploadFailed', { message: formatApiError(err) }), true);
    } finally {
      local.uploading = false;
      renderGrid();
    }
  }

  function syncSelectionInPlace() {
    const selectedId = getSelectedId();
    for (const card of grid.querySelectorAll('.skin-card[data-skin-id]')) {
      const active = card.dataset.skinId === selectedId;
      card.classList.toggle('is-selected', active);
      card.setAttribute('aria-pressed', active ? 'true' : 'false');
      const check = card.querySelector('.skin-selected-check');
      if (check) check.hidden = !active;
    }
  }

  function buildSkinCard(skin, selectedId) {
    const isSelected = skin.id === selectedId;
    const thumbChildren = [];

    if (skin.preview_url) {
      const placeholder = createPlaceholder();
      placeholder.hidden = true;
      const img = el('img', {
        class: 'skin-thumb-img',
        src: skin.preview_url,
        alt: skin.name,
        loading: 'lazy',
        decoding: 'async',
      });
      img.addEventListener('error', () => {
        img.hidden = true;
        placeholder.hidden = false;
      });
      thumbChildren.push(img, placeholder);
    } else {
      thumbChildren.push(createPlaceholder());
    }

    thumbChildren.push(
      el(
        'span',
        { class: 'skin-selected-check', 'aria-hidden': 'true', hidden: !isSelected },
        icon('check', 14),
      ),
    );

    const authorText = skin.author ? skin.author : '';
    let sourceText = '';
    if (skin.source === 'builtin') sourceText = t('skin.sourceBuiltin');
    else if (skin.source === 'upload') sourceText = t('skin.sourceUpload');
    const metaText = [authorText, sourceText].filter(Boolean).join(' · ');

    return el(
      'button',
      {
        type: 'button',
        class: isSelected ? 'skin-card is-selected' : 'skin-card',
        'aria-pressed': isSelected ? 'true' : 'false',
        dataset: { skinId: skin.id },
        onClick: () => {
          onSelect?.(skin.id, skin);
          updateSelectedBadge();
          syncSelectionInPlace();
        },
      },
      el('div', { class: 'skin-thumb' }, ...thumbChildren),
      el(
        'div',
        { class: 'skin-card-body' },
        el('span', { class: 'skin-card-name', title: skin.name }, skin.name),
        el('span', { class: 'skin-card-author', title: metaText }, metaText || '\u00a0'),
      ),
    );
  }

  function buildUploadCard() {
    const card = el(
      'button',
      {
        type: 'button',
        class: local.uploading ? 'skin-card skin-upload-card is-uploading' : 'skin-card skin-upload-card',
        id: 'skin-upload-card',
        disabled: local.uploading,
        onClick: () => {
          if (!local.uploading) fileInput?.click();
        },
      },
      el(
        'div',
        { class: 'skin-upload-inner' },
        icon('upload'),
        el('span', { class: 'skin-upload-title' }, local.uploading ? t('skin.uploading') : t('skin.uploadCardTitle')),
        el('span', { class: 'skin-upload-sub' }, t('skin.uploadCardSub')),
      ),
    );

    card.addEventListener('dragover', (ev) => {
      ev.preventDefault();
      card.classList.add('is-dragover');
    });
    card.addEventListener('dragleave', () => {
      card.classList.remove('is-dragover');
    });
    card.addEventListener('drop', (ev) => {
      ev.preventDefault();
      card.classList.remove('is-dragover');
      const file = ev.dataTransfer?.files?.[0];
      if (file) handleSkinFile(file);
    });

    return card;
  }

  function renderGrid() {
    clearChildren(grid);
    clearChildren(emptyWrap);
    clearChildren(footerWrap);

    if (local.loading) {
      grid.appendChild(el('p', { class: 'skin-loading-note muted' }, t('skin.loading')));
      emptyWrap.hidden = true;
      footerWrap.hidden = true;
      return;
    }

    const selectedId = getSelectedId();
    const matches = filteredSkins();
    const isFiltered = local.query.trim().length > 0 || local.activeTag !== 'all';

    let visible = matches;
    const canCollapse = !isFiltered && matches.length > COLLAPSED_SKIN_COUNT;

    if (canCollapse && !local.expanded) {
      visible = matches.slice(0, COLLAPSED_SKIN_COUNT);
      // Keep the user's selected skin visible even when collapsed
      if (selectedId && !visible.some((s) => s.id === selectedId)) {
        const selectedSkin = matches.find((s) => s.id === selectedId);
        if (selectedSkin) {
          visible = [visible[0], selectedSkin, ...visible.slice(1, COLLAPSED_SKIN_COUNT - 1)];
        }
      }
    }

    for (const skin of visible) {
      grid.appendChild(buildSkinCard(skin, selectedId));
    }

    // Always include the Upload .osk card in the gallery
    grid.appendChild(buildUploadCard());

    if (matches.length === 0) {
      const msg = local.query.trim()
        ? t('skin.emptyFilter', { query: local.query.trim() })
        : t('skin.emptyTag');
      emptyWrap.appendChild(el('span', { class: 'muted' }, msg));
      emptyWrap.appendChild(
        el(
          'button',
          {
            type: 'button',
            class: 'text-btn',
            onClick: () => {
              local.query = '';
              local.activeTag = 'all';
              if (searchInput) searchInput.value = '';
              if (clearSearchBtn) clearSearchBtn.hidden = true;
              renderTags();
              renderGrid();
            },
          },
          t('skin.clearFilters'),
        ),
      );
      emptyWrap.hidden = false;
    } else {
      emptyWrap.hidden = true;
    }

    if (canCollapse) {
      footerWrap.appendChild(
        el(
          'button',
          {
            type: 'button',
            id: 'skin-expand-btn',
            class: 'btn btn-quiet btn-sm',
            onClick: () => {
              local.expanded = !local.expanded;
              renderGrid();
            },
          },
          local.expanded
            ? t('skin.showFewer')
            : t('skin.showAll', { count: matches.length }),
        ),
      );
      footerWrap.hidden = false;
    } else {
      footerWrap.hidden = true;
    }
  }

  // Bind search & upload inputs
  searchInput?.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter') {
      ev.preventDefault();
    }
  });

  searchInput?.addEventListener('input', () => {
    local.query = searchInput.value;
    if (clearSearchBtn) clearSearchBtn.hidden = !local.query;
    renderGrid();
  });

  clearSearchBtn?.addEventListener('click', () => {
    local.query = '';
    if (searchInput) {
      searchInput.value = '';
      searchInput.focus();
    }
    clearSearchBtn.hidden = true;
    renderGrid();
  });

  fileInput?.addEventListener('change', () => {
    const file = fileInput.files?.[0];
    fileInput.value = '';
    if (file) handleSkinFile(file);
  });

  renderGrid();

  return {
    getSkin(id) {
      return local.skins.find((s) => s.id === id) || null;
    },
    setSkins(list) {
      local.loading = false;
      const fallback = [{
        id: 'default',
        name: t('skin.defaultName'),
        author: 'osu-replay',
        source: 'builtin',
        preview_url: null,
        popularity: null,
        tags: [],
      }];
      local.skins = sortSkins(Array.isArray(list) && list.length > 0 ? list : fallback);

      const currentId = getSelectedId();
      if (!local.skins.some((s) => s.id === currentId)) {
        onSelect?.(local.skins[0].id, local.skins[0]);
      }
      renderTags();
      updateSelectedBadge();
      renderGrid();
    },
  };
}
