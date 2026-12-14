mod bundle;
mod catalog;
mod download;
mod files;
mod model;
mod osu;
mod previews;
mod queue;
mod routes;
mod store;
mod stream;

#[cfg(test)]
mod tests;

use std::{env, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, ensure};
use reqwest::Url;

use catalog::Catalog;
use download::Downloads;
use files::Paths;
use model::SkinRef;
use previews::Previews;
use queue::FakeRender;
use store::Store;

struct Config {
    port: u16,
    data: PathBuf,
    web: PathBuf,
    concurrency: usize,
    public_url: Option<Url>,
    osu: Option<osu::Config>,
    /// `OSU_REPLAY_FAKE_RENDER=1`: a paced test pattern instead of the pipeline.
    fake_render: Option<FakeRender>,
    /// How long a finished render keeps its live stream (the MP4 replaces it).
    stream_keep: Duration,
    catalog_path: Option<PathBuf>,
    skin_prefetch: usize,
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
        let osu = match (env::var("OSU_CLIENT_ID"), env::var("OSU_CLIENT_SECRET")) {
            (Ok(id), Ok(secret)) if !id.is_empty() && !secret.is_empty() => {
                let base = public_url
                    .as_ref()
                    .map(|url| url.as_str().trim_end_matches('/').to_owned())
                    .unwrap_or_else(|| format!("http://localhost:{port}"));
                let redirect_uri = Url::parse(
                    &env::var("OSU_REDIRECT_URI")
                        .unwrap_or_else(|_| format!("{base}/auth/osu/callback")),
                )
                .context("invalid OSU_REDIRECT_URI")?;
                ensure!(
                    matches!(redirect_uri.scheme(), "http" | "https")
                        && redirect_uri.host().is_some()
                        && redirect_uri.username().is_empty()
                        && redirect_uri.password().is_none()
                        && redirect_uri.fragment().is_none()
                        && !redirect_uri.path().contains(';'),
                    "invalid OSU_REDIRECT_URI"
                );

                let api_base = Url::parse(
                    &env::var("OSU_API_BASE").unwrap_or_else(|_| "https://osu.ppy.sh".into()),
                )
                .context("invalid OSU_API_BASE")?;
                let loopback = match api_base.host() {
                    Some(url::Host::Domain("localhost")) => true,
                    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                    _ => false,
                };
                ensure!(
                    api_base.host().is_some()
                        && api_base.username().is_empty()
                        && api_base.password().is_none()
                        && api_base.query().is_none()
                        && api_base.fragment().is_none()
                        && (api_base.scheme() == "https"
                            || (api_base.scheme() == "http" && loopback)),
                    "OSU_API_BASE must use HTTPS or local loopback HTTP"
                );
                Some(osu::Config {
                    id: id.parse().context("invalid OSU_CLIENT_ID")?,
                    secret,
                    redirect_uri,
                    api_base,
                    admin_token: env::var("OSU_REPLAY_ADMIN_TOKEN")
                        .ok()
                        .filter(|value| !value.is_empty()),
                })
            }
            _ => None,
        };
        Ok(Self {
            port,
            data: env::var_os("OSU_REPLAY_DATA").map_or_else(|| "./data".into(), PathBuf::from),
            web: env::var_os("OSU_REPLAY_WEB_DIR").map_or_else(|| "./web".into(), PathBuf::from),
            concurrency,
            public_url,
            osu,
            fake_render: (env::var("OSU_REPLAY_FAKE_RENDER").as_deref() == Ok("1"))
                .then(|| {
                    let duration_s = env::var("OSU_REPLAY_FAKE_DURATION")
                        .map_or(Ok(30.0), |value| value.parse())
                        .context("invalid OSU_REPLAY_FAKE_DURATION")?;
                    let speed = env::var("OSU_REPLAY_FAKE_SPEED")
                        .map_or(Ok(4.0), |value| value.parse())
                        .context("invalid OSU_REPLAY_FAKE_SPEED")?;
                    ensure!(
                        (0.5..=3600.0).contains(&duration_s) && (0.1..=1000.0).contains(&speed),
                        "OSU_REPLAY_FAKE_DURATION must be 0.5..=3600 s and OSU_REPLAY_FAKE_SPEED 0.1..=1000"
                    );
                    Ok(FakeRender { duration_s, speed })
                })
                .transpose()?,
            stream_keep: Duration::from_secs(
                env::var("OSU_REPLAY_STREAM_KEEP_SECS")
                    .map_or(Ok(3600), |value| value.parse())
                    .context("invalid OSU_REPLAY_STREAM_KEEP_SECS")?,
            ),
            catalog_path: Some(
                env::var_os("SKIN_CATALOG_PATH")
                    .map_or_else(|| "skins/catalog.json".into(), PathBuf::from),
            ),
            skin_prefetch: env::var("SKIN_PREFETCH")
                .map_or(Ok(10), |value| value.parse())
                .context("invalid SKIN_PREFETCH")?,
        })
    }
}

struct App {
    paths: Paths,
    web: PathBuf,
    public_url: Option<Url>,
    fake_render: Option<FakeRender>,
    stream_keep: Duration,
    store: Store,
    downloads: Downloads,
    catalog: Catalog,
    previews: Previews,
}

impl App {
    fn open(config: Config) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(&config.data)?;
        // Absolute paths also work if the pipeline sets an ffmpeg working directory.
        let paths = Paths::new(&config.data.canonicalize()?)?;
        let previews = Previews::new(paths.skins.clone());
        let catalog = Catalog::open(
            config.catalog_path.as_deref(),
            paths.skins.clone(),
            previews.clone(),
        )?;
        Ok(Arc::new(Self {
            paths,
            web: config.web,
            public_url: config.public_url,
            fake_render: config.fake_render,
            stream_keep: config.stream_keep,
            store: Store::open(&config.data.join("renders.sqlite3"))?,
            downloads: Downloads::new(
                config
                    .osu
                    .map(|osu| osu::Osu::open(osu, &config.data))
                    .transpose()?,
            )?,
            catalog,
            previews,
        }))
    }

    fn skin(&self, id: &str) -> anyhow::Result<Option<SkinRef>> {
        if let Some(entry) = self.catalog.entry(id) {
            return Ok(Some(entry.reference()));
        }
        self.store.skin(id)
    }

    fn start_skin_tasks(self: &Arc<Self>, prefetch: usize) -> anyhow::Result<()> {
        self.previews.schedule("default");
        for skin in self.store.uploaded_skins()? {
            self.previews.schedule(&skin.reference.id);
        }
        let app = self.clone();
        tokio::spawn(async move { app.catalog.prefetch(prefetch).await });
        Ok(())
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
    let prefetch = config.skin_prefetch;
    let app = App::open(config)?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    app.start_skin_tasks(prefetch)?;
    tokio::spawn(queue::dispatch(app.clone(), concurrency));
    tokio::spawn(stream::janitor(app.clone(), app.stream_keep));
    tracing::info!(address = %listener.local_addr()?, "listening");
    axum::serve(listener, routes::router(app)).await?;
    Ok(())
}
