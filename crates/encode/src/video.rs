use std::{
    io::{self, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        OnceLock,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result, anyhow, ensure};

use crate::{Codec, Quality, VideoOptions, ffmpeg};

const FRAME_BUFFERS: usize = 3;

/// An ffmpeg process encoding raw frames written to it.
pub struct VideoEncoder {
    encoder: &'static str,
    frame_bytes: usize,
    frames: Option<SyncSender<Vec<u8>>>,
    recycled: Receiver<Vec<u8>>,
    child: Child,
    writer: Option<JoinHandle<io::Result<()>>>,
    stderr: Option<JoinHandle<io::Result<String>>>,
}

impl VideoEncoder {
    /// Start ffmpeg. `audio`: a track (e.g. from [`crate::mix_audio`]) to mux in,
    /// starting at video time 0.
    pub fn start(opts: &VideoOptions, audio: Option<&Path>) -> Result<Self> {
        let frame_bytes = frame_bytes(opts)?;
        let encoder = Encoder::select(opts)?;
        let (frames, pending) = sync_channel::<Vec<u8>>(FRAME_BUFFERS);
        let (recycle, recycled) = sync_channel(FRAME_BUFFERS);
        for _ in 0..FRAME_BUFFERS {
            recycle.send(Vec::new()).expect("pool is open");
        }

        let mut child = video_command(opts, audio, encoder)?
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting ffmpeg video encoder")?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        // A larger pipe reduces wakeups when a single frame is several MiB.
        // Linux may decline the request depending on the user's pipe quota.
        #[cfg(target_os = "linux")]
        let _ = rustix::pipe::fcntl_setpipe_size(&stdin, frame_bytes.min(1024 * 1024));
        let stderr = child.stderr.take().expect("piped stderr");
        let mut process = Self {
            encoder: encoder.name(),
            frame_bytes,
            frames: Some(frames),
            recycled,
            child,
            writer: None,
            stderr: None,
        };
        process.stderr = Some(
            thread::Builder::new()
                .name("ffmpeg-stderr".into())
                .spawn(move || ffmpeg::read_stderr(stderr))
                .context("starting ffmpeg stderr reader")?,
        );
        process.writer = Some(
            thread::Builder::new()
                .name("ffmpeg-frames".into())
                .spawn(move || {
                    for frame in pending {
                        stdin.write_all(&frame)?;
                        let _ = recycle.send(frame);
                    }
                    Ok(())
                })
                .context("starting ffmpeg frame writer")?,
        );
        Ok(process)
    }

    /// Write one raw frame (exactly one frame of `input_pix_fmt` at width x height).
    /// Frames are copied into a bounded pool and sent to ffmpeg by a worker thread.
    pub fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
        ensure!(
            frame.len() == self.frame_bytes,
            "expected {} raw frame bytes, got {}",
            self.frame_bytes,
            frame.len()
        );
        let frames = self.frames.as_ref().context("ffmpeg input is closed")?;
        if let Ok(mut buf) = self.recycled.recv() {
            buf.clear();
            buf.extend_from_slice(frame);
            if frames.send(buf).is_ok() {
                return Ok(());
            }
        }

        self.wait()?;
        Err(anyhow!("ffmpeg closed its raw video input"))
    }

    /// Close the input, wait for ffmpeg and check it succeeded.
    pub fn finish(mut self) -> Result<()> {
        self.wait()
    }

    /// Name of the ffmpeg encoder in use (e.g. "h264_nvenc", "libx264").
    pub fn encoder_name(&self) -> &str {
        self.encoder
    }

    fn wait(&mut self) -> Result<()> {
        self.frames.take().context("ffmpeg input is closed")?;
        let writer = self.writer.take().map(JoinHandle::join);
        let status = self.child.wait().context("waiting for ffmpeg")?;
        let stderr = self
            .stderr
            .take()
            .expect("stderr reader started")
            .join()
            .map_err(|_| anyhow!("ffmpeg stderr reader panicked"))??;
        ensure!(
            status.success(),
            "ffmpeg video encoder {0} exited with {status}: {stderr}",
            self.encoder
        );
        if let Some(result) = writer {
            result
                .map_err(|_| anyhow!("ffmpeg frame writer panicked"))?
                .with_context(|| format!("writing frames to ffmpeg: {stderr}"))?;
        }
        Ok(())
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        self.frames.take();
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(stderr) = self.stderr.take() {
            let _ = stderr.join();
        }
    }
}

fn frame_bytes(opts: &VideoOptions) -> Result<usize> {
    ensure!(opts.fps > 0, "frame rate must be positive");
    ensure!(
        opts.width > 0
            && opts.height > 0
            && opts.width.is_multiple_of(2)
            && opts.height.is_multiple_of(2),
        "yuv420p output requires positive, even video dimensions"
    );
    let pixels = (opts.width as usize).checked_mul(opts.height as usize);
    let bytes = match opts.input_pix_fmt.as_str() {
        "rgba" => pixels.and_then(|n| n.checked_mul(4)),
        "yuv420p" => pixels.and_then(|n| n.checked_add(n / 2)),
        format => return Err(anyhow!("unsupported raw video pixel format: {format}")),
    };
    bytes.context("raw video frame size overflow")
}

