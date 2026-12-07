//! Runtime tests with fake ports and paused tokio time (`start_paused`): sleeps and
//! timeouts advance virtually, so an 8 s deadline costs nothing.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use duckly_model::{
    Capability, CatalogDescriptor, ContentType, ExtraDef, FailureKind, MediaPreview, MediaRef,
    Page, Parsed, Phase, ProviderDescriptor, ProviderFlags, ProviderId, ProviderKind, ResourceKind,
    Url,
};
use duckly_ports::{
    Provider, ProviderError, ProviderFactory, ProviderRequest, ProviderResponse, RequestCtx, Store,
    StoreError, StoreOp, StoreSnapshot, StoredProvider, TraceSink,
};
use duckly_protocol::{AddonOutcome, View};

use crate::{CacheConfig, Cached, Engine, EngineHandle, Retry, RingTrace, Traced};

type Answer = Result<Parsed<ProviderResponse>, ProviderError>;

#[derive(Clone, Copy)]
enum Mode {
    Answer,
    Hang,
}

/// Counts what happened to its fetches.
#[derive(Default)]
struct Counters {
    started: AtomicUsize,
    dropped_early: AtomicUsize,
}

struct Unfinished(Arc<Counters>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        self.0.dropped_early.fetch_add(1, Ordering::SeqCst);
    }
}

struct FakeProvider {
    descriptor: ProviderDescriptor,
    mode: Mode,
    counters: Arc<Counters>,
}

#[async_trait]
impl Provider for FakeProvider {
    fn descriptor(&self) -> &ProviderDescriptor {
        &self.descriptor
    }

    async fn fetch(&self, _req: ProviderRequest, _ctx: &RequestCtx) -> Answer {
        self.counters.started.fetch_add(1, Ordering::SeqCst);
        match self.mode {
            Mode::Hang => {
                // Counted only if the future is dropped while waiting (cancelled).
                let _guard = Unfinished(self.counters.clone());
                std::future::pending::<()>().await;
                Err(ProviderError::new(FailureKind::Cancelled, "unreachable"))
            }
            Mode::Answer => {
                let item = MediaPreview {
                    media: MediaRef::new(ContentType::movie(), "tt0000001"),
                    title: "Example Film".to_string(),
                    poster: None,
                    poster_shape: None,
                    year_text: None,
                    provider: self.descriptor.id.clone(),
                };
                let page = Page::from_items(vec![item], 0);
                Ok(Parsed::clean(ProviderResponse::Catalog(page)))
            }
        }
    }
}

fn descriptor(id: &str) -> ProviderDescriptor {
    ProviderDescriptor {
        id: ProviderId::new(id),
        name: id.to_string(),
        version: "1.0.0".to_string(),
        kind: ProviderKind::StremioAddon,
        capabilities: vec![Capability {
            resource: ResourceKind::Catalog,
            types: vec![ContentType::movie()],
            id_prefixes: None,
        }],
        catalogs: vec![CatalogDescriptor::new(
            "top",
            ContentType::movie(),
            "Top",
            vec![ExtraDef::optional("search")],
        )],
        flags: ProviderFlags::default(),
    }
}

/// Providers whose id starts with `slow` hang; the others answer.
struct FakeFactory {
    counters: Arc<Counters>,
}

#[async_trait]
impl ProviderFactory for FakeFactory {
    async fn probe(
        &self,
        url: &Url,
        local: bool,
    ) -> Result<Parsed<ProviderDescriptor>, ProviderError> {
        let name = url
            .host_str()
            .unwrap_or("x")
            .split('.')
            .next()
            .unwrap_or("x");
        let mut d = descriptor(&format!("stremio:{name}"));
        d.flags.is_local = local;
        Ok(Parsed::clean(d))
    }

    fn build(&self, stored: &StoredProvider) -> Result<Arc<dyn Provider>, ProviderError> {
        let slow = stored.descriptor.id.as_str().starts_with("stremio:slow");
        Ok(Arc::new(FakeProvider {
            descriptor: stored.descriptor.clone(),
            mode: if slow { Mode::Hang } else { Mode::Answer },
            counters: self.counters.clone(),
        }))
    }
}

#[derive(Default)]
struct FakeStore {
    snapshot: StoreSnapshot,
    ops: Mutex<Vec<StoreOp>>,
}

#[async_trait]
impl Store for FakeStore {
    async fn load_snapshot(&self) -> Result<StoreSnapshot, StoreError> {
        Ok(self.snapshot.clone())
    }
    async fn apply(&self, op: StoreOp) -> Result<(), StoreError> {
        self.ops
            .lock()
            .map_err(|_| StoreError("lock".into()))?
            .push(op);
        Ok(())
    }
}

