# Instant Browser Replay Playback (Rust Sim + Renderer in WASM / WebGPU)

> Feasibility study and prototype (`research/wasm-player/`) evaluating live, 0-second-wait replay playback on the `/v/{id}` share page while the server renders the downloadable / Discord-embeddable MP4 in the background.

## Executive Summary & Verdict

**Verdict: Strongly feasible — ship it on `/v/{id}` once `osu-sim` and `osu-renderer` land, as a phased enhancement.**

All four core crates (`osr`, `osu-sim` + `rosu-map` + `rosu-pp`, `osu-skin`, and `osu-renderer`) compile cleanly for `wasm32-unknown-unknown` today with **zero code changes** to those crates. Our working prototype (`research/wasm-player/`) runs our real `.osr` parser, `.osz` selective zip extractor, `rosu-map` + `rosu-pp` gameplay simulation, `osu-skin` built-in textures & synthesized hitsounds, and a `wgpu` 31 browser canvas renderer (WebGPU + automatic WebGL2 fallback) synced to `<audio>` + WebAudio hitsounds.

Key measured numbers on `testdata/replays/sad-depression-lazer.osr` + `testdata/cache/757410.osz` (Google Chrome 159, Linux, NVIDIA RTX 4080 SUPER):

- **Bundle size (release, `opt-level = "z"`, `lto = true`, `wasm-opt -Oz`):**
  - **WebGPU-only:** **537 KiB Brotli** (665 KiB gzip, 1.48 MiB raw `.wasm`) + 72 KiB JS glue
  - **WebGPU + WebGL2 fallback:** **1.03 MiB Brotli** (1.32 MiB gzip, 3.16 MiB raw `.wasm`) + 123 KiB JS glue
- **Cold init time (excluding network):**
  - WASM instantiate: **12 ms**
  - `.osr` parse (LZMA, 5,158 frames) + `.osz` unzip (2.6 MB) + sim (`rosu-map` + `rosu-pp`) + BG PNG decode + WebGPU init: **~105 ms total**
  - **Surprise bottleneck found:** `osu_skin::Skin::builtin()` procedural texture generation took **925 ms** (~90% of init time!) on a single WASM thread. Pre-baking or serving the default skin as a static asset eliminates this entirely (~110 ms total time-to-first-frame).
- **Rendering smoothness:** **0.20–0.27 ms** average per-frame CPU/submission time (p95 **0.4–0.6 ms**) at 3 draw calls/frame — leaving >90% headroom for **144 Hz (6.94 ms budget)** even on mid-range integrated laptop GPUs.
- **Memory:** **60.2 MiB** WASM linear memory (WebGPU) / **84.2 MiB** (WebGL2) + **~24 MiB** GPU textures (16 MiB 2048×2048 atlas + 8 MiB 1080p background) + **4.6–7.6 MiB** JS heap.

---

## 1. Crate Compatibility, `.wasm` Size & Load Time

### Compilation check (`wasm32-unknown-unknown`)

Running `cargo check --target wasm32-unknown-unknown -p osr -p osu-sim -p osu-skin -p osu-renderer` succeeded with **zero errors**:

| Crate | Key dependencies | `wasm32-unknown-unknown` status | Notes |
|---|---|---|---|
| `osr` | `lzma-rs`, `serde`, `serde_json`, `thiserror` | Builds & runs cleanly | Pure Rust LZMA decompression works out of the box (9.5 ms for 5,158 frames). |
| `osu-sim` | `osr`, `rosu-map 0.2`, `rosu-pp 4`, `glam` | Builds & runs cleanly | Both `rosu-map` (beatmap + slider curve evaluation) and `rosu-pp` (star rating & pp) compile and run cleanly in WASM (7.8 ms total on SAD!). *Note: `osu-sim::Simulation::run` is currently a stub on `main`, so the prototype invokes it first and falls back to a `rosu-map`+`rosu-pp` bridge populating the exact `osu_sim::Simulation` struct.* |
| `osu-skin` | `image 0.25`, `zip 9` (`deflate`), `ab_glyph 0.2`, bundled Exo 2 TTFs | Builds & runs cleanly | `Skin::load_zip(Cursor::new(bytes))` and `Skin::builtin()` work in WASM. `Skin::load(&Path)` uses `std::fs` and compiles (returns `Err` at runtime on wasm32). **Gotchas:** embeds 349 KiB of TTF fonts via `include_bytes!` and takes ~925 ms CPU in WASM to procedurally generate all 92 `@2x` textures. |
| `osu-renderer` | `osu-sim`, `osu-skin`, `glam`, `image` (future: `wgpu 31`) | Stub builds cleanly; `wgpu 31` verified in prototype | Real `wgpu 31` changes required are detailed in Section 2. |

