use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use osu_pipeline::{BeatmapInfo, Grade, RenderOptions, Stage, Stats, osr::Replay};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ErrorBody {
    pub error: String,
    pub message: String,
}

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub ErrorBody);

impl ApiError {
    pub fn new(status: StatusCode, error: &str, message: impl Into<String>) -> Self {
        Self(
            status,
            ErrorBody {
                error: error.into(),
                message: message.into(),
            },
        )
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    pub fn too_large() -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "A field exceeds its upload size limit.",
        )
    }

    pub fn not_standard() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_osu_standard",
            "Only osu!standard replays are supported.",
        )
    }

    pub fn missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "Render not found.")
    }

    pub fn skin_missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "Skin not found.")
    }

    pub fn beatmap_missing() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "beatmap_not_found",
            "The replay's beatmap was not found. Upload its .osz archive.",
        )
    }

    pub fn internal(error: impl std::fmt::Display) -> Self {
        tracing::error!(%error);
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "An internal server error occurred.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Downloading,
    Rendering,
    Done,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Rendering => "rendering",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RenderStatus {
    pub id: String,
    pub status: Status,
    pub stage: Option<Stage>,
    pub progress: f32,
    pub queue_position: Option<usize>,
    pub render_fps: Option<f32>,
    pub eta_s: Option<f64>,
    pub error: Option<ErrorBody>,
    pub created_at: u64,
    pub finished_at: Option<u64>,
    pub elapsed_s: Option<f64>,
    pub replay: ReplayInfo,
    pub beatmap: Option<Beatmap>,
    pub result: Option<RenderResult>,
    /// Live HLS playlist while rendering, once it lists a segment.
    #[serde(default)]
    pub stream_url: Option<String>,
    /// Length of the video, known once rendering starts.
    #[serde(default)]
    pub video_duration_s: Option<f64>,
    pub video_url: Option<String>,
    pub thumbnail_url: Option<String>,
    pub replay_url: String,
    pub beatmap_url: Option<String>,
    pub share_url: String,
    pub skin: SkinRef,
    /// What the instant in-browser player needs to replay the render as the
    /// MP4 shows it. Absent on renders created before it existed.
    #[serde(default)]
    pub player: Option<PlayerInputs>,
}

/// Inputs of a render for the instant in-browser player (see `README.md`).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PlayerInputs {
    /// The `.osr`.
    pub replay_url: String,
    /// Stripped beatmap bundle (`.osz` holding the difficulty, its audio,
    /// background and custom samples); 404 until the beatmap is downloaded.
    pub beatmap_bundle_url: String,
    /// MD5 of the played `.osu` (the bundle's difficulty).
    pub beatmap_md5: String,
    /// Known before download for mirror maps; `None` for unsubmitted uploads.
    pub beatmapset_id: Option<i32>,
    pub skin_id: String,
    /// The skin archive (`.osk`); `None` for the built-in skin, which the
    /// player has compiled in.
    pub skin_url: Option<String>,
    /// The render options exactly as the renderer received them.
    pub options: RenderOptions,
}

impl PlayerInputs {
    pub fn new(render: &RenderStatus, options: RenderOptions, beatmapset_id: Option<i32>) -> Self {
        let skin_id = render.skin.id.clone();
        Self {
            replay_url: render.replay_url.clone(),
            beatmap_bundle_url: format!("/media/{}.osz", render.id),
            beatmap_md5: render.replay.beatmap_md5.clone(),
            beatmapset_id: beatmapset_id.filter(|&id| id > 0),
            skin_url: (skin_id != "default").then(|| format!("/api/skins/{skin_id}.osk")),
            skin_id,
            options,
        }
    }
}

impl RenderStatus {
    pub fn new(id: String, replay: &Replay, skin: SkinRef, beatmap: Option<Beatmap>) -> Self {
        Self {
            stage: None,
            progress: 0.0,
            queue_position: None,
            render_fps: None,
            eta_s: None,
            error: None,
            created_at: now(),
            finished_at: None,
            elapsed_s: None,
            replay: ReplayInfo::from(replay),
            status: Status::Queued,
            beatmap_url: beatmap.as_ref().and_then(Beatmap::url),
            beatmap,
            result: None,
            stream_url: None,
            video_duration_s: None,
            video_url: None,
            thumbnail_url: None,
            replay_url: format!("/media/{id}.osr"),
            share_url: format!("/v/{id}"),
            id,
            skin,
            player: None,
        }
    }

    pub fn reset(&mut self, position: usize) {
        self.status = Status::Queued;
        self.stage = None;
        self.progress = 0.0;
        self.queue_position = Some(position);
        self.render_fps = None;
        self.eta_s = None;
        self.stream_url = None;
        self.video_duration_s = None;
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReplayInfo {
    pub player_name: String,
    pub mods: Vec<String>,
    pub n300: u16,
    pub n100: u16,
    pub n50: u16,
    pub nmiss: u16,
    pub max_combo: u16,
    pub score: i32,
    pub accuracy: f64,
    pub played_at: i64,
    pub beatmap_md5: String,
}

impl From<&Replay> for ReplayInfo {
    fn from(replay: &Replay) -> Self {
        let mods = match &replay.lazer {
            Some(info) => info.mods.iter().map(|m| m.acronym.clone()).collect(),
            None => replay
                .mods
                .acronyms()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        Self {
            player_name: replay.player_name.clone(),
            mods,
            n300: replay.n300,
            n100: replay.n100,
            n50: replay.n50,
            nmiss: replay.nmiss,
            max_combo: replay.max_combo,
            score: replay.score,
            accuracy: replay.accuracy(),
            played_at: replay.unix_timestamp(),
            beatmap_md5: replay.beatmap_md5.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Beatmap {
    pub title: String,
    pub artist: String,
    pub version: String,
    pub creator: String,
    pub beatmap_id: i32,
    pub beatmapset_id: i32,
    pub stars: Option<f64>,
}

impl Beatmap {
    pub fn url(&self) -> Option<String> {
        (self.beatmapset_id > 0 && self.beatmap_id > 0).then(|| {
            format!(
                "https://osu.ppy.sh/beatmapsets/{}#osu/{}",
                self.beatmapset_id, self.beatmap_id
            )
        })
    }
}

impl From<BeatmapInfo> for Beatmap {
    fn from(map: BeatmapInfo) -> Self {
        Self {
            title: map.title,
            artist: map.artist,
            version: map.version,
            creator: map.creator,
            beatmap_id: map.beatmap_id,
            beatmapset_id: map.beatmapset_id,
            stars: Some(map.stars),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RenderResult {
    pub pp: Option<f64>,
    pub grade: Option<Grade>,
    pub stats: Stats,
    pub video_duration_s: f64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub size_bytes: u64,
    pub encoder: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SkinRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Skin {
    #[serde(flatten)]
    pub reference: SkinRef,
    pub author: String,
    pub source: SkinSource,
    pub preview_url: Option<String>,
    pub popularity: Option<u64>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinSource {
    Builtin,
    Catalog,
    Upload,
}

impl Default for Skin {
    fn default() -> Self {
        Self {
            reference: SkinRef {
                id: "default".into(),
                name: "Default".into(),
            },
            author: "osu-replay".into(),
            source: SkinSource::Builtin,
            preview_url: None,
            popularity: None,
            tags: Vec::new(),
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn random_id() -> String {
    use rand::distr::{Alphanumeric, SampleString};
    Alphanumeric.sample_string(&mut rand::rng(), 8)
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 8 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}
