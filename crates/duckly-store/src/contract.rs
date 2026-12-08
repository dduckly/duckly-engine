//! One test suite, run against every `Store` implementation.

use duckly_model::{
    ContentType, LangTag, LibraryItem, MediaRef, Preferences, ProviderDescriptor, ProviderFlags,
    ProviderId, ProviderKind, Resolution, StreamId, Timestamp, Url, VideoRef,
};
use duckly_ports::{Progress, Store, StoreOp, StoredProvider, StreamMemory};
use futures::executor::block_on;

use crate::{MemoryStore, SqliteStore};

fn provider(id: &str, position: u32) -> StoredProvider {
    StoredProvider {
        descriptor: ProviderDescriptor {
            id: ProviderId::new(id),
            name: id.to_uppercase(),
            version: "1.0.0".to_string(),
            description: None,
            logo: None,
            kind: ProviderKind::StremioAddon,
            capabilities: Vec::new(),
            catalogs: Vec::new(),
            flags: ProviderFlags::default(),
        },
        transport_url: format!("https://{id}.example.invalid/token/manifest.json"),
        enabled: true,
        position,
        scopes: None,
    }
}

fn video(id: &str) -> VideoRef {
    VideoRef::new(ContentType::movie(), id)
}

fn ids(store: &dyn Store) -> Vec<(String, u32, bool)> {
    block_on(store.load_snapshot())
        .map(|s| {
            s.providers
                .into_iter()
                .map(|p| (p.descriptor.id.as_str().to_string(), p.position, p.enabled))
                .collect()
        })
        .unwrap_or_default()
}

fn apply(store: &dyn Store, op: StoreOp) {
    assert!(block_on(store.apply(op)).is_ok());
}

fn contract(store: &dyn Store) {
    let empty = block_on(store.load_snapshot()).expect("load");
    assert!(empty.providers.is_empty() && empty.progress.is_empty() && empty.memory.is_empty());

    apply(store, StoreOp::UpsertProvider(provider("b", 1)));
    apply(store, StoreOp::UpsertProvider(provider("a", 0)));
    apply(store, StoreOp::UpsertProvider(provider("a", 0)));
    assert_eq!(ids(store), [("a".into(), 0, true), ("b".into(), 1, true)]);

    apply(
        store,
        StoreOp::SetProviderEnabled(ProviderId::new("a"), false),
    );
    apply(
        store,
        StoreOp::SetProviderOrder(vec![ProviderId::new("b"), ProviderId::new("a")]),
    );
    assert_eq!(ids(store), [("b".into(), 0, true), ("a".into(), 1, false)]);

    let mut scoped = provider("b", 0);
    scoped.scopes = Some(vec![duckly_model::ResourceKind::Catalog]);
    apply(store, StoreOp::UpsertProvider(scoped));
    let snapshot = block_on(store.load_snapshot()).expect("load");
    let b = snapshot
        .providers
        .iter()
        .find(|p| p.descriptor.id.as_str() == "b");
    assert_eq!(
        b.and_then(|p| p.scopes.clone()),
        Some(vec![duckly_model::ResourceKind::Catalog]),
        "scopes round-trip"
    );
    apply(store, StoreOp::RemoveProvider(ProviderId::new("b")));
    assert_eq!(ids(store), [("a".into(), 1, false)]);
    let saved = block_on(store.load_snapshot()).expect("load");
    assert_eq!(
        saved.providers.first().map(|p| p.descriptor.clone()),
        Some(provider("a", 0).descriptor)
    );

    apply(
        store,
        StoreOp::SetWatched {
            video: video("tt2"),
            watched: true,
        },
    );
    apply(
        store,
        StoreOp::UpsertProgress(Progress {
            position_ms: 5_000,
            duration_ms: Some(100_000),
            ..Progress::new(video("tt1"))
        }),
    );
    apply(
        store,
        StoreOp::UpsertProgress(Progress {
            position_ms: 7_000,
            duration_ms: Some(100_000),
            ..Progress::new(video("tt1"))
        }),
    );
    let progress = block_on(store.load_snapshot()).expect("load").progress;
    let summary: Vec<(String, u64, bool)> = progress
        .iter()
        .map(|p| (p.video.id.clone(), p.position_ms, p.watched))
        .collect();
    assert_eq!(
        summary,
        [("tt1".into(), 7_000, false), ("tt2".into(), 0, true)]
    );

    for (i, group) in [Some("g"), None].into_iter().enumerate() {
        apply(
            store,
            StoreOp::RememberStream(StreamMemory {
                video: video("tt1"),
                stream: StreamId::new(format!("s{i}")),
                provider: ProviderId::new("a"),
                binge_group: group.map(str::to_string),
            }),
        );
    }
    let memory = block_on(store.load_snapshot()).expect("load").memory;
    let streams: Vec<&str> = memory.iter().map(|m| m.stream.as_str()).collect();
    assert_eq!(streams, ["s0", "s1"]);
    assert_eq!(
        memory.first().and_then(|m| m.binge_group.clone()),
        Some("g".to_string())
    );
    continue_watching_fields(store);
    preferences(store);
    library(store);
}

