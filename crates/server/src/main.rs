mod download;
mod files;
mod model;
mod queue;
mod routes;
mod store;

#[cfg(test)]
mod tests;

use std::{env, net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::{Context, ensure};
use reqwest::Url;

use download::{Credentials, Downloads};
use files::Paths;
use store::Store;

struct Config {
    port: u16,
    data: PathBuf,
    web: PathBuf,
    concurrency: usize,
    public_url: Option<Url>,
    credentials: Option<Credentials>,
    fake_render: bool,
}

impl Config {
    fn from_env() -> anyhow::Result<Self> {
        let port = env::var("PORT")
            .map_or(Ok(8080), |value| value.parse())
            .context("invalid PORT")?;
        let concurrency = env::var("RENDER_CONCURRENCY")
            .map_or(Ok(2), |value| value.parse())
            .context("invalid RENDER_CONCURRENCY")?;
        ensure!(
            (1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&concurrency),
            "invalid RENDER_CONCURRENCY"
        );
        let public_url = env::var("PUBLIC_URL")
            .ok()
            .map(|value| {
                let url = Url::parse(&value).context("invalid PUBLIC_URL")?;
                ensure!(
                    matches!(url.scheme(), "http" | "https")
                        && url.host().is_some()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.query().is_none()
                        && url.fragment().is_none(),
                    "PUBLIC_URL must be an absolute HTTP(S) base URL"
                );
                Ok::<_, anyhow::Error>(url)
            })
            .transpose()?;
        let credentials = match (env::var("OSU_CLIENT_ID"), env::var("OSU_CLIENT_SECRET")) {
            (Ok(id), Ok(secret)) if !id.is_empty() && !secret.is_empty() => Some(Credentials {
                id: id.parse().context("invalid OSU_CLIENT_ID")?,
                secret,
            }),
            _ => None,
        };
        Ok(Self {
            port,
            data: env::var_os("OSU_REPLAY_DATA").map_or_else(|| "./data".into(), PathBuf::from),
            web: env::var_os("OSU_REPLAY_WEB_DIR").map_or_else(|| "./web".into(), PathBuf::from),
            concurrency,
            public_url,
            credentials,
            fake_render: env::var("OSU_REPLAY_FAKE_RENDER").as_deref() == Ok("1"),
        })
    }
}

struct App {
    paths: Paths,
    web: PathBuf,
    public_url: Option<Url>,
    fake_render: bool,
    store: Store,
    downloads: Downloads,
}

impl App {
    fn open(config: Config) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(&config.data)?;
        // Absolute paths also work if the pipeline sets an ffmpeg working directory.
        let paths = Paths::new(&config.data.canonicalize()?)?;
        Ok(Arc::new(Self {
            paths,
            web: config.web,
            public_url: config.public_url,
            fake_render: config.fake_render,
            store: Store::open(&config.data.join("renders.sqlite3"))?,
            downloads: Downloads::new(config.credentials)?,
        }))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let config = Config::from_env()?;
    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    let concurrency = config.concurrency;
    let app = App::open(config)?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tokio::spawn(queue::dispatch(app.clone(), concurrency));
    tracing::info!(address = %listener.local_addr()?, "listening");
    axum::serve(listener, routes::router(app)).await?;
    Ok(())
}
