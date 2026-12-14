use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use axum::{
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use rand::distr::{Alphanumeric, SampleString};
use reqwest::{Client, Url, redirect::Policy};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

use crate::{
    App,
    download::{AGENT, REPLAY_TIMEOUT, download_failed, response_bytes, save_response},
    files::REPLAY_LIMIT,
    model::{ApiError, ApiResult, now},
};

const SCOPE: &str = "public identify";
const COOKIE: &str = "osu_replay_oauth_state";
const STATE_TTL: u64 = 600;

pub struct Config {
    pub id: u64,
    pub secret: String,
    pub redirect_uri: Url,
    pub api_base: Url,
    pub admin_token: Option<String>,
}

pub struct Osu {
    config: Config,
    client: Client,
    token_path: PathBuf,
    token: Mutex<Option<UserToken>>,
    login: Mutex<Option<PendingLogin>>,
}

struct PendingLogin {
    state: String,
    started: Instant,
}

#[derive(Serialize, Deserialize)]
struct UserToken {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

#[derive(Deserialize)]
struct Account {
    username: String,
}

#[derive(Deserialize)]
struct Score {
    ruleset_id: Option<u8>,
    beatmap: Option<ScoreBeatmap>,
}

#[derive(Deserialize)]
pub struct ScoreBeatmap {
    pub checksum: Option<String>,
    pub beatmapset_id: i32,
    pub difficulty_rating: Option<f64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ScoreLink {
    pub mode: Option<&'static str>,
    pub id: u64,
}

impl ScoreLink {
    fn api_path(&self) -> String {
        match self.mode {
            Some(mode) => format!("/api/v2/scores/{mode}/{}", self.id),
            None => format!("/api/v2/scores/{}", self.id),
        }
    }
}

impl Osu {
    pub fn open(config: Config, data: &Path) -> anyhow::Result<Self> {
        let token_path = data.join("osu_token.json");
        let token = match std::fs::read(&token_path) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).context("invalid osu_token.json")?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).context("reading osu_token.json"),
        };
        let client = Client::builder()
            .user_agent(AGENT)
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(REPLAY_TIMEOUT)
            .build()?;
        Ok(Self {
            config,
            client,
            token_path,
            token: Mutex::new(token),
            login: Mutex::default(),
        })
    }

    fn url(&self, path: &str) -> Url {
        self.config
            .api_base
            .join(path)
            .expect("fixed osu! API path")
    }

    fn save_token(&self, token: &UserToken) -> anyhow::Result<()> {
        let dir = self
            .token_path
            .parent()
            .context("missing token directory")?;
        // A newly created NamedTempFile has owner-only permissions on Unix.
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        serde_json::to_writer(&mut file, token)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(&self.token_path)?;
        Ok(())
    }

    async fn exchange(
        &self,
        mut body: serde_json::Value,
        refreshing: bool,
    ) -> ApiResult<UserToken> {
        body["client_id"] = json!(self.config.id);
        body["client_secret"] = json!(self.config.secret);
        let response = self
            .client
            .post(self.url("/oauth/token"))
            .header(header::ACCEPT, "application/json")
            .json(&body)
            .send()
            .await
            .map_err(download_failed)?;
        if refreshing
            && matches!(
                response.status(),
                StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED
            )
        {
            return Err(not_linked());
        }
        let response: TokenResponse = api_json(response).await?;
        if response.access_token.is_empty() || response.refresh_token.is_empty() {
            return Err(download_failed("missing OAuth token"));
        }
        Ok(UserToken {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_at: now().saturating_add(response.expires_in),
        })
    }

    async fn access_token(&self, rejected: Option<&str>) -> ApiResult<String> {
        let mut current = self.token.lock().await;
        let token = current.as_ref().ok_or_else(not_linked)?;
        if now().saturating_add(30) < token.expires_at
            && rejected != Some(token.access_token.as_str())
        {
            return Ok(token.access_token.clone());
        }
        let new_token = self
            .exchange(
                json!({
                    "grant_type": "refresh_token", "refresh_token": token.refresh_token,
                }),
                true,
            )
            .await?;
        let saved = self.save_token(&new_token);
        let access = new_token.access_token.clone();
        // Keep the rotated pair available if the provider invalidated the old one.
        *current = Some(new_token);
        saved.map_err(ApiError::internal)?;
        Ok(access)
    }

    async fn get(&self, path: &str, accept: &'static str) -> ApiResult<reqwest::Response> {
        let token = self.access_token(None).await?;
        let request = || {
            self.client
                .get(self.url(path))
                .header(header::ACCEPT, accept)
                .header("x-api-version", "20220705")
        };
        let response = request()
            .bearer_auth(&token)
            .send()
            .await
            .map_err(download_failed)?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        drop(response);
        let token = self.access_token(Some(&token)).await?;
        request()
            .bearer_auth(token)
            .send()
            .await
            .map_err(download_failed)
    }

    pub async fn replay(
        &self,
        link: ScoreLink,
        incoming: &Path,
    ) -> ApiResult<(tempfile::TempPath, Option<ScoreBeatmap>)> {
        let path = link.api_path();
        // Metadata can be unavailable for an otherwise downloadable replay.
        let score = self.get(&path, "application/json").await?;
        let beatmap = match api_json::<Score>(score).await {
            Ok(score) => {
                if score.ruleset_id.is_some_and(|id| id != 0) {
                    return Err(ApiError::not_standard());
                }
                score.beatmap
            }
            Err(_) => None,
        };
        let response = self
            .get(&format!("{path}/download"), "application/octet-stream")
            .await?;
        let replay = save_response(response, incoming, REPLAY_LIMIT).await?;
        Ok((replay, beatmap))
    }

    fn cookie(&self, state: &str, max_age: u64) -> HeaderValue {
        let path = self.config.redirect_uri.path();
        let secure = if self.config.redirect_uri.scheme() == "https" {
            "; Secure"
        } else {
            ""
        };
        HeaderValue::from_str(&format!(
            "{COOKIE}={state}; Max-Age={max_age}; Path={path}; HttpOnly; SameSite=Lax{secure}"
        ))
        .expect("validated callback path and alphanumeric state")
    }
}