#[derive(Clone, Copy)]
enum Encoder {
    Nvenc(Codec),
    X264,
    X265,
    SvtAv1,
    AomAv1,
}

impl Encoder {
    fn select(opts: &VideoOptions) -> Result<Self> {
        let codec = opts.codec;
        // NVENC has a minimum picture size even when the encoder is available.
        if opts.hardware && opts.width >= 160 && opts.height >= 128 {
            static H264_NVENC: OnceLock<bool> = OnceLock::new();
            static HEVC_NVENC: OnceLock<bool> = OnceLock::new();
            static AV1_NVENC: OnceLock<bool> = OnceLock::new();
            let cache = match codec {
                Codec::H264 => &H264_NVENC,
                Codec::Hevc => &HEVC_NVENC,
                Codec::Av1 => &AV1_NVENC,
            };
            let nvenc = Self::Nvenc(codec);
            if *cache.get_or_init(|| nvenc.probe()) {
                return Ok(nvenc);
            }
        }

        match codec {
            Codec::H264 => Ok(Self::X264),
            Codec::Hevc => Ok(Self::X265),
            Codec::Av1 => {
                static ENCODER: OnceLock<Encoder> = OnceLock::new();
                if let Some(&encoder) = ENCODER.get() {
                    return Ok(encoder);
                }
                let output = ffmpeg::command()
                    .arg("-encoders")
                    .output()
                    .context("listing ffmpeg encoders")?;
                ensure!(
                    output.status.success(),
                    "listing ffmpeg encoders: {}",
                    ffmpeg::stderr_tail(&output.stderr)
                );
                let list = String::from_utf8_lossy(&output.stdout);
                let has = |name| {
                    list.lines()
                        .any(|line| line.split_whitespace().nth(1) == Some(name))
                };
                let encoder = if has("libsvtav1") {
                    Self::SvtAv1
                } else if has("libaom-av1") {
                    Self::AomAv1
                } else {
                    return Err(anyhow!(
                        "ffmpeg has no supported software AV1 encoder (libsvtav1 or libaom-av1)"
                    ));
                };
                Ok(*ENCODER.get_or_init(|| encoder))
            }
        }
    }

