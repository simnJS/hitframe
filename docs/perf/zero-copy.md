# Zero-copy GPU rendering → NVENC

Research for the "frames never leave the GPU" encoder path. Prototype:
[`research/zero-copy-nvenc/`](../../research/zero-copy-nvenc/) (own Cargo
workspace; `cd research/zero-copy-nvenc && cargo build --release`).

## TL;DR

* **It works on this machine.** wgpu renders into Vulkan memory exported
  as an fd, CUDA imports it, NVENC encodes it in place; only the compressed
  stream (13 Mbit/s at 1080p) reaches the CPU, muxed by `ffmpeg -c copy`.
  Playable MP4s, **same quality** as today's path (PSNR within 0.06 dB, size
  within 1 %).
* **Clearly a win: 2.1x faster at 1080p and 2.3x at 4K than today's path**
  (1799 vs 864 fps, 484 vs 213 fps, whole job, median of 3) **with 8–16x
  less CPU per frame** (0.2–0.4 cores instead of 1.5–1.9). Against a pipe
  path that also uses both NVENC engines (two ffmpeg sessions) it is still
  1.44x / 1.77x faster with 12–23x less CPU per frame.
* Where the speed comes from: the NVENC engines are the ceiling
  (~1000 fps per engine at 1080p, ~265 at 4K for H.264 P2), and zero-copy
  sits at 97–98 % of it. A single session gains only 13–22 % over the pipe;
  the big gain is feeding **both engines** (2 sessions on two halves of the
  timeline) without a 3–12 MB-per-frame trip through the CPU, which the
  pipe path cannot sustain (it stalls at 55–68 % of the engines with two
  sessions).
* **Cost**: NVIDIA + Linux only (CUDA + NVENC), ~800 lines (mostly `unsafe`
  FFI), NVENC must be loaded with `dlopen` in the product, and today's pipe
  path stays as the automatic fallback. Vulkan Video encode is exposed by
  the driver but is a much bigger job; it is the portable option for later.
* **Recommendation**: schedule the integration (plan at the end, ~2–3 days):
  NV12 "GPU frame sink" in `osu-renderer`, a new `osu-gpu-encode` crate,
  bitstream muxing in `osu-encode`, runtime choice with fallback in
  `osu-pipeline`. Then measure the real renderer: this synthetic scene
  renders at ~9900 fps (1080p) / ~2900 fps (4K), so the encoders limit
  here; if `osu-renderer` renders slower than ~1800 / ~490 fps, it becomes
  the limit and the gain shrinks accordingly.

## What was built

The prototype renders a synthetic osu!-like frame with wgpu 31 on Vulkan
(4x MSAA, premultiplied alpha, a texture-array atlas with mipmaps, a dimmed
1080p background, 267–338 textured sprites per frame: hit circles, approach
circles, numbers, sliders as chains of circles, follow points, an additive
cursor trail, judgement bursts, HUD digits and bars). Like `crates/render`,
it resolves into an `Rgba8Unorm` texture and a compute pass packs it into
YUV 4:2:0, BT.709 limited range, with the renderer's own arithmetic.

Then the same frames go through:

* **`pipe`, today's path**: pack to `yuv420p` → copy into a ring of 6
  mappable buffers → `map_async` → memcpy into a pool of 3 frames → writer
  thread → ffmpeg's stdin (`-f rawvideo`) → ffmpeg uploads to CUDA →
  `h264_nvenc`. ffmpeg arguments copied from `crates/encode`
  (`-preset p2 -rc vbr -cq 23 -b:v 0 -maxrate 20000k`, BT.709 tags).
* **`pipe2`**: the same with the timeline split in two chunks, each piped to
  its own ffmpeg (one NVENC session each), parts joined with the concat
  demuxer. This is the multi-session idea perf-encode is exploring, added
  here so the zero-copy path is also compared with a pipe path that uses
  both NVENC engines.
* **`zc1`, zero-copy**: pack to NV12 **straight into buffers shared with
  CUDA**; NVENC encodes them in place; only the compressed bitstream
  (~13 Mbit/s at 1080p) reaches the CPU, piped to `ffmpeg -f h264 -c copy`
  for the MP4.
* **`zc2`**: zero-copy with the timeline split in two chunks, one NVENC
  session (and thread) each, the two Annex B streams concatenated into the
  muxer (each chunk starts with an IDR + SPS/PPS, same parameters, so the
  result is one valid stream).