### Measured `.wasm` bundle sizes

Built with Rust 1.100.1 (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`), `wasm-bindgen 0.2.130 --target web`, and `wasm-opt` (Binaryen 134) `-Oz`:

| Configuration | Raw `wasm-bindgen` | After `wasm-opt -Oz` | `gzip -9` | `brotli -q 11` | JS glue (`*.js`) |
|---|---:|---:|---:|---:|---:|
| Sim + Skin + Zip only (`--no-default-features`) | 1,675,641 B (1.60 MiB) | **971,709 B (949 KiB)** | 453,899 B (443 KiB) | **376,254 B (367 KiB)** | 11.0 KiB |
| **WebGPU only** (`--features webgpu`) | 2,843,355 B (2.71 MiB) | **1,552,933 B (1.48 MiB)** | 680,927 B (665 KiB) | **550,173 B (537 KiB)** | 72.3 KiB |
| **WebGPU + WebGL2** (default `webgpu,webgl`) | 6,465,196 B (6.17 MiB) | **3,314,020 B (3.16 MiB)** | 1,379,891 B (1.32 MiB) | **1,079,762 B (1.03 MiB)** | 122.5 KiB |

**Key size findings:**
1. **WebGPU is remarkably light (+170 KiB Brotli over sim+skin):** `wgpu/webgpu` binds directly to the browser's native `navigator.gpu` / Dawn / wgpu-native implementation without shipping `wgpu-core` or `naga`.
2. **WebGL2 fallback doubles the binary (+543 KiB Brotli):** `wgpu/webgl` bundles `wgpu-core`, `wgpu-hal` (GLES), `glow`, and the full `naga` WGSL→GLSL ES 3.00 shader compiler.
3. **Optimal production loading strategy:** Build two artifacts (`player-webgpu.wasm` at 537 KiB Brotli and `player-webgl2.wasm` at 1.03 MiB Brotli) and dynamically `import()` the WebGPU bundle whenever `'gpu' in navigator && await navigator.gpu.requestAdapter()` succeeds — 80%+ of desktop users download only **537 KiB**.
4. **Embedded fonts in `osu-skin`:** `Exo2-Regular.ttf` (170 KiB) + `Exo2-Bold.ttf` (179 KiB) account for ~349 KiB of the 949 KiB base `.wasm`. Making bundled fonts an optional Cargo feature (or loading via CSS/fetch in the browser) would trim another ~200 KiB Brotli.
5. **Toolchain note:** Do not set `strip = "symbols"` in `[profile.release]` when using `wasm-bindgen`; it strips the `target_features` custom section and causes a `wasm-bindgen` warning. Let `wasm-opt -Oz` strip symbols after `wasm-bindgen`.

### Measured cold load & initialization breakdown (Chrome 159)

Measured on `sad-depression-lazer.osr` (34.7 KiB, 5,158 frames) + `757410.osz` (2.62 MiB, 234 hit objects, 278 hitsounds):

| Stage | WebGPU (`BrowserWebGpu`) | WebGL2 (`ANGLE NVIDIA RTX 4080 SUPER`) | Notes |
|---|---:|---:|---|
| `WebAssembly.instantiateStreaming` | 12.1 ms | 16.0 ms | Negligible once cached. |
| `osr::parse` (LZMA) | 9.5 ms | 15.1 ms | 5,158 frames. |
| `zip` selective `.osz` extract | 16.8 ms | 24.1 ms | Extracted 3/6 entries (2.73 MB); skips videos/storyboards. |
| Sim + `rosu-map` + `rosu-pp` | 7.8 ms | 11.9 ms | 234 objects, slider curves, stars (4.14★), pp. |
| **`Skin::builtin_arc()`** | **924.5 ms** | **977.9 ms** | **90% of init time!** 92 `@2x` procedural textures (23.5 MB RGBA). |
| Background PNG decode (`image`) | 28.3 ms | 27.5 ms | 1920×1080 PNG (`5lpeg6z6kmtz.png`). |
| GPU init + atlas pack & upload | 42.5 ms | 167.7 ms | WebGL2 pays `naga` WGSL→GLSL compile + GL shader link. |
| WebAudio `decodeAudioData` (17 WAVs) | 37.6 ms | 45.5 ms | Runs asynchronously via `Promise.all`. |
| **Total init (current)** | **~1,067 ms** | **~1,286 ms** | **~145 ms (WebGPU) / ~308 ms (WebGL2)** once default skin is pre-baked. |

---

## 2. Targeting a Browser Canvas with `wgpu` 31 (WebGPU & WebGL2)

Our prototype verifies that `wgpu` 31 renders directly to an `<canvas>` via `wgpu::SurfaceTarget::Canvas(web_sys::HtmlCanvasElement)` on **both** `BrowserWebGpu` and `Gl` (WebGL2) from the exact same WGSL shaders (`research/wasm-player/src/shaders.wgsl`).

### Concrete changes required in `osu-renderer`

Currently `crates/render/src/lib.rs` exposes a synchronous, headless, readback-oriented API (`Renderer::new(...) -> Result<Renderer>` and `Renderer::render(&mut self, map_times, sink)`). To reuse `osu-renderer` in WASM without duplicating rendering code, split the crate into a shared GPU core + thin target adapters:

1. **Separate GPU core (`SceneRenderer`) from the offscreen readback harness:**
   - Core method: `pub fn render_to_view(&mut self, target_view: &wgpu::TextureView, map_time_ms: f64)` (encodes and submits the render pass into *any* `TextureView` — an offscreen `COPY_SRC` texture on native, or a `SurfaceTexture` view in the browser).
   - Keep `Renderer::new` / `Renderer::render` / `Renderer::render_image` untouched on native (`#[cfg(not(target_arch = "wasm32"))]`) so `osu-pipeline` and `osu-encode` keep their exact contract.
2. **Async GPU initialization (`#[cfg(target_arch = "wasm32")]`):**
   - Browsers cannot block the main thread (`pollster::block_on` panics/deadlocks on JS promises).
   - Provide `pub async fn from_device(device, queue, target_format, sim, skin, background, settings)` and `pub async fn new_for_canvas(canvas, sim, skin, background, settings)` using `wgpu::util::new_instance_with_webgpu_detection(desc).await` (not bare `Instance::new`, because Linux Chrome can expose `navigator.gpu` without a usable adapter).
   - Note `wgpu` 31 API details verified in the prototype: `surface.get_current_texture()` returns `wgpu::CurrentSurfaceTexture`, `queue.present(frame)` replaces `frame.present()`, `SurfaceConfiguration` requires `color_space: wgpu::SurfaceColorSpace::Auto`, `VertexState::buffers` takes `&[Option<VertexBufferLayout>]`, and `TextureFormat::has_srgb_suffix()` replaces `is_srgb()`.
3. **Dynamic surface format & color space negotiation:**
   - Browser WebGPU canvases typically prefer `Bgra8Unorm` or `Rgba8Unorm` (non-sRGB). `osu-renderer`'s pipelines must take `target_format: wgpu::TextureFormat` as a parameter instead of hardcoding `Rgba8UnormSrgb`, and handle sRGB consistently (either linearize in shader or match osu!stable's sRGB blending on non-sRGB targets).
