# Web API contract (server <-> web front-end)

The server (`crates/server`, binary `osu-replay-server`) serves the static
front-end from `web/` and this JSON API. Everything is free and anonymous: no
account, no quotas, no watermark, every resolution / fps / skin option open.

Data lives under `$OSU_REPLAY_DATA` (default `./data`): renders, cached
beatmapsets, skin library, SQLite database.

## Pages

| Path | Serves |
|---|---|
| `GET /` | `web/index.html` — upload form, options, recent renders |
| `GET /v/{id}` | `web/video.html` with `<!--OG_META-->` in its `<head>` replaced by OpenGraph / Twitter tags for the render (title, description, `og:video` = the MP4, `og:image` = the thumbnail) so the link embeds in Discord & co. 404 page when unknown. |
| `GET /static/*` | other files of `web/` (`/static/app.js` → `web/app.js`) |
| `GET /media/{id}.mp4` | the video (HTTP range requests supported) |
| `GET /media/{id}.jpg` | the thumbnail |
| `GET /media/{id}.osr` | the replay file (download name: `{player} - {artist} - {title} [{version}].osr`) |
| `GET /media/{id}/stream/stream.m3u8` and `GET /media/{id}/stream/*` | live HLS stream of the video **while it renders** (EVENT playlist, fMP4 segments, audio included; `#EXT-X-ENDLIST` when complete). `Cache-Control: no-cache` on the playlist. Available from the first segment until some time after `done` (then the MP4 is the reference; the stream may be deleted). |

## JSON API

Errors: non-2xx with `{"error": "<code>", "message": "<human text>"}`.
Codes: `bad_request`, `not_osu_standard`, `invalid_replay`, `replay_url_unsupported`,
`replay_download_failed`, `osu_api_not_configured`, `beatmap_not_found`
(the UI then asks for the .osz), `too_large`, `not_found`, `internal`.

### `POST /api/renders` — start a render (multipart/form-data)

| Field | Type | |
|---|---|---|
| `replay` | file (.osr, ≤ 10 MB) | either this… |
| `replay_url` | text | …or a link: an osu! score page (`https://osu.ppy.sh/scores/{id}`, `/scores/osu/{id}`) or a direct http(s) link to a `.osr` file |
| `beatmap` | file (.osz, ≤ 200 MB), optional | only needed for maps the mirrors don't have |
| `skin_id` | text, optional | from `GET /api/skins`; default `"default"` |
| `options` | text (JSON), optional | `RenderOptions` below; missing fields take defaults |

→ `202 {"id": "aB3dE9xQ", "share_url": "/v/aB3dE9xQ", "status_url": "/api/renders/aB3dE9xQ"}`

`RenderOptions` (serde of `osu_pipeline::RenderOptions`, all fields optional):

```json
{
  "render": {
    "width": 1920, "height": 1080, "fps": 60,
    "background_dim": 0.8, "undim_in_breaks": true,
    "cursor_size": 1.0, "cursor_trail": true,
    "beatmap_colors": true, "hit_judgments": true, "hide_300s": false,
    "follow_points": true,
    "hud": { "score": true, "combo": true, "accuracy": true, "hp_bar": true,
             "progress": true, "key_overlay": true, "hit_error_meter": true,
             "pp_counter": true, "judgment_counter": true, "mods": true,
             "play_info": true, "unstable_rate": true, "strain_graph": false,
             "aim_error_meter": false },
    // customisation — see RenderSettings docs in crates/render/src/lib.rs
    "break_dim": 0.5, "background_blur": 0.0, "background_parallax": false,
    "kiai_flash": false,
    "cursor_trail_length": 1.0, "cursor_trail_glow": false,
    "cursor_rainbow": false, "cursor_ripples": false,
    "cursor_scale_to_cs": false, "skin_cursor": true,
    "slider_snaking_in": true, "slider_snaking_out": false,
    "approach_circles": true, "combo_numbers": true, "hit_lighting": false,
    "objects_rainbow": false, "objects_flash_to_beat": false,
    "show_slider_breaks": false,
    "combo_colors": [],          // [[r,g,b], …] overrides skin + beatmap colours
    "playfield_scale": 1.0, "playfield_borders": false, "hud_scale": 1.0,
    "motion_blur": 1,            // 1 = off, 2..16 sub-frames blended per frame
    "results_screen_s": 0        // seconds to add for the results screen
  },
  "codec": "h264",            // h264 | hevc | av1
  "quality": "standard",      // low | standard | high
  "hardware_encoding": true,
  "music_volume": 0.6, "hitsound_volume": 0.6,
  "audio": {
    "master_volume": 1.0,              // gain on the combined mix (0..=1)
    "use_beatmap_hitsounds": true,    // use map samples when available
    "combo_break_sound": true,
    "slider_slide_sounds": false,     // loop slide and whistle while tracking sliders
    "spinner_sounds": true,           // rising spin sound and spinner bonuses
    "nightcore_beats": true,          // add skin percussion when Nightcore is active
    "keep_pitch_on_rate_change": true, // DT and HT; NC and DC always shift pitch
    "audio_offset_ms": 0              // integer delay in video time (-200..=200)
  },
  "skip_intro": true
}
```

Positive audio offsets delay music and gameplay sounds together. Negative
offsets advance them. Missing skin sounds use the built-in samples. When
results are enabled, music fades from the results transition to the end of
the video or the end of the song, whichever comes first.

Limits the server enforces: width×height ≤ 3840×2160 (even numbers), fps ∈
{30, 60, 120, 144, 240}; anything else → `bad_request`.

### `GET /api/renders/{id}` — status