* **`render`**: rendering + NV12 packing only, no encoding (the ceiling).

```
            zero-copy (zc1 / zc2)                       today (pipe)
 wgpu render ─► NV12 pack ─► shared VkBuffer      wgpu render ─► yuv420p pack ─► copy ─► map
                               │ (same memory)                                         │ PCIe
                     CUDA device pointer                          memcpy ─► pipe ─► ffmpeg
                               │                                                       │ PCIe
                     NVENC (1 session / engine)                       cuMemcpy ─► NVENC
                               │                                                       │
              bitstream ─► ffmpeg -c copy ─► MP4                              ffmpeg ─► MP4
```

### How the zero-copy path is wired (all of it works on this machine)

1. **Shared memory.** wgpu-hal 31 already enables
   `VK_KHR_external_memory_fd` on the Vulkan device when the driver has it,
   so no custom device creation is needed. Each NVENC input buffer is a
   `VkBuffer` created with ash (`VkExternalMemoryBufferCreateInfo`
   `OPAQUE_FD`, device-local memory with `VkExportMemoryAllocateInfo`, a
   dedicated allocation when the driver asks for one), handed to wgpu with
   `wgpu::hal::vulkan::Buffer::from_raw_managed` +
   `Device::create_buffer_from_hal` (wgpu then owns and frees it), and its
   memory exported with `vkGetMemoryFdKHR`
   ([`interop.rs`](../../research/zero-copy-nvenc/src/interop.rs)).
2. **CUDA import.** `cuImportExternalMemory` (opaque fd) +
   `cuExternalMemoryGetMappedBuffer` give a `CUdeviceptr` on the same
   bytes. The CUDA device is picked by matching the Vulkan device UUID.
   CUDA comes from `cudarc` with run-time loading (no CUDA toolkit needed).
3. **NVENC.** A session opened on the CUDA context
   (`NV_ENC_DEVICE_TYPE_CUDA`), each shared buffer registered once as
   `NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR`, `NV12`, row pitch 2048 B
   (1080p) / 3840 B (4K), then map → `nvEncEncodePicture` → lock bitstream
   → unmap per frame ([`nvenc.rs`](../../research/zero-copy-nvenc/src/nvenc.rs)).
   NVENC reads RGB too, but we already pack to YUV on the GPU with the
   renderer's exact BT.709 arithmetic, so NV12 keeps colours identical to
   today's path.
4. **Synchronisation.** One Vulkan **timeline semaphore**: before each
   `queue.submit`, `queue.as_hal::<Vulkan>().add_signal_semaphore(sem,
   Some(n))` makes that submission signal value `n`; the NVENC thread waits
   for `n` with `vkWaitSemaphores` (no wgpu lock taken, unlike
   `Device::poll`) before handing the buffer to NVENC. Exporting the
   semaphore to CUDA (`cuImportExternalSemaphore` +
   `nvEncSetIOCudaStreams`) is not needed: with the loop below the wait is
   already over when it is reached (`ZC_TRACE=1`: 0.01 s in total for 3600
   frames).
5. **Pipelining.** Per session: 4 shared buffers, 3 encodes queued in NVENC.
   The NVENC thread collects (locks) the oldest bitstream *before* waiting
   for the newest frame's semaphore, so NVENC always has work while the GPU
   finishes the next frame. This ordering matters: waiting for the
   semaphore first left NVENC idle and capped two sessions at
   ~1100–1400 fps instead of ~1840. The render thread renders the next
   frame of whichever session frees a buffer first.

## Leads