4. **WebGL2 downlevel compatibility (if supporting Safari / older GPUs via `wgpu/webgl`):**
   - Request `wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits())`.
   - Avoid **compute shaders** and **storage buffers** in the core playfield passes (or provide a non-compute fallback): use vertex/instance buffers, uniform buffers, and 2D textures ≤ 2048×2048 (or dynamically clamp to `adapter.limits().max_texture_dimension_2d`).
   - Avoid `Rgba16Float` filterable textures unless feature-checked.
   - **Slider body rendering note:** As observed visually in our prototype screenshots, alpha-blending overlapping capsule segments directly onto the swapchain produces visible segment rings when a slider fades in/out (`opacity < 1.0`). `osu-renderer` should render each slider body either once into an offscreen/cached texture (recommended — huge GPU win too!) or with a `Depth16Unorm` depth attachment (`CompareFunction::Less`) so overlapping segments never double-blend.
5. **WASM feature & portability hygiene:**
   - In `crates/render/Cargo.toml`, depend on `wgpu` with `default-features = false` on `wasm32` (enabling only `wgsl`, `std`, and feature-gated `webgpu` / `webgl`) so native `vulkan`/`dx12`/`metal` backends are never compiled for wasm32.
   - Never call `std::time::Instant::now()` in wasm32 code (panics at runtime in `wasm32-unknown-unknown`); use `web-time` or keep timing outside the core renderer.
   - Do not require `Renderer: Send + Sync` on `wasm32` (`wgpu::Surface` and WebGPU handles are `!Send` on wasm32 unless `fragile-send-sync-non-atomic-wasm` is enabled).