/// Newest first; adding again moves an item to the front; removing takes it out.
fn library(store: &dyn Store) {
    let item = |id: &str| LibraryItem {
        media: MediaRef::new(ContentType::new("series"), id),
        title: format!("Show {id}"),
        poster: Some(Url::parse("https://img.example.invalid/p.jpg").expect("url")),
        added_at: Some(Timestamp::from_unix_millis(5)),
    };
    let ids = |store: &dyn Store| -> Vec<String> {
        block_on(store.load_snapshot())
            .expect("load")
            .library
            .into_iter()
            .map(|i| i.media.id)
            .collect()
    };
    assert!(ids(store).is_empty());
    apply(store, StoreOp::LibraryAdd(item("a")));
    apply(store, StoreOp::LibraryAdd(item("b")));
    apply(store, StoreOp::LibraryAdd(item("c")));
    assert_eq!(ids(store), ["c", "b", "a"]);
    apply(store, StoreOp::LibraryAdd(item("a")));
    assert_eq!(ids(store), ["a", "c", "b"]);
    apply(
        store,
        StoreOp::LibraryRemove(MediaRef::new(ContentType::new("series"), "c")),
    );
    assert_eq!(ids(store), ["a", "b"]);
    let first = block_on(store.load_snapshot())
        .expect("load")
        .library
        .remove(0);
    assert_eq!(first, item("a"), "every field survives");
}

/// Preferences start unsaved and the last save wins.
fn preferences(store: &dyn Store) {
    assert_eq!(
        block_on(store.load_snapshot()).expect("load").preferences,
        None
    );
    let mut prefs = Preferences {
        quality: Some(Resolution::P1080),
        ..Preferences::default()
    };
    apply(store, StoreOp::SetPreferences(prefs.clone()));
    prefs.subtitle_langs = vec![LangTag::new("sr"), LangTag::new("en")];
    apply(store, StoreOp::SetPreferences(prefs.clone()));
    assert_eq!(
        block_on(store.load_snapshot()).expect("load").preferences,
        Some(prefs)
    );
}