| lead | status on this machine |
|---|---|
| 1. Vulkan external memory → CUDA → NVENC | **works**, prototyped, measured below |
| 2. Vulkan Video encode (`VK_KHR_video_encode_h264/h265`) | driver 595 exposes `VK_KHR_video_encode_queue`, `_h264`, `_h265`, `_av1` (queue family 4: `VIDEO_ENCODE`, 2 queues). Not prototyped, see [below](#vulkan-video-lead-2) |
| 3. Elementary stream → MP4 | works: Annex B piped into `ffmpeg -f h264 -framerate 60 -i pipe:0 -c:v copy` (13 Mbit/s instead of 3.1 GB/s of raw yuv420p frames at 1080p and 1000 fps). The MP4 is correct: 60/1 fps, exact frame count and duration, `bt709`/`tv` tags from the VUI |
| 4. Multiple sessions / both engines | works: `NV_ENC_CAPS_NUM_ENCODER_ENGINES` = 2; 2 sessions ≈ 1.85x one session; a 3rd session adds nothing |

## Results

Measured on 2026-12-14: RTX 4080 SUPER (2 NVENC engines), driver 595.112.07,
Ryzen 9 7950X3D, ffmpeg 8.0.1, H.264 Main, `Quality::Standard` settings,
60 fps video, 3600 frames (1 min) at 1080p and 1800 frames (30 s) at 4K.
Every number is the whole job: setup, rendering, encoding, MP4 written.

Other workers shared the machine (one of them benchmarked NVENC with up to
five sessions in parallel). So the bench waits until nobody else holds an
NVENC session and the GPU is under 30 % busy, samples `nvidia-smi` every
100 ms during each run, and **redoes any run during which another process
opened an NVENC session** (that happened 11 times in bench 1, once in bench
2). Paths are interleaved run by run, so a slow period hits all of them.
Columns: CPU cores = (user + system time of the prototype and its ffmpeg
children) / wall time; GPU % and NVENC % = `nvidia-smi` mean during the
run; "before" = other processes' GPU load and the 1-minute load average
just before the run (other workers' builds).

All the runs below were made before the machine's owner started using the
GPU for something else; benchmarking then stopped at the orchestrator's
request. Not measured for that reason: 1440p, repeated HEVC runs, and the
render-only ceiling in bench 2.

```sh
cd research/zero-copy-nvenc
./target/release/zero-copy-nvenc bench --res 1080p,4k --paths pipe,pipe2,zc1,zc2 --runs 3      # bench 2
./target/release/zero-copy-nvenc bench --res 1080p,4k --paths render,pipe,zc1,zc2 --runs 3     # bench 1
ZC_STATIC=1 ./target/release/zero-copy-nvenc bench --res 1080p,4k --paths zc1,zc2,zc3 --runs 3 # NVENC only
./target/release/zero-copy-nvenc quality --res 1080p --frames 600                              # and 4k, 300
```

Raw output of the three benches (tables and per-run logs):
[`research/zero-copy-nvenc/results/`](../../research/zero-copy-nvenc/results/).

### Bench 2

| res | path | fps (median of 3) | all runs | CPU cores | GPU % | NVENC % | GPU % before (others) | load avg before |
|---|---|---|---|---|---|---|---|---|
| 1080p | pipe (today) | **864** | 864 / 829 / 869 | 1.46 | 50 | 44 | 5 | 9.3–12.3 |
| 1080p | pipe2 | **1248** | 1250 / 1176 / 1248 | 3.23 | 58 | 66 | 4 | 8.7–10.8 |
| 1080p | zc1 | **979** | 985 / 962 / 979 | 0.22 | 31 | 42 | 4 | 8.4–10.8 |
| 1080p | zc2 | **1799** | 1808 / 1799 / 1786 | 0.39 | 34 | 67 | 4 | 9.1–11.0 |
| 4K | pipe (today) | **213** | 213 / 229 / 170 | 1.74 | 37 | 42 | 17 | 8.0–20.2 |
| 4K | pipe2 | **274** | 274 / 287 / 232 | 3.08 | 44 | 61 | 4 | 7.3–19.5 |
| 4K | zc1 | **259** | 260 / 256 / 259 | 0.11 | 19 | 46 | 6 | 7.0–18.1 |
| 4K | zc2 | **484** | 484 / 418 / 486 | 0.24 | 29 | 87 | 8 | 6.8–15.4 |

### Bench 1 (earlier the same day, with the render-only ceiling)

| res | path | fps (median of 3) | all runs | CPU cores | GPU % | NVENC % | GPU % before (others) |
|---|---|---|---|---|---|---|---|
| 1080p | render only | **9856** | 9511 / 9935 / 9856 | 0.33 | 25 | 0 | 2 |
| 1080p | pipe (today) | **696** | 696 / 647 / 886 | 1.89 | 39 | 33 | 12 |
| 1080p | zc1 | **991** | 991 / 1012 / 976 | 0.27 | 30 | 43 | 10 |
| 1080p | zc2 | **1837** | 1811 / 1855 / 1837 | 0.41 | 31 | 66 | 6 |
| 4K | render only | **2869** | 3050 / 2869 / 2737 | 0.10 | 31 | 0 | 4 |
| 4K | pipe (today) | **228** | 229 / 228 / 148 | 1.52 | 43 | 47 | 7 |
| 4K | zc1 | **260** | 261 / 259 / 260 | 0.14 | 18 | 46 | 5 |
| 4K | zc2 | **489** | 491 / 477 / 489 | 0.24 | 26 | 89 | 7 |

### NVENC alone (`ZC_STATIC=1`: the first frames rendered once, then re-encoded)

| res | sessions | fps (median of 3) | all runs | CPU cores | NVENC % |
|---|---|---|---|---|---|
| 1080p | 1 | **1009** | 1001 / 1009 / 1010 | 0.14 | 43 |
| 1080p | 2 | **1838** | 1849 / 1838 / 1835 | 0.31 | 70 |
| 1080p | 3 | **1828** | 1824 / 1851 / 1828 | 0.34 | 81 |
| 4K | 1 | **265** | 265 / 265 / 257 | 0.10 | 45 |
| 4K | 2 | **500** | 500 / 498 / 500 | 0.22 | 83 |
| 4K | 3 | **501** | 503 / 501 / 500 | 0.27 | 82 |

### What the numbers say

* **The NVENC engines are the ceiling, and zero-copy reaches it.** One
  H.264 P2 session tops out at ~1009 fps at 1080p and ~265 fps at 4K (one
  engine), two at ~1838 / ~500; zc1 and zc2 with live rendering get 97–98 %
  of that (bench 2; up to 100 % in bench 1). A third session adds nothing
  (2 engines). Rendering this scene costs ~0.1 ms (1080p) / ~0.35 ms (4K)
  of GPU per frame, far from limiting.
* **Today's pipe loses 14–31 % of one engine** to the transport (bench 2:
  864 of 1009 fps at 1080p, 213 of 265 at 4K), more when the CPU is busy
  (bench 1 at 1080p: 647–886 fps for the same job; zero-copy stayed within
  ±2 %).
* **Two sessions are where it pays.** With two ffmpeg pipes the transport
  becomes the wall: pipe2 reaches 1248 fps (1080p) and 274 (4K), 68 % and
  55 % of what the engines can do, while burning 3+ cores. zc2 gets
  1799 / 484.
* **CPU per frame**: 1080p pipe 1.7 ms, pipe2 2.6 ms, zc2 0.22 ms; 4K pipe
  8.2 ms, pipe2 11.2 ms, zc2 0.5 ms. The zero-copy CPU time is the scene
  building and submission on the render thread, the NVENC threads waiting,
  and ffmpeg copying ~13–33 Mbit/s into the MP4.
* **Reading `nvidia-smi`**: "encoder utilization" averages the two engines;
  one saturated engine shows ~42–46 %, both ~70–90 %.

Speed-up of zc2, the configuration to ship:

| vs | 1080p | 4K | CPU |
|---|---|---|---|
| today's path (pipe) | **2.1x** (1799 / 864; 2.6x in bench 1) | **2.3x** (484 / 213; 2.1x in bench 1) | 3.7–7x fewer cores, 8–16x less CPU per frame |
| pipe with 2 sessions (pipe2) | **1.44x** | **1.77x** | 8–13x fewer cores, 12–23x less CPU per frame |

For reference, perf-encode's `ChunkedEncoder` (branch
`hangar/make-video-encoding-2x-faster-605a93`, `docs/perf/encoding.md`)
reports 1184 fps at 1080p and 445 fps at 4K with 3–4 ffmpeg sessions and
`vmsplice`, encoding pre-made frames (no rendering or readback in that
number) at 240 fps output. Zero-copy's 1799 / 484 include the rendering:
+52 % at 1080p, +9 % at 4K, where a well-fed pipe gets close to the two
engines too, but at several cores per render.