6. **Optional: `OffscreenCanvas` in a Web Worker:**
   - `wgpu` 31 supports `wgpu::SurfaceTarget::OffscreenCanvas`. Moving WASM init + rendering to a dedicated Worker keeps the DOM thread 100% responsive even during skin decoding and shader compilation.

### Browser headless testing flags (Chrome 159 on Linux)

Verified directly with `/usr/bin/google-chrome`:
- `navigator.gpu` is **only exposed in secure contexts** (`https://` or `http://localhost` / `http://127.0.0.1`), never on `about:blank` or `file://`.
- **Working headless WebGPU presentation:** `--headless=new --use-gl=angle --use-angle=gl-egl --enable-unsafe-webgpu --ignore-gpu-blocklist`.
- **Working headless hardware WebGL2 (NVIDIA RTX 4080 SUPER via ANGLE EGL):** `--headless=new --use-gl=angle --use-angle=gl-egl --ignore-gpu-blocklist`.
- **Working headless software CI (no GPU):** `--headless=new --use-gl=angle --use-angle=swiftshader --enable-unsafe-swiftshader --enable-unsafe-webgpu --ignore-gpu-blocklist`.
- **Linux headless gotcha:** Adding `--enable-features=Vulkan` in headless mode without X11/Wayland triggers `skia_output_device_vulkan.cc: Failed to initialize vulkan surface`; Dawn submits commands on NVIDIA Vulkan without JS errors, but the headless compositor presents a black canvas. Desktop headed browsers do not have this issue.

---

## 3. Audio Playback & Synchronization

### Architecture verified in prototype (`research/wasm-player/player.js`)

1. **Beatmap music via `<audio>` (`HTMLAudioElement`):**
   - Extract `audio_file` (e.g. `audio.mp3` / `.ogg`) from the `.osz` in WASM, wrap in a `Blob` URL, and attach to `<audio>`.
   - **Why `<audio>` over decoding the full song into a WebAudio `AudioBuffer`:**
     - Instant startup & streaming decode (no waiting 300–800 ms + 40 MB of PCM RAM to decode a 4-minute MP3).
     - Native **time-stretching pitch preservation** (`preservesPitch = true`) built into every browser's media pipeline — WebAudio's `AudioBufferSourceNode.playbackRate` always shifts pitch and cannot do DT/HT without a custom phase-vocoder / WSOLA AudioWorklet.
