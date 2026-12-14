//! ffmpeg child processes: the current raw-frame pipe (same arguments as
//! `crates/encode` for yuv420p + NVENC + Quality::Standard), and the muxer of
//! the zero-copy path (elementary stream in, `-c copy` to MP4).

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    thread::JoinHandle,
};

use anyhow::{Context, Result, anyhow, ensure};

use crate::nvenc::{Codec, maxrate_kbps};

fn base() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    cmd
}

fn color_args(cmd: &mut Command) {
    cmd.args([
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
    ]);
}

struct Proc {
    child: Child,
    stderr: Option<JoinHandle<String>>,
}

impl Proc {
    fn spawn(mut cmd: Command) -> Result<(Proc, ChildStdin)> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting ffmpeg")?;
        let stdin = child.stdin.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let stderr = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            s
        });
        Ok((
            Proc {
                child,
                stderr: Some(stderr),
            },
            stdin,
        ))
    }

    fn wait(mut self) -> Result<()> {
        let status = self.child.wait()?;
        let err = self
            .stderr
            .take()
            .map(|h| h.join().unwrap_or_default())
            .unwrap_or_default();
        ensure!(status.success(), "ffmpeg exited with {status}: {err}");
        Ok(())
    }
}

const FRAME_BUFFERS: usize = 3;

/// Raw yuv420p frames piped to ffmpeg, which uploads them again for NVENC.
/// Mirrors `osu_encode::VideoEncoder`: bounded pool of 3 frame copies and a
/// writer thread.
pub struct RawPipe {
    proc: Proc,
    frames: Option<SyncSender<Vec<u8>>>,
    recycled: Receiver<Vec<u8>>,
    writer: Option<JoinHandle<std::io::Result<()>>>,
}

impl RawPipe {
    pub fn start(
        codec: Codec,
        width: u32,
        height: u32,
        fps: u32,
        output: &Path,
    ) -> Result<RawPipe> {
        let mut cmd = base();
        cmd.args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s"])
            .arg(format!("{width}x{height}"))
            .arg("-r")
            .arg(fps.to_string())
            .args(["-i", "pipe:0", "-map", "0:v:0", "-vf"])
            .arg("setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709")
            .args([
                "-c:v",
                codec.ffmpeg_encoder(),
                "-preset",
                "p2",
                "-rc",
                "vbr",
                "-cq",
                "23",
                "-b:v",
                "0",
                "-maxrate",
            ])
            .arg(format!("{}k", maxrate_kbps(width, height, fps)));
        if codec == Codec::Hevc {
            cmd.args(["-tag:v", "hvc1"]);
        }
        cmd.args(["-pix_fmt", "yuv420p"]);
        color_args(&mut cmd);
        cmd.arg(output);
        let (proc, mut stdin) = Proc::spawn(cmd)?;
        let frame_bytes = (width * height * 3 / 2) as libc::c_int;
        unsafe {
            // Same pipe enlargement as crates/encode (F_SETPIPE_SZ).
            use std::os::fd::AsRawFd;
            libc::fcntl(
                stdin.as_raw_fd(),
                libc::F_SETPIPE_SZ,
                frame_bytes.min(1 << 20),
            );
        }
        let (frames, pending) = sync_channel::<Vec<u8>>(FRAME_BUFFERS);
        let (recycle, recycled) = sync_channel(FRAME_BUFFERS);
        for _ in 0..FRAME_BUFFERS {
            recycle.send(Vec::new()).expect("open");
        }
        let writer = std::thread::spawn(move || {
            for frame in pending {
                stdin.write_all(&frame)?;
                let _ = recycle.send(frame);
            }
            Ok(())
        });
        Ok(RawPipe {
            proc,
            frames: Some(frames),
            recycled,
            writer: Some(writer),
        })
    }

    pub fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
        let mut buf = self
            .recycled
            .recv()
            .map_err(|_| anyhow!("ffmpeg writer died"))?;
        buf.clear();
        buf.extend_from_slice(frame);
        self.frames
            .as_ref()
            .expect("open")
            .send(buf)
            .map_err(|_| anyhow!("ffmpeg writer died"))
    }

    pub fn finish(mut self) -> Result<()> {
        self.frames.take();
        let writer = self.writer.take().expect("started").join();
        self.proc.wait()?;
        writer.map_err(|_| anyhow!("writer panicked"))??;
        Ok(())
    }
}

/// Elementary stream (Annex B) piped to `ffmpeg -c copy` into an MP4.
pub struct Mux {
    proc: Proc,
    stdin: Option<ChildStdin>,
}

impl Mux {
    pub fn start(codec: Codec, fps: u32, output: &Path) -> Result<Mux> {
        let mut cmd = base();
        cmd.args(["-f", codec.ffmpeg_demuxer(), "-framerate"])
            .arg(fps.to_string())
            .args(["-i", "pipe:0", "-map", "0:v:0", "-c:v", "copy"]);
        if codec == Codec::Hevc {
            cmd.args(["-tag:v", "hvc1"]);
        }
        color_args(&mut cmd);
        cmd.arg(output);
        let (proc, stdin) = Proc::spawn(cmd)?;
        Ok(Mux {
            proc,
            stdin: Some(stdin),
        })
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.stdin
            .as_mut()
            .expect("open")
            .write_all(data)
            .context("writing to the ffmpeg muxer")
    }

    pub fn finish(mut self) -> Result<()> {
        drop(self.stdin.take());
        self.proc.wait()
    }
}

/// Join MP4 parts with the concat demuxer, without re-encoding.
pub fn concat(parts: &[PathBuf], output: &Path) -> Result<()> {
    let list = output.with_extension("parts.txt");
    let mut text = String::new();
    for p in parts {
        text.push_str(&format!("file '{}'\n", std::path::absolute(p)?.display()));
    }
    std::fs::write(&list, text)?;
    let mut cmd = base();
    cmd.args(["-f", "concat", "-safe", "0", "-i"])
        .arg(&list)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(output);
    let out = cmd.output().context("running ffmpeg concat")?;
    std::fs::remove_file(&list)?;
    ensure!(
        out.status.success(),
        "ffmpeg concat: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}