fn stored(id: &str, position: u32) -> StoredProvider {
    StoredProvider {
        descriptor: descriptor(id),
        transport_url: format!("https://{id}.example.invalid/manifest.json"),
        enabled: true,
        position,
        scopes: None,
    }
}

async fn engine(providers: &[&str]) -> (Engine, EngineHandle, Arc<Counters>, Arc<FakeStore>) {
    let counters = Arc::new(Counters::default());
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot {
            providers: providers
                .iter()
                .zip(0..)
                .map(|(id, pos)| stored(id, pos))
                .collect(),
            ..StoreSnapshot::default()
        },
        ops: Mutex::new(Vec::new()),
    });
    let engine = Engine::builder()
        .store(store.clone())
        .factory(Arc::new(FakeFactory {
            counters: counters.clone(),
        }))
        .build()
        .await
        .expect("engine starts");
    let handle = engine.handle();
    (engine, handle, counters, store)
}

fn outcome(view: &View, provider: &str) -> Option<AddonOutcome> {
    let View::Search(v) = view else { return None };
    v.outcomes
        .iter()
        .find(|o| o.provider.as_str() == provider)
        .map(|o| o.outcome.clone())
}

#[tokio::test(start_paused = true)]
async fn search_end_to_end_with_deadline() {
    let (engine, handle, counters, _) = engine(&["stremio:a", "stremio:slow"]).await;
    let mut sub = handle.search("film");
    let done = |v: &View| matches!(v, View::Search(s) if s.complete);
    let view = sub.wait_until(done).await.expect("a complete view");

    assert!(matches!(
        outcome(&view, "stremio:a"),
        Some(AddonOutcome::Ok { count: 1, .. })
    ));
    assert!(matches!(
        outcome(&view, "stremio:slow"),
        Some(AddonOutcome::Failed {
            kind: FailureKind::Timeout {
                phase: Phase::Overall
            },
            ..
        })
    ));
    assert_eq!(
        counters.dropped_early.load(Ordering::SeqCst),
        1,
        "the slow fetch was cancelled"
    );

    let text = handle.explain(&sub);
    assert!(
        text.contains("Search \"film\"") && text.contains("timeout"),
        "{text}"
    );
    engine.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn dropping_a_subscription_cancels_its_work() {
    let (engine, handle, counters, _) = engine(&["stremio:slow"]).await;
    let sub = handle.search("film");
    while counters.started.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    drop(sub);
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(counters.dropped_early.load(Ordering::SeqCst), 1);
    engine.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn install_needs_confirmation_and_is_saved() {
    let (engine, handle, _, store) = engine(&[]).await;
    let preview = handle
        .install_addon("https://new.example.invalid/manifest.json")
        .await
        .expect("a preview");
    assert_eq!(preview.provider.as_str(), "stremio:new");

    let id = handle.confirm_install(&preview).await.expect("installed");
    let mut addons = handle.addons();
    let view = addons
        .wait_until(|v| matches!(v, View::Addons(a) if !a.providers.is_empty()))
        .await
        .expect("addons view");
    let View::Addons(a) = view.as_ref() else {
        panic!()
    };
    assert_eq!(a.providers.first().map(|p| p.id.clone()), Some(id));

    engine.shutdown().await;
    let ops = store.ops.lock().expect("lock");
    assert!(
        ops.iter()
            .any(|op| matches!(op, StoreOp::UpsertProvider(_))),
        "flushed on shutdown"
    );
}

#[tokio::test(start_paused = true)]
async fn bad_install_url_is_an_error() {
    let (engine, handle, _, _) = engine(&[]).await;
    let result = handle.install_addon("ftp://nope").await;
    assert!(result.is_err());
    engine.shutdown().await;
}

// ---- decorators ---------------------------------------------------------------------

/// Answers from a script: one entry per call, the last one repeats.
struct Scripted {
    descriptor: ProviderDescriptor,
    script: Vec<Result<usize, FailureKind>>,
    calls: AtomicUsize,
}

#[async_trait]
impl Provider for Scripted {
    fn descriptor(&self) -> &ProviderDescriptor {
        &self.descriptor
    }

    async fn fetch(&self, _req: ProviderRequest, _ctx: &RequestCtx) -> Answer {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let step = self.script.get(n).or(self.script.last()).cloned();
        match step {
            Some(Ok(count)) => {
                let items = (0..count)
                    .map(|i| MediaPreview {
                        media: MediaRef::new(ContentType::movie(), format!("tt{i}")),
                        title: format!("Film {i}"),
                        poster: None,
                        poster_shape: None,
                        year_text: None,
                        provider: self.descriptor.id.clone(),
                    })
                    .collect();
                Ok(Parsed::clean(ProviderResponse::Catalog(Page::from_items(
                    items, 0,
                ))))
            }
            Some(Err(kind)) => Err(ProviderError::new(kind, "scripted")),
            None => Err(ProviderError::new(FailureKind::Cancelled, "empty script")),
        }
    }
}

fn scripted(script: Vec<Result<usize, FailureKind>>) -> Arc<Scripted> {
    Arc::new(Scripted {
        descriptor: descriptor("stremio:s"),
        script,
        calls: AtomicUsize::new(0),
    })
}

fn catalog_request() -> ProviderRequest {
    ProviderRequest::Catalog {
        content_type: ContentType::movie(),
        catalog_id: "top".to_string(),
        extras: Default::default(),
    }
}

fn ctx() -> RequestCtx {
    RequestCtx {
        request_id: duckly_model::RequestId(1),
    }
}

#[tokio::test(start_paused = true)]
async fn retry_once_on_5xx_but_not_on_4xx() {
    let inner = scripted(vec![Err(FailureKind::HttpStatus(503)), Ok(2)]);
    let retry = Retry::new(inner.clone());
    assert!(retry.fetch(catalog_request(), &ctx()).await.is_ok());
    assert_eq!(inner.calls.load(Ordering::SeqCst), 2);

    let inner = scripted(vec![Err(FailureKind::HttpStatus(404)), Ok(2)]);
    let retry = Retry::new(inner.clone());
    assert!(retry.fetch(catalog_request(), &ctx()).await.is_err());
    assert_eq!(inner.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn cache_hits_and_stale_if_error() {
    let inner = scripted(vec![Ok(3), Err(FailureKind::HttpStatus(500))]);
    let cached = Cached::new(inner.clone(), CacheConfig::default());
    assert!(cached.fetch(catalog_request(), &ctx()).await.is_ok());
    assert!(cached.fetch(catalog_request(), &ctx()).await.is_ok());
    assert_eq!(
        inner.calls.load(Ordering::SeqCst),
        1,
        "second call is a cache hit"
    );

    tokio::time::advance(Duration::from_secs(601)).await;
    let stale = cached
        .fetch(catalog_request(), &ctx())
        .await
        .expect("stale answer");
    assert_eq!(inner.calls.load(Ordering::SeqCst), 2);
    assert!(stale.warnings.iter().any(|w| w.path == "$cache"));
}

#[tokio::test(start_paused = true)]
async fn traced_records_redacted_events() {
    let ring = Arc::new(RingTrace::new(2));
    let sink: Arc<dyn TraceSink> = ring.clone();
    let traced = Traced::new(
        scripted(vec![Ok(1), Ok(0), Err(FailureKind::HttpStatus(502))]),
        sink,
    );
    for _ in 0..3 {
        let _ = traced.fetch(catalog_request(), &ctx()).await;
    }
    let events = ring.recent(&ProviderId::new("stremio:s"));
    let outcomes: Vec<&str> = events.iter().map(|e| e.outcome.as_str()).collect();
    assert_eq!(
        outcomes,
        ["empty", "failed HttpStatus(502)"],
        "capacity 2 keeps the last two"
    );
}

#[tokio::test(start_paused = true)]
async fn a_subscription_is_a_stream() {
    use futures::StreamExt;
    let (engine, handle, _, _) = engine(&["stremio:a"]).await;
    let mut stream = Box::pin(handle.search("film").into_stream());
    let mut complete = None;
    while let Some(view) = stream.next().await {
        if matches!(view.as_ref(), View::Search(s) if s.complete) {
            complete = Some(view);
            break;
        }
    }
    let view = complete.expect("a complete view arrives on the stream");
    assert!(matches!(
        outcome(&view, "stremio:a"),
        Some(AddonOutcome::Ok { .. })
    ));
    engine.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn local_install_is_marked_and_shown() {
    let (engine, handle, _, _) = engine(&[]).await;
    let preview = handle
        .install_local_addon("http://nas.example.invalid:7000/manifest.json")
        .await
        .expect("a preview");
    assert!(preview.warnings.iter().any(|w| w.contains("local")));
    handle.confirm_install(&preview).await.expect("installed");
    let mut addons = handle.addons();
    let view = addons
        .wait_until(|v| matches!(v, View::Addons(a) if !a.providers.is_empty()))
        .await
        .expect("addons view");
    let View::Addons(a) = view.as_ref() else {
        panic!()
    };
    assert_eq!(a.providers.first().map(|p| p.local), Some(true));

    let remote_http = handle
        .install_addon("http://nas.example.invalid:7000/manifest.json")
        .await;
    assert!(remote_http.is_err(), "plain http needs the local flag");
    engine.shutdown().await;
}