### HEVC (indicative)

`--codec hevc` works the same way (`hvc1` tag, Main, BT.709). One run each at
4K, 1200 frames, not repeated (another worker's NVENC session was open right
after): pipe 176 fps (1.69 cores), zc1 **408 fps** (0.22 cores), zc2 458 fps
(0.30 cores). One HEVC session at 4K is far above one engine's H.264 rate,
which fits NVENC's automatic split-frame encoding (the driver spreads each
4K HEVC frame over both engines); not checked further. H.264 has no such
mode, hence the two-session design for the default codec.

### Quality parity

Both paths compared with the exact yuv420p frames the renderer produced
(`ffmpeg -lavfi psnr / ssim`); same encoder settings, so this checks that
nothing is lost or shifted on the way (pitch, chroma siting, colour tags):

| res | path | size MB | Mbit/s | PSNR Y dB | PSNR avg dB | SSIM |
|---|---|---|---|---|---|---|
| 1080p, 600 frames | pipe | 16.8 | 13.4 | 40.150 | 41.392 | 0.99262 |
| 1080p, 600 frames | zc1 | 16.9 | 13.5 | 40.150 | 41.390 | 0.99261 |
| 1080p, 600 frames | zc2 | 16.9 | 13.5 | 40.150 | 41.389 | 0.99260 |
| 4K, 300 frames | pipe | 20.4 | 32.6 | 40.155 | 41.432 | 0.99362 |
| 4K, 300 frames | zc1 | 20.6 | 33.0 | 40.210 | 41.481 | 0.99362 |
| 4K, 300 frames | zc2 | 20.4 | 32.6 | 40.215 | 41.486 | 0.99362 |

