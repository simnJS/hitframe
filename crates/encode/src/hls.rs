use std::{
    fmt::Write as _,
    fs,
    io::{ErrorKind, Write as _},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use tempfile::{NamedTempFile, TempDir};

use crate::video::video_micros;

const PLAYLIST: &str = "stream.m3u8";
const POLL: Duration = Duration::from_millis(20);
const AUDIO_RATE: u32 = 48_000;
const AAC_FRAME_SAMPLES: u128 = 1024;

pub(crate) struct LiveStream {
    pub(crate) files: Arc<LiveFiles>,
    stop: Option<Sender<()>>,
    publisher: Option<JoinHandle<Result<Publisher>>>,
}

pub(crate) struct LiveFiles {
    dir: TempDir,
    root: PathBuf,
    id: String,
    chunks: usize,
}

impl LiveStream {
    pub(crate) fn start(root: &Path, chunks: usize) -> Result<Self> {
        let root = std::path::absolute(root)?;
        fs::create_dir_all(&root).context("creating HLS stream directory")?;
        let dir = tempfile::Builder::new()
            .prefix(".osu-hls-")
            .tempdir_in(&root)
            .context("creating HLS working directory")?;
        let id = dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        // A retry gets new media names, and announces itself only after its
        // first completed segment replaces the previous public playlist.
        match fs::remove_file(root.join(PLAYLIST)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("clearing previous HLS playlist"),
        }
        let files = Arc::new(LiveFiles {
            dir,
            root,
            id,
            chunks,
        });
        let (stop, receiver) = mpsc::channel();
        let publisher = {
            let files = Arc::clone(&files);
            thread::Builder::new()
                .name("hls-playlist".into())
                .spawn(move || Publisher::run(files, receiver))
                .context("starting HLS playlist publisher")?
        };
        Ok(Self {
            files,
            stop: Some(stop),
            publisher: Some(publisher),
        })
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        self.stop.take();
        self.publisher
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("HLS playlist publisher panicked"))??
            .update(true)
    }
}

impl Drop for LiveStream {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(publisher) = self.publisher.take() {
            let _ = publisher.join();
        }
    }
}

