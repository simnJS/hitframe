use std::{
    collections::HashSet,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, bail, ensure};
use reqwest::{Client, Url};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
};

use crate::{
    download::AGENT,
    files::SKIN_LIMIT,
    model::{Skin, SkinRef, SkinSource, valid_id},
    previews::Previews,
};

type DownloadResult = Option<Result<(), String>>;

#[derive(Debug, Deserialize)]
pub struct Entry {
    #[serde(flatten)]
    reference: SkinRef,
    author: String,
    source_url: Url,
    sha256: String,
    size: u64,
    popularity: u64,
    tags: Vec<String>,
    #[serde(skip)]
    ready: AtomicBool,
    #[serde(skip)]
    in_flight: Mutex<Option<watch::Receiver<DownloadResult>>>,
}

pub struct Catalog {
    entries: Vec<Arc<Entry>>,
    client: Client,
    root: PathBuf,
    previews: Previews,
}

impl Catalog {
    pub fn open(path: Option<&Path>, root: PathBuf, previews: Previews) -> anyhow::Result<Self> {
        let entries = match path {
            Some(path) => {
                let read = || Self::parse(&std::fs::read(path)?);
                read().with_context(|| format!("loading skin catalog {}", path.display()))?
            }
            None => Vec::new(),
        };
        let client = Client::builder()
            .user_agent(AGENT)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(120))
            .build()?;
        Ok(Self {
            entries,
            client,
            root,
            previews,
        })
    }

    fn parse(input: &[u8]) -> anyhow::Result<Vec<Arc<Entry>>> {
        let mut entries: Vec<Entry> = serde_json::from_slice(input)?;
        let mut ids = HashSet::new();
        for entry in &entries {
            let id = entry.id();
            ensure!(
                id != "default"
                    // Eight-character alphanumeric IDs belong to existing uploads.
                    && !valid_id(id)
                    && id.len() <= 80
                    && id.split('-').all(|word| !word.is_empty()
                        && word.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())),
                "invalid or reserved catalog skin ID: {id}"
            );
            ensure!(ids.insert(id), "duplicate catalog skin ID: {id}");
            ensure!(
                entry.size > 0 && entry.size <= SKIN_LIMIT,
                "invalid catalog skin size for {id}"
            );
            ensure!(
                entry.sha256.len() == 64 && entry.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid catalog skin SHA-256 for {id}"
            );
            ensure!(
                entry.source_url.host().is_some()
                    && entry.source_url.username().is_empty()
                    && entry.source_url.password().is_none()
                    && (entry.source_url.scheme() == "https"
                        || (cfg!(test)
                            && entry.source_url.scheme() == "http"
                            && entry.source_url.host_str() == Some("127.0.0.1"))),
                "invalid catalog skin URL for {id}"
            );
        }
        entries.sort_by(|a, b| {
            b.popularity
                .cmp(&a.popularity)
                .then_with(|| a.id().cmp(b.id()))
        });
        Ok(entries.into_iter().map(Arc::new).collect())
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().map(Arc::as_ref)
    }

    pub fn entry(&self, id: &str) -> Option<&Arc<Entry>> {
        self.entries.iter().find(|entry| entry.id() == id)
    }

    pub fn needs_download(&self, id: &str) -> bool {
        self.entry(id)
            .is_some_and(|entry| !entry.ready() || !self.archive(id).is_file())
    }

    pub async fn prefetch(&self, count: usize) {
        for (index, entry) in self.entries.iter().enumerate() {
            if (index < count || self.archive(entry.id()).is_file())
                && let Err(error) = self.ensure(entry).await
            {
                tracing::warn!(id = entry.id(), %error, "could not prefetch catalog skin");
            }
        }
    }

    pub async fn ensure(&self, entry: &Arc<Entry>) -> anyhow::Result<PathBuf> {
        let archive = self.archive(entry.id());
        let mut download = {
            let mut in_flight = entry.in_flight.lock().expect("skin download lock poisoned");
            if entry.ready() && archive.is_file() {
                self.previews.schedule(entry.id());
                return Ok(archive);
            }
            if let Some(download) = in_flight.as_ref() {
                download.clone()
            } else {
                entry.ready.store(false, Ordering::Relaxed);
                let (tx, rx) = watch::channel(None);
                *in_flight = Some(rx.clone());
                let (client, entry, archive, previews) = (
                    self.client.clone(),
                    Arc::clone(entry),
                    archive.clone(),
                    self.previews.clone(),
                );
                // Keep downloading even if the request that started it goes away.
                tokio::spawn(async move {
                    let result = cache_skin(&client, &entry, &archive).await;
                    let mut in_flight =
                        entry.in_flight.lock().expect("skin download lock poisoned");
                    if result.is_ok() {
                        entry.ready.store(true, Ordering::Relaxed);
                        previews.schedule(entry.id());
                    }
                    tx.send_replace(Some(result.map_err(|error| format!("{error:#}"))));
                    *in_flight = None;
                });
                rx
            }
        };
        let result = download
            .wait_for(Option::is_some)
            .await
            .context("skin download ended without a result")?
            .clone()
            .expect("skin download result ready");
        result.map_err(anyhow::Error::msg)?;
        Ok(archive)
    }

    fn archive(&self, id: &str) -> PathBuf {
        self.root.join(id).join("skin.osk")
    }
}

