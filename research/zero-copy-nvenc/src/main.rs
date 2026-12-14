//! Zero-copy wgpu -> NVENC prototype (see docs/perf/zero-copy.md).
//!
//! ```text
//! zero-copy-nvenc bench   [--res 1080p,4k] [--paths render,pipe,zc1,zc2] [--runs 3]
//!                         [--frames N] [--codec h264|hevc] [--out DIR]
//! zero-copy-nvenc encode  --path pipe|zc1|zc2 [--res 1080p] [--frames N] [--codec h264|hevc] [--out FILE]
//! zero-copy-nvenc quality [--res 1080p] [--frames N] [--codec h264|hevc] [--out DIR]
//! ```

mod ffmpeg;
mod gpu;
mod interop;
mod nvenc;
mod paths;
mod scene;
mod stats;

use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};

use crate::{
    gpu::{Gpu, Renderer},
    nvenc::Codec,
    paths::Timing,
};

const FPS: u32 = 60;

struct Args {
    cmd: String,
    opts: HashMap<String, String>,
}

impl Args {
    fn parse() -> Result<Args> {
        let mut it = std::env::args().skip(1);
        let cmd = it.next().unwrap_or_else(|| "bench".into());
        let mut opts = HashMap::new();
        while let Some(k) = it.next() {
            let Some(name) = k.strip_prefix("--") else {
                bail!("unexpected argument {k}")
            };
            opts.insert(
                name.to_owned(),
                it.next()
                    .with_context(|| format!("--{name} needs a value"))?,
            );
        }
        Ok(Args { cmd, opts })
    }
    fn get(&self, k: &str, default: &str) -> String {
        self.opts
            .get(k)
            .cloned()
            .unwrap_or_else(|| default.to_owned())
    }
}

fn resolution(name: &str) -> Result<(u32, u32)> {
    Ok(match name {
        "720p" => (1280, 720),
        "1080p" => (1920, 1080),
        "1440p" => (2560, 1440),
        "4k" | "2160p" => (3840, 2160),
        _ => bail!("unknown resolution {name}"),
    })
}

fn codec(name: &str) -> Result<Codec> {
    Ok(match name {
        "h264" => Codec::H264,
        "hevc" | "h265" => Codec::Hevc,
        _ => bail!("unknown codec {name}"),
    })
}

/// Default frame count: ~1 min of 60 fps video at 1080p, 30 s at 4K.
fn default_frames(w: u32) -> usize {
    if w > 2560 { 1800 } else { 3600 }
}

fn run_path(
    gpu: &Gpu,
    r: &mut Renderer,
    path: &str,
    codec: Codec,
    frames: usize,
    out: &Path,
) -> Result<Timing> {
    match path {
        "pipe" => paths::pipe(gpu, r, codec, 1, frames, FPS, out, None),
        "pipe2" => paths::pipe(gpu, r, codec, 2, frames, FPS, out, None),
        "zc1" => paths::zero_copy(gpu, r, codec, 1, frames, FPS, out),
        "zc2" => paths::zero_copy(gpu, r, codec, 2, frames, FPS, out),
        "zc3" => paths::zero_copy(gpu, r, codec, 3, frames, FPS, out),
        "render" => paths::render_only(gpu, r, frames, FPS),
        _ => bail!("unknown path {path} (render, pipe, pipe2, zc1, zc2, zc3)"),
    }
}

struct Run {
    fps: f64,
    setup_s: f64,
    cores: f64,
    load: stats::GpuLoad,
    /// GPU % of other processes just before the run.
    idle_gpu: f64,
    /// 1-minute load average just before the run.
    load_avg: f64,
}

fn own_sessions(path: &str) -> u32 {
    match path {
        "render" => 0,
        "zc2" | "pipe2" => 2,
        "zc3" => 3,
        _ => 1,
    }
}