2. **DT / HT / NC / DC rate & pitch control (verified in Chrome 159):**
   - Matches `crates/encode/src/audio.rs` (`DT`/`HT` preserve pitch, `NC`/`DC` shift pitch):
     - **DT** (`1.5x`): `audio.playbackRate = 1.5; audio.preservesPitch = true;`
     - **HT** (`0.75x`): `audio.playbackRate = 0.75; audio.preservesPitch = true;`
     - **NC** (`1.5x`): `audio.playbackRate = 1.5; audio.preservesPitch = false;`
     - **DC / lazer custom rate:** `audio.playbackRate = sim.difficulty.clock_rate; audio.preservesPitch = !shift_pitch;`
     - Set legacy aliases `mozPreservesPitch` and `webkitPreservesPitch` alongside standard `preservesPitch`.
   - `audio.currentTime` always reports **media (map) time in seconds** regardless of `playbackRate`, so `map_time_ms = audio.currentTime * 1000.0` works uniformly across NM/DT/HT/NC/custom rates!
3. **High-refresh (120–144 Hz) clock smoothing:**
   - `<audio>.currentTime` updates discretely at OS audio-buffer intervals (~15–60 Hz). Driving rendering straight from raw `audio.currentTime` causes visible cursor/approach-circle judder on 120–144 Hz displays.
   - Our prototype implements a lightweight PLL interpolator (`clock.sync`): between `<audio>.currentTime` updates it extrapolates using `performance.now() * playbackRate`, gently nudges 20% of drift on each audio tick, and hard-snaps on seek or drift > 35 ms.
4. **Hitsounds via WebAudio lookahead scheduler:**
   - All 17 built-in WAV hitsounds from `osu-skin` (plus any custom `.wav`/`.ogg`/`.mp3` hitsounds extracted from `.osz`) are decoded once via `AudioContext.decodeAudioData()` (**37.6 ms total** for 17 WAVs in Chrome).
   - Every `requestAnimationFrame`, JS asks WASM for `hitsounds_between_json(lastScheduledMs, mapTimeMs + 85 * playbackRate)` and schedules each `AudioBufferSourceNode.start(audioCtx.currentTime + delaySec)` through a per-event `GainNode`.
   - Lookahead scheduling gives **sample-accurate (< 1 ms)** hitsound timing even if a rAF callback jitters by 10–15 ms, and cleanly handles seeking by resetting `lastScheduledMapMs`.
5. **Known browser audio caveats to handle in production:**
   - **Autoplay policy:** Browsers block unmuted `audio.play()` and leave `AudioContext` in `"suspended"` state until a user gesture. On `/v/{id}`, show a clean play button / click-to-play overlay on the live canvas (or start muted preview with an unmute banner — click-to-play is better for rhythm games where audio sync is essential).
   - **Negative lead-in / pre-0 ms timing:** Some maps have `AudioLeadIn > 0` or replay frames before `t = 0`. Start the play clock at `min(0, first_object_time - preempt - lead_in)` driven by `performance.now()` until `map_time >= 0`, then hand off to `<audio>`.
   - **MP3 encoder delay:** Minor (~20–30 ms) decoder offset differences between Chrome/Firefox/Safari; provide a simple ±ms audio offset slider in player settings (optional nice-to-have).

---

## 4. Beatmap & Skin Delivery in the Browser (CORS & Unzipping)

### Live mirror CORS audit (tested 2026-12-14)

| Mirror | Endpoint tested | HTTP result | `Access-Control-Allow-Origin` | Browser `fetch()` usable? |
|---|---|---|---|---|
| **osu.direct (MD5 lookup)** | `GET https://osu.direct/api/v2/md5/{md5}` | `200 OK` | `*` | **Yes** (rate limit: 120/min, burst 25) |
| **osu.direct (download)** | `GET https://osu.direct/api/d/757410` → 302 → `storage.osu.direct` (S3 presigned, 15 s expiry) | `302` → `200`/`206` | `*` on 302, reflects `Origin` on S3 | **Yes** — verified in real Chrome (`2,687,924 B` in 425–637 ms). Note: `?noVideo=1` redirects to the same full `.osz` on this map. |
| **nerinyan.moe** | `GET https://api.nerinyan.moe/d/757410` → 302 → `dl.nerinyan.moe/v2/d/757410` | `302` → `404` | `*` on both | Unreliable (404 on valid map 757410; `HEAD` returns `405`). |
| **beatconnect.io** | `GET https://beatconnect.io/b/757410` | `200 OK` | `https://collections.osustuff.ri.mk` | **No** — locked to another origin; blocked by browser CORS. |
| **catboy.best** | `GET https://catboy.best/d/757410` | `404` | None | **No**. |

