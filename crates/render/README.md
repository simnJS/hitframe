# osu-renderer

GPU renderer (wgpu 31) of a simulated osu!standard play. The same core
(`SceneRenderer`) draws:

- the video frames, native and headless (`Renderer`: RGBA / YUV 4:2:0 packing
  and pipelined readback, used by `osu-pipeline`);
- into any `wgpu::TextureView` (`SceneRenderer::render_to_view`), a browser
  canvas included (`CanvasRenderer`, wasm32: WebGPU, WebGL2 fallback).

The frames are the same on every target. The API for the browser player
(constructors, resize, drawing at a map time, live settings / skin /
background changes, what WebGL2 degrades) is documented in the crate docs
(the top of `src/lib.rs`); with the wasm32-only items:

```sh
cargo doc -p osu-renderer --no-deps --target wasm32-unknown-unknown --features webgpu,webgl --open
```

## Build for the browser

wgpu is built without native backends on wasm32; pick the browser backends
with the crate's features:

```sh
rustup target add wasm32-unknown-unknown
# WebGPU only (small .wasm)
cargo build -p osu-renderer --target wasm32-unknown-unknown --features webgpu
# WebGL2 only
cargo build -p osu-renderer --target wasm32-unknown-unknown --features webgl
# Both: WebGPU first, WebGL2 when the browser has no usable WebGPU adapter
cargo build -p osu-renderer --target wasm32-unknown-unknown --features webgpu,webgl
```

The features do nothing on native builds.

## Tests

```sh
cargo test -p osu-renderer
```

GPU tests skip when no adapter exists. `tests/view.rs` checks that drawing
into views (canvas formats, sRGB formats, another size, motion blur, live
changes, a device with WebGL2's limits) gives the video's frames. Its GL test
runs wgpu's GL backend (naga's GLSL, as on WebGL2); with NVIDIA's EGL, whose
GL device does not open headless, run it on Mesa's:

```sh
__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json \
  cargo test -p osu-renderer --test view gl_backend
```
