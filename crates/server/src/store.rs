use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{Mutex, MutexGuard},
};

use anyhow::Context;
use osu_pipeline::RenderOptions;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};

use crate::{
    download::MirrorMap,
    files::{Paths, SkinMetadata, persist},
    model::{RenderStatus, Skin, SkinRef, SkinSource, Status, random_id},
};

#[derive(Serialize, Deserialize)]
pub struct JobInput {
    pub options: RenderOptions,
    pub beatmapset_id: Option<i32>,
    pub mirror_stars: Option<f64>,
    pub mods: u32,
}

pub type StatusUpdate = watch::Receiver<RenderStatus>;

pub struct Store {
    inner: Mutex<StoreInner>,
    pub ready: Notify,
}

struct StoreInner {
    db: Connection,
    queue: VecDeque<String>,
    active: HashMap<String, watch::Sender<RenderStatus>>,
}

impl Store {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS renders (
                 id TEXT PRIMARY KEY NOT NULL,
                 status TEXT NOT NULL,
                 finished_at INTEGER,
                 snapshot TEXT NOT NULL,
                 input TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS renders_status ON renders(status, finished_at);
             CREATE TABLE IF NOT EXISTS beatmap_cache (
                 md5 TEXT PRIMARY KEY NOT NULL,
                 set_id INTEGER NOT NULL,
                 stars REAL
             );
             CREATE TABLE IF NOT EXISTS skins (
                 id TEXT PRIMARY KEY NOT NULL,
                 hash TEXT UNIQUE NOT NULL,
                 name TEXT NOT NULL,
                 author TEXT NOT NULL
             );",
        )?;
        let mut inner = StoreInner {
            db,
            queue: VecDeque::new(),
            active: HashMap::new(),
        };
        let interrupted = {
            let mut query = inner.db.prepare(
                "SELECT snapshot FROM renders WHERE status IN ('queued', 'rendering', 'downloading') ORDER BY rowid",
            )?;
            query
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for snapshot in interrupted {
            let mut status: RenderStatus = serde_json::from_str(&snapshot)?;
            status.reset(inner.queue.len());
            inner.save(&status)?;
            inner.queue.push_back(status.id.clone());
            inner
                .active
                .insert(status.id.clone(), watch::channel(status).0);
        }
        Ok(Self {
            inner: Mutex::new(inner),
            ready: Notify::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, StoreInner> {
        self.inner.lock().expect("render store lock poisoned")
    }

    pub fn enqueue(&self, mut render: RenderStatus, input: JobInput) -> anyhow::Result<()> {
        let mut inner = self.lock();
        render.queue_position = Some(inner.queue.len());
        inner.db.execute(
            "INSERT INTO renders (id, status, snapshot, input) VALUES (?1, 'queued', ?2, ?3)",
            params![
                render.id,
                serde_json::to_string(&render)?,
                serde_json::to_string(&input)?
            ],
        )?;
        inner.queue.push_back(render.id.clone());
        inner
            .active
            .insert(render.id.clone(), watch::channel(render).0);
        self.ready.notify_one();
        Ok(())
    }

    pub fn next(
        &self,
        needs_skin: impl FnOnce(&str) -> bool,
    ) -> anyhow::Result<Option<(RenderStatus, JobInput)>> {
        let mut inner = self.lock();
        let Some(id) = inner.queue.front() else {
            return Ok(None);
        };
        let mut render = inner.active[id].borrow().clone();
        let input: String =
            inner
                .db
                .query_row("SELECT input FROM renders WHERE id = ?1", [id], |r| {
                    r.get(0)
                })?;
        let input: JobInput = serde_json::from_str(&input)?;
        render.queue_position = None;
        render.status = if input.beatmapset_id.is_some() || needs_skin(&render.skin.id) {
            Status::Downloading
        } else {
            Status::Rendering
        };
        if render.status == Status::Rendering {
            render.stage = Some(osu_pipeline::Stage::Preparing);
        }
        inner.save(&render)?;
        inner.active[id].send_replace(render.clone());
        inner.queue.pop_front();
        for (index, id) in inner.queue.iter().enumerate() {
            inner.active[id].send_modify(|queued| queued.queue_position = Some(index));
        }
        Ok(Some((render, input)))
    }

    pub fn publish(&self, render: &RenderStatus) -> anyhow::Result<()> {
        let mut inner = self.lock();
        inner.save(render)?;
        if let Some(tx) = inner.active.get(&render.id) {
            tx.send_replace(render.clone());
        }
        if render.status.terminal() {
            inner.active.remove(&render.id);
        }
        Ok(())
    }

    /// Change the live status of a queued or running render in place (and
    /// persist it), leaving the fields `change` does not touch as they are.
    /// Does nothing for finished renders.
    pub fn modify(&self, id: &str, change: impl FnOnce(&mut RenderStatus)) -> anyhow::Result<()> {
        let inner = self.lock();
        let Some(tx) = inner.active.get(id) else {
            return Ok(());
        };
        let mut render = tx.borrow().clone();
        change(&mut render);
        inner.save(&render)?;
        tx.send_replace(render);
        Ok(())
    }

    /// Whether render `id` is queued or running.
    pub fn is_active(&self, id: &str) -> bool {
        self.lock().active.contains_key(id)
    }

    pub fn subscribe(&self, id: &str) -> anyhow::Result<Option<StatusUpdate>> {
        let inner = self.lock();
        if let Some(tx) = inner.active.get(id) {
            return Ok(Some(tx.subscribe()));
        }
        let status: Option<String> = inner
            .db
            .query_row("SELECT snapshot FROM renders WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        status
            .map(|value| {
                let status = serde_json::from_str(&value)?;
                Ok(watch::channel(status).1)
            })
            .transpose()
    }

    pub fn recent(&self, before: i64, limit: u32) -> anyhow::Result<Vec<RenderStatus>> {
        let inner = self.lock();
        let mut query = inner.db.prepare(
            "SELECT snapshot FROM renders WHERE status = 'done' AND finished_at < ?1
             ORDER BY finished_at DESC, rowid DESC LIMIT ?2",
        )?;
        query
            .query_map(params![before, limit], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }

    pub fn stats(&self) -> anyhow::Result<(i64, i64, i64)> {
        let inner = self.lock();
        Ok(inner.db.query_row(
            "SELECT COUNT(CASE WHEN status = 'done' THEN 1 END),
                    COUNT(CASE WHEN status = 'queued' THEN 1 END),
                    COUNT(CASE WHEN status IN ('downloading', 'rendering') THEN 1 END)
             FROM renders",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?)
    }

    pub fn cached_set(&self, md5: &str) -> anyhow::Result<Option<MirrorMap>> {
        Ok(self
            .lock()
            .db
            .query_row(
                "SELECT set_id, stars FROM beatmap_cache WHERE md5 = ?1",
                [md5],
                |row| {
                    Ok(MirrorMap {
                        beatmapset_id: row.get(0)?,
                        difficulty_rating: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn remember_set(&self, md5: &str, set: i32, stars: Option<f64>) -> anyhow::Result<()> {
        self.lock().db.execute(
            "INSERT INTO beatmap_cache (md5, set_id, stars) VALUES (?1, ?2, ?3)
             ON CONFLICT(md5) DO UPDATE SET set_id = excluded.set_id, stars = excluded.stars",
            params![md5, set, stars],
        )?;
        Ok(())
    }

    pub fn uploaded_skins(&self) -> anyhow::Result<Vec<Skin>> {
        let inner = self.lock();
        let mut query = inner
            .db
            .prepare("SELECT id, name, author FROM skins ORDER BY rowid DESC")?;
        Ok(query.query_map([], read_skin)?.collect::<Result<_, _>>()?)
    }

    pub fn skin(&self, id: &str) -> anyhow::Result<Option<SkinRef>> {
        if id == "default" {
            return Ok(Some(Skin::default().reference));
        }
        let inner = self.lock();
        let skin = inner
            .db
            .query_row(
                "SELECT id, name, author FROM skins WHERE id = ?1",
                [id],
                read_skin,
            )
            .optional()?;
        Ok(skin.map(|skin| skin.reference))
    }

    pub fn add_skin(
        &self,
        paths: &Paths,
        temp: tempfile::TempPath,
        meta: SkinMetadata,
    ) -> anyhow::Result<Skin> {
        let inner = self.lock();
        let existing = inner
            .db
            .query_row(
                "SELECT id, name, author FROM skins WHERE hash = ?1",
                [&meta.hash],
                read_skin,
            )
            .optional()?;
        if let Some(skin) = existing {
            return Ok(skin);
        }
        let (id, dir) = create_id_dir(&paths.skins)?;
        let result = (|| {
            persist(temp, &dir.join("skin.osk"))?;
            inner.db.execute(
                "INSERT INTO skins (id, hash, name, author) VALUES (?1, ?2, ?3, ?4)",
                params![id, meta.hash, meta.name, meta.author],
            )?;
            Ok(Skin {
                reference: SkinRef {
                    id,
                    name: meta.name,
                },
                author: meta.author,
                source: SkinSource::Upload,
                preview_url: None,
                popularity: None,
                tags: Vec::new(),
            })
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(dir);
        }
        result
    }
}

impl StoreInner {
    fn save(&self, render: &RenderStatus) -> anyhow::Result<()> {
        self.db.execute(
            "UPDATE renders SET status = ?2, finished_at = ?3, snapshot = ?4 WHERE id = ?1",
            params![
                render.id,
                render.status.as_str(),
                render.finished_at.map(|timestamp| timestamp as i64),
                serde_json::to_string(render)?
            ],
        )?;
        Ok(())
    }
}

fn read_skin(row: &rusqlite::Row<'_>) -> rusqlite::Result<Skin> {
    Ok(Skin {
        reference: SkinRef {
            id: row.get(0)?,
            name: row.get(1)?,
        },
        author: row.get(2)?,
        source: SkinSource::Upload,
        preview_url: None,
        popularity: None,
        tags: Vec::new(),
    })
}

pub fn create_id_dir(parent: &Path) -> anyhow::Result<(String, std::path::PathBuf)> {
    loop {
        let id = random_id();
        let dir = parent.join(&id);
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok((id, dir)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).context("creating storage directory"),
        }
    }
}