fn measure(
    gpu: &Gpu,
    r: &mut Renderer,
    path: &str,
    codec: Codec,
    frames: usize,
    out: &Path,
) -> Result<Run> {
    // Other workers share this GPU: start when nobody else is encoding.
    let idle_gpu = stats::wait_quiet(180).map(|s| s.0).unwrap_or(f64::NAN);
    let load_avg = stats::loadavg();
    let sampler = stats::Sampler::start();
    std::thread::sleep(std::time::Duration::from_millis(200));
    if let Some(s) = &sampler {
        s.reset();
    }
    let (s0, c0) = stats::cpu_seconds();
    let t = run_path(gpu, r, path, codec, frames, out)?;
    let (s1, c1) = stats::cpu_seconds();
    let load = sampler.map(stats::Sampler::stop).unwrap_or_default();
    Ok(Run {
        fps: frames as f64 / t.total_s,
        setup_s: t.setup_s,
        cores: (s1 - s0 + c1 - c0) / t.total_s,
        load,
        idle_gpu,
        load_avg,
    })
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn bench(a: &Args) -> Result<()> {
    let gpu = Gpu::new()?;
    let codec = codec(&a.get("codec", "h264"))?;
    let runs: usize = a.get("runs", "3").parse()?;
    let out_dir = PathBuf::from(a.get("out", "/tmp/zero-copy-nvenc"));
    std::fs::create_dir_all(&out_dir)?;
    println!("GPU: {}", gpu.name());
    {
        let vk = interop::Vk::new(&gpu.device)?;
        let ctx = interop::cuda_context(&vk)?;
        let settings = nvenc::Settings {
            codec,
            width: 1920,
            height: 1080,
            fps: FPS,
            pitch: paths::nv12_pitch(1920),
        };
        let probe = nvenc::Encoder::new(&ctx, &settings, 1)?;
        println!("NVENC engines ({codec:?}): {}", probe.engines()?);
    }
    let idle = stats::baseline(1500);
    println!(
        "nvidia-smi before the runs (other processes): GPU {:.0} %, NVENC {:.0} %, NVENC sessions {}",
        idle.gpu, idle.enc, idle.max_sessions
    );
    let paths: Vec<String> = a
        .get("paths", "render,pipe,zc1,zc2")
        .split(',')
        .map(str::to_owned)
        .collect();
    let mut table = Vec::new();
    for res in a.get("res", "1080p,4k").split(',') {
        let (w, h) = resolution(res)?;
        let frames = a
            .opts
            .get("frames")
            .map(|f| f.parse())
            .transpose()?
            .unwrap_or(default_frames(w));
        let mut r = Renderer::new(&gpu, w, h)?;
        // Warm-up: pipelines, driver, NVENC.
        paths::render_only(&gpu, &mut r, 120, FPS)?;
        paths::zero_copy(&gpu, &mut r, codec, 1, 60, FPS, &out_dir.join("warmup.mp4"))?;
        // Interleave the paths so a burst of foreign load hits all of them.
        let mut results: Vec<Vec<Run>> = paths.iter().map(|_| Vec::new()).collect();
        for run in 0..runs {
            for (i, path) in paths.iter().enumerate() {
                let out = out_dir.join(format!("{res}-{path}.mp4"));
                // Redo a run during which another process opened an NVENC session.
                let mut m = measure(&gpu, &mut r, path, codec, frames, &out)?;
                for _ in 0..4 {
                    if m.load.max_sessions <= own_sessions(path) {
                        break;
                    }
                    eprintln!(
                        "  {res} {path}: foreign NVENC session during the run ({:.0} fps), redoing",
                        m.fps
                    );
                    m = measure(&gpu, &mut r, path, codec, frames, &out)?;
                }
                eprintln!(
                    "  {res} {path} run {}: {:.0} fps, {:.2} cores, GPU {:.0} %, NVENC {:.0} %, sessions {} (before: GPU {:.0} %, load avg {:.1})",
                    run + 1,
                    m.fps,
                    m.cores,
                    m.load.gpu,
                    m.load.enc,
                    m.load.max_sessions,
                    m.idle_gpu,
                    m.load_avg
                );
                results[i].push(m);
            }
        }
        for (path, res_runs) in paths.iter().zip(results) {
            let fps: Vec<f64> = res_runs.iter().map(|x| x.fps).collect();
            let m = median(fps.clone());
            let mid = res_runs
                .iter()
                .find(|x| x.fps == m)
                .expect("median is a run");
            let foreign = res_runs
                .iter()
                .map(|x| x.load.max_sessions.saturating_sub(own_sessions(path)))
                .max()
                .unwrap_or(0);
            let loads: Vec<f64> = res_runs.iter().map(|x| x.load_avg).collect();
            let (lo, hi) = loads
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
            table.push(format!(
                "| {res} | {path} | {frames} | **{:.0}** | {} | {:.2} | {:.2} | {:.0} | {:.0} | {:.0} | {lo:.1}–{hi:.1} | {foreign} |",
                mid.fps,
                fps.iter().map(|f| format!("{f:.0}")).collect::<Vec<_>>().join(" / "),
                mid.setup_s,
                mid.cores,
                mid.load.gpu,
                mid.load.enc,
                mid.idle_gpu,
            ));
        }
    }
    println!(
        "\n| res | path | frames | fps (median of {runs}) | all runs | setup s | CPU cores | GPU % | NVENC % | GPU % before (others) | load avg before | foreign NVENC sessions |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|");
    for line in table {
        println!("{line}");
    }
    Ok(())
}

fn encode(a: &Args) -> Result<()> {
    let gpu = Gpu::new()?;
    let (w, h) = resolution(&a.get("res", "1080p"))?;
    let frames = a
        .opts
        .get("frames")
        .map(|f| f.parse())
        .transpose()?
        .unwrap_or(default_frames(w));
    let path = a.get("path", "zc1");
    let out = PathBuf::from(a.get("out", "/tmp/zero-copy-nvenc/out.mp4"));
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut r = Renderer::new(&gpu, w, h)?;
    let run = measure(
        &gpu,
        &mut r,
        &path,
        codec(&a.get("codec", "h264"))?,
        frames,
        &out,
    )?;
    println!(
        "{path} {w}x{h}: {frames} frames, {:.0} fps, setup {:.2} s, {:.2} CPU cores, GPU {:.0} %, NVENC {:.0} % -> {}",
        run.fps,
        run.setup_s,
        run.cores,
        run.load.gpu,
        run.load.enc,
        out.display()
    );
    Ok(())
}

/// Encode the same frames through both paths and compare each MP4 with the
/// exact yuv420p frames the renderer produced (ffmpeg psnr / ssim).
fn quality(a: &Args) -> Result<()> {
    let gpu = Gpu::new()?;
    let res = a.get("res", "1080p");
    let (w, h) = resolution(&res)?;
    let frames: usize = a.get("frames", "600").parse()?;
    let codec = codec(&a.get("codec", "h264"))?;
    let dir = PathBuf::from(a.get("out", "/tmp/zero-copy-nvenc"));
    std::fs::create_dir_all(&dir)?;
    let mut r = Renderer::new(&gpu, w, h)?;
    let reference = dir.join(format!("{res}-reference.yuv"));
    let pipe_mp4 = dir.join(format!("{res}-quality-pipe.mp4"));
    let zc_mp4 = dir.join(format!("{res}-quality-zc1.mp4"));
    let zc2_mp4 = dir.join(format!("{res}-quality-zc2.mp4"));
    {
        let mut file = BufWriter::new(File::create(&reference)?);
        let mut dump = |frame: &[u8]| -> Result<()> { Ok(file.write_all(frame)?) };
        paths::pipe(
            &gpu,
            &mut r,
            codec,
            1,
            frames,
            FPS,
            &pipe_mp4,
            Some(&mut dump),
        )?;
        file.flush()?;
    }
    paths::zero_copy(&gpu, &mut r, codec, 1, frames, FPS, &zc_mp4)?;
    paths::zero_copy(&gpu, &mut r, codec, 2, frames, FPS, &zc2_mp4)?;
    println!("{res}, {frames} frames, {codec:?}; reference = the renderer's own yuv420p frames\n");
    println!("| path | size MB | Mbit/s | PSNR Y dB | PSNR avg dB | SSIM all | stream |");
    println!("|---|---|---|---|---|---|---|");
    for (name, mp4) in [
        ("pipe (ffmpeg h264_nvenc)", &pipe_mp4),
        ("zero-copy, 1 session", &zc_mp4),
        ("zero-copy, 2 sessions", &zc2_mp4),
    ] {
        let size = std::fs::metadata(mp4)?.len() as f64;
        let mbps = size * 8.0 / 1e6 / (frames as f64 / f64::from(FPS));
        let (psnr_y, psnr_avg, ssim) = compare(mp4, &reference, w, h)?;
        println!(
            "| {name} | {:.1} | {mbps:.1} | {psnr_y} | {psnr_avg} | {ssim} | {} |",
            size / 1e6,
            probe(mp4)?
        );
    }
    std::fs::remove_file(&reference)?;
    Ok(())
}

fn compare(mp4: &Path, reference: &Path, w: u32, h: u32) -> Result<(String, String, String)> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(mp4)
        .args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s"])
        .arg(format!("{w}x{h}"))
        .args(["-r", &FPS.to_string(), "-i"])
        .arg(reference)
        .args(["-lavfi", "[0:v][1:v]psnr;[0:v][1:v]ssim", "-f", "null", "-"])
        .output()?;
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        bail!("ffmpeg compare failed: {err}");
    }
    let field = |line_key: &str, key: &str| -> String {
        err.lines()
            .find(|l| l.contains(line_key))
            .and_then(|l| l.split_whitespace().find_map(|t| t.strip_prefix(key)))
            .unwrap_or("?")
            .to_owned()
    };
    Ok((
        field("PSNR", "y:"),
        field("PSNR", "average:"),
        field("SSIM", "All:"),
    ))
}

fn probe(mp4: &Path) -> Result<String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_frames",
            "-show_entries",
            "stream=codec_name,profile,width,height,nb_read_frames,r_frame_rate,color_range,color_space,color_primaries,color_transfer,duration",
            "-of",
            "compact=p=0:nk=0",
        ])
        .arg(mp4)
        .output()?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim()
        .replace('|', " "))
}

fn main() -> Result<()> {
    let a = Args::parse()?;
    match a.cmd.as_str() {
        "bench" => bench(&a),
        "encode" => encode(&a),
        "quality" => quality(&a),
        c => bail!("unknown command {c} (bench, encode, quality)"),
    }
}