impl Entry {
    pub fn id(&self) -> &str {
        &self.reference.id
    }

    fn ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    pub fn reference(&self) -> SkinRef {
        self.reference.clone()
    }

    pub fn describe(&self) -> Skin {
        Skin {
            reference: self.reference(),
            author: self.author.clone(),
            source: SkinSource::Catalog,
            preview_url: None,
            popularity: Some(self.popularity),
            tags: self.tags.clone(),
        }
    }

    fn matches(&self, size: u64, hash: Sha256) -> bool {
        size == self.size
            && self
                .sha256
                .eq_ignore_ascii_case(&format!("{:x}", hash.finalize()))
    }
}

async fn cache_skin(client: &Client, entry: &Entry, archive: &Path) -> anyhow::Result<()> {
    match tokio::fs::File::open(archive).await {
        Ok(mut file) if file.metadata().await?.len() == entry.size => {
            let mut bytes = vec![0; 64 * 1024];
            let mut hash = Sha256::new();
            let mut size = 0;
            loop {
                let read = file.read(&mut bytes).await?;
                if read == 0 {
                    break;
                }
                size += read as u64;
                if size > entry.size {
                    break;
                }
                hash.update(&bytes[..read]);
            }
            if entry.matches(size, hash) {
                return Ok(());
            }
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("opening cached skin archive"),
    }

    let dir = archive.parent().context("missing skin cache directory")?;
    tokio::fs::create_dir_all(dir).await?;
    match tokio::fs::remove_file(dir.join("preview.jpg")).await {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("removing outdated skin preview"),
    }
    let mut response = client.get(entry.source_url.clone()).send().await?;
    if !response.status().is_success() {
        bail!("skin mirror returned HTTP {}", response.status());
    }
    ensure!(
        response
            .content_length()
            .is_none_or(|size| size == entry.size),
        "skin download has unexpected size"
    );
    let (file, path) = tempfile::NamedTempFile::new_in(dir)?.into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut size = 0;
    let mut hash = Sha256::new();
    while let Some(bytes) = response.chunk().await? {
        size += bytes.len() as u64;
        ensure!(size <= entry.size, "skin download exceeds expected size");
        hash.update(&bytes);
        file.write_all(&bytes).await?;
    }
    ensure!(
        entry.matches(size, hash),
        "skin download size or SHA-256 mismatch"
    );
    file.flush().await?;
    drop(file);
    crate::files::persist(path, archive)
}
