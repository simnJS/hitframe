#!/usr/bin/env python3
"""Measure NVENC tuning, parallel sessions, and transport (Linux; NumPy required)."""

import argparse
import ctypes
import errno
from concurrent.futures import ThreadPoolExecutor
import fcntl
import os
from pathlib import Path
import re
import statistics
import subprocess as sp
import tempfile
import time

FFMPEG = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y"]
REFERENCE_FRAMES = 240


class Iovec(ctypes.Structure):
    _fields_ = [("base", ctypes.c_void_p), ("length", ctypes.c_size_t)]


VMSPLICE = ctypes.CDLL(None, use_errno=True).vmsplice
VMSPLICE.argtypes = [ctypes.c_int, ctypes.POINTER(Iovec), ctypes.c_ulong, ctypes.c_uint]
VMSPLICE.restype = ctypes.c_ssize_t


def vmsplice_frame(pipe, buffer):
    address = ctypes.addressof(ctypes.c_ubyte.from_buffer(buffer))
    count = 0
    while count < len(buffer):
        iov = Iovec(address + count, len(buffer) - count)
        sent = VMSPLICE(pipe, ctypes.byref(iov), 1, 0)
        if sent <= 0:
            raise OSError(ctypes.get_errno(), "vmsplice failed")
        count += sent


