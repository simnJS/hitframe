use std::{io, net::IpAddr, path::Path, sync::Arc, time::Duration};

use axum::http::StatusCode;
use reqwest::{
    Client, Url,
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::Policy,
};
use serde::Deserialize;
use tempfile::TempPath;
use tokio::{io::AsyncWriteExt, sync::Mutex, time::Instant};

use crate::{
    files::{BEATMAP_LIMIT, REPLAY_LIMIT, temp_file},
    model::{ApiError, ApiResult},
};

const AGENT: &str = "osu-replay-renderer/0.1";
const REPLAY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Downloads {
    public: Client,
    osu: Client,
    credentials: Option<Credentials>,
    token: Arc<Mutex<Option<Token>>>,
}

#[derive(Clone)]
pub struct Credentials {
    pub id: u64,
    pub secret: String,
}

struct Token {
    value: String,
    expires_at: Instant,
}

#[derive(Debug, Deserialize)]
pub struct MirrorMap {
    pub beatmapset_id: i32,
    pub difficulty_rating: Option<f64>,
}

impl Downloads {
    pub fn new(credentials: Option<Credentials>) -> anyhow::Result<Self> {
        let public = Client::builder()
            .user_agent(AGENT)
            .no_proxy()
            .dns_resolver(Arc::new(PublicDns))
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 || !public_url(attempt.url()) {
                    attempt.error("unsafe or excessive redirects")
                } else {
                    attempt.follow()
                }
            }))
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(120))
            .build()?;
        let osu = Client::builder()
            .user_agent(AGENT)
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(REPLAY_TIMEOUT)
            .build()?;
        Ok(Self {
            public,
            osu,
            credentials,
            token: Arc::default(),
        })
    }

    pub async fn replay(&self, input: &str, dir: &Path) -> ApiResult<TempPath> {
        let url = Url::parse(input.trim()).map_err(|_| unsupported())?;
        if !public_url(&url) {
            return Err(unsupported());
        }
        let request = if let Some(id) = score_id(&url) {
            let token = self.access_token().await?;
            self.public
                .get(format!("https://osu.ppy.sh/api/v2/scores/{id}/download"))
                .timeout(REPLAY_TIMEOUT)
                .bearer_auth(token)
        } else if percent_encoding::percent_decode_str(url.path())
            .decode_utf8_lossy()
            .to_ascii_lowercase()
            .ends_with(".osr")
        {
            self.public.get(url).timeout(REPLAY_TIMEOUT)
        } else {
            return Err(unsupported());
        };
        let response = request
            .send()
            .await
            .map_err(|error| download_failed(error.without_url()))?;
        save_response(response, dir, REPLAY_LIMIT).await
    }

    async fn access_token(&self) -> ApiResult<String> {
        let credentials = self.credentials.as_ref().ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "osu_api_not_configured",
                "Score links require osu! API credentials. Upload the .osr replay instead.",
            )
        })?;
        let mut cached = self.token.lock().await;
        let now = Instant::now();
        if let Some(token) = cached.as_ref().filter(|token| now < token.expires_at) {
            return Ok(token.value.clone());
        }

        #[derive(Deserialize)]
        struct OAuthResponse {
            access_token: String,
            expires_in: u64,
        }

        let response = self
            .osu
            .post("https://osu.ppy.sh/oauth/token")
            .json(&serde_json::json!({
                "client_id": credentials.id, "client_secret": credentials.secret,
                "grant_type": "client_credentials", "scope": "public",
            }))
            .send()
            .await
            .map_err(download_failed)?;
        let bytes = response_bytes(response, 64 * 1024).await?;
        let response: OAuthResponse = serde_json::from_slice(&bytes).map_err(download_failed)?;
        let expires_at =
            now + Duration::from_secs(response.expires_in.min(86_400).saturating_sub(30));
        *cached = Some(Token {
            value: response.access_token.clone(),
            expires_at,
        });
        Ok(response.access_token)
    }

    pub async fn lookup(&self, md5: &str) -> ApiResult<MirrorMap> {
        debug_assert!(md5.len() == 32 && md5.bytes().all(|c| c.is_ascii_hexdigit()));
        for base in [
            "https://osu.direct/api/v2/md5/",
            "https://catboy.best/api/v2/md5/",
        ] {
            let url = format!("{base}{md5}");
            let result = async {
                let response = self
                    .public
                    .get(&url)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await
                    .map_err(download_failed)?;
                let body = response_bytes(response, 128 * 1024).await?;
                serde_json::from_slice::<MirrorMap>(&body).map_err(download_failed)
            }
            .await;
            match result {
                Ok(map) if map.beatmapset_id > 0 => return Ok(map),
                other => tracing::debug!(%url, ?other, "beatmap lookup missed"),
            }
        }
        Err(ApiError::beatmap_missing())
    }

    pub async fn beatmap_mirror(&self, base: &str, set: i32, dir: &Path) -> ApiResult<TempPath> {
        let response = self
            .public
            .get(format!("{base}{set}"))
            .send()
            .await
            .map_err(download_failed)?;
        save_response(response, dir, BEATMAP_LIMIT).await
    }
}

