use std::{
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context, Result, ensure};
use tempfile::TempDir;

use crate::{
    Codec, VideoEncoder, VideoOptions, ffmpeg,
    hls::{LiveChapter, LiveFiles, LiveStream},
    video::{Encoder, frame_bytes, map_video_audio, publish_mp4, video_micros},
};

/// Encode consecutive H.264 frame ranges concurrently, then stream-copy them
/// into a faststart MP4. Each sink takes one range, in presentation order.
pub struct ChunkedEncoder {
    work: Arc<Work>,
    chunk_frames: Vec<u64>,
    fps: u32,
    output: PathBuf,
    audio: Option<PathBuf>,
    live: Option<LiveStream>,
}

/// The frame writer for one chunk. Move each sink to its own render worker.
pub struct ChunkSink {
    // Drop the encoder before cleaning up its files.
    encoder: VideoEncoder,
    work: Arc<Work>,
    index: usize,
    remaining: u64,
}

struct Work {
    dir: TempDir,
    live_files: Option<Arc<LiveFiles>>,
    finished: AtomicUsize,
}

impl ChunkedEncoder {
    /// Start one ffmpeg process per chunk. `chunk_frames` specifies the
    /// exact number of frames in each consecutive range. Renderers must be able
    /// to produce those ranges independently to benefit from parallel encoding.
    ///
    /// All sinks use the same encoder (NVENC if selected, otherwise libx264).
    /// Choose the number of chunks for the machine's encoder capacity, and
    /// drive every returned sink to completion before calling [Self::finish].
    /// When progressive playback is enabled, schedule the first sink first so
    /// playback can start while later ranges render.
    pub fn start(
        opts: &VideoOptions,
        audio: Option<&Path>,
        chunk_frames: &[u64],
    ) -> Result<(Self, Vec<ChunkSink>)> {
        ensure!(opts.codec == Codec::H264, "chunked encoding requires H.264");
        let bytes = frame_bytes(opts)?;
        // The concat demuxer offsets packets in microseconds.
        ensure!(
            opts.fps <= 1_000_000,
            "frame rate exceeds concat time resolution"
        );
        ensure!(
            !chunk_frames.is_empty() && !chunk_frames.contains(&0),
            "chunked encoding requires at least one frame in every chunk"
        );
        let total = chunk_frames
            .iter()
            .try_fold(0_u64, |sum, &n| sum.checked_add(n));
        ensure!(
            total.is_some_and(|n| video_micros(n, opts.fps) <= i64::MAX as u128),
            "chunked video duration overflow"
        );

        let output = std::path::absolute(&opts.output)?;
        let audio = audio.map(std::path::absolute).transpose()?;
        let parent = output.parent().context("output path has no parent")?;
        let live = opts
            .stream_dir
            .as_deref()
            .map(|root| LiveStream::start(root, chunk_frames.len()))
            .transpose()?;
        let work = Arc::new(Work {
            dir: tempfile::Builder::new()
                .prefix(".osu-encode-")
                .tempdir_in(parent)
                .context("creating temporary directory for video chunks")?,
            live_files: live.as_ref().map(|live| Arc::clone(&live.files)),
            finished: AtomicUsize::new(0),
        });
        let encoder = Encoder::select(opts)?;
        let mut chunk_opts = opts.clone();
        let mut sinks = Vec::with_capacity(chunk_frames.len());
        let mut start_frame = 0;
        for (index, &remaining) in chunk_frames.iter().enumerate() {
            chunk_opts.output = work.chunks_dir().join(LiveFiles::video_name(index));
            let live_chapter = work.live_files.as_deref().map(|files| LiveChapter {
                files,
                index,
                audio: audio.as_deref(),
                start_frame,
                frames: Some(remaining),
            });
            let encoder = VideoEncoder::start_chunk(&chunk_opts, bytes, encoder, live_chapter)
                .with_context(|| format!("starting video chunk {index}"))?;
            sinks.push(ChunkSink {
                encoder,
                work: Arc::clone(&work),
                index,
                remaining,
            });
            start_frame += remaining;
        }
        let job = Self {
            work,
            chunk_frames: chunk_frames.to_vec(),
            fps: opts.fps,
            output,
            audio,
            live,
        };
        Ok((job, sinks))
    }

    /// Join finished chunks without re-encoding, mux optional audio starting at
    /// video time zero, and publish the finished MP4.
    pub fn finish(self) -> Result<()> {
        ensure!(
            self.work.finished.load(Ordering::Acquire) == self.chunk_frames.len(),
            "cannot join video before all chunks finish successfully"
        );
        let dir = self.work.dir.path();
        let manifest = self.work.chunks_dir().join("video.ffconcat");
        let staged = dir.join("joined.mp4");
        fs::write(&manifest, self.manifest()).context("writing video chunk manifest")?;

        let mut command = ffmpeg::command();
        command.args(["-f", "concat", "-i"]).arg(manifest);
        map_video_audio(
            &mut command,
            self.audio.as_deref(),
            video_micros(self.chunk_frames.iter().sum(), self.fps),
        )?;
        command
            .arg("-video_track_timescale")
            .arg(self.fps.to_string())
            .arg("-movie_timescale")
            .arg((self.fps * 1000).to_string());
        publish_mp4(command, &staged, &self.output)?;
        if let Some(live) = self.live {
            live.finish()?;
        }
        Ok(())
    }

    fn manifest(&self) -> String {
        let mut manifest = String::from("ffconcat version 1.0\n");
        let mut frames = 0;
        let mut previous = 0;
        for (index, &len) in self.chunk_frames.iter().enumerate() {
            frames += len;
            let boundary = video_micros(frames, self.fps);
            // Round cumulative boundaries so rounding cannot accumulate across chunks.
            let duration = boundary - previous;
            previous = boundary;
            writeln!(
                manifest,
                "file {}\nduration {}.{:06}",
                LiveFiles::video_name(index),
                duration / 1_000_000,
                duration % 1_000_000
            )
            .expect("writing to a String");
        }
        manifest
    }
}

impl ChunkSink {
    /// Name of the selected ffmpeg encoder.
    pub fn encoder_name(&self) -> &str {
        self.encoder.encoder_name()
    }

    /// Submit the next frame in this chunk's range.
    pub fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
        ensure!(self.remaining > 0, "video chunk {} is full", self.index);
        self.encoder
            .write_frame(frame)
            .with_context(|| format!("writing video chunk {}", self.index))?;
        self.remaining -= 1;
        Ok(())
    }

    /// Close this chunk and verify ffmpeg successfully encoded its entire range.
    pub fn finish(self) -> Result<()> {
        ensure!(
            self.remaining == 0,
            "video chunk {} is missing {} frames",
            self.index,
            self.remaining
        );
        self.encoder
            .finish()
            .with_context(|| format!("finishing video chunk {}", self.index))?;
        self.work.finished.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

impl Work {
    fn chunks_dir(&self) -> &Path {
        self.live_files
            .as_ref()
            .map_or_else(|| self.dir.path(), |files| files.work_dir())
    }
}
