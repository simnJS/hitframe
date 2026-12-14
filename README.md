<p align="center">
  <img src="web/favicon.svg" width="72" height="72" alt="">
</p>

<h1 align="center">Hitframe</h1>

<p align="center">
  Free osu!standard replay renderer, written in Rust.<br>
  Drop an <code>.osr</code> or paste a score link, get an MP4 and a page to share it.
</p>

<p align="center">
  <a href="https://osu.simnjs.fr">osu.simnjs.fr</a>
</p>

---

Hitframe turns an osu!standard replay into a video: the play is simulated
frame by frame on the real beatmap, drawn on the GPU with your skin and
encoded to MP4. Every option is free, with no account and no watermark.

- **Exact simulation.** Every hit is judged again from the replay: 300/100/50/miss,
  slider ticks and ends, combo, score, HP, unstable rate. It matches osu!'s results
  on the test replays. Star rating and pp follow osu!'s July 2026 algorithm
  (a patched [rosu-pp](third_party/rosu-pp/NOTICE.md)).
- **Fast.** With a GPU, a whole play renders in seconds: about 5 s for an 80 s map at
  1080p60 on an RTX 4080. wgpu renders the frames, NVENC encodes them in parallel
  chunks, and the audio is mixed while the video renders.
- **Watch while it renders.** The share page streams the video (HLS) before the MP4 is done.
- **Any skin.** Upload a `.osk`, or pick one from a catalog of well-known skins with
  previews drawn by the renderer itself.
- **Everything is configurable.**
  - Video: up to 4K and 240 fps, H.264/HEVC/AV1.
  - Gameplay: cursor and trail, background dim and blur, HUD elements, hit error meter,
    key overlay, pp counter, strain graph, motion blur, results screen.
  - Audio: volumes, hitsounds, nightcore beats, pitch.
- **No GPU? Still works.** Without a GPU, it renders on the CPU (Mesa lavapipe +
  libx264). The public instance currently runs this way.

## How it works

| Crate | What it does |
|---|---|
| [`osr`](crates/osr) | `.osr` parser (stable and lazer exports) |
| [`osu-sim`](crates/sim) | Replays the input on the beatmap: judgments, combo, score, HP, pp timelines |
| [`osu-skin`](crates/skin) | Skin loading (`.osk`/folder, `skin.ini`, @2x, animations, sounds) and a built-in default skin |
| [`osu-renderer`](crates/render) | wgpu renderer of a simulated play. Headless for video, and a canvas target for the browser (WebGPU/WebGL2) |
| [`osu-encode`](crates/encode) | Audio mix (music + hitsounds, DT/HT/NC) and video encoding through ffmpeg, with NVENC when available |
| [`osu-pipeline`](crates/pipeline) | Replay + beatmap + skin → simulation → frames → MP4, chunked and streamed |
| [`osu-render-cli`](crates/cli) | `osu-render` command line tool |
| [`osu-replay-server`](crates/server) | The web app: uploads, score links, beatmap mirrors, render queue, share pages, live stream |

The web front end in [`web/`](web) is plain HTML, CSS and JavaScript, with no build step.
The HTTP API is documented in [`docs/api.md`](docs/api.md), and performance notes are
in [`docs/perf/`](docs/perf).

## Run it

You need Rust (stable, edition 2024), ffmpeg on `PATH`, and a Vulkan, Metal, DX12 or GL
driver. An NVIDIA GPU makes encoding much faster but is optional.

Render a replay from the command line:

```sh
cargo run --release -p osu-render-cli -- replay.osr --beatmap map.osz --skin skin.osk -o replay.mp4
```

Run the web app on http://localhost:8080:

```sh
cargo run --release -p osu-replay-server
```

The server keeps renders, caches and its SQLite database in `./data`
(`OSU_REPLAY_DATA`). It serves `./web` (`OSU_REPLAY_WEB_DIR`). Beatmaps come from
public mirrors. Score links (`osu.ppy.sh/scores/…`) need an osu! OAuth application:
see [docs/api.md](docs/api.md#osu-account-link-operator-one-time--needed-for-score-links).

Docker (the image renders on the CPU unless a GPU is passed through):

```sh
docker build -f deploy/Dockerfile -t hitframe .
docker run -p 8080:8080 -v "$PWD/data:/data" hitframe
```

See [deploy/README.md](deploy/README.md) for how the public instance is deployed.

### Tests

```sh
cargo test --workspace
./scripts/fetch-testdata.sh     # test beatmaps and extra replays
cargo test --release --workspace -- --ignored   # slow end-to-end renders and pp checks
```

## License

Hitframe is free software under the [GNU Affero General Public License v3.0](LICENSE).
If you run a modified version as a service, you must publish its source.

Third-party parts keep their own licenses:

- [`third_party/rosu-pp`](third_party/rosu-pp) (MIT). Our changes are listed in its NOTICE.md.
- The Geist fonts in [`web/vendor/fonts`](web/vendor/fonts) and the Exo 2 fonts in
  [`crates/skin/assets/fonts`](crates/skin/assets/fonts) (SIL Open Font License 1.1).
- [hls.js](web/vendor/hls.js) (Apache-2.0).

The site's visual direction follows the *unslop* method by Damir Sokolovsky
(CC BY 4.0).

Hitframe is a fan project. It is not affiliated with osu! or ppy Pty Ltd. "osu!" is a
trademark of ppy Pty Ltd.
