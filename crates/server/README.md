# osu-replay-server

The web app: upload a replay (or paste a score link), get a rendered MP4 and a
share page at `/v/{id}`. The full API is in [`docs/api.md`](../../docs/api.md);
the section below documents the routes and fields the instant in-browser player
uses (see `docs/perf/instant-playback.md` §4), to be merged into `docs/api.md`.

## Instant player inputs

On `/v/{id}` the browser replays the render at once with the WASM build of the
simulator and renderer while the server renders the MP4. Everything it needs
comes from this server (no third-party mirror: CORS, rate limits, uploaded
maps and 100 MB videos make them unusable from a browser).

### `player` in the render JSON

`GET /api/renders/{id}`, its `events` stream and `GET /api/renders` carry a new
`player` object (only added: no existing field changed). It is `null` for
renders created before this field existed.

```json
"player": {
  "replay_url": "/media/Ab3dE5gH.osr",
  "beatmap_bundle_url": "/media/Ab3dE5gH.osz",
  "beatmap_md5": "c7b6d6f0e9d1c3a8b2a4e5f60718293a",
  "beatmapset_id": 757410,
  "skin_id": "default",
  "skin_url": null,
  "options": { "render": { "width": 1920, "height": 1080, "fps": 60, "...": "..." },
               "codec": "h264", "quality": "standard", "music_volume": 0.6, "...": "..." }
}
```

| Field | Meaning |
|---|---|
| `replay_url` | The `.osr` (same as the top-level `replay_url`). |
| `beatmap_bundle_url` | The stripped beatmap bundle (below). |
| `beatmap_md5` | MD5 of the played `.osu`, the difficulty the bundle holds (same as `replay.beatmap_md5`). |
| `beatmapset_id` | Set ID when known: at creation for mirror maps, from the `.osu` for uploads; `null` for unsubmitted maps. `beatmap.beatmap_id` gives the difficulty ID once the map is read. |
| `skin_id` | The render's skin (same as `skin.id`). |
| `skin_url` | `/api/skins/{skin_id}.osk`, or `null` for the built-in skin. |
| `options` | The complete `RenderOptions` the renderer received, defaults filled in: draw with these to look like the MP4. |

### `GET /media/{id}.osz`: stripped beatmap bundle

A zip with only what the render's difficulty needs, at the archive root:

- the `.osu` whose MD5 is `beatmap_md5` (no other difficulty),
- its `AudioFilename`,
- its background image (first `0,0,"file"` event),
- the custom hitsound samples it uses: `{normal,soft,drum}-{hitnormal,hitwhistle,hitfinish,hitclap,slidertick,sliderslide,sliderwhistle}{index}.{wav,ogg,mp3}`
  for the sample indices of its timing points and objects, and the per-object sample files.

Videos, storyboards (`.osb`, sprites, storyboard sounds) and other difficulties
are left out. Entries are copied still compressed. SAD! (757410): 2,687,924 B `.osz`
→ 2,679,687 B bundle (that set has no video: only the 3 other difficulties go; sets
with a video or a storyboard shrink by tens of MB).

- Uploaded `.osz`: bundled at upload (the upload itself is deleted after the
  render), stored as `renders/{id}/bundle.osz`; available as soon as the
  render is accepted.
- Mirror maps: built on the first request from the `.osz` the renderer cached
  under `$OSU_REPLAY_DATA/beatmaps/`, then kept as
  `beatmaps/bundles/{md5}.osz` and shared by every render of that difficulty.
- Until the map is downloaded (status `queued`/`downloading` the first time a
  map is used): `404 {"error":"beatmap_not_ready"}`; retry once the status is
  `rendering`. A finished render without a beatmap: `404 {"error":"beatmap_not_found"}`.
- Headers: `Content-Type: application/x-osu-beatmap-archive`,
  `Cache-Control: public, max-age=86400, immutable`, `Accept-Ranges: bytes`
  (Range requests answer `206`), `Last-Modified` / conditional requests.

### `GET /api/skins/{skin_id}.osk`: skin archive

The cached `.osk` of an uploaded or catalog skin, as the renderer uses it.
`Content-Type: application/x-osu-skin-archive`,
`Cache-Control: public, max-age=86400, immutable` (an ID always names the same
archive), Range requests supported.

- `default`: `404 {"error":"builtin_skin"}`. The built-in skin is never
  downloaded: `osu-skin` embeds it pre-baked (`crates/skin/assets/builtin.bin`,
  `include_bytes!`, LZ4 pixels decoded in ~10 ms), so the player's WASM has it
  and must use `osu_skin::builtin_skin()`, not regenerate it (925 ms in WASM).
  Custom skins also fall back to it for missing elements.
- A catalog skin not downloaded yet: `404 {"error":"skin_not_ready"}`. Creating
  a render with a catalog skin now starts its download at once (not when the
  render leaves the queue), so it is usually there within seconds.
- Unknown skin: `404 {"error":"not_found"}`.

### Player build: `/static/player/`

`/static/` serves `$OSU_REPLAY_WEB_DIR` (default `./web`), so the player's
wasm-bindgen output goes in `$OSU_REPLAY_WEB_DIR/player/` and is served at
`/static/player/…`: `.wasm` as `application/wasm` (needed for
`WebAssembly.instantiateStreaming`), `.js` as `text/javascript`,
`Cache-Control: public, max-age=300`. Precompressed siblings are used when the
client accepts them: put `x.wasm.br` and/or `x.wasm.gz` next to `x.wasm`
(e.g. `brotli -q 11 -k x.wasm`) and the server answers with
`Content-Encoding: br`/`gzip` and the original `Content-Type`; any `/static/`
file works the same way.