Same quality within 0.06 dB and 1 % of size. All six files: H.264 Main,
level 4.2 (1080p) / 5.2 (4K), no B-frames, `tv` range and `bt709`
primaries, transfer and matrix, 60/1 fps, exact frame count. The MP4 made from the elementary stream lasts
10.0002 s instead of 10.0000 s (timestamp rounding of ffmpeg's raw H.264
demuxer; `-video_track_timescale` can square it if it matters).

## Vulkan Video (lead 2)

Driver 595 exposes `VK_KHR_video_queue`, `VK_KHR_video_encode_queue`,
`VK_KHR_video_encode_h264` / `_h265` / `_av1` (plus quantization maps and
intra refresh) and a `VIDEO_ENCODE` queue family with 2 queues. On NVIDIA it
drives the same NVENC engines as lead 1, so it cannot be faster; its value is
portability (Mesa's RADV and ANV also implement H.264/H.265 encode) and no
CUDA dependency. Not prototyped, because on top of wgpu it needs much more:

* the wgpu device created through `wgpu-hal`'s `open_with_callback` to add the
  video extensions and the encode queue family (wgpu only uses its first
  queue; ours would come from `vkGetDeviceQueue`);
* the encoder input as a 2-plane `G8_B8R8_2PLANE_420_UNORM` `VkImage` created
  for the video profile (`VkVideoProfileListInfoKHR`), which wgpu cannot
  create: the pack pass writes a buffer and our own command buffer copies it
  into the image (still GPU-only);
* the whole encoder by hand: video session and its memory, H.264 SPS/PPS
  (`StdVideoH264*`), DPB images and reference slots, rate control
  (`VkVideoEncodeRateControlInfoKHR` has CBR / VBR / CQP but no
  constant-quality target like NVENC's `-cq 23`, so matching today's output
  needs tuning), bitstream buffer and feedback queries, SPS/PPS bytes from
  `vkGetEncodedVideoSessionParametersKHR`, queue-family ownership transfers
  and semaphores between wgpu's queue and the encode queue.

That is an estimated 1500–2500 lines of unsafe ash code against ~800 for
lead 1, on a younger driver path. Worth it only if render servers may be AMD
or Intel; it can come later without changing the renderer side of the plan
below (same NV12 pack, same "GPU frame sink" API).

## Complexity and portability

* **NVIDIA only.** CUDA + NVENC. Requirements checked at run time: wgpu
  chose the Vulkan backend on the NVIDIA GPU (not GL, not llvmpipe), the
  device has `VK_KHR_external_memory_fd`, `libcuda.so.1` loads and a CUDA
  device has the same UUID, `libnvidia-encode.so.1` loads and accepts NVENC
  API 12.1 (driver ≥ 530), the session opens (codec supported: H.264 / HEVC
  everywhere, AV1 only on Ada and later). In Docker this needs the NVIDIA
  Container Toolkit with `NVIDIA_DRIVER_CAPABILITIES=compute,video,graphics`.
* **Linux only as written** (opaque fd). Windows would use `OPAQUE_WIN32`
  handles (cudarc has the import; untested here). macOS has no NVENC.
* **Fallback: today's pipe path stays**, unchanged, and is chosen whenever any
  check above fails (or when the user asks for a software encoder). Both
  paths produce the same pixels into the encoder (same pack arithmetic), so
  the output does not change with the path.
* **Session limit.** GeForce drivers cap concurrent NVENC sessions per
  system (12 on current drivers, per NVIDIA's
  [NVENC application note](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.1/nvenc-application-note/)). Both
  paths use one session per range, so this is not new, but the server must
  count sessions when it runs renders in parallel (a failed open falls back
  to the pipe path, which needs a session too: queueing is the answer).
* **Setup cost**: ~0.1 s per render for the CUDA context, the NVENC session
  and the shared buffers (the `setup s` column), nothing next to a 1–5 minute
  replay.
* **Code**: the prototype's interop is ~270 lines, the NVENC wrapper ~380
  and the session threads ~150, much of it `unsafe` FFI. Dependencies:
  `ash` 0.38 (already pulled by wgpu, must stay the version wgpu-hal
  uses), `cudarc` (driver API only, loaded at
  run time), NVENC bindings. The prototype uses the `nvidia-video-codec-sdk`
  crate, which **links `libnvidia-encode` at build time**: a binary built
  that way does not start on a machine without the NVIDIA driver, so the
  product must load NVENC with `libloading` (`NvEncodeAPICreateInstance`
  from `libnvidia-encode.so.1`) and keep only the struct definitions (MIT,
  from NVIDIA's header; the crate's `sys` module or a vendored copy).
* **Coupling to wgpu internals**: `as_hal`, `create_buffer_from_hal`,
  `Buffer::from_raw_managed`, `Queue::add_signal_semaphore` are public but
  `unsafe` wgpu-hal APIs that change between wgpu majors; a wgpu upgrade
  will need a look at ~50 lines.
* **Several Vulkan devices in one process crash now and then on this
  machine.** On 2026-12-14 the kernel log shows segfaults and a general
  protection fault inside the Vulkan loader (`libvulkan.so.1.4.341`, at
  offsets 0x236dc / 0x236f2 every time). They hit threads named
  `render-chunk-N` / `chunked_render_` (the chunked pipeline branch, one
  renderer per range) and the test thread `every_option_re`
  (`osu-renderer`'s `tests/render.rs`, whose tests create renderers in
  parallel). Not caused by zero-copy (this prototype opens a single
  device), and not reproduced in 5 runs of the renderer tests alone. But
  the plan below also gives each range worker its own renderer, so the
  integration should create (and drop) the wgpu instances and devices one
  at a time, or share one `wgpu::Instance`. Whether that removes the
  crash is untested.
* **CI** has no NVIDIA GPU: unit tests stay on the pipe path; the zero-copy
  path gets an `#[ignore]` GPU test (encode 120 frames, check frame count and
  PSNR against the pipe path) run on the render machine.

## Integration plan

The split keeps CUDA and NVENC out of `osu-renderer`, keeps today's pipe
path as the fallback, only adds API (no renames), and follows the shape of
perf-encode's `ChunkedEncoder` (one sink per frame range, each driven by its
own render worker, joined at the end), so the pipeline schedules ranges the
same way whichever path encodes them.