pub const BEATMAP_MIRRORS: [&str; 3] = [
    "https://osu.direct/api/d/",
    "https://api.nerinyan.moe/d/",
    "https://catboy.best/d/",
];

fn unsupported() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "replay_url_unsupported",
        "Use an osu! score page or a public HTTP(S) link to an .osr file.",
    )
}

fn download_failed(error: impl std::fmt::Display) -> ApiError {
    tracing::debug!(%error, "download failed");
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "replay_download_failed",
        "The remote file could not be downloaded.",
    )
}

fn check_response(response: &reqwest::Response, limit: u64) -> ApiResult<()> {
    if !response.status().is_success() {
        return Err(download_failed(response.status()));
    }
    if response.content_length().is_some_and(|len| len > limit) {
        return Err(ApiError::too_large());
    }
    Ok(())
}

async fn response_bytes(mut response: reqwest::Response, limit: u64) -> ApiResult<Vec<u8>> {
    check_response(&response, limit)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(download_failed)? {
        if (bytes.len() + chunk.len()) as u64 > limit {
            return Err(ApiError::too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn save_response(
    mut response: reqwest::Response,
    dir: &Path,
    limit: u64,
) -> ApiResult<TempPath> {
    check_response(&response, limit)?;
    let (mut file, path) = temp_file(dir)?;
    let mut size = 0;
    while let Some(chunk) = response.chunk().await.map_err(download_failed)? {
        size += chunk.len() as u64;
        if size > limit {
            return Err(ApiError::too_large());
        }
        file.write_all(&chunk).await.map_err(ApiError::internal)?;
    }
    file.flush().await.map_err(ApiError::internal)?;
    Ok(path)
}

fn score_id(url: &Url) -> Option<u64> {
    if url.host_str() != Some("osu.ppy.sh") || url.port().is_some() {
        return None;
    }
    let parts: Vec<_> = url.path().trim_end_matches('/').split('/').collect();
    let id = match parts.as_slice() {
        ["", "scores", id]
        | [
            "",
            "scores",
            "osu" | "taiko" | "fruits" | "catch" | "mania",
            id,
        ] => id,
        _ => return None,
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse().ok().filter(|id| *id > 0)
}

fn public_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.host().is_some_and(|host| match host {
            url::Host::Ipv4(ip) => public_ip(ip.into()),
            url::Host::Ipv6(ip) => public_ip(ip.into()),
            url::Host::Domain(host) => {
                let host = host.trim_end_matches('.');
                host.contains('.') && !host.ends_with(".localhost") && !host.ends_with(".local")
            }
        })
}

fn public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
            )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            // Global unicast only. Exclude transition and documentation ranges.
            (0x2000..=0x3fff).contains(&a)
                && !matches!((a, b), (0x2001, 0..=0x01ff | 0x0db8) | (0x2002 | 0x3fff, _))
        }
    }
}

struct PublicDns;

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            // The HTTP client connects using these exact addresses.
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if addresses.is_empty() || addresses.iter().any(|addr| !public_ip(addr.ip())) {
                return Err(
                    io::Error::other("host did not resolve exclusively to public IPs").into(),
                );
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_links() {
        for input in [
            "https://osu.ppy.sh/scores/42",
            "https://osu.ppy.sh/scores/osu/42/",
            "https://osu.ppy.sh/scores/taiko/42?x=3",
        ] {
            assert_eq!(score_id(&Url::parse(input).unwrap()), Some(42));
        }
        for input in [
            "https://example.com/scores/42",
            "https://osu.ppy.sh/b/42",
            "https://osu.ppy.sh/scores/osu/42/extra",
            "https://osu.ppy.sh/scores/+42",
        ] {
            assert_eq!(score_id(&Url::parse(input).unwrap()), None);
        }
    }

    #[test]
    fn ssrf_guard() {
        for input in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.5.8",
            "127.0.0.1",
            "169.254.169.254",
            "172.31.0.1",
            "192.168.1.1",
            "224.1.1.1",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!public_ip(input.parse().unwrap()), "{input}");
        }
        for input in ["8.8.8.8", "2606:4700::1111", "::ffff:8.8.8.8"] {
            assert!(public_ip(input.parse().unwrap()), "{input}");
        }
        for input in [
            "file:///tmp/test.osr",
            "http://localhost./test.osr",
            "http://127.0.0.1/test.osr",
            "http://[::1]/test.osr",
            "https://user@example.com/test.osr",
        ] {
            assert!(!public_url(&Url::parse(input).unwrap()), "{input}");
        }
    }
}
