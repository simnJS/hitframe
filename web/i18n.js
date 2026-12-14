/**
 * Centralized UI string dictionary for easy localization (e.g. adding `fr` later).
 */

const STRINGS = {
  en: {
    // Brand & navigation
    'brand.name': 'osu-replay',
    'brand.tagline': 'Free osu! replay renderer',
    'nav.newRender': 'New render',
    'nav.recent': 'Recent renders',
    'nav.statsTotal': '{count} renders',
    'nav.statsRunning': '{count} rendering',
    'nav.statsQueued': '{count} queued',
    'footer.note': 'Free, open, and anonymous osu!standard replay rendering. Not affiliated with osu! or ppy.',

    // Hero
    'hero.badge': 'Free · No account · No watermark · Up to 4K 240 fps',
    'hero.title': 'Turn any osu! replay into crisp video',
    'hero.subtitle': 'Drop an .osr file or paste an osu! score link. Every resolution, framerate, codec, and custom skin is open to everyone.',

    // Upload form
    'upload.dropTitle': 'Drop your .osr replay here',
    'upload.dropSubtitle': 'or click to browse · osu!standard · max 10 MB',
    'upload.dropActive': 'Release to select this replay',
    'upload.fileReady': 'Replay selected',
    'upload.clearFile': 'Remove file',
    'upload.orDivider': 'or paste a link',
    'upload.urlLabel': 'Score or replay link',
    'upload.urlPlaceholder': 'https://osu.ppy.sh/scores/… or direct .osr URL',
    'upload.urlHint': 'Supports osu.ppy.sh score URLs and direct links to .osr files.',
    'upload.submit': 'Render replay',
    'upload.submitting': 'Starting render…',
    'upload.validationNeedInput': 'Select an .osr replay file or paste a score/replay link.',
    'upload.validationFileTooLarge': 'Replay file is too large ({size}). Maximum allowed size is 10 MB.',
    'upload.validationOszTooLarge': 'Beatmap archive is too large ({size}). Maximum allowed size is 200 MB.',
    'upload.validationOskTooLarge': 'Skin archive is too large ({size}). Maximum allowed size is 100 MB.',
    'upload.validationBadUrl': 'Enter a valid http:// or https:// link.',

    // Beatmap .osz fallback prompt
    'osz.title': 'Beatmap not found on mirrors',
    'osz.description': 'We could not download this beatmap automatically. Drop the .osz archive from your osu! folder to continue rendering.',
    'osz.dropTitle': 'Drop the .osz beatmap here',
    'osz.dropSubtitle': 'or click to browse · max 200 MB',
    'osz.retry': 'Upload .osz & render',
    'osz.cancel': 'Dismiss',
    'osz.needFile': 'Please select a .osz beatmap file first.',

    // Skin picker
    'skin.label': 'Skin',
    'skin.loading': 'Loading skins…',
    'skin.defaultName': 'Default',
    'skin.uploadButton': 'Upload .osk',
    'skin.uploading': 'Uploading skin…',
    'skin.uploaded': 'Skin "{name}" uploaded and selected.',
    'skin.uploadFailed': 'Could not upload skin: {message}',

    // Options
    'options.heading': 'Render options',
    'options.resolution': 'Resolution',
    'options.fps': 'Framerate',
    'options.fpsUnit': '{fps} fps',
    'options.backgroundDim': 'Background dim',
    'options.musicVolume': 'Music volume',
    'options.hitsoundVolume': 'Hitsound volume',
    'options.advancedToggle': 'Advanced options',
    'options.advancedSummary': 'Cursor, visuals, HUD elements, codec & quality',
    'options.resetDefaults': 'Reset defaults',
    'options.groupVisuals': 'Gameplay & Visuals',
    'options.groupEncoding': 'Video Encoding',
    'options.groupHud': 'HUD Elements',
    'options.hudAll': 'All on',
    'options.hudMinimal': 'Minimal',
    'options.cursorSize': 'Cursor size',
    'options.cursorTrail': 'Cursor trail',
    'options.beatmapColors': 'Beatmap combo colours',
    'options.undimInBreaks': 'Undim during breaks',
    'options.hitJudgments': 'Show hit judgments',
    'options.hide300s': 'Hide 300s',
    'options.followPoints': 'Follow points',
    'options.skipIntro': 'Skip intro',
    'options.codec': 'Codec',
    'options.codecH264': 'H.264 (Best compatibility)',
    'options.codecHevc': 'HEVC / H.265',
    'options.codecAv1': 'AV1 (Smallest size)',
    'options.quality': 'Quality',
    'options.qualityLow': 'Low (Fast / Small)',
    'options.qualityStandard': 'Standard',
    'options.qualityHigh': 'High',
    'options.hardwareEncoding': 'Hardware GPU encoding',

    // HUD labels
    'hud.score': 'Score',
    'hud.combo': 'Combo',
    'hud.accuracy': 'Accuracy',
    'hud.hp_bar': 'HP bar',
    'hud.progress': 'Progress bar',
    'hud.key_overlay': 'Key overlay',
    'hud.hit_error_meter': 'Hit error meter',
    'hud.pp_counter': 'PP counter',
    'hud.judgment_counter': 'Judgment counter',
    'hud.mods': 'Mods',
    'hud.play_info': 'Play info',

    // Progress card
    'progress.titleRendering': 'Rendering your replay',
    'progress.titleQueued': 'Waiting in render queue',
    'progress.titleDownloading': 'Fetching replay & beatmap',
    'progress.titleDone': 'Render complete',
    'progress.titleFailed': 'Render failed',
    'progress.openShare': 'Open share page',
    'progress.renderAnother': 'Render another replay',
    'progress.live': 'Live',
    'progress.polling': 'Auto-refreshing',
    'progress.metricQueue': 'Queue',
    'progress.metricStage': 'Stage',
    'progress.metricProgress': 'Progress',
    'progress.metricSpeed': 'Render speed',
    'progress.metricEta': 'ETA',
    'progress.queueNext': 'Next up',
    'progress.queueAhead': '{count} ahead',
    'progress.fpsValue': '{fps} fps',
    'progress.dash': '—',
    'progress.redirecting': 'Opening share page…',
    'progress.downloadVideo': 'Download video',
    'progress.watchingDone': 'Render complete. Keep watching, download the video, or open the share page.',

    // Live player (progressive playback while rendering)
    'player.label': 'Replay video',
    'player.waitingFirst': 'The video starts here as soon as its first seconds are rendered.',
    'player.startingIn': 'Starting in {seconds} s…',
    'player.starting': 'Starting…',
    'player.startingSoon': 'Starting soon…',
    'player.pressPlay': 'Press play to watch while it renders',
    'player.unsupported': 'The video appears here when the render is complete.',
    'player.liveBadge': 'Rendering live · {pct}%',
    'player.stalled': 'Rendering… {pct}% · resumes in a moment',
    'player.unmute': 'Unmute',

    // Status & stage labels
    'status.queued': 'Queued',
    'status.downloading': 'Downloading',
    'status.rendering': 'Rendering',
    'status.done': 'Done',
    'status.failed': 'Failed',
    'stage.preparing': 'Preparing',
    'stage.simulating': 'Simulating',
    'stage.audio': 'Audio',
    'stage.rendering': 'Rendering',
    'stage.finalizing': 'Finalizing',
    'stage.done': 'Done',

    // Recent renders
    'recent.heading': 'Recent renders',
    'recent.empty': 'No rendered replays yet. Drop an .osr above to render the first one!',
    'recent.loading': 'Loading recent renders…',
    'recent.error': 'Could not load recent renders.',
    'recent.retry': 'Retry',
    'recent.loadMore': 'Load more',
    'recent.loadingMore': 'Loading…',
    'recent.byPlayer': 'by {player}',

    // Share / video page
    'share.pageTitle': '{artist} - {title} [{version}] · {player} — osu-replay',
    'share.pageTitleLoading': 'Loading render — osu-replay',
    'share.pageTitleNotFound': 'Render not found — osu-replay',
    'share.loading': 'Loading render details…',
    'share.mappedBy': 'mapped by {creator}',
    'share.playedBy': 'Played by {player}',
    'share.noMods': 'NoMod',
    'share.downloadVideo': 'Download video',
    'share.downloadReplay': 'Download replay',
    'share.openBeatmap': 'Open on osu.ppy.sh',
    'share.copyLink': 'Copy share link',
    'share.copiedLink': 'Link copied!',
    'share.copyFailed': 'Copy failed',
    'share.statPp': 'Performance',
    'share.statAccuracy': 'Accuracy',
    'share.statCombo': 'Max Combo',
    'share.statScore': 'Score',
    'share.judgmentsHeading': 'Judgments',
    'share.j300': '300',
    'share.j100': '100',
    'share.j50': '50',
    'share.jMiss': 'Miss',
    'share.detailsVideo': 'Video',
    'share.detailsDuration': 'Duration',
    'share.detailsSize': 'File size',
    'share.detailsSkin': 'Skin',
    'share.detailsEncoder': 'Encoder',
    'share.detailsRenderTime': 'Rendered in',
    'share.renderYourOwn': 'Render your own replay',
    'share.notFoundTitle': 'Render not found',
    'share.notFoundBody': 'This render does not exist or may have expired. Check the link or render a new replay.',
    'share.backHome': 'Back to home',
    'share.failedTitle': 'This render failed',
    'share.failedFallback': 'An unexpected error occurred while rendering this replay.',

    // API error messages
    'error.bad_request': 'Invalid request parameters.',
    'error.not_osu_standard': 'Only osu!standard replays are supported.',
    'error.invalid_replay': 'The uploaded file is not a valid osu! replay (.osr).',
    'error.replay_url_unsupported': 'That URL format is not supported. Use an osu.ppy.sh score link or direct .osr URL.',
    'error.replay_download_failed': 'Could not download the replay from that link.',
    'error.osu_api_not_configured': 'Score links are unavailable on this server right now. Please upload the .osr file instead.',
    'error.beatmap_not_found': 'Beatmap not found on mirrors. Please upload the .osz file.',
    'error.too_large': 'The uploaded file exceeds the size limit.',
    'error.not_found': 'The requested item was not found.',
    'error.internal': 'Internal server error. Please try again shortly.',
    'error.network': 'Network error. Please check your connection and try again.',
    'error.unknown': 'Something went wrong. Please try again.',
  },
};

let currentLang = 'en';

export function getLang() {
  return currentLang;
}

export function setLang(lang) {
  if (STRINGS[lang]) {
    currentLang = lang;
  }
}

export function t(key, params = null) {
  const dict = STRINGS[currentLang] || STRINGS.en;
  let value = dict[key] ?? STRINGS.en[key] ?? key;
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      value = value.replaceAll(`{${k}}`, String(v ?? ''));
    }
  }
  return value;
}

export function formatApiError(err) {
  if (!err) return t('error.unknown');
  if (err.message && typeof err.message === 'string' && err.message.trim()) {
    return err.message;
  }
  const code = err.code || err.error;
  if (code && STRINGS.en[`error.${code}`]) {
    return t(`error.${code}`);
  }
  return t('error.unknown');
}
