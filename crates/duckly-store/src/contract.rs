//! One test suite, run against every `Store` implementation.

use duckly_model::{
    ContentType, ProviderDescriptor, ProviderFlags, ProviderId, ProviderKind, StreamId, VideoRef,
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
            video: video("tt1"),
            position_ms: 5_000,
            duration_ms: Some(100_000),
            watched: false,
        }),
    );
    apply(
        store,
        StoreOp::UpsertProgress(Progress {
            video: video("tt1"),
            position_ms: 7_000,
            duration_ms: Some(100_000),
            watched: false,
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

    let store = SqliteStore::from_connection(conn).expect("migrates");
    let steps = i64::try_from(crate::sqlite::STEPS).expect("small");
    assert_eq!(crate::sqlite::schema_version(&store), Some(steps));
    let snapshot = block_on(store.load_snapshot()).expect("load");
    let old = snapshot.providers.first().expect("the old row survived");
    assert_eq!(old.scopes, None, "a new column starts as `all resources`");
}
