//! Progressive playback: the live HLS stream a render publishes in
//! `renders/{id}/stream/` while it runs (see `RenderJob::stream_dir`).

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use crate::{App, model::Status};

/// Folder of a render's stream, under its render directory.
pub const DIR: &str = "stream";
/// The playlist the pipeline writes in that folder.
pub const PLAYLIST: &str = "stream.m3u8";

pub fn dir(app: &App, id: &str) -> PathBuf {
    app.paths.renders.join(id).join(DIR)
}

pub fn url(id: &str) -> String {
    format!("/media/{id}/stream/{PLAYLIST}")
}

/// Whether an HLS media playlist lists at least one segment.
pub fn has_segment(playlist: &str) -> bool {
    playlist
        .lines()
        .map(str::trim)
        .any(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Content type of a file a client may request from a stream folder, or
/// `None` for names that are not stream files (temp files, paths, …).
pub fn content_type(name: &str) -> Option<&'static str> {
    if name.is_empty()
        || name.len() > 64
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(match name.rsplit_once('.')?.1 {
        "m3u8" => "application/vnd.apple.mpegurl",
        "m4s" => "video/iso.segment",
        "mp4" => "video/mp4",
        "ts" => "video/mp2t",
        _ => return None,
    })
}

/// Waits for the stream of render `id` to list its first segment, then
/// publishes `stream_url` (an SSE event follows). Runs until then; the render
/// job aborts it when it ends.
pub async fn announce(app: Arc<App>, id: String) {
    let playlist = dir(&app, &id).join(PLAYLIST);
    loop {
        if let Ok(text) = tokio::fs::read_to_string(&playlist).await
            && has_segment(&text)
        {
            let url = url(&id);
            if let Err(error) = app.store.modify(&id, |render| {
                if render.status == Status::Rendering {
                    render.stream_url = Some(url);
                }
            }) {
                tracing::error!(%error, %id, "could not publish stream url");
            }
            return;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Deletes the streams of finished renders `keep` after their last change:
/// the MP4 is the reference by then.
pub async fn janitor(app: Arc<App>, keep: Duration) {
    let period = (keep / 4).clamp(Duration::from_secs(1), Duration::from_secs(300));
    loop {
        let worker = app.clone();
        match tokio::task::spawn_blocking(move || sweep(&worker, keep)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "could not sweep expired streams"),
            Err(error) => tracing::warn!(%error, "stream sweep panicked"),
        }
        tokio::time::sleep(period).await;
    }
}

pub fn sweep(app: &App, keep: Duration) -> std::io::Result<()> {
    let now = SystemTime::now();
    for entry in std::fs::read_dir(&app.paths.renders)? {
        let entry = entry?;
        let stream = entry.path().join(DIR);
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        // Queued or running renders own their folder (a restarted one cleans it).
        if app.store.is_active(&id) {
            continue;
        }
        let Some(changed) = last_change(&stream) else {
            continue;
        };
        if now.duration_since(changed).unwrap_or_default() >= keep {
            match std::fs::remove_dir_all(&stream) {
                Ok(()) => tracing::debug!(%id, "removed expired stream"),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => tracing::warn!(%error, %id, "could not remove expired stream"),
            }
        }
    }
    Ok(())
}

fn last_change(stream: &Path) -> Option<SystemTime> {
    let dir = std::fs::metadata(stream).ok()?.modified().ok()?;
    let playlist = std::fs::metadata(stream.join(PLAYLIST))
        .and_then(|meta| meta.modified())
        .unwrap_or(dir);
    Some(dir.max(playlist))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_segments() {
        assert!(!has_segment(
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"init.mp4\"\n"
        ));
        assert!(has_segment(
            "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:1.0,\nseg00000.m4s\n"
        ));
    }

    #[test]
    fn stream_file_names() {
        assert_eq!(
            content_type("stream.m3u8"),
            Some("application/vnd.apple.mpegurl")
        );
        assert_eq!(content_type("seg00001.m4s"), Some("video/iso.segment"));
        assert_eq!(content_type("init.mp4"), Some("video/mp4"));
        for bad in [
            "",
            ".m3u8",
            "seg.m4s.tmp",
            "stream.m3u8.tmp",
            "../video.mp4",
            "a/b.m4s",
            "a\\b.m4s",
            "replay.osr",
            "noext",
        ] {
            assert_eq!(content_type(bad), None, "{bad}");
        }
    }
}