    fn probe(self) -> bool {
        let mut cmd = ffmpeg::command();
        cmd.args([
            "-f",
            "lavfi",
            "-i",
            "color=s=256x256:r=60",
            "-frames:v",
            "1",
            "-pix_fmt",
            "yuv420p",
        ]);
        self.configure(&mut cmd, 256, 256, 60, Quality::Standard);
        match cmd.args(["-f", "null", "-"]).output() {
            Ok(out) if out.status.success() => true,
            Ok(out) => {
                tracing::debug!(encoder = self.name(), stderr = %ffmpeg::stderr_tail(&out.stderr), "NVENC unavailable");
                false
            }
            Err(error) => {
                tracing::debug!(encoder = self.name(), %error, "NVENC probe failed");
                false
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Nvenc(Codec::H264) => "h264_nvenc",
            Self::Nvenc(Codec::Hevc) => "hevc_nvenc",
            Self::Nvenc(Codec::Av1) => "av1_nvenc",
            Self::X264 => "libx264",
            Self::X265 => "libx265",
            Self::SvtAv1 => "libsvtav1",
            Self::AomAv1 => "libaom-av1",
        }
    }

    fn configure(self, cmd: &mut Command, width: u32, height: u32, fps: u32, quality: Quality) {
        let level = match quality {
            Quality::Low => 0,
            Quality::Standard => 1,
            Quality::High => 2,
        };
        cmd.args(["-c:v", self.name()]);
        match self {
            Self::Nvenc(_) => {
                // Scale the VBR ceiling by pixel count and sublinearly with fps.
                // CQ lets simpler scenes use less than the ceiling.
                let pixels = f64::from(width) * f64::from(height);
                let scale = pixels / (1920.0 * 1080.0) * (f64::from(fps) / 60.0).sqrt();
                let maxrate = ([12_000.0, 20_000.0, 32_000.0][level] * scale).max(500.0) as u64;
                cmd.args([
                    "-preset",
                    ["p1", "p2", "p4"][level],
                    "-rc",
                    "vbr",
                    "-cq",
                    ["29", "23", "18"][level],
                    "-b:v",
                    "0",
                    "-maxrate",
                ])
                .arg(format!("{maxrate}k"));
            }
            Self::X264 => {
                cmd.args([
                    "-preset",
                    ["superfast", "veryfast", "veryfast"][level],
                    "-crf",
                    ["27", "21", "17"][level],
                ]);
            }
            Self::X265 => {
                cmd.args([
                    "-preset",
                    ["ultrafast", "superfast", "veryfast"][level],
                    "-crf",
                    ["30", "24", "19"][level],
                ]);
            }
            Self::SvtAv1 => {
                cmd.args([
                    "-preset",
                    ["12", "11", "9"][level],
                    "-crf",
                    ["42", "32", "25"][level],
                ]);
            }
            Self::AomAv1 => {
                cmd.args([
                    "-cpu-used",
                    ["8", "7", "6"][level],
                    "-row-mt",
                    "1",
                    "-b:v",
                    "0",
                    "-crf",
                    ["42", "32", "25"][level],
                ]);
            }
        }
    }
}

fn video_command(opts: &VideoOptions, audio: Option<&Path>, encoder: Encoder) -> Result<Command> {
    let mut cmd = ffmpeg::command();
    cmd.args([
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        &opts.input_pix_fmt,
        "-s",
    ])
    .arg(format!("{}x{}", opts.width, opts.height))
    .arg("-r")
    .arg(opts.fps.to_string())
    .args(["-i", "pipe:0"]);
    if let Some(path) = audio {
        cmd.arg("-i").arg(std::path::absolute(path)?);
    }
    cmd.args(["-map", "0:v:0"]);
    if audio.is_some() {
        // Infinite silence padding makes video EOF the duration authority.
        cmd.args([
            "-map",
            "1:a:0",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-af",
            "apad",
            "-shortest",
        ]);
    }
    // Tag the frames as well as the stream. Some encoders take their
    // color metadata from the first filtered frame.
    const BT709: &str =
        "setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709";
    let filter = if opts.input_pix_fmt == "rgba" {
        cmd.args(["-filter_threads", "4"]);
        format!("scale=out_color_matrix=bt709:out_range=tv,{BT709}")
    } else {
        BT709.to_owned()
    };
    cmd.args(["-vf", &filter]);
    encoder.configure(&mut cmd, opts.width, opts.height, opts.fps, opts.quality);
    if opts.codec == Codec::Hevc {
        cmd.args(["-tag:v", "hvc1"]);
    }
    cmd.args([
        "-pix_fmt",
        "yuv420p",
        "-color_range",
        "tv",
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-movflags",
        "+faststart",
        "-f",
        "mp4",
    ])
    .arg(std::path::absolute(&opts.output)?);
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(codec: Codec, fmt: &str) -> VideoOptions {
        VideoOptions {
            width: 1920,
            height: 1080,
            fps: 120,
            input_pix_fmt: fmt.into(),
            codec,
            quality: Quality::Standard,
            hardware: false,
            output: "video.mp4".into(),
        }
    }

    #[test]
    fn raw_video_and_mux_arguments() {
        let options = opts(Codec::Hevc, "rgba");
        let cmd = video_command(&options, Some(Path::new("mix.wav")), Encoder::X265).unwrap();
        let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
        for group in [
            &[
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                "1920x1080",
                "-r",
                "120",
            ][..],
            &["-c:v", "libx265", "-preset", "superfast", "-crf", "24"],
            &["-tag:v", "hvc1"],
            &["-c:a", "aac", "-b:a", "192k", "-af", "apad", "-shortest"],
            &[
                "-pix_fmt",
                "yuv420p",
                "-color_range",
                "tv",
                "-colorspace",
                "bt709",
            ],
            &["-movflags", "+faststart", "-f", "mp4"],
        ] {
            assert!(
                args.windows(group.len()).any(|window| window == group),
                "{args:?}"
            );
        }
        assert!(args.windows(2).any(|pair| pair[0] == "-vf"
            && pair[1].starts_with("scale=out_color_matrix=bt709:out_range=tv,setparams=")));
        assert_eq!(frame_bytes(&options).unwrap(), 1920 * 1080 * 4);
        assert_eq!(
            frame_bytes(&opts(Codec::Av1, "yuv420p")).unwrap(),
            1920 * 1080 * 3 / 2
        );
    }

    #[test]
    fn encoder_presets_and_video_only_mapping() {
        for (encoder, name, preset_flag, preset, quality_flag, quality) in [
            (
                Encoder::Nvenc(Codec::Av1),
                "av1_nvenc",
                "-preset",
                "p2",
                "-cq",
                "23",
            ),
            (
                Encoder::X264,
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "21",
            ),
            (Encoder::SvtAv1, "libsvtav1", "-preset", "11", "-crf", "32"),
            (
                Encoder::AomAv1,
                "libaom-av1",
                "-cpu-used",
                "7",
                "-crf",
                "32",
            ),
        ] {
            let cmd = video_command(&opts(Codec::Av1, "yuv420p"), None, encoder).unwrap();
            let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
            for pair in [
                ["-c:v", name],
                [preset_flag, preset],
                [quality_flag, quality],
                ["-map", "0:v:0"],
            ] {
                assert!(args.windows(2).any(|window| window == pair), "{args:?}");
            }
            assert!(!args.iter().any(|arg| matches!(*arg, "-c:a" | "-shortest")));
        }
    }
}
