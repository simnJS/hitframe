# hls.js (vendored)

- Package: [hls.js](https://github.com/video-dev/hls.js) **1.7.5**, file
  `dist/hls.light.min.mjs` (ES module, light build: no alternate audio,
  subtitles or DRM) copied unchanged from the npm tarball.
- npm tarball `hls.js-1.7.5.tgz`: sha1 `43ac4c1ee623f1641b59fb9adc43423ea5e11038`
  (matches the registry's `dist.shasum`), sha512 integrity
  `sha512-QeE7+eC4fQ5LoeUbfg86tf6M5Nr9LMPMtRCRN42SsKM7AAKGjNULFFlWfKlNZDtBbFBmwQ8VM/pKIcx7TvNE5g==`.
- License: Apache License 2.0, see `LICENSE` (copied from the package).
- Used by `web/live-player.js` to play the live HLS stream of a render where the
  browser has Media Source Extensions; loaded on demand, from this server only.

Update: `npm pack hls.js@<version>`, extract, copy `dist/hls.light.min.mjs` and
`LICENSE` here, update this file.
