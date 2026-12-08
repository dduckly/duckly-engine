//! `SqliteStore`: user data in SQLite, schema versioned with `PRAGMA user_version`.
//!
//! Calls are synchronous inside the async methods: each is one small statement, and the
//! engine calls the store from a single writer task, so nothing else waits on it.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use duckly_model::{
    ContentType, LibraryItem, MediaRef, Preferences, ProviderDescriptor, ProviderId, StreamId,
    Timestamp, Url, VideoRef,
};
use duckly_ports::{
    Progress, Store, StoreError, StoreOp, StoreSnapshot, StoredProvider, StreamMemory,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{MEMORY_LIMIT, store_error};

/// Schema steps. Step `n` moves `user_version` from `n` to `n + 1`. Never edit a step that
/// shipped; add a new one.
/// The only profile until a server wrapper has users.
const PROFILE: &str = "default";

const MIGRATIONS: &[&str] = &[
    r"
CREATE TABLE providers (
    id            TEXT PRIMARY KEY,
    descriptor    TEXT NOT NULL,
    transport_url TEXT NOT NULL,
    enabled       INTEGER NOT NULL,
    position      INTEGER NOT NULL
);
CREATE TABLE progress (
    content_type TEXT NOT NULL,
    video_id     TEXT NOT NULL,
    position_ms  INTEGER NOT NULL,
    duration_ms  INTEGER,
    watched      INTEGER NOT NULL,
    PRIMARY KEY (content_type, video_id)
);
CREATE TABLE memory (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    content_type TEXT NOT NULL,
    video_id     TEXT NOT NULL,
    stream_id    TEXT NOT NULL,
    provider     TEXT NOT NULL,
    binge_group  TEXT
);
",
    r"
-- Per-provider scopes (JSON list of resources); NULL means all resources.
ALTER TABLE providers ADD COLUMN scopes TEXT;
",
    r"
-- What continue watching shows (decision 043). NULL when unknown.
ALTER TABLE progress ADD COLUMN media_type TEXT;
ALTER TABLE progress ADD COLUMN media_id TEXT;
ALTER TABLE progress ADD COLUMN title TEXT;
ALTER TABLE progress ADD COLUMN video_title TEXT;
ALTER TABLE progress ADD COLUMN poster TEXT;
ALTER TABLE progress ADD COLUMN updated_at INTEGER;
",
    r"
-- The user's preferences as JSON, per profile; one profile `default` for now (decision 045).
CREATE TABLE preferences (
    profile TEXT PRIMARY KEY NOT NULL,
    data TEXT NOT NULL
);
",
    r"
-- Saved titles per profile (decision 047).
CREATE TABLE library (
    profile TEXT NOT NULL,
    media_type TEXT NOT NULL,
    media_id TEXT NOT NULL,
    title TEXT NOT NULL,
    poster TEXT,
    added_at INTEGER,
    seq INTEGER NOT NULL,
    PRIMARY KEY (profile, media_type, media_id)
);
",
];

/// Brings the schema up to date. Safe to run on every start.
pub(crate) fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let done = usize::try_from(version).unwrap_or(0);
    for (index, step) in MIGRATIONS.iter().enumerate().skip(done) {
        let tx = conn.transaction()?;
        tx.execute_batch(step)?;
        tx.execute_batch(&format!(
            "PRAGMA user_version = {}",
            index.saturating_add(1)
        ))?;
        tx.commit()?;
    }
    Ok(())
}

/// A store backed by an SQLite file.
#[derive(Debug)]
pub struct SqliteStore {
    conn: Mutex<Connection>,
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

impl SqliteStore {
    /// Opens (or creates) the database file and migrates it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path).map_err(store_error)?;
        Self::from_connection(conn)
    }

    /// A database that lives only in memory (tests).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory().map_err(store_error)?;
        Self::from_connection(conn)
    }

    pub(crate) fn from_connection(mut conn: Connection) -> Result<Self, StoreError> {
        // WAL keeps readers and the single writer from blocking each other.
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
            .map_err(store_error)?;
        migrate(&mut conn).map_err(store_error)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn
            .lock()
            .map_err(|_| StoreError("sqlite store lock poisoned".to_string()))
    }
}