def fixture(path, width, height):
    import numpy as np

    scale = width / 1920
    x = np.arange(width, dtype=np.float32)[None, :]
    y = np.arange(height, dtype=np.float32)[:, None]
    background = (27 + 6 * np.sin(x / (260 * scale) + y / (520 * scale))
                  + 5 * np.cos(x / (76 * scale) - y / (117 * scale))).astype(np.uint8)
    targets = [(360, 405), (650, 310), (900, 600), (1230, 400), (1450, 620),
               (1100, 780), (780, 730), (520, 610)]
    with path.open("wb") as stream:
        for i in range(REFERENCE_FRAMES):
            luma = background.copy()
            u = np.full((height // 2, width // 2), 131, np.uint8)
            v = np.full_like(u, 125)

            def circle(cx, cy, radius, thickness, color):
                cx, cy = round(cx * scale), round(cy * scale)
                radius, thickness = max(1, round(radius * scale)), round(thickness * scale)
                left, top = (cx - radius - 4) & ~1, (cy - radius - 4) & ~1
                right, bottom = (cx + radius + 5) & ~1, (cy + radius + 5) & ~1
                dist = ((x[:, left:right] - cx) ** 2 + (y[top:bottom] - cy) ** 2)
                mask = dist <= radius ** 2
                if thickness < radius:
                    mask &= dist >= (radius - thickness) ** 2
                luma[top:bottom, left:right][mask] = color[0]
                u[top // 2:bottom // 2, left // 2:right // 2][mask[::2, ::2]] = color[1]
                v[top // 2:bottom // 2, left // 2:right // 2][mask[::2, ::2]] = color[2]

            target, phase = divmod(i, 30)
            for ahead in reversed(range(3)):
                cx, cy = targets[(target + ahead) % len(targets)]
                ring = 52 + (30 * ahead + 29 - phase) * 0.9
                circle(cx, cy, 49, 49, (85, 109, 167) if ahead % 2 else (99, 165, 109))
                circle(cx, cy, 49, 4, (222, 128, 128))
                circle(cx, cy, ring, 3, (181, 136, 158))
            x0, y0 = targets[(target - 1) % len(targets)]
            x1, y1 = targets[target]
            for trail in reversed(range(8)):
                fraction = max(0, phase - trail) / 29
                circle(x0 + (x1 - x0) * fraction, y0 + (y1 - y0) * fraction,
                       12 if trail == 0 else 4, 12, (232 - trail * 10, 112, 145))
            for bit in range(14):
                if (i * 13 + 2107) & (1 << bit):
                    a, b = round((1430 + bit * 25) * scale), round((1444 + bit * 25) * scale)
                    luma[round(45 * scale):round(70 * scale), a:b] = 216
            luma[round(95 * scale):round(101 * scale),
                 round(1430 * scale):round((1431 + i * 1.5) * scale)] = 201
            stream.write(luma)
            stream.write(u)
            stream.write(v)


def raw(width, height, fps):
    return ["-f", "rawvideo", "-pixel_format", "yuv420p",
            "-video_size", f"{width}x{height}", "-framerate", str(fps)]


def nvenc(codec="h264", preset=2, **changes):
    flags = {"preset": f"p{preset}", "rc": "vbr", "cq": "23", "b:v": "0", "maxrate": "{rate}"}
    flags.update({k: v for k, v in changes.items()})
    return ["-c:v", f"{codec}_nvenc", *[arg for k, v in flags.items() for arg in (f"-{k}", v)]]


def x264(preset, threads):
    return ["-c:v", "libx264", "-preset", preset, "-crf", "21", "-threads", str(threads)]


P2 = nvenc()
P1_NO_B = nvenc(preset=1, bf="0")
P2_NO_B = nvenc(bf="0")
P2_FILTER = [*P2_NO_B, "-filter_threads", "1"]
P2_CUDA = [*P2_NO_B, "-pix_fmt", "cuda"]


def matrix(group):
    if group == "tuning":
        return [
            *[(f"h264 p{p}", [nvenc(preset=p)], "pipe") for p in range(1, 8)],
            *[(f"h264 p1 {tune}", [nvenc(preset=1, tune=tune)], "pipe")
              for tune in ("hq", "ll", "ull")],
            ("h264 p1 bf0", [P1_NO_B], "pipe"),
            ("h264 p1 bf2", [nvenc(preset=1, bf="2")], "pipe"),
            ("h264 p1 bf0 lookahead16", [nvenc(preset=1, bf="0", **{"rc-lookahead": "16"})], "pipe"),
            *[(f"h264 p2 surfaces{n}", [nvenc(surfaces=str(n))], "pipe") for n in (16, 32)],
            ("h264 p1 constqp23", [nvenc(preset=1, rc="constqp", qp="23")], "pipe"),
            ("h264 p1 cbr", [nvenc(preset=1, rc="cbr", **{"b:v": "{rate}"})], "pipe"),
            *[(f"{codec} p1 split={split}", [nvenc(codec, 1, **{"split_encode_mode": split})], "pipe")
              for codec in ("hevc", "av1") for split in ("disabled", "auto", "2")],
        ]
    if group == "hybrid":
        return [
            (f"{n}x NVENC + x264 {preset} t16 vmsplice", [P2_NO_B] * n + [x264(preset, 16)], "vmsplice")
            for n in (2, 3) for preset in ("ultrafast", "superfast")
        ]
    return [
        ("h264 p2 pipe", [P2], "pipe"),
        ("h264 p2 bf0 pipe", [P2_NO_B], "pipe"),
        ("h264 p1 bf0 pipe", [P1_NO_B], "pipe"),
        ("h264 p1 bf0 pipe4k", [P1_NO_B], "small"),
        ("h264 p1 bf0 pipe+copy", [P1_NO_B], "copy"),
        ("h264 p1 bf0 shared file", [P1_NO_B], "file"),
        ("h264 p1 bf0 FIFO", [P1_NO_B], "fifo"),
        ("h264 p1 bf0 sendfile", [P1_NO_B], "sendfile"),
        *[(f"{n}x h264 p1 bf0 {transport}", [P1_NO_B] * n, transport)
          for n, transport in [(2, "pipe"), (3, "pipe"), (4, "pipe"), (2, "file"), (2, "sendfile")]],
        *[(f"{n}x h264 p2 bf0 vmsplice", [P2_NO_B] * n, "vmsplice") for n in (1, 2, 3, 4)],
        *[(f"{n}x h264 p1 bf0 vmsplice", [P1_NO_B] * n, "vmsplice") for n in (1, 4)],
        *[(f"{n}x h264 p2 bf0 pipe", [P2_NO_B] * n, "pipe") for n in (2, 3, 4)],
        *[(f"{n}x h264 p2 bf0 one filter thread", [P2_FILTER] * n, "pipe") for n in (1, 2, 3)],
        *[(f"{n}x h264 p2 bf0 CUDA upload", [P2_CUDA] * n, "pipe") for n in (1, 2, 3)],
        *[(f"x264 {preset} t{threads}", [x264(preset, threads)], "pipe")
          for preset in ("ultrafast", "superfast") for threads in (8, 16)],
        *[(f"{n}x NVENC + x264 {preset} t{threads}", [P1_NO_B] * n + [x264(preset, threads)], "pipe")
          for n in (1, 2) for preset in ("ultrafast", "superfast") for threads in (8, 16)],
    ]


def fifo_writer(path, child):
    while child.poll() is None:
        try:
            fd = os.open(path, os.O_WRONLY | os.O_NONBLOCK)
        except OSError as error:
            if error.errno != errno.ENXIO:
                raise
            time.sleep(0.001)
        else:
            os.set_blocking(fd, True)
            return os.fdopen(fd, "wb", buffering=0)
    raise BrokenPipeError("ffmpeg exited before opening FIFO")


def encode(source, out, dims, fps, frames, flags, transport, offset=0):
    width, height = dims
    frame_bytes = width * height * 3 // 2
    rate = int(20_000 * width * height / (1920 * 1080) * (fps / 60) ** 0.5)
    flags = list(flags)
    cmd = FFMPEG.copy()
    if "-filter_threads" in flags:
        option = flags.index("-filter_threads")
        cmd += flags[option:option + 2]
        del flags[option:option + 2]
    cmd += raw(width, height, fps)
    if transport == "file":
        cmd += ["-stream_loop", "-1", "-i", str(source)]
    else:
        input_path = out.with_suffix(".fifo") if transport == "fifo" else "pipe:0"
        if transport == "fifo":
            input_path.unlink(missing_ok=True)
            os.mkfifo(input_path)
        cmd += ["-i", str(input_path)]
    color = "setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709"
    if "-pix_fmt" in flags:
        color += ",hwupload_cuda"
    else:
        flags += ["-pix_fmt", "yuv420p"]
    cmd += ["-vf", color, "-frames:v", str(frames),
            *[value.format(rate=f"{rate}k") for value in flags],
            "-movflags", "+faststart", str(out)]
    if transport == "file":
        sp.run(cmd, check=True, stderr=sp.PIPE)
        return
    with sp.Popen(cmd, stdin=sp.PIPE, stderr=sp.PIPE, bufsize=0) as child:
        try:
            writer = fifo_writer(input_path, child) if transport == "fifo" else child.stdin
            with writer, source.open("rb", buffering=0) as reader:
                wanted = 4096 if transport == "small" else 1024 * 1024
                try:
                    fcntl.fcntl(writer, fcntl.F_SETPIPE_SZ, wanted)
                except PermissionError:
                    pass
                # VM-spliced pages can only be reused after a later frame, larger
                # than the whole pipe, has pushed them out of the pipe.
                buffers = [bytearray(frame_bytes)]
                if transport == "vmsplice":
                    assert frame_bytes > fcntl.fcntl(writer, fcntl.F_GETPIPE_SZ)
                    buffers.append(bytearray(frame_bytes))
                for i in range(frames):
                    position = (i + offset) % REFERENCE_FRAMES
                    if transport == "sendfile":
                        sent = 0
                        while sent < frame_bytes:
                            copied = os.sendfile(writer.fileno(), reader.fileno(),
                                                 position * frame_bytes + sent, frame_bytes - sent)
                            if copied == 0:
                                raise RuntimeError("short sendfile read on benchmark fixture")
                            sent += copied
                        continue
                    if i == 0 or position == 0:
                        reader.seek(position * frame_bytes)
                    buffer = buffers[i % len(buffers)]
                    if reader.readinto(buffer) != frame_bytes:
                        raise RuntimeError("short read on benchmark fixture")
                    if transport == "vmsplice":
                        vmsplice_frame(writer.fileno(), buffer)
                        continue
                    pending = memoryview(buffer.copy() if transport == "copy" else buffer)
                    while pending:
                        pending = pending[writer.write(pending):]
        except BrokenPipeError:
            pass
        stderr = child.stderr.read().decode().strip()
        if child.wait():
            raise RuntimeError(stderr)


def quality(source, out, dims, fps):
    result = sp.run(["ffmpeg", "-hide_banner", "-nostdin", "-threads", "4", "-i", str(out),
                     *raw(*dims, fps), "-i", str(source), "-filter_complex_threads", "4",
                     "-filter_complex", "[0:v]split[a][b];[1:v]split[c][d];"
                     "[a][c]psnr=shortest=1[p];[b][d]ssim=shortest=1[s]",
                     "-map", "[p]", "-map", "[s]", "-f", "null", "-"],
                    check=True, stderr=sp.PIPE, text=True).stderr
    psnr = float(re.search(r"average:([\d.]+|inf)", result)[1])
    ssim = float(re.search(r"All:([\d.]+)", result)[1])
    return f"{psnr:.2f} / {ssim:.5f}"


def run_case(root, source, dims, fps, frames, name, encoders, transport, scores, cpu_share):
    counts = [max(1, round(frames * cpu_share)) if flags[1] == "libx264" else frames
              for flags in encoders]
    def measure():
        parts = [root / f"part-{i}.mp4" for i in range(len(encoders))]
        start = time.perf_counter()
        if len(encoders) == 1:
            encode(source, parts[0], dims, fps, counts[0], encoders[0], transport)
        else:
            with ThreadPoolExecutor(max_workers=len(parts)) as pool:
                jobs = []
                offset = 0
                for out, flags, count in zip(parts, encoders, counts):
                    jobs.append(pool.submit(encode, source, out, dims, fps, count, flags,
                                            transport, offset))
                    offset += count
                for job in jobs:
                    job.result()
            manifest = root / "parts.ffconcat"
            manifest.write_text("".join(f"file {part.name}\n" for part in parts))
            sp.run(FFMPEG + ["-f", "concat", "-i", str(manifest), "-c", "copy", "-movflags",
                            "+faststart", str(root / "joined.mp4")], check=True, stderr=sp.PIPE)
        return sum(counts) / (time.perf_counter() - start)

    try:
        # Alternate configurations only after all three runs finish. Retain the individual
        # values so a co-tenant or GPU clock outlier is visible in the report.
        samples = [measure() for _ in range(3)]
        row = f"{dims[1]}p @{fps} | {name} | {statistics.median(samples):.1f} | " + ", ".join(
            f"{sample:.1f}" for sample in samples)
        if scores is not None:
            row_scores = []
            for flags in {tuple(flags) for flags in encoders}:
                if flags not in scores:
                    out = root / "quality.mp4"
                    encode(source, out, dims, fps, 120, flags, "file")
                    scores[flags] = f"{flags[1]} {quality(source, out, dims, fps)} ({out.stat().st_size / 1024:.0f} KiB)"
                row_scores.append(scores[flags])
            row += " | " + "; ".join(sorted(row_scores))
        print(row, flush=True)
    except (RuntimeError, sp.CalledProcessError) as error:
        detail = error.stderr.decode().strip() if isinstance(error, sp.CalledProcessError) else str(error)
        print(f"{dims[1]}p @{fps} | {name} | error: {detail}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", type=Path, default=Path("/dev/shm"))
    parser.add_argument("--group", choices=("tuning", "pipeline", "hybrid"), default="tuning")
    parser.add_argument("--height", type=int, choices=(1080, 2160), required=True)
    parser.add_argument("--fps", type=int, default=240)
    parser.add_argument("--frames", type=int, default=480)
    parser.add_argument("--cpu-share", type=float, default=1.0, help="CPU chunk length relative to an NVENC chunk")
    parser.add_argument("--match", default="", help="regular expression matching case names")
    parser.add_argument("--reference", type=Path, help="existing raw 240-frame fixture in scratch memory")
    parser.add_argument("--quality", action="store_true")
    args = parser.parse_args()
    if not 0 < args.cpu_share <= 1:
        parser.error("--cpu-share must be between zero and one")
    if args.fps < 1 or args.frames < 1:
        parser.error("--fps and --frames must be positive")
    dims = (args.height * 16 // 9, args.height)
    with tempfile.TemporaryDirectory(dir=args.scratch) as directory:
        root = Path(directory)
        source = args.reference or root / "reference.yuv"
        if args.reference is None:
            fixture(source, *dims)
        if source.stat().st_size != REFERENCE_FRAMES * dims[0] * dims[1] * 3 // 2:
            parser.error("reference must contain exactly 240 yuv420p frames at --height")
        scores = {} if args.quality else None
        for name, encoders, transport in matrix(args.group):
            if re.search(args.match, name):
                run_case(root, source, dims, args.fps, args.frames, name, encoders,
                         transport, scores, args.cpu_share)


if __name__ == "__main__":
    main()