```json
{
  "id": "aB3dE9xQ",
  "status": "queued",          // queued | downloading | rendering | done | failed
  "stage": "rendering",        // pipeline stage when rendering: preparing | simulating | audio | rendering | finalizing | done
  "progress": 0.42,            // 0..1 overall
  "queue_position": 0,         // when queued
  "render_fps": 812.5,         // frames rendered per second, when rendering
  "eta_s": 7.5,                // estimate, may be null
  "error": null,               // {"error", "message"} when failed
  "created_at": 1765720000,    // unix seconds
  "finished_at": null,
  "elapsed_s": null,           // render wall time when done
  "replay": {                  // from the .osr header, known at once
    "player_name": "simnJS", "mods": ["HD", "DT"],
    "n300": 143, "n100": 39, "n50": 9, "nmiss": 43,
    "max_combo": 30, "score": 162513, "accuracy": 0.7564,
    "played_at": 1765718000, "beatmap_md5": "78f2…"
  },
  "beatmap": {                 // once known (after download): osu_sim::BeatmapInfo subset
    "title": "SAD!", "artist": "XXXTENTACION", "version": "Depression",
    "creator": "Chromoxx", "beatmap_id": 1593361, "beatmapset_id": 757410,
    "stars": 4.15
  },
  "result": {                  // when done: osu_pipeline::RenderSummary subset
    "pp": 41.2, "grade": "C", "stats": { …osu_sim::Stats… },
    "video_duration_s": 103.4, "width": 1920, "height": 1080, "fps": 60,
    "size_bytes": 48123456, "encoder": "h264_nvenc"
  },
  "stream_url": "/media/aB3dE9xQ/stream/stream.m3u8", // once the first segment exists (rendering), null before
  "video_duration_s": 103.4,               // known once rendering starts: lets the player decide when to start
  "video_url": "/media/aB3dE9xQ.mp4",      // when done
  "thumbnail_url": "/media/aB3dE9xQ.jpg",  // when done
  "replay_url": "/media/aB3dE9xQ.osr",
  "beatmap_url": "https://osu.ppy.sh/beatmapsets/757410#osu/1593361",
  "share_url": "/v/aB3dE9xQ",
  "skin": {"id": "default", "name": "Default"}
}
```

### `GET /api/renders/{id}/events` — live status (Server-Sent Events)

Each event: `event: status`, `data:` the same JSON as `GET /api/renders/{id}`.
Sent on every change (progress at most ~4 times per second); the stream closes
after `done` or `failed`.

### `GET /api/renders?limit=24&before={unix}` — recent finished renders

`{"renders": [ <status objects, status "done" only, newest first> ]}`

### `GET /api/skins` — skin library

```json
{"skins": [
  {"id": "default", "name": "Default", "author": "osu-replay",
   "source": "builtin",            // builtin | catalog | upload
   "preview_url": "/media/skins/default/preview.jpg",  // null until generated
   "popularity": null,             // catalog: how widely used (for sorting), else null
   "tags": []},                    // e.g. ["popular", "clean", "anime", "dark"]
  {"id": "whitecat-2-1", "name": "WhiteCat 2.1", "author": "cyperdark",
   "source": "catalog", "preview_url": "/media/skins/whitecat-2-1/preview.jpg",
   "popularity": 98962, "tags": ["popular", "clean"]},
  …
]}
```

Order: built-in first, then catalog skins by popularity, then uploads (newest
first). Catalog skins are well-known community skins offered by default; the
server downloads a catalog skin from its source the first time it is used (or
in the background at startup) and caches it; the render waits for it
(`status: "downloading"`). Previews are frames rendered by our own renderer
with that skin (same demo scene for every skin), generated once and cached.

`GET /media/skins/{id}/preview.jpg` — the preview (16:9, 640x360).

### `POST /api/skins` — add a skin (multipart, field `skin`: .osk ≤ 100 MB)

→ `201 {"id": "…", "name": "…", "author": "…", "preview_url": null}` (same
skin uploaded twice → same id). The UI uploads a custom skin here, then
passes its `skin_id` to `POST /api/renders`.

### `GET /api/stats`

`{"renders_total": 123, "renders_queued": 2, "renders_running": 1}`

## osu! account link (operator, one time) — needed for score links

osu!'s replay download endpoint (`GET /api/v2/scores/{id}/download`) needs a
*user* token, not a client-credentials one. The operator links an osu! account
once; the server then downloads replays with it, refreshing the token itself.

- Env: `OSU_CLIENT_ID`, `OSU_CLIENT_SECRET` (an OAuth application created at
  osu.ppy.sh → Settings → OAuth), `OSU_REDIRECT_URI` (default
  `{PUBLIC_URL}/auth/osu/callback`, must match the application's callback URL),
  optional `OSU_REPLAY_ADMIN_TOKEN` (required as `?token=` on the login route when set).
- `GET /auth/osu/login` → redirect to osu! authorize (scope `public identify`).
- `GET /auth/osu/callback?code&state` → stores the token pair in
  `$OSU_REPLAY_DATA/osu_token.json`, shows the linked username.
- Without a linked account, score links fail with `osu_api_not_configured`.

## Progressive playback (watch while it renders)

Renders are much faster than real time, so the share page starts playing the
HLS `stream_url` as soon as it appears, while the render keeps going ahead of
the playhead. The player starts only when it can play to the end without
stalling: remaining render time `(1 - progress) * eta-based estimate` ≤ video
time left after the current position (plus a small margin); otherwise it shows
the progress and starts later. When the status becomes `done`, the page keeps
the current position and switches to the MP4 (`video_url`) at the next
convenient moment (or on pause / seek), which also enables download.
