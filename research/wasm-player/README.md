# osu! Instant Browser Replay Player (`research/wasm-player`)

Self-contained Cargo workspace prototyping instant, 0-second-wait osu!standard replay playback in the browser using our workspace crates (`osr`, `osu-sim`, `osu-skin`) plus `wgpu` 31 (WebGPU with automatic WebGL2 fallback), `<audio>` music sync, and WebAudio hitsounds.

## Prerequisites

- Rust target: `rustup target add wasm32-unknown-unknown`
- `wasm-bindgen-cli` matching `Cargo.toml` (`0.2.130`):
  `cargo install --locked wasm-bindgen-cli --version 0.2.130`
- Optional (recommended for size): `wasm-opt` from [Binaryen](https://github.com/WebAssembly/binaryen/releases)
- Test beatmap archive: run `./scripts/fetch-testdata.sh` from the repository root to populate `testdata/cache/757410.osz`.

## Build

Quick compile check (acceptance check):

```bash
cd research/wasm-player && cargo build --release --target wasm32-unknown-unknown
```

Build the browser ES module bundle into `research/wasm-player/pkg/`:

```bash
cd research/wasm-player
./build.sh                  # Default: WebGPU + WebGL2 fallback (~1.03 MiB brotli)
./build.sh --webgpu-only    # Smaller WebGPU-only bundle (~537 KiB brotli)
./build.sh --sim-only       # Sim + skin + zip only, no wgpu (~367 KiB brotli)
```

You can override tool paths via `WASM_BINDGEN=/path/to/wasm-bindgen WASM_OPT=/path/to/wasm-opt ./build.sh`.

## Run Locally

Serve from the repository root so `index.html` can fetch `../../testdata/replays/sad-depression-lazer.osr` and `../../testdata/cache/757410.osz`:

```bash
python3 -m http.server 21120
```

Open `http://localhost:21120/research/wasm-player/` in Chrome, Edge, Firefox, or Safari.
Query parameters:

- `?backend=auto|webgpu|webgl2` — select GPU backend (default `auto`: WebGPU, falling back to WebGL2)
- `?osr=<url>&osz=<url>` — load a custom replay and beatmap archive

## Testing in Headless Chrome (Linux)

Chrome requires a **secure context** (`http://localhost:...` or `https://...`, not `about:blank` or `file://`) to expose `navigator.gpu`. In headless Chrome on Linux (tested with Google Chrome 159), GPU presentation requires explicit ANGLE/WebGPU flags:

- **WebGPU (working headless presentation):**
  ```bash
  google-chrome --headless=new --no-sandbox \
    --use-gl=angle --use-angle=gl-egl \
    --enable-unsafe-webgpu --ignore-gpu-blocklist \
    --autoplay-policy=no-user-gesture-required \
    "http://localhost:21120/research/wasm-player/?backend=webgpu"
  ```
- **Hardware WebGL2 (ANGLE EGL):**
  ```bash
  google-chrome --headless=new --no-sandbox \
    --use-gl=angle --use-angle=gl-egl \
    --ignore-gpu-blocklist \
    --autoplay-policy=no-user-gesture-required \
    "http://localhost:21120/research/wasm-player/?backend=webgl2"
  ```
- **Software CI fallback (no GPU):**
  ```bash
  google-chrome --headless=new --no-sandbox \
    --use-gl=angle --use-angle=swiftshader --enable-unsafe-swiftshader \
    --enable-unsafe-webgpu --ignore-gpu-blocklist \
    "http://localhost:21120/research/wasm-player/?backend=auto"
  ```

> **Linux headless caveat:** Passing `--enable-features=Vulkan` in headless mode without a Wayland/X11 compositor causes Skia's Vulkan surface initialization to fail (`skia_output_device_vulkan.cc: Failed to initialize vulkan surface`), producing black canvas presentation even though Dawn submits WebGPU commands cleanly. Keep Chrome's headless compositor on `--use-angle=gl-egl` (or `swiftshader`) when testing headless screenshots.

## Automated Benchmark Hook

The page exposes `window.__osuWasmTest`:

- `await window.__osuWasmTest.ready` — resolves once WASM, replay, beatmap, skin, and GPU are initialized
- `await window.__osuWasmTest.runBenchmark(180)` — measures rAF FPS, CPU frame times (avg/p50/p95/p99/max), draw calls, and WASM memory
- `window.__osuWasmTest.runUncapped1080p(300)` — measures uncapped 1920×1080 submission throughput
- `window.__osuWasmTest.testAudioProps()` — verifies `<audio>` `playbackRate` / `preservesPitch` for DT/NC/HT and WebAudio hitsound decoding
- `await window.__osuWasmTest.testCorsFetch('https://osu.direct/api/d/757410')` — tests direct browser CORS download from `osu.direct`
