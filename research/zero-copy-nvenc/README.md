# zero-copy-nvenc (research prototype)

Renders a synthetic osu!-like scene with wgpu (Vulkan) and encodes it with
NVENC **without the frames leaving GPU memory**, next to today's path
(GPU readback → ffmpeg pipe → ffmpeg uploads again for NVENC). Results,
analysis and the integration plan are in
[`docs/perf/zero-copy.md`](../../docs/perf/zero-copy.md).

This is its own Cargo workspace, so it stays out of the main one.

```sh
cargo build --release
# all paths, 1080p and 4K, median of 3 (waits for other NVENC users to stop)
./target/release/zero-copy-nvenc bench --res 1080p,4k --paths render,pipe,zc1,zc2 --runs 3
# one MP4
./target/release/zero-copy-nvenc encode --path zc1 --res 1080p --frames 600 --out /tmp/zc.mp4
# PSNR / SSIM of both paths against the renderer's exact yuv420p frames
./target/release/zero-copy-nvenc quality --res 1080p --frames 600
```

Paths: `render` (render + pack only, the ceiling), `pipe` (today), `zc1` /
`zc2` / `zc3` (zero-copy with 1, 2, 3 NVENC sessions, the timeline split in
that many chunks). Environment: `ZC_TRACE=1` prints where each NVENC thread
waits, `ZC_DEPTH=n` sets the frames queued per session (default 3),
`ZC_STATIC=1` re-encodes the first frames instead of rendering new ones
(NVENC-only ceiling).

Needs Linux, an NVIDIA GPU with its driver (Vulkan, `libcuda.so`,
`libnvidia-encode.so`) and `ffmpeg` with `h264_nvenc` in `PATH`. No CUDA
toolkit: CUDA is loaded at run time; the prebuilt NVENC 12.1 bindings come
from the `nvidia-video-codec-sdk` crate (which links `libnvidia-encode`).

| file | what |
|---|---|
| `src/scene.rs` | the synthetic scene (267–338 textured sprites per frame, 279 on average) and its procedural textures |
| `src/gpu.rs`, `src/shaders/` | wgpu device, 4x MSAA sprite renderer, RGBA → NV12 / yuv420p packing passes |
| `src/interop.rs` | Vulkan exportable buffers wrapped into wgpu and imported into CUDA; timeline semaphore |
| `src/nvenc.rs` | NVENC session on CUDA device pointers, settings mirroring `crates/encode` |
| `src/paths.rs` | the pipelines: `pipe`, `zero_copy` (n sessions), `render_only` |
| `src/ffmpeg.rs` | ffmpeg raw pipe (same arguments as `crates/encode`) and `-c copy` muxer |
| `src/stats.rs` | CPU time (getrusage), GPU / NVENC load and sessions (nvidia-smi) |