**1. Workspace.** Move `wgpu = "31"` into `[workspace.dependencies]`: the
renderer and the encoder must use the same wgpu to share buffers.

**2. `osu-renderer`** (no new dependency): an NV12 entry point in the pack
shader (`nv12_main` from the prototype, same arithmetic as `yuv_main`) and a
render loop that packs into buffers owned by a sink instead of reading back.

```rust
/// Receives frames that stay in GPU memory (zero-copy encoders).
pub trait GpuFrameSink {
    /// Buffers to pack into (STORAGE, created on `Renderer::wgpu()`'s
    /// device), all with this NV12 layout. Asked once.
    fn targets(&self) -> (&[wgpu::Buffer], Nv12Layout);
    /// A free target; blocks while the encoder uses all of them.
    fn acquire(&mut self) -> anyhow::Result<usize>;
    /// Called right before the `queue.submit` that fills target `slot`
    /// (the sink attaches its timeline-semaphore signal here).
    fn before_submit(&mut self, queue: &wgpu::Queue, slot: usize) -> anyhow::Result<()>;
    /// The frame packed into `slot` was submitted (next in presentation order).
    fn submitted(&mut self, slot: usize) -> anyhow::Result<()>;
}

#[derive(Clone, Copy)]
pub struct Nv12Layout { pub pitch: u32, pub chroma_offset: u64 }

impl Renderer {
    /// The renderer's device, for sinks that allocate shared buffers on it.
    pub fn wgpu(&self) -> (&wgpu::Device, &wgpu::Queue);
    /// Like `render`, but frames go to `sink` without leaving the GPU.
    pub fn render_to_gpu(&mut self, map_times: &[f64], sink: &mut dyn GpuFrameSink) -> anyhow::Result<()>;
}
```