impl LiveFiles {
    pub(crate) fn work_dir(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn video_name(index: usize) -> String {
        format!("chunk-{index}.mp4")
    }

    fn chapter_name(&self, index: usize) -> String {
        format!("{}-{index}.m3u8", self.id)
    }

    fn media_name(&self, index: usize) -> String {
        format!("{}-{index}", self.id.trim_start_matches(".osu-hls-"))
    }

    fn init_name(&self, index: usize) -> String {
        format!("init-{}.mp4", self.media_name(index))
    }

    pub(crate) fn append_mux(
        &self,
        cmd: &mut Command,
        index: usize,
        fps: u32,
        start_frame: u64,
        audio: bool,
    ) {
        // Use generated relative paths so arbitrary user paths are never
        // interpreted as separators or options by ffmpeg's tee parser.
        let playlist = self.chapter_name(index);
        let init = self.init_name(index);
        let segment = format!("seg-{}-%05d.m4s", self.media_name(index));
        let video = Self::video_name(index);
        // AAC primes with one packet. Apply the same offset to every
        // chapter to keep the first chapter's timestamps continuous with
        // the others despite the fMP4 muxer's negative timestamp correction.
        let priming = if audio {
            (AAC_FRAME_SAMPLES * 1_000_000).div_ceil(u128::from(AUDIO_RATE))
        } else {
            0
        };
        let start = video_micros(start_frame, fps) + priming;
        // Keep the chapter offset in the fMP4 fragment timestamps. The
        // ordinary MP4 tee output retains zero-based chunk timestamps.
        let tee = format!(
            "[f=hls:hls_time=1:hls_playlist_type=event:hls_segment_type=fmp4:\
             hls_flags=temp_file+independent_segments:hls_fmp4_init_filename={init}:\
             hls_segment_filename={segment}:output_ts_offset={start}us:\
             hls_segment_options=movflags=+frag_discont]{playlist}|\
             [f=mp4:select=v:video_track_timescale={fps}]{}/{video}",
            self.id
        );
        cmd.current_dir(&self.root).args(["-f", "tee", &tee]);
    }
}

impl Drop for LiveFiles {
    fn drop(&mut self) {
        for index in 0..self.chunks {
            let chapter = self.chapter_name(index);
            let _ = fs::remove_file(self.root.join(&chapter));
            let _ = fs::remove_file(self.root.join(format!("{chapter}.tmp")));
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LiveChapter<'a> {
    pub(crate) files: &'a LiveFiles,
    pub(crate) index: usize,
    pub(crate) audio: Option<&'a Path>,
    pub(crate) start_frame: u64,
    pub(crate) frames: Option<u64>,
}

impl LiveChapter<'_> {
    pub(crate) fn map_input(&self, cmd: &mut Command, fps: u32) {
        if let Some(audio) = self.audio {
            cmd.arg("-i").arg(audio);
        }
        cmd.args(["-map", "0:v:0"]);
        if self.audio.is_some() {
            // Pad before seeking on the decoded audio timeline. Even a
            // chunk that starts after the source track ends gets silence.
            let start = video_micros(self.start_frame, fps);
            let filter = format!("apad,atrim=start={start}us,asetpts=PTS-STARTPTS");
            cmd.args([
                "-map",
                "1:a:0",
                "-c:a",
                "aac",
                "-ar",
                &AUDIO_RATE.to_string(),
                "-b:a",
                "192k",
                "-af",
                &filter,
                "-shortest",
            ]);
        }
        if let Some(frames) = self.frames {
            cmd.arg("-t")
                .arg(format!("{}us", video_micros(frames, fps)));
        }
    }
}

struct Publisher {
    files: Arc<LiveFiles>,
    chapter: usize,
    seen: usize,
    playlist: String,
}

impl Publisher {
    fn run(files: Arc<LiveFiles>, stop: Receiver<()>) -> Result<Self> {
        let mut publisher = Self {
            files,
            chapter: 0,
            seen: 0,
            playlist: String::from(concat!(
                "#EXTM3U\n",
                "#EXT-X-VERSION:7\n",
                "#EXT-X-TARGETDURATION:1\n",
                "#EXT-X-MEDIA-SEQUENCE:0\n",
                "#EXT-X-PLAYLIST-TYPE:EVENT\n",
                "#EXT-X-INDEPENDENT-SEGMENTS\n",
            )),
        };
        while matches!(stop.recv_timeout(POLL), Err(RecvTimeoutError::Timeout)) {
            publisher.update(false)?;
        }
        Ok(publisher)
    }

    fn update(&mut self, final_update: bool) -> Result<()> {
        let previous = self.playlist.len();
        // Only inspect the earliest unfinished chapter. Once it ends, the
        // next chapter may already contain several completed segments.
        while self.chapter < self.files.chunks {
            let chapter = self.files.chapter_name(self.chapter);
            let source = match fs::read_to_string(self.files.root.join(&chapter)) {
                Ok(source) => source,
                Err(error) if error.kind() == ErrorKind::NotFound => break,
                Err(error) => return Err(error).with_context(|| format!("reading {chapter}")),
            };
            let mut lines = source.lines();
            let mut count = 0;
            while let Some(line) = lines.next() {
                if !line.starts_with("#EXTINF:") {
                    continue;
                }
                let segment = lines.next().context("missing HLS segment URI")?;
                if count >= self.seen {
                    if count == 0 {
                        if self.chapter != 0 {
                            self.playlist.push_str("#EXT-X-DISCONTINUITY\n");
                        }
                        writeln!(
                            self.playlist,
                            "#EXT-X-MAP:URI=\"{}\"",
                            self.files.init_name(self.chapter)
                        )?;
                    }
                    writeln!(self.playlist, "{line}\n{segment}")?;
                }
                count += 1;
            }
            ensure!(
                count >= self.seen,
                "HLS chapter lost already published segments"
            );
            self.seen = count;
            if !source.lines().any(|line| line == "#EXT-X-ENDLIST") {
                break;
            }
            ensure!(count > 0, "completed HLS chapter has no segments");
            self.chapter += 1;
            self.seen = 0;
        }
        if final_update {
            ensure!(
                self.chapter == self.files.chunks,
                "HLS stream is missing a completed chapter"
            );
            self.playlist.push_str("#EXT-X-ENDLIST\n");
        }
        if previous != self.playlist.len() {
            let mut staged = NamedTempFile::new_in(&self.files.root)?;
            staged.write_all(self.playlist.as_bytes())?;
            staged
                .persist(self.files.root.join(PLAYLIST))
                .context("publishing HLS playlist")?;
        }
        Ok(())
    }
}