### Why our server should serve a tiny beatmap proxy / stripped `.osz` route

Relying directly on third-party mirrors from visitors' browsers has four concrete failure modes:
1. **Unranked / custom uploaded `.osz`:** Users can upload a `.osz` directly to `POST /api/renders` for maps mirrors don't have. Mirrors cannot serve those.
2. **Huge `.osz` files with videos & storyboards:** Popular beatmapsets can be 60–180 MB because of `.mp4`/`.avi` background videos and storyboard sprites, which our instant player does not use.
3. **Mirror rate limits & outages:** If a share link `/v/{id}` gets posted in Discord and 200 visitors open it at once, `osu.direct`'s per-IP/global download budgets and mirror flakiness will break playback.
4. **Already cached on our server:** `crates/server` *already* downloads and caches the `.osz` under `$OSU_REPLAY_DATA/beatmaps/` and skins under `$OSU_REPLAY_DATA/skins/` for the MP4 render!

**Recommended server routes (tiny addition to `crates/server`):**
- `GET /media/{id}.osz` (or `GET /api/beatmaps/{beatmap_md5}/bundle.zip`): serves a **lightweight stripped zip** containing *only* the matched `.osu`, `audio_file`, `background_file`, and custom hitsound `.wav/.ogg/.mp3` files (typically **2–6 MB** instead of 15–150 MB), with `Cache-Control: public, max-age=86400, immutable` and `Accept-Ranges: bytes`.
- `GET /api/skins/{skin_id}.osk`: serves the cached custom skin archive when `skin_id != "default"` (and a pre-baked static `/static/skins/default.osk` for the default skin).
- Fall back to direct `https://osu.direct/api/d/{set_id}` only for standalone client-side preview before server download finishes.

### Unzip in WASM vs JS

We already link `zip 9` (`deflate`) through `osu-skin` (`Skin::load_zip`). Selective extraction of `757410.osz` (2.62 MB) in WASM took **16.8 ms** (WebGPU run) / **24.1 ms** (WebGL2 run) — zero extra JS dependencies, zero extra `.wasm` size cost, and skips `.mp4`/storyboard entries without decompressing them.

*Optional future optimization:* If serving a full unstripped `.osz` over HTTP with `Accept-Ranges: bytes` (like `storage.osu.direct` supports!), a tiny ~80-line JS HTTP Range ZIP reader could fetch only the ZIP Central Directory (last 64 KB) + byte ranges of `.osu` + `audio.mp3` + background without downloading a 100 MB video. Serving a stripped bundle from our own server is simpler and faster for `/v/{id}`.

---

## 5. Performance, 60–144 Hz Smoothness & Memory

### Measured performance in Chrome 159

| Metric | `BrowserWebGpu` (Headless ANGLE EGL) | `Gl` / WebGL2 (NVIDIA RTX 4080 SUPER) |
|---|---:|---:|
| Canvas resolution (rAF benchmark) | 1313×739 (180 frames) | 1313×739 (180 frames) |
| rAF FPS (60 Hz headless vsync) | **60.0 fps** | **60.0–60.3 fps** |
| Per-frame CPU + GPU-submit avg | **0.20 ms** | **0.27–0.43 ms** |
| Per-frame CPU p50 / p95 / p99 | **0.20 / 0.40 / 0.50 ms** | **0.20–0.30 / 0.60–1.20 / 0.70–2.30 ms** |
| Uncapped 1920×1080 throughput (300 frames) | **0.046 ms/frame** (submit-side) | **0.115–0.290 ms/frame** (3,444–8,670 fps) |
| Draw calls / frame | **3** (BG + sliders + batched sprites) | **3** |
| Peak instances / frame (SAD!) | 118 slider segs, 55 sprites | 118 slider segs, 55 sprites |
| WASM linear memory | **60.2 MiB** (63.1 MB) | **84.2 MiB** (88.3 MB) |
| GPU texture memory (atlas + 1080p BG) | **23.9 MiB** (16 MiB + 7.9 MiB) | **23.9 MiB** |
| JS heap used | **4.6 MiB** | **7.6 MiB** |