**3. New crate `osu-gpu-encode`** (Linux, compiled with the `zero-copy`
feature): `interop.rs` and `nvenc.rs` from the prototype plus the session
thread of `paths::zero_copy`. Dependencies: wgpu (workspace), ash 0.38,
cudarc (`driver`, `dynamic-loading`), libloading for NVENC.

```rust
/// One NVENC session encoding one frame range, fed from one renderer's device.
pub struct NvencChunk { /* shared buffers, CUDA imports, timeline, thread */ }

impl NvencChunk {
    /// Runs every check of "Complexity and portability"; `Err` says which
    /// one failed (logged, then the pipeline uses the pipe path).
    pub fn new(device: &wgpu::Device, opts: &osu_encode::VideoOptions, frames: u64) -> anyhow::Result<NvencChunk>;
    /// Wait for the last frame; the range's Annex B stream (starts with an IDR).
    pub fn finish(self) -> anyhow::Result<Vec<u8>>;
}
impl osu_renderer::GpuFrameSink for NvencChunk { /* … */ }
```

Ranges: one per NVENC engine (`NV_ENC_CAPS_NUM_ENCODER_ENGINES`, 2 here)
for videos longer than ~10 s, else 1 (each range costs one extra IDR frame);
the NVENC settings mirror how `crates/encode` maps `Quality` to ffmpeg's
options (the prototype's `nvenc.rs` does `Standard`; `Low` / `High` change
preset, `cq` and `maxrate` the same way). A range's stream stays in memory
(13 Mbit/s at 1080p: ~100 MB per minute at most) or in a temp file.

**4. `osu-encode`**: mux compressed ranges, sharing the audio mapping and
colour tags of `video_command` / `ChunkedEncoder::finish`:

```rust
/// ffmpeg `-f h264|hevc -framerate fps -i pipe:0 [-i audio] -c:v copy
/// [-c:a aac …] -movflags +faststart out.mp4`, fed the ranges in order
/// (H.264 / HEVC Annex B streams concatenate as they are).
pub fn mux_bitstreams(opts: &VideoOptions, audio: Option<&Path>, ranges: &[&[u8]]) -> Result<()>;
```

**5. `osu-pipeline`** chooses per render, the `zero-copy` feature on by
default on Linux and `OSU_ZERO_COPY=0` forcing the pipe:

```rust
// For each range worker, after creating its Renderer:
let chunk = zero_copy_enabled(&opts)
    .then(|| NvencChunk::new(renderer.wgpu().0, &opts, range.len() as u64))
    .transpose()
    .unwrap_or_else(|e| { tracing::info!("zero-copy unavailable ({e:#}), using the ffmpeg pipe"); None });
```

Create the range workers' renderers (and `NvencChunk`s) one after the
other, not in parallel (see the Vulkan loader crash under "Complexity and
portability"). All ranges of a render take the same path (decided by the
first range's probe); a failure in the middle of a render fails the job like today (no
silent switch halfway). The server counts NVENC sessions per GPU when it
runs renders in parallel (one per range on either path; GeForce cards have a
system-wide session cap, 12 on current drivers per NVIDIA's NVENC
application note).

**6. Tests**: NV12 pack equals the I420 pack re-interleaved (runs on
llvmpipe in CI); an `#[ignore]` GPU test of a whole zero-copy render (frame
count, duration, colour tags, PSNR against the pipe path within 0.1 dB, as
in the table above).

Estimated size of the follow-up: 2–3 days for one worker, most of the code
moving from the prototype.