/// What continue watching needs survives, and a later save without it keeps it.
fn continue_watching_fields(store: &dyn Store) {
    let episode = VideoRef::new(ContentType::new("series"), "tt9:1:2");
    let poster = Url::parse("https://img.example.invalid/p.jpg").expect("url");
    apply(
        store,
        StoreOp::UpsertProgress(Progress {
            position_ms: 1_000,
            media: Some(MediaRef::new(ContentType::new("series"), "tt9")),
            title: Some("Show".to_string()),
            video_title: Some("Pilot".to_string()),
            poster: Some(poster.clone()),
            updated_at: Some(Timestamp::from_unix_millis(100)),
            ..Progress::new(episode.clone())
        }),
    );
    apply(
        store,
        StoreOp::UpsertProgress(Progress {
            position_ms: 2_000,
            updated_at: Some(Timestamp::from_unix_millis(200)),
            ..Progress::new(episode.clone())
        }),
    );
    let progress = block_on(store.load_snapshot()).expect("load").progress;
    let saved = progress.iter().find(|p| p.video == episode).expect("saved");
    assert_eq!(saved.position_ms, 2_000);
    assert_eq!(saved.media.as_ref().map(|m| m.id.as_str()), Some("tt9"));
    assert_eq!(saved.title.as_deref(), Some("Show"));
    assert_eq!(saved.video_title.as_deref(), Some("Pilot"));
    assert_eq!(saved.poster.as_ref(), Some(&poster));
    assert_eq!(saved.updated_at, Some(Timestamp::from_unix_millis(200)));
}

#[test]
fn memory_store_passes_the_contract() {
    contract(&MemoryStore::new());
}

#[test]
fn sqlite_store_passes_the_contract() {
    let store = SqliteStore::open_in_memory().expect("open");
    contract(&store);
}

#[test]
fn migrations_are_applied_once() {
    let store = SqliteStore::open_in_memory().expect("open");
    let steps = i64::try_from(crate::sqlite::STEPS).expect("small");
    assert_eq!(crate::sqlite::schema_version(&store), Some(steps));
}

#[test]
fn memory_is_capped() {
    let store = MemoryStore::new();
    for i in 0..(crate::MEMORY_LIMIT + 5) {
        apply(
            &store,
            StoreOp::RememberStream(StreamMemory {
                video: video("tt1"),
                stream: StreamId::new(format!("s{i}")),
                provider: ProviderId::new("a"),
                binge_group: None,
            }),
        );
    }
    let memory = block_on(store.load_snapshot()).expect("load").memory;
    assert_eq!(memory.len(), crate::MEMORY_LIMIT);
    assert_eq!(memory.first().map(|m| m.stream.as_str()), Some("s5"));
}

#[test]
fn a_version_1_database_is_upgraded_in_place() {
    // A database as release 0.1 left it: schema step 1 and one provider.
    let conn = rusqlite::Connection::open_in_memory().expect("open");
    conn.execute_batch(include_str!("contract_v1_schema.sql"))
        .expect("v1 schema");
    let descriptor = serde_json::to_string(&provider("old", 0).descriptor).expect("json");
    conn.execute(
        "INSERT INTO providers (id, descriptor, transport_url, enabled, position) \
         VALUES ('old', ?1, 'https://x.invalid/manifest.json', 1, 0)",
        [descriptor],
    )
    .expect("insert");
    conn.execute(
        "INSERT INTO progress (content_type, video_id, position_ms, duration_ms, watched) \
         VALUES ('movie', 'tt1', 5000, NULL, 0)",
        [],
    )
    .expect("insert progress");

    let store = SqliteStore::from_connection(conn).expect("migrates");
    let steps = i64::try_from(crate::sqlite::STEPS).expect("small");
    assert_eq!(crate::sqlite::schema_version(&store), Some(steps));
    let snapshot = block_on(store.load_snapshot()).expect("load");
    let old = snapshot.providers.first().expect("the old row survived");
    assert_eq!(old.scopes, None, "a new column starts as `all resources`");
    let progress = snapshot
        .progress
        .first()
        .expect("the old progress survived");
    assert_eq!(progress.position_ms, 5_000);
    assert_eq!(progress.media, None, "unknown until it is played again");
}

#[test]
fn preferences_that_no_longer_parse_fall_back_to_the_defaults() {
    let conn = rusqlite::Connection::open_in_memory().expect("open");
    let store = SqliteStore::from_connection(conn).expect("migrates");
    crate::sqlite::execute(
        &store,
        "INSERT INTO preferences (profile, data) VALUES ('default', '{\"quality\": 7}')",
    );
    let snapshot = block_on(store.load_snapshot()).expect("a bad row does not fail the load");
    assert_eq!(snapshot.preferences, None);
}