fn load(conn: &Connection) -> rusqlite::Result<StoreSnapshot> {
    let mut stmt = conn.prepare(
        "SELECT descriptor, transport_url, enabled, position, scopes FROM providers \
         ORDER BY position, id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut providers = Vec::new();
    for row in rows {
        let (json, transport_url, enabled, position, scopes) = row?;
        // A row that no longer parses (older schema of the descriptor) is skipped, not fatal.
        let Ok(descriptor) = serde_json::from_str::<ProviderDescriptor>(&json) else {
            continue;
        };
        providers.push(StoredProvider {
            descriptor,
            transport_url,
            enabled,
            position: u32::try_from(position).unwrap_or(u32::MAX),
            // Unreadable scopes fall back to "all": never lock a provider out by accident.
            scopes: scopes.and_then(|s| serde_json::from_str(&s).ok()),
        });
    }

    let mut stmt = conn.prepare(
        "SELECT content_type, video_id, position_ms, duration_ms, watched, media_type, media_id, \
         title, video_title, poster, updated_at FROM progress ORDER BY content_type, video_id",
    )?;
    let progress = stmt
        .query_map([], |row| {
            let media = match (
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
            ) {
                (Some(kind), Some(id)) => Some(MediaRef::new(ContentType::new(kind), id)),
                _ => None,
            };
            Ok(Progress {
                video: VideoRef::new(
                    ContentType::new(row.get::<_, String>(0)?),
                    row.get::<_, String>(1)?,
                ),
                position_ms: to_u64(row.get(2)?),
                duration_ms: row.get::<_, Option<i64>>(3)?.map(to_u64),
                watched: row.get(4)?,
                media,
                title: row.get(7)?,
                video_title: row.get(8)?,
                // A poster that no longer parses is dropped, the rest stays.
                poster: row
                    .get::<_, Option<String>>(9)?
                    .and_then(|text| Url::parse(&text).ok()),
                updated_at: row
                    .get::<_, Option<i64>>(10)?
                    .map(Timestamp::from_unix_millis),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut stmt = conn.prepare(
        "SELECT content_type, video_id, stream_id, provider, binge_group FROM memory ORDER BY seq",
    )?;
    let memory = stmt
        .query_map([], |row| {
            Ok(StreamMemory {
                video: VideoRef::new(
                    ContentType::new(row.get::<_, String>(0)?),
                    row.get::<_, String>(1)?,
                ),
                stream: StreamId::new(row.get::<_, String>(2)?),
                provider: ProviderId::new(row.get::<_, String>(3)?),
                binge_group: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    // Saved preferences that no longer parse fall back to the defaults.
    let preferences = conn
        .query_row(
            "SELECT data FROM preferences WHERE profile = ?1",
            params![PROFILE],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .and_then(|json| serde_json::from_str::<Preferences>(&json).ok());

    let mut stmt = conn.prepare(
        "SELECT media_type, media_id, title, poster, added_at FROM library \
         WHERE profile = ?1 ORDER BY seq DESC",
    )?;
    let library = stmt
        .query_map(params![PROFILE], |row| {
            Ok(LibraryItem {
                media: MediaRef::new(
                    ContentType::new(row.get::<_, String>(0)?),
                    row.get::<_, String>(1)?,
                ),
                title: row.get(2)?,
                poster: row
                    .get::<_, Option<String>>(3)?
                    .and_then(|text| Url::parse(&text).ok()),
                added_at: row
                    .get::<_, Option<i64>>(4)?
                    .map(Timestamp::from_unix_millis),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(StoreSnapshot {
        providers,
        progress,
        memory,
        preferences,
        library,
    })
}

fn apply(conn: &mut Connection, op: StoreOp) -> Result<(), StoreError> {
    match op {
        StoreOp::UpsertProvider(p) => {
            let json = serde_json::to_string(&p.descriptor).map_err(store_error)?;
            let scopes = match &p.scopes {
                Some(list) => Some(serde_json::to_string(list).map_err(store_error)?),
                None => None,
            };
            conn.execute(
                "INSERT INTO providers (id, descriptor, transport_url, enabled, position, scopes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET descriptor = excluded.descriptor,
                     transport_url = excluded.transport_url, enabled = excluded.enabled,
                     position = excluded.position, scopes = excluded.scopes",
                params![
                    p.descriptor.id.as_str(),
                    json,
                    p.transport_url,
                    p.enabled,
                    p.position,
                    scopes
                ],
            )
            .map_err(store_error)?;
        }
        StoreOp::RemoveProvider(id) => {
            conn.execute("DELETE FROM providers WHERE id = ?1", params![id.as_str()])
                .map_err(store_error)?;
        }
        StoreOp::SetProviderEnabled(id, enabled) => {
            conn.execute(
                "UPDATE providers SET enabled = ?2 WHERE id = ?1",
                params![id.as_str(), enabled],
            )
            .map_err(store_error)?;
        }
        StoreOp::SetProviderOrder(order) => {
            let tx = conn.transaction().map_err(store_error)?;
            for (position, id) in order.iter().enumerate() {
                tx.execute(
                    "UPDATE providers SET position = ?2 WHERE id = ?1",
                    params![id.as_str(), i64::try_from(position).unwrap_or(i64::MAX)],
                )
                .map_err(store_error)?;
            }
            tx.commit().map_err(store_error)?;
        }
        StoreOp::UpsertProgress(p) => {
            conn.execute(
                "INSERT INTO progress (content_type, video_id, position_ms, duration_ms, watched,
                     media_type, media_id, title, video_title, poster, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(content_type, video_id) DO UPDATE SET
                     position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
                     watched = excluded.watched,
                     media_type = COALESCE(excluded.media_type, media_type),
                     media_id = COALESCE(excluded.media_id, media_id),
                     title = COALESCE(excluded.title, title),
                     video_title = COALESCE(excluded.video_title, video_title),
                     poster = COALESCE(excluded.poster, poster),
                     updated_at = COALESCE(excluded.updated_at, updated_at)",
                params![
                    p.video.content_type.as_str(),
                    p.video.id,
                    to_i64(p.position_ms),
                    p.duration_ms.map(to_i64),
                    p.watched,
                    p.media
                        .as_ref()
                        .map(|m| m.content_type.as_str().to_string()),
                    p.media.as_ref().map(|m| m.id.clone()),
                    p.title,
                    p.video_title,
                    p.poster.as_ref().map(Url::as_str),
                    p.updated_at.map(|t| t.0),
                ],
            )
            .map_err(store_error)?;
        }
        StoreOp::SetWatched { video, watched } => {
            conn.execute(
                "INSERT INTO progress (content_type, video_id, position_ms, duration_ms, watched)
                 VALUES (?1, ?2, 0, NULL, ?3)
                 ON CONFLICT(content_type, video_id) DO UPDATE SET watched = excluded.watched",
                params![video.content_type.as_str(), video.id, watched],
            )
            .map_err(store_error)?;
        }
        StoreOp::SetPreferences(p) => {
            let json = serde_json::to_string(&p).map_err(store_error)?;
            conn.execute(
                "INSERT INTO preferences (profile, data) VALUES (?1, ?2)
                 ON CONFLICT(profile) DO UPDATE SET data = excluded.data",
                params![PROFILE, json],
            )
            .map_err(store_error)?;
        }
        StoreOp::LibraryAdd(item) => {
            // `seq` keeps the order of adding even when two items share a time stamp.
            conn.execute(
                "INSERT OR REPLACE INTO library
                     (profile, media_type, media_id, title, poster, added_at, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6,
                     (SELECT COALESCE(MAX(seq), 0) + 1 FROM library WHERE profile = ?1))",
                params![
                    PROFILE,
                    item.media.content_type.as_str(),
                    item.media.id,
                    item.title,
                    item.poster.as_ref().map(Url::as_str),
                    item.added_at.map(|t| t.0),
                ],
            )
            .map_err(store_error)?;
        }
        StoreOp::LibraryRemove(media) => {
            conn.execute(
                "DELETE FROM library WHERE profile = ?1 AND media_type = ?2 AND media_id = ?3",
                params![PROFILE, media.content_type.as_str(), media.id],
            )
            .map_err(store_error)?;
        }
        StoreOp::RememberStream(m) => {
            let tx = conn.transaction().map_err(store_error)?;
            tx.execute(
                "INSERT INTO memory (content_type, video_id, stream_id, provider, binge_group)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    m.video.content_type.as_str(),
                    m.video.id,
                    m.stream.as_str(),
                    m.provider.as_str(),
                    m.binge_group
                ],
            )
            .map_err(store_error)?;
            tx.execute(
                "DELETE FROM memory WHERE seq NOT IN
                     (SELECT seq FROM memory ORDER BY seq DESC LIMIT ?1)",
                params![i64::try_from(MEMORY_LIMIT).unwrap_or(i64::MAX)],
            )
            .map_err(store_error)?;
            tx.commit().map_err(store_error)?;
        }
        _ => {}
    }
    Ok(())
}

#[async_trait]
impl Store for SqliteStore {
    async fn load_snapshot(&self) -> Result<StoreSnapshot, StoreError> {
        let conn = self.lock()?;
        load(&conn).map_err(store_error)
    }

    async fn apply(&self, op: StoreOp) -> Result<(), StoreError> {
        let mut conn = self.lock()?;
        apply(&mut conn, op)
    }
}

/// Used by tests to check that `user_version` matches the number of steps.
#[cfg(test)]
pub(crate) fn schema_version(store: &SqliteStore) -> Option<i64> {
    let conn = store.lock().ok()?;
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .optional()
        .ok()
        .flatten()
}

#[cfg(test)]
pub(crate) const STEPS: usize = MIGRATIONS.len();

/// Runs raw SQL against the store (tests only).
#[cfg(test)]
pub(crate) fn execute(store: &SqliteStore, sql: &str) {
    let conn = store.lock().expect("lock");
    conn.execute_batch(sql).expect("sql runs");
}