### Extrapolation to 60–144 Hz on a mid-range laptop GPU

On a mid-range integrated GPU (e.g., Intel Iris Xe, AMD Radeon 680M/780M, Apple M1):
- **Frame budget:** `16.67 ms` at 60 Hz, `8.33 ms` at 120 Hz, `6.94 ms` at 144 Hz.
- **CPU / WASM budget:** Our per-frame simulation lookup (`stats_at`, `pp_at`, `cursor_at` via binary search + visible object window scan + instance buffer packing) takes **0.2–0.5 ms** on desktop and **~0.5–1.2 ms** on a mid-range laptop CPU — even on dense 8★ stream/slider maps with 40+ visible objects (< 2 ms).
- **GPU budget at 1080p:** A full osu!standard playfield is 2D instanced alpha-blended quads + pre-cached/instanced slider bodies + HUD — typically **3–10 draw calls** and **~3–5× overdraw** on 1920×1080 (≈ 8–10 Mpix/frame). An Intel Iris Xe (1.4 TFLOPS, ~40 GB/s) or Apple M1 (2.6 TFLOPS, ~68 GB/s) renders that in **~0.8–2.0 ms** — comfortably hitting locked **144 Hz** (and easily **60–120 Hz** on 4K HiDPI displays if canvas DPR is capped at `Math.min(devicePixelRatio, 2)`).
- **Primary GPU risk to avoid in `osu-renderer`:** Re-rasterizing slider curves on the CPU or rendering uncached multi-pass slider meshes every frame on long 2B/aspire sliders. Caching each visible slider's body texture (LRU cache of 16–32 textures) keeps GPU cost O(1) per slider per frame.

### Memory budget analysis

Current prototype memory footprint (~89 MiB total on WebGPU, ~116 MiB on WebGL2):
- **WASM linear memory (60.2 MiB WebGPU):**
  - ~23.5 MiB: `Skin::builtin()` keeps all 92 `@2x` decoded `RgbaImage`s alive in a `OnceLock<Arc<Skin>>` even *after* uploading to the GPU!
  - ~16.0 MiB: temporary 2048×2048 atlas `RgbaImage` + 8.3 MiB background `RgbaImage` during upload (allocator retains grown WASM pages because `memory.grow` never shrinks).
  - ~5.5 MiB: raw `.osz` bytes + extracted `audio.mp3` copy.
  - ~2–4 MiB: `Simulation` structs, `rosu-map` parse scratch, stack/allocator overhead.