async fn api_json<T: DeserializeOwned>(response: reqwest::Response) -> ApiResult<T> {
    let bytes = response_bytes(response, 256 * 1024).await?;
    serde_json::from_slice(&bytes).map_err(download_failed)
}

pub fn not_linked() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "osu_api_not_configured",
        "Score links require a linked osu! account. Ask the server operator to open /auth/osu/login, or upload the .osr replay.",
    )
}

#[derive(Deserialize)]
pub struct LoginQuery {
    #[serde(alias = "OSU_REPLAY_ADMIN_TOKEN", alias = "admin_token")]
    token: Option<String>,
}

pub async fn login(
    State(app): State<Arc<App>>,
    Query(query): Query<LoginQuery>,
) -> ApiResult<Response> {
    let osu = app.downloads.osu.as_ref().ok_or_else(not_linked)?;
    if let Some(expected) = &osu.config.admin_token {
        let supplied = Sha256::digest(query.token.as_deref().unwrap_or_default());
        let expected = Sha256::digest(expected);
        if !bool::from(supplied.ct_eq(&expected)) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "bad_request",
                "Operator access required.",
            ));
        }
    }
    let state = Alphanumeric.sample_string(&mut rand::rng(), 32);
    let mut authorize = osu.url("/oauth/authorize");
    authorize
        .query_pairs_mut()
        .append_pair("client_id", &osu.config.id.to_string())
        .append_pair("redirect_uri", osu.config.redirect_uri.as_str())
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPE)
        .append_pair("state", &state);
    let query = authorize.query().unwrap_or_default().replace('+', "%20");
    authorize.set_query(Some(&query));
    let cookie = osu.cookie(&state, STATE_TTL);
    *osu.login.lock().await = Some(PendingLogin {
        state,
        started: Instant::now(),
    });
    let mut response = Redirect::to(authorize.as_str()).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
}

pub async fn callback(
    State(app): State<Arc<App>>,
    Query(query): Query<CallbackQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let osu = app.downloads.osu.as_ref().ok_or_else(not_linked)?;
    let invalid_state =
        || ApiError::bad("Invalid or expired osu! login. Open /auth/osu/login again.");
    let state = query.state.ok_or_else(invalid_state)?;
    let cookie_state = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';').map(str::trim))
        .filter_map(|cookie| cookie.split_once('='))
        .any(|(name, value)| name == COOKIE && value == state);
    let mut pending = osu.login.lock().await;
    if !cookie_state
        || !pending.as_ref().is_some_and(|login| {
            bool::from(login.state.as_bytes().ct_eq(state.as_bytes()))
                && login.started.elapsed() < Duration::from_secs(STATE_TTL)
        })
    {
        return Err(invalid_state());
    }
    *pending = None;
    drop(pending);
    let code = query
        .code
        .filter(|code| !code.is_empty())
        .ok_or_else(|| ApiError::bad("osu! authorization was not completed."))?;
    let token = osu
        .exchange(
            json!({
                "grant_type": "authorization_code", "code": code,
                "redirect_uri": osu.config.redirect_uri.as_str(),
            }),
            false,
        )
        .await?;
    let profile = osu
        .client
        .get(osu.url("/api/v2/me"))
        .header(header::ACCEPT, "application/json")
        .bearer_auth(&token.access_token)
        .send()
        .await
        .map_err(download_failed)?;
    let account: Account = api_json(profile).await?;
    let mut current = osu.token.lock().await;
    osu.save_token(&token).map_err(ApiError::internal)?;
    *current = Some(token);
    let mut response = format!("osu! account linked as {}", account.username).into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, osu.cookie("", 0));
    Ok(response)
}
