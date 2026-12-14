# Replay video encoding

The fast path is H.264 NVENC with concurrent, independently rendered ranges.
`ChunkedEncoder::start` returns the job and one sink per range. Pass each sink
to its render worker, submit the requested number of frames in order, and
finish every sink before calling `job.finish()`. The job joins the compressed
chunks and muxes the full audio track once. The existing `VideoEncoder` entry
point serves renderers that produce a single ordered frame stream.

Start with three concurrent ranges on this host. The Rust benchmark reached
**1,184 fps at 1080p240** and **445 fps at 4K60**. Four ranges reached
**455 fps at 4K240**. The 240 fps results are **2.12×** and **2.08×**
the supplied 558 and 218 fps baselines. The synthetic gameplay fixture
peaked at 1,082 fps at 1080p240 and 409 fps at 4K240.

Standard quality stays at p2 VBR CQ 23. The chunked path disables B-frames
so timestamps remain in presentation order at every join. H.264 and AAC
in MP4 provide broad browser support.
[MDN video codec guide](https://developer.mozilla.org/en-US/docs/Web/Media/Guides/Formats/Video_codecs)

## Method

RTX 4080 SUPER (two NVENC engines), Ryzen 9 7950X3D (16 cores, 32 threads),
NVIDIA 595.112.07, and FFmpeg 8.0.1. The desktop and other development work
remained active. Each throughput cell is the median of three timed runs.
The FFmpeg matrix feeds 480 frames per session from a looped 240-frame
fixture. The fixture has a dark textured background, saturated hit circles,
animated approach rings, a cursor trail, and changing HUD marks. Output is
limited-range 8-bit BT.709 4:2:0. Each parallel time includes all workers,
the slowest chunk, and the final faststart stream copy.

At 1 Hz with the encoder idle, graphics utilization ranged from 0% to 97% (median 12%). Active runs reached 100% encoder utilization. Noisy cases were re-run and both medians are shown where available.

The quality columns show full-plane PSNR in dB, SSIM, and MP4 size in KiB
for the same 120-frame excerpt. They capture distortion on the fixture.
Retest quality with real gameplay across skins and backgrounds when the
renderer is integrated. For the rate-control sweep, the base configuration
is standard quality (`p2`, default HQ, VBR CQ 23, zero target bitrate, and
a resolution- and fps-scaled ceiling). Other rows vary only the listed
settings. Pipe rows use frame-sized writes to a 1 MiB pipe unless labeled
otherwise.

The tuning, transport, and hybrid tables use 240 fps output timestamps. An
arrow separates median measurements from successive runs of the same
configuration.

```bash
python3 crates/encode/examples/encoding_matrix.py --height 1080 --group tuning --quality
python3 crates/encode/examples/encoding_matrix.py --height 2160 --group pipeline --quality
python3 crates/encode/examples/encoding_matrix.py --height 2160 --fps 60 --group pipeline --match 'vmsplice|h264 p2 pipe' --quality
python3 crates/encode/examples/encoding_matrix.py --height 2160 --group hybrid --match superfast --cpu-share 0.67 --quality
cargo run --release -p osu-encode --example nvenc_throughput
```

The Python matrix uses NumPy and a Linux tmpfs (`/dev/shm` by default).
The 4K raw fixture occupies 2.8 GiB. The Rust benchmark exercises the actual
bounded pool, process startup, finalization and chunk joining with the same
mostly static byte-pattern input as the original example. The two benchmark
workloads have different input and transport costs.

## NVENC settings

Ada's split-frame mode can distribute a single HEVC or AV1 frame across
NVENC engines. H.264 distributes independent sessions across the engines.
NVIDIA documents a system-wide limit of 12 sessions on non-qualified GPUs
for current drivers. The measurements here use up to four sessions.
[NVENC application note](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.1/nvenc-application-note/)

| Setting | 1080p fps | 1080p quality | 4K fps | 4K quality |
| --- | ---: | --- | ---: | --- |
| H.264 p1 | 531.1 | 45.23 / 0.99733 / 413 | 167.7 | 45.38 / 0.99808 / 738 |
| H.264 p2 | 598.8 → 550.1 | 45.24 / 0.99733 / 410 | 155.0 → 170.9 | 45.38 / 0.99808 / 728 |
| H.264 p3 | 503.7 | 45.27 / 0.99749 / 389 | 169.1 | 45.41 / 0.99818 / 797 |
| H.264 p4 | 385.2 | 45.26 / 0.99748 / 350 | 118.7 | 45.40 / 0.99813 / 717 |
| H.264 p5 | 294.9 | 45.28 / 0.99748 / 334 | 86.7 | 45.40 / 0.99813 / 702 |
| H.264 p6 | 283.4 | 45.28 / 0.99750 / 331 | 85.6 | 45.41 / 0.99816 / 756 |
| H.264 p7 | 276.7 | 45.27 / 0.99750 / 330 | 81.3 | 45.41 / 0.99816 / 745 |
| H.264 p1 hq | 623.8 → 532.9 | 45.23 / 0.99733 / 413 | 171.1 → 122.5 | 45.38 / 0.99808 / 738 |
| H.264 p1 ll | 606.1 | 45.16 / 0.99726 / 459 | 150.0 | 45.23 / 0.99801 / 845 |
| H.264 p1 ull | 595.9 → 542.1 | 45.16 / 0.99726 / 459 | 185.9 → 149.4 | 45.23 / 0.99801 / 845 |
| H.264 p1 B=0 | 541.1 → 553.2 | 45.23 / 0.99733 / 413 | 120.8 → 158.7 | 45.38 / 0.99808 / 738 |
| H.264 p1 B=2 | 481.2 → 534.6 | 45.24 / 0.99744 / 526 | 154.4 → 151.4 | 45.40 / 0.99814 / 1226 |
| H.264 p1 B=0 lookahead16 | 478.0 → 466.8 | 45.28 / 0.99741 / 409 | 102.9 → 134.9 | 45.40 / 0.99811 / 738 |
| H.264 p1 constqp23 | 590.6 | 45.17 / 0.99713 / 295 | 150.5 | 45.36 / 0.99794 / 518 |
| H.264 p1 cbr | 600.0 | 45.29 / 0.99751 / 978 | 162.2 | 45.48 / 0.99837 / 9767 |
| H.264 p2 surfaces16 | 479.3 | 45.24 / 0.99733 / 410 | 177.1 | 45.38 / 0.99808 / 728 |
| H.264 p2 surfaces32 | 518.8 | 45.24 / 0.99733 / 410 | 158.4 | 45.38 / 0.99808 / 728 |
| HEVC p1 split=disabled | 558.5 | 45.43 / 0.99795 / 467 | 157.6 | 45.48 / 0.99839 / 1034 |
| HEVC p1 split=auto | 601.8 | 45.43 / 0.99795 / 467 | 142.8 | 45.48 / 0.99839 / 1042 |
| HEVC p1 split=2 | 564.5 | 45.43 / 0.99794 / 475 | 133.1 | 45.48 / 0.99839 / 1042 |
| AV1 p1 split=disabled | 489.3 | 45.39 / 0.99787 / 424 | 131.0 | 45.46 / 0.99833 / 889 |
| AV1 p1 split=auto | 408.1 | 45.39 / 0.99787 / 424 | 133.5 | 45.46 / 0.99833 / 908 |
| AV1 p1 split=2 | 406.0 | 45.39 / 0.99786 / 436 | 130.4 | 45.46 / 0.99833 / 908 |

On the reduced-copy transport, p2 was faster than p1 at 1080p240 with
essentially identical quality. Higher presets, B-frames, and lookahead
gave small quality changes for this clip. Forced HEVC and AV1 split
encoding didn't improve throughput with the tested pipe.

## Concurrent sessions and transports

For a 3-minute 4K60 video, storing the full raw timeline takes about 125 GiB.
The regular-file and sendfile rows test the throughput ceiling of serving
raw frames already in shared memory. FFmpeg reads the named FIFO with the
same enlarged pipe capacity as the anonymous pipe. The extra-copy row adds
one userspace frame copy to a serial producer for comparison. The Rust pool
can overlap that copy with the FFmpeg writer.

On Linux, both APIs use `vmsplice` when a frame is larger than the pipe.
That maps the pooled frame's pages into the pipe. A buffer returns to the
pool once writing the next frame guarantees the reader has consumed the
previous one. The final pending buffers stay alive until ffmpeg exits.
Small frames and platforms without an available splice path use writes.
Four 4K sessions use about 142 MiB for their Rust frame pools in total,
plus ffmpeg and GPU allocations.

| Setting | 1080p fps | 1080p quality | 4K fps | 4K quality |
| --- | ---: | --- | ---: | --- |
| H.264 p2 pipe | 624.0 → 607.4 | 45.24 / 0.99733 / 410 | 173.9 | 45.38 / 0.99808 / 728 |
| H.264 p1 B=0 pipe | 601.8 → 593.9 | 45.23 / 0.99733 / 413 | 157.1 | 45.38 / 0.99808 / 738 |
| H.264 p1 B=0 pipe 4 KiB | 190.1 → 175.1 | 45.23 / 0.99733 / 413 | 49.1 | 45.38 / 0.99808 / 738 |
| H.264 p1 B=0 pipe+copy | 501.6 → 389.6 | 45.23 / 0.99733 / 413 | 136.4 | 45.38 / 0.99808 / 738 |
| H.264 p1 B=0 shared file | 638.5 → 397.2 | 45.23 / 0.99733 / 413 | 229.4 | 45.38 / 0.99808 / 738 |
| H.264 p2 B=0 pipe | 616.2 | 45.24 / 0.99733 / 410 | 148.2 | 45.38 / 0.99808 / 728 |
| H.264 p1 B=0 FIFO | 385.5 | 45.23 / 0.99733 / 413 | 169.3 | 45.38 / 0.99808 / 738 |
| H.264 p1 B=0 sendfile | 403.2 | 45.23 / 0.99733 / 413 | 228.2 | 45.38 / 0.99808 / 738 |
| 2× H.264 p1 B=0 pipe | 628.9 | 45.23 / 0.99733 / 413 | 268.0 | 45.38 / 0.99808 / 738 |
| 3× H.264 p1 B=0 pipe | 753.9 | 45.23 / 0.99733 / 413 | 311.2 | 45.38 / 0.99808 / 738 |
| 4× H.264 p1 B=0 pipe | 842.3 | 45.23 / 0.99733 / 413 | 334.1 | 45.38 / 0.99808 / 738 |
| 2× H.264 p1 B=0 file | 505.4 → 751.4 | 45.23 / 0.99733 / 413 | 411.4 | 45.38 / 0.99808 / 738 |
| 2× H.264 p1 B=0 sendfile | 506.1 → 745.6 | 45.23 / 0.99733 / 413 | 414.0 | 45.38 / 0.99808 / 738 |
| 2× H.264 p2 B=0 pipe | 482.5 → 713.6 | 45.24 / 0.99733 / 410 | 250.0 | 45.38 / 0.99808 / 728 |
| 3× H.264 p2 B=0 pipe | 1030.3 | 45.24 / 0.99733 / 410 | 303.6 | 45.38 / 0.99808 / 728 |
| 4× H.264 p2 B=0 pipe | 1065.7 | 45.24 / 0.99733 / 410 | 336.8 | 45.38 / 0.99808 / 728 |
| 1× H.264 p2 B=0 vmsplice | 654.7 | 45.24 / 0.99733 / 410 | 229.2 | 45.38 / 0.99808 / 728 |
| 2× H.264 p2 B=0 vmsplice | 1017.9 | 45.24 / 0.99733 / 410 | 318.6 | 45.38 / 0.99808 / 728 |
| 3× H.264 p2 B=0 vmsplice | 1081.9 | 45.24 / 0.99733 / 410 | 377.8 | 45.38 / 0.99808 / 728 |
| 4× H.264 p2 B=0 vmsplice | 1068.9 → 825.4 | 45.24 / 0.99733 / 410 | 409.3 | 45.38 / 0.99808 / 728 |
| 1× H.264 p1 B=0 vmsplice | 578.3 | 45.23 / 0.99733 / 413 | — | — |
| 4× H.264 p1 B=0 vmsplice | 943.5 | 45.23 / 0.99733 / 413 | — | — |
| 1× H.264 p2 B=0 one filter thread | 513.6 | 45.24 / 0.99733 / 410 | 169.0 | 45.38 / 0.99808 / 728 |
| 2× H.264 p2 B=0 one filter thread | 837.8 | 45.24 / 0.99733 / 410 | 247.3 | 45.38 / 0.99808 / 728 |
| 3× H.264 p2 B=0 one filter thread | 1031.7 | 45.24 / 0.99733 / 410 | 271.5 | 45.38 / 0.99808 / 728 |
| 1× H.264 p2 B=0 CUDA upload | 374.1 | 45.24 / 0.99733 / 410 | 139.0 | 45.38 / 0.99808 / 728 |
| 2× H.264 p2 B=0 CUDA upload | 573.4 | 45.24 / 0.99733 / 410 | 226.2 | 45.38 / 0.99808 / 728 |
| 3× H.264 p2 B=0 CUDA upload | 560.1 | 45.24 / 0.99733 / 410 | 327.2 | 45.38 / 0.99808 / 728 |

## CPU and hybrid

The hybrid rows stream-copy H.264 segments encoded by NVENC and libx264
at the same time. The pipe rows use equal-length segments and NVENC p1.
The vmsplice rows use NVENC p2 and give the CPU 67% of an NVENC chunk's
frame count. Each hybrid quality score is for the CPU segment (x264 CRF 21).

At 1080p240, the equal-length ultrafast t16 hybrid reached 1,169 fps. Its
CPU segment used 1.7× the bytes of NVENC despite similar PSNR. The
shorter superfast t16 CPU chunk with two NVENC sessions reached 1,207 fps
with similar file size. Both exceed the 600–1,000 fps renderer target,
so extra encoder headroom trades away CPU time without raising that
target. At 4K240 the tested reduced-copy hybrid peaked at 290 fps,
compared with 409 fps for four NVENC sessions. The shipped H.264 join
uses one encoder configuration across the whole file, avoiding
parameter-set changes at chunk boundaries.

| Setting | 1080p fps | 1080p quality | 4K fps | 4K quality |
| --- | ---: | --- | ---: | --- |
| x264 ultrafast t8 | 734.5 | 45.23 / 0.99713 / 714 | 131.1 → 144.2 | 45.41 / 0.99807 / 1790 |
| x264 ultrafast t16 | 727.0 | 45.23 / 0.99714 / 713 | 97.7 → 180.8 | 45.41 / 0.99807 / 1745 |
| x264 superfast t8 | 590.1 | 45.07 / 0.99761 / 430 | 113.3 | 45.25 / 0.99820 / 922 |
| x264 superfast t16 | 643.6 | 45.06 / 0.99760 / 424 | 141.2 | 45.24 / 0.99820 / 889 |
| 1× NVENC + x264 ultrafast t8 | 942.8 | 45.23 / 0.99713 / 714 | 229.8 | 45.41 / 0.99807 / 1790 |
| 1× NVENC + x264 ultrafast t16 | 989.5 | 45.23 / 0.99714 / 713 | 229.0 | 45.41 / 0.99807 / 1745 |
| 1× NVENC + x264 superfast t8 | 944.2 | 45.07 / 0.99761 / 430 | 214.9 → 212.3 | 45.25 / 0.99820 / 922 |
| 1× NVENC + x264 superfast t16 | 888.3 | 45.06 / 0.99760 / 424 | 209.9 | 45.24 / 0.99820 / 889 |
| 2× NVENC + x264 ultrafast t8 | 1070.4 | 45.23 / 0.99713 / 714 | 282.2 → 262.0 | 45.41 / 0.99807 / 1790 |
| 2× NVENC + x264 ultrafast t16 | 1169.1 | 45.23 / 0.99714 / 713 | 280.1 | 45.41 / 0.99807 / 1745 |
| 2× NVENC + x264 superfast t8 | 1027.7 | 45.07 / 0.99761 / 430 | 267.8 | 45.25 / 0.99820 / 922 |
| 2× NVENC + x264 superfast t16 | 1073.5 | 45.06 / 0.99760 / 424 | 269.6 | 45.24 / 0.99820 / 889 |
| 2× NVENC + x264 superfast t16 vmsplice | 1207.1 | 45.06 / 0.99760 / 424 | 290.3 | 45.24 / 0.99820 / 889 |
| 3× NVENC + x264 superfast t16 vmsplice | 990.0 | 45.06 / 0.99760 / 424 | 269.4 | 45.24 / 0.99820 / 889 |

## Actual crate throughput and 3-minute estimates

| FFmpeg setting | 1080p60 fps | 1080p60 PSNR / SSIM / size | 4K60 fps | 4K60 PSNR / SSIM / size |
| --- | ---: | --- | ---: | --- |
| H.264 p2 pipe | 530.0 | 45.29 / 0.99742 (413 KiB) | 149.8 | 45.40 / 0.99810 (730 KiB) |
| 1× H.264 p2 B=0 vmsplice | 662.6 | 45.29 / 0.99742 (413 KiB) | 231.4 | 45.40 / 0.99810 (730 KiB) |
| 2× H.264 p2 B=0 vmsplice | 1020.9 | 45.29 / 0.99742 (413 KiB) | 347.7 | 45.40 / 0.99810 (730 KiB) |
| 3× H.264 p2 B=0 vmsplice | 1126.6 | 45.29 / 0.99742 (413 KiB) | 400.4 | 45.40 / 0.99810 (730 KiB) |
| 4× H.264 p2 B=0 vmsplice | 1176.4 | 45.29 / 0.99742 (413 KiB) | 405.9 | 45.40 / 0.99810 (730 KiB) |
| 1× H.264 p1 B=0 vmsplice | 661.7 | 45.27 / 0.99742 (418 KiB) | 211.9 | 45.40 / 0.99810 (739 KiB) |
| 4× H.264 p1 B=0 vmsplice | 1021.7 | 45.27 / 0.99742 (418 KiB) | 399.3 | 45.40 / 0.99810 (739 KiB) |

| Rust pipeline | Sessions | Median fps | Sample range |
| --- | ---: | ---: | ---: |
| 1080p60 yuv420p | 1 | 637.4 | 467.7–637.7 |
| 1080p60 yuv420p | 2 | 881.4 | 878.7–901.1 |
| 1080p60 yuv420p | 3 | 977.7 | 967.6–992.1 |
| 1080p60 yuv420p | 4 | 952.6 | 877.1–1154.1 |
| 1080p240 yuv420p | 1 | 630.6 | 543.7–633.4 |
| 1080p240 yuv420p | 2 | 863.3 | 833.8–872.4 |
| 1080p240 yuv420p | 3 | 1183.5 | 992.1–1218.9 |
| 1080p240 yuv420p | 4 | 1046.9 | 1026.2–1050.3 |
| 2160p60 yuv420p | 1 | 240.2 | 235.5–245.2 |
| 2160p60 yuv420p | 2 | 425.9 | 389.6–427.1 |
| 2160p60 yuv420p | 3 | 444.8 | 443.5–448.6 |
| 2160p60 yuv420p | 4 | 439.5 | 426.0–442.5 |
| 2160p240 yuv420p | 1 | 224.2 | 104.2–244.2 |
| 2160p240 yuv420p | 2 | 312.8 | 247.0–371.2 |
| 2160p240 yuv420p | 3 | 439.6 | 399.7–447.6 |
| 2160p240 yuv420p | 4 | 454.5 | 453.0–455.1 |
| 1080p240 rgba | 1 | 488.8 | 396.4–513.7 |
| 2160p240 rgba | 1 | 97.8 | 94.7–103.3 |

For the estimates, three render ranges stream into three encoder
sessions. Render and encode overlap, so the video stage takes
`frames / min(render_fps, encode_fps)`. This uses the renderer target
of 600–1,000 fps at 1080p and assumes 250–400 fps at 4K. The audio mix
fixture took 0.45 s. A three-minute faststart stream copy with AAC
encoding took medians of 2.02 s, 2.07 s, and 2.15 s respectively at
1080p60, 1080p240, and 4K60. The projection adds those audio costs.

| Three-minute output | Frames | Encode only | Projected render, encode and audio |
| --- | ---: | ---: | ---: |
| 1080p60 | 10,800 | 11.0 s | 13.5–20.5 s |
| 1080p240 | 43,200 | 36.5 s | 45.7–74.5 s |
| 4K60 | 10,800 | 24.3 s | 29.6–45.8 s |

These are projections from standalone measurements. They assume the
renderer can produce independent ranges and sustain the stated rates
while encoding runs. They exclude asset loading and replay simulation.

## Join verification

The chunk tests encode ranges of 7, 1, and 11 frames at 240 fps, then verify
that the MP4 contains 19 frames with exact one-tick PTS/DTS spacing, with
keyframes at frames 0, 7, and 8. They decode all frames and check unique
luma values around each boundary. They also verify the start of the AAC
track, padding and duration, codec and color tags, and `moov` before `mdat`.
The software test uses a frame larger than the Linux pipe and exercises
reuse of the frame buffers. The NVENC test runs when a hardware probe
succeeds.

For both encoders, the mux uses the submitted frame count to trim or
pad audio to the video endpoint. This avoids the audio overrun observed
when FFmpeg's `-shortest` had to infer the endpoint from delayed packets.

Chrome 159 played the 24-second 1080p60 MP4 produced by the Rust benchmark.
It decoded sought frames at 7.95 s, 8.05 s, 15.95 s, and 16.05 s on the
two sides of the joins, and continued playback after the final seek.

Direct Rust NVENC SDK bindings or CUDA interop could remove more of the
host-side staging and upload costs. The GPU-to-NVENC investigation is
tracked separately.

## Progressive playback

Set `VideoOptions.stream_dir` to enable `stream.m3u8`. FFmpeg tees the
same encoded packets to an EVENT HLS stream and a temporary video-only MP4.
HLS uses fMP4 media, a forced keyframe each second, and AAC from the mixed
track when provided. The final faststart MP4 stream-copies the video and
muxes AAC against the exact submitted frame count. AAC is encoded for
each output, so the final mux can pad or trim the full track independently
of live segment timing. [FFmpeg muxer documentation](https://ffmpeg.org/ffmpeg-formats.html#hls-2)

For parallel renders, schedule the first sink first so it can produce
the first segment immediately. The publisher follows the earliest
unfinished chunk and atomically appends its completed segments. Later
chunks can encode concurrently and wait on disk for any gaps. Their
fMP4 timestamps carry the chunk's start offset, and the playlist includes
a discontinuity and new init section at each join. The publisher adds
`#EXT-X-ENDLIST` after the final MP4 is ready.

`cargo run --release -p osu-encode --example live_throughput` alternates
HLS off and on for three trials per case. The workload is the byte-pattern
fixture at 60 fps with 480 frames per NVENC session and a mixed stereo
track. Throughput includes startup and the final mux. The tail measures
from the last submitted frame to the completed MP4 and playlist.

| Output | NVENC sessions | MP4 only fps | HLS + MP4 fps | MP4 tail | HLS + MP4 tail |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1080p60 | 1 | 433.0 | 422.6 | 0.429 s | 0.429 s |
| 1080p60 | 3 | 683.4 | 683.3 | 0.792 s | 0.789 s |
| 4K60 | 1 | 172.4 | 171.0 | 0.560 s | 0.565 s |
| 4K60 | 3 | 284.7 → 357.6 | 346.4 → 376.0 | 0.780 → 0.924 s | 0.780 → 0.813 s |

HLS reduced the single-session medians by 2.4% at 1080p and 0.8% at 4K.
Three-session 1080p FPS and finish time were effectively unchanged.
The three-session 4K sample ranges overlapped on both sweeps and the
medians varied between sweeps. The measurements show no consistent
finish penalty. Video is encoded once, with extra storage for the live
segments until the server expires them.