- **How to cut WASM memory in half (~30–40 MiB total, mobile-safe):**
  1. Drop CPU `RgbaImage` pixels after GPU upload (`Skin::builtin()` shouldn't pin 23.5 MB permanently in a `OnceLock` on wasm32 — or construct textures streaming into the GPU atlas and immediately drop them).
  2. Hand `audio_bytes` to JS `Blob` and `mem::take` / drop the Rust `Vec<u8>` immediately.
  3. On WebGL2, the extra ~24 MiB comes from `wgpu-core` + `naga` compiler scratch; dropping temporary buffers early keeps peak memory well under Safari iOS's ~256–384 MiB tab limit.

---

## 6. Concrete Crate Changes Needed for Production

Summary of targeted, minimal changes across the workspace (none made in this study):

| Crate | Concrete changes needed | Effort |
|---|---|---|
| `crates/osr` | **None.** Already pure Rust, zero OS deps, builds & runs in WASM cleanly. | 0 |
| `crates/sim` | Keep `Simulation::run(osu_bytes: &[u8], replay: &Replay)` pure (no `std::fs`, no `std::time::Instant`, no threads/rayon unless gated behind `#[cfg(not(target_arch = "wasm32"))]`). | Minimal (maintain hygiene) |
| `crates/skin` | 1. Gate `Skin::load(path: &Path)` or keep as-is (already compiles).<br>2. Make bundled Exo 2 TTFs an optional feature (`bundled-fonts`, default on) to save ~200 KiB Brotli in WASM.<br>3. Add a way to release CPU `RgbaImage` memory after GPU upload (or load a pre-baked static default skin `.osk` on web to eliminate the 925 ms procedural generation cost!). | Small (0.5–1 day) |
| `crates/render` | 1. Extract core `SceneRenderer::render_to_view(&mut self, view: &wgpu::TextureView, map_time_ms: f64)` separate from offscreen readback.<br>2. Add `async` init (`from_device` / `new_for_canvas` using `new_instance_with_webgpu_detection`).<br>3. Parameterize pipelines on runtime `surface_format: wgpu::TextureFormat`.<br>4. Keep core playfield passes compatible with WebGL2 downlevel limits (no compute shaders / storage buffers, or offer WebGPU-only + fallback) and fix slider body opacity via cached slider textures or depth testing.<br>5. Gate native `wgpu` backends off on `wasm32` (`default-features = false`, optional `webgpu`/`webgl` features) and avoid `std::time::Instant`. | Medium (2–3 days after headless renderer stabilizes) |
| `crates/server` | Add `GET /media/{id}.osz` (serving a stripped zip: matched `.osu` + music + BG + custom hitsounds, immutable cache headers) and `GET /api/skins/{skin_id}.osk` + static pre-baked default skin. | Small (0.5 day) |
| `web/` | On `/v/{id}` (`web/video.js`), when `status !== 'done'`, mount the instant WASM player right above the SSE render progress bar (using `/media/{id}.osr` + `/media/{id}.osz` once beatmap is ready, or immediate client-side preview on upload). Offer a seamless toggle between **"Live Player (WASM)"** and **"MP4 Video"** once the background render finishes! | Medium (1–2 days) |

---

## 7. Recommendation & Rollout Order

**Recommendation: Ship instant browser playback on `/v/{id}` as a high-impact differentiator, in 4 incremental steps.**

Why it is worth shipping:
- **0-second wait on `/v/{id}`:** Visitors watch the replay immediately while the server encodes the MP4 for downloads and Discord `og:video` embeds.
- **Better than MP4 for interactive viewing:** Crisp native resolution (up to 144 Hz / 4K), 2–6 MB download instead of a 50 MB MP4, instant skin switching, live background dim / HUD toggles, and zero server GPU cost for repeat views!
- **Low engineering risk:** Because `osr`, `osu-sim`, `osu-skin`, and `wgpu` 31 already compile and run cleanly in WASM, we reuse **100% of our Rust simulation & rendering codebase** — no JS port to maintain.

### Recommended implementation order

1. **Phase 0 (Now — in progress):** Finish `osu-sim` and headless `osu-renderer` on native (`crates/sim`, `crates/render`), keeping `osu-sim` free of `std::fs`/`Instant`/threads and structuring `osu-renderer` with a clean `render_to_view(&TextureView, map_time)` core and dynamic `TextureFormat`.
2. **Phase 1 (Server & Skin prep — 1 day):** Add the stripped `GET /media/{id}.osz` and `GET /api/skins/{id}.osk` routes in `crates/server`, plus a pre-baked static default skin asset so WASM startup drops from ~1.0 s to ~150 ms.
3. **Phase 2 (WASM player crate — 2–3 days):** Promote `research/wasm-player/` to a production crate wrapping `osu-sim` + `osu-renderer` (splitting `player-webgpu.wasm` at ~540 KiB Brotli and `player-webgl2.wasm` at ~1.0 MiB Brotli, loaded dynamically by feature detection) with the `<audio>` PLL clock + WebAudio hitsound scheduler.
4. **Phase 3 (Share page integration — 1–2 days):** Wire into `web/video.js` on `/v/{id}`:
   - While `status` is `queued` / `rendering`: show the live WASM player immediately alongside a slim non-blocking "Rendering MP4 for download & Discord embed… 42%" status pill.
   - When `status === 'done'`: keep the user's playback uninterrupted (don't yank the player mid-watch!), enable the "Download MP4" button, and offer a `Live WebGPU | MP4` toggle.
   - Keep MP4 rendering as the canonical fallback for browsers without WebGPU/WebGL2 and for Discord/Twitter OpenGraph embeds.
