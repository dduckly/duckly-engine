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

    async fn fetch(&self, req: ProviderRequest, _ctx: &RequestCtx) -> Answer {
        self.counters.started.fetch_add(1, Ordering::SeqCst);
        if let ProviderRequest::Streams(video) = req {
            let mut candidate = stream_candidate(&self.descriptor.id);
            if video.id == "tt-torrent" {
                candidate.source = duckly_model::StreamSource::Torrent {
                    info_hash: "0123456789abcdef0123456789abcdef01234567".to_string(),
                    file_idx: None,
                    sources: Vec::new(),
                };
            }
            return Ok(Parsed::clean(ProviderResponse::Streams(vec![candidate])));
        }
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
        description: None,
        logo: None,
        kind: ProviderKind::StremioAddon,
        capabilities: vec![
            Capability {
                resource: ResourceKind::Catalog,
                types: vec![ContentType::movie()],
                id_prefixes: None,
            },
            Capability {
                resource: ResourceKind::Stream,
                types: vec![ContentType::movie()],
                id_prefixes: None,
            },
        ],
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

struct PngTransport;

#[async_trait]
impl duckly_ports::HttpTransport for PngTransport {
    async fn get(
        &self,
        _req: duckly_ports::HttpRequest,
    ) -> Result<duckly_ports::HttpResponse, duckly_ports::TransportError> {
        Ok(duckly_ports::HttpResponse {
            status: 200,
            headers: vec![("content-type".to_string(), "image/jpeg".to_string())],
            body: duckly_ports::Bytes::from_static(b"\xff\xd8jpeg"),
            timings: duckly_ports::Timings::default(),
        })
    }
}

#[tokio::test]
async fn the_handle_fetches_images_through_the_configured_transport() {
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot::default(),
        ops: Mutex::new(Vec::new()),
    });
    let factory = Arc::new(FakeFactory {
        counters: Arc::new(Counters::default()),
    });
    let url = duckly_model::Url::parse("https://img.example.invalid/p.jpg").expect("url");

    let without = Engine::builder()
        .store(store.clone())
        .factory(factory.clone())
        .build()
        .await
        .expect("engine starts");
    let error = without
        .handle()
        .fetch_image(&url)
        .await
        .expect_err("no transport");
    assert_eq!(error.code, duckly_protocol::ErrorCode::Unsupported);
    without.shutdown().await;

    let with = Engine::builder()
        .store(store)
        .factory(factory)
        .transport(Arc::new(PngTransport))
        .build()
        .await
        .expect("engine starts");
    let bytes = with.handle().fetch_image(&url).await.expect("an image");
    assert_eq!(bytes.as_ref(), b"\xff\xd8jpeg");
    with.shutdown().await;
}

// ---- playback through the gateway slot ----------------------------------------------

fn stream_candidate(provider: &ProviderId) -> duckly_model::StreamCandidate {
    let url = Url::parse("https://v.example.invalid/archive").expect("url");
    duckly_model::StreamCandidate {
        id: duckly_model::StreamId::new("s1"),
        provider: provider.clone(),
        source: duckly_model::StreamSource::Url { url },
        raw_name: Some("1080p".to_string()),
        raw_title: None,
        attrs: duckly_model::StreamAttrs::default(),
        hints: duckly_model::StreamHints::default(),
        embedded_subtitles: Vec::new(),
    }
}

struct NoBytes;

#[async_trait]
impl duckly_ports::ByteSource for NoBytes {
    fn len(&self) -> Option<u64> {
        Some(0)
    }
    async fn read_at(&self, _: u64, _: usize) -> std::io::Result<duckly_ports::Bytes> {
        Ok(duckly_ports::Bytes::new())
    }
}

/// Resolves every source to bytes, like an archive or torrent resolver would.
struct BytesResolver;

#[async_trait]
impl duckly_ports::Resolver for BytesResolver {
    fn can_resolve(&self, _src: &duckly_model::StreamSource) -> bool {
        true
    }
    fn source_kinds(&self) -> &'static [&'static str] {
        &["torrent"]
    }
    async fn resolve(
        &self,
        _src: &duckly_model::StreamSource,
        _ctx: &duckly_ports::ResolveCtx,
    ) -> Result<duckly_ports::Resolved, duckly_ports::ResolveError> {
        Ok(duckly_ports::Resolved::Bytes(Arc::new(NoBytes)))
    }
}

/// Publishes everything as session `g1` and records which sessions were closed.
#[derive(Default)]
struct LoopbackGateway {
    closed: Mutex<Vec<String>>,
}

#[async_trait]
impl duckly_ports::GatewayPort for LoopbackGateway {
    async fn publish(
        &self,
        _src: Arc<dyn duckly_ports::ByteSource>,
        _meta: duckly_ports::GatewayMeta,
    ) -> Result<duckly_ports::Published, duckly_ports::GatewayError> {
        Ok(duckly_ports::Published {
            url: Url::parse("http://127.0.0.1:11470/s/1").expect("url"),
            session: "g1".to_string(),
        })
    }

    async fn close(&self, session: &str) {
        self.closed.lock().expect("lock").push(session.to_string());
    }
}

async fn play_bytes(
    gateway: Option<Arc<dyn duckly_ports::GatewayPort>>,
) -> Result<crate::Playback, duckly_protocol::ApiError> {
    play_bytes_and(gateway, false).await
}

/// Prepares a bytes-only stream; with `end` the player then reports the end.
async fn play_bytes_and(
    gateway: Option<Arc<dyn duckly_ports::GatewayPort>>,
    end: bool,
) -> Result<crate::Playback, duckly_protocol::ApiError> {
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot {
            providers: vec![stored("stremio:a", 0)],
            ..StoreSnapshot::default()
        },
        ops: Mutex::new(Vec::new()),
    });
    let mut builder = Engine::builder()
        .store(store)
        .factory(Arc::new(FakeFactory {
            counters: Arc::new(Counters::default()),
        }))
        .resolver(Arc::new(BytesResolver));
    if let Some(gateway) = gateway {
        builder = builder.gateway(gateway);
    }
    let engine = builder.build().await.expect("engine starts");
    let handle = engine.handle();
    let video = duckly_model::VideoRef::new(ContentType::movie(), "tt0000001");
    let mut sub = handle.streams(video.clone());
    sub.wait_until(|v| matches!(v, View::Streams(s) if !s.items.is_empty()))
        .await
        .expect("a stream");
    let result = handle
        .prepare_playback(duckly_model::StreamId::new("s1"), video)
        .await;
    drop(sub);
    if end {
        handle
            .report(duckly_protocol::PlayerReport::Ended)
            .await
            .expect("engine runs");
        // `close` runs on its own task; give it a moment.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    engine.shutdown().await;
    result
}

#[tokio::test]
async fn bytes_play_through_the_configured_gateway() {
    let playback = play_bytes(Some(Arc::new(LoopbackGateway::default())))
        .await
        .expect("playable");
    let crate::Playback::Play(handle) = playback else {
        panic!("a play handle")
    };
    assert!(matches!(
        handle.target,
        duckly_protocol::PlayTarget::Gateway { ref url, .. } if url.host_str() == Some("127.0.0.1")
    ));
}

#[tokio::test]
async fn bytes_without_a_gateway_need_one() {
    let error = play_bytes(None).await.expect_err("no gateway");
    assert_eq!(
        error.unsupported,
        Some(duckly_model::Unsupported::NeedsGateway)
    );
}

#[tokio::test]
async fn the_gateway_session_is_closed_when_playback_ends() {
    let gateway = Arc::new(LoopbackGateway::default());
    play_bytes_and(Some(gateway.clone()), true)
        .await
        .expect("playable");
    assert_eq!(
        *gateway.closed.lock().expect("lock"),
        vec!["g1".to_string()]
    );
}

/// Claims torrents and says so, like `duckly-torrent`'s resolver.
struct TorrentKinds;

#[async_trait]
impl duckly_ports::Resolver for TorrentKinds {
    fn can_resolve(&self, src: &duckly_model::StreamSource) -> bool {
        matches!(src, duckly_model::StreamSource::Torrent { .. })
    }
    fn source_kinds(&self) -> &'static [&'static str] {
        &["torrent"]
    }
    async fn resolve(
        &self,
        _src: &duckly_model::StreamSource,
        _ctx: &duckly_ports::ResolveCtx,
    ) -> Result<duckly_ports::Resolved, duckly_ports::ResolveError> {
        Err(duckly_ports::ResolveError::Failed(
            "not in this test".to_string(),
        ))
    }
}

/// (playable, unsupported) counts for a torrent-only stream list.
async fn torrent_listing(with_resolver: bool) -> (usize, usize) {
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot {
            providers: vec![stored("stremio:a", 0)],
            ..StoreSnapshot::default()
        },
        ops: Mutex::new(Vec::new()),
    });
    let mut builder = Engine::builder()
        .store(store)
        .factory(Arc::new(FakeFactory {
            counters: Arc::new(Counters::default()),
        }));
    if with_resolver {
        builder = builder.resolver(Arc::new(TorrentKinds));
    }
    let engine = builder.build().await.expect("engine starts");
    let video = duckly_model::VideoRef::new(ContentType::movie(), "tt-torrent");
    let mut sub = engine.handle().streams(video);
    let view = sub
        .wait_until(|v| matches!(v, View::Streams(s) if s.complete))
        .await
        .expect("streams");
    let View::Streams(s) = view.as_ref() else {
        panic!()
    };
    let counts = (s.items.len(), s.unsupported.len());
    drop(sub);
    engine.shutdown().await;
    counts
}

#[tokio::test]
async fn the_builder_tells_the_core_which_sources_resolvers_play() {
    assert_eq!(torrent_listing(false).await, (0, 1));
    assert_eq!(torrent_listing(true).await, (1, 0));
}

// ---- downloads ----------------------------------------------------------------------

#[derive(Default)]
struct FakeDownloads {
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl duckly_ports::Downloads for FakeDownloads {
    fn folder(&self) -> Option<std::path::PathBuf> {
        Some(std::path::PathBuf::from("/data/torrents"))
    }

    async fn shutdown(&self) {
        self.calls
            .lock()
            .expect("lock")
            .push("shutdown".to_string());
    }

    async fn list(&self) -> Vec<duckly_model::DownloadInfo> {
        let film = duckly_model::DownloadInfo {
            id: "abc".to_string(),
            title: Some("Film".to_string()),
            name: None,
            size: 10,
            downloaded: 5,
            uploaded: 0,
            complete: false,
            kept: true,
            seeding: false,
            paused: false,
            watching: true,
            activity: duckly_model::DownloadActivity {
                peers: 3,
                read_at: Some(4),
                ..Default::default()
            },
            video: None,
        };
        let other = duckly_model::DownloadInfo {
            id: "def".to_string(),
            title: Some("Other".to_string()),
            watching: false,
            kept: false,
            activity: Default::default(),
            ..film.clone()
        };
        vec![film, other]
    }
    async fn set_keep(&self, id: &str, keep: bool) -> Result<(), duckly_ports::DownloadError> {
        self.calls
            .lock()
            .expect("lock")
            .push(format!("keep {id} {keep}"));
        Ok(())
    }
    async fn set_seeding(&self, id: &str, _on: bool) -> Result<(), duckly_ports::DownloadError> {
        Err(if id == "abc" {
            duckly_ports::DownloadError::NotKept
        } else {
            duckly_ports::DownloadError::Failed("disk full".to_string())
        })
    }
    async fn remove(&self, id: &str) -> Result<(), duckly_ports::DownloadError> {
        self.calls
            .lock()
            .expect("lock")
            .push(format!("remove {id}"));
        Ok(())
    }

    async fn set_paused(&self, id: &str, paused: bool) -> Result<(), duckly_ports::DownloadError> {
        self.calls
            .lock()
            .expect("lock")
            .push(format!("paused {id} {paused}"));
        Ok(())
    }

    async fn source(
        &self,
        id: &str,
    ) -> Result<duckly_ports::DownloadSource, duckly_ports::DownloadError> {
        if id != "abc" {
            return Err(duckly_ports::DownloadError::NotFound);
        }
        Ok(duckly_ports::DownloadSource {
            source: duckly_model::StreamSource::Torrent {
                info_hash: "abc".to_string(),
                file_idx: Some(0),
                sources: Vec::new(),
            },
            video: Some(duckly_model::VideoRef::new(ContentType::movie(), "tt7")),
            title: Some("Film".to_string()),
            kept: true,
        })
    }
}

async fn engine_with(downloads: Option<Arc<FakeDownloads>>) -> Engine {
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot::default(),
        ops: Mutex::new(Vec::new()),
    });
    let mut builder = Engine::builder()
        .store(store)
        .factory(Arc::new(FakeFactory {
            counters: Arc::new(Counters::default()),
        }));
    if let Some(d) = downloads {
        builder = builder.downloads(d);
    }
    builder.build().await.expect("engine starts")
}

#[tokio::test]
async fn without_a_downloads_backend_there_is_nothing_to_manage() {
    let engine = engine_with(None).await;
    let h = engine.handle();
    assert!(h.downloads().await.is_empty());
    assert_eq!(h.download_folder(), None);
    let error = h.set_keep("abc", true).await.expect_err("nothing to keep");
    assert_eq!(error.code, duckly_protocol::ErrorCode::InvalidInput);
    engine.shutdown().await;
}

#[tokio::test]
async fn the_handle_passes_downloads_through_and_maps_errors() {
    let fake = Arc::new(FakeDownloads::default());
    let engine = engine_with(Some(fake.clone())).await;
    let h = engine.handle();
    let list = h.downloads().await;
    assert_eq!(list.first().and_then(|d| d.title.as_deref()), Some("Film"));
    assert_eq!(
        h.download_folder(),
        Some(std::path::PathBuf::from("/data/torrents"))
    );
    h.set_keep("abc", false).await.expect("ok");
    h.remove_download("abc").await.expect("ok");
    assert_eq!(
        *fake.calls.lock().expect("lock"),
        ["keep abc false", "remove abc"]
    );

    let not_kept = h.set_seeding("abc", true).await.expect_err("not kept");
    assert_eq!(not_kept.code, duckly_protocol::ErrorCode::InvalidInput);
    assert!(not_kept.message.contains("kept"));
    let failed = h.set_seeding("other", true).await.expect_err("failed");
    assert_eq!(failed.code, duckly_protocol::ErrorCode::ProviderFailed);
    engine.shutdown().await;
}

#[tokio::test]
async fn explain_playback_shows_only_the_download_being_watched() {
    let engine = engine_with(Some(Arc::new(FakeDownloads::default()))).await;
    let text = engine.handle().explain_playback().await;
    assert!(text.contains("Download \"Film\" (abc)"), "{text}");
    assert!(
        text.contains("3 connected") && text.contains("player at  4 B"),
        "{text}"
    );
    assert!(!text.contains("Other"), "{text}");
    engine.shutdown().await;

    let engine = engine_with(None).await;
    let text = engine.handle().explain_playback().await;
    assert!(text.contains("nothing is downloading"), "{text}");
    engine.shutdown().await;
}

#[tokio::test]
async fn continue_watching_comes_through_the_handle_and_saves_carry_a_time() {
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot {
            providers: vec![stored("stremio:a", 0)],
            ..StoreSnapshot::default()
        },
        ops: Mutex::new(Vec::new()),
    });
    let engine = Engine::builder()
        .store(store.clone())
        .factory(Arc::new(FakeFactory {
            counters: Arc::new(Counters::default()),
        }))
        .resolver(Arc::new(BytesResolver))
        .gateway(Arc::new(LoopbackGateway::default()))
        .build()
        .await
        .expect("engine starts");
    let handle = engine.handle();
    let video = duckly_model::VideoRef::new(ContentType::movie(), "tt0000001");
    let mut streams = handle.streams(video.clone());
    streams
        .wait_until(|v| matches!(v, View::Streams(s) if !s.items.is_empty()))
        .await
        .expect("a stream");
    handle
        .prepare_playback(duckly_model::StreamId::new("s1"), video.clone())
        .await
        .expect("playable");
    handle
        .report(duckly_protocol::PlayerReport::Position {
            position_ms: 42_000,
            duration_ms: Some(100_000),
        })
        .await
        .expect("engine runs");

    let mut watching = handle.continue_watching();
    let view = watching
        .wait_until(|v| matches!(v, View::Continue(c) if !c.items.is_empty()))
        .await
        .expect("an item");
    let View::Continue(view) = view.as_ref() else {
        panic!("a continue view")
    };
    assert_eq!(view.items[0].video, video);
    assert_eq!(view.items[0].position_ms, 42_000);

    drop((streams, watching));
    engine.shutdown().await;
    let ops = store.ops.lock().expect("lock");
    let saves: Vec<&duckly_ports::Progress> = ops
        .iter()
        .filter_map(|op| match op {
            StoreOp::UpsertProgress(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(!saves.is_empty(), "progress was saved");
    assert!(
        saves.iter().all(|p| p.updated_at.is_some_and(|t| t.0 > 0)),
        "the engine stamps every save"
    );
}

#[tokio::test]
async fn preferences_go_through_the_handle_and_are_saved() {
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot::default(),
        ops: Mutex::new(Vec::new()),
    });
    let engine = Engine::builder()
        .store(store.clone())
        .factory(Arc::new(FakeFactory {
            counters: Arc::new(Counters::default()),
        }))
        .build()
        .await
        .expect("engine starts");
    let handle = engine.handle();
    let mut prefs = handle.preferences();
    let wanted = duckly_model::Preferences {
        quality: Some(duckly_model::Resolution::P1080),
        ..duckly_model::Preferences::default()
    };
    handle
        .set_preferences(wanted.clone())
        .await
        .expect("engine runs");
    prefs
        .wait_until(|v| matches!(v, View::Preferences(p) if *p == wanted))
        .await
        .expect("the view follows");
    drop(prefs);
    engine.shutdown().await;
    let ops = store.ops.lock().expect("lock");
    assert!(ops.contains(&StoreOp::SetPreferences(wanted)));
}

#[tokio::test]
async fn the_library_goes_through_the_handle_and_saves_carry_a_time() {
    let store = Arc::new(FakeStore {
        snapshot: StoreSnapshot::default(),
        ops: Mutex::new(Vec::new()),
    });
    let engine = Engine::builder()
        .store(store.clone())
        .factory(Arc::new(FakeFactory {
            counters: Arc::new(Counters::default()),
        }))
        .build()
        .await
        .expect("engine starts");
    let handle = engine.handle();
    let mut library = handle.library();
    let media = MediaRef::new(ContentType::movie(), "tt1");
    handle
        .library_add(media.clone())
        .await
        .expect("engine runs");
    library
        .wait_until(|v| matches!(v, View::Library(l) if l.items.len() == 1))
        .await
        .expect("the view follows");
    handle.library_remove(media).await.expect("engine runs");
    library
        .wait_until(|v| matches!(v, View::Library(l) if l.items.is_empty()))
        .await
        .expect("and again");
    drop(library);
    engine.shutdown().await;
    let ops = store.ops.lock().expect("lock");
    assert!(ops.iter().any(|op| matches!(
        op,
        StoreOp::LibraryAdd(item) if item.added_at.is_some_and(|t| t.0 > 0)
    )));
    assert!(ops.iter().any(|op| matches!(op, StoreOp::LibraryRemove(_))));
}

#[tokio::test]
async fn a_download_plays_again_through_the_gateway_and_counts_for_continue_watching() {
    let fake = Arc::new(FakeDownloads::default());
    let gateway = Arc::new(LoopbackGateway::default());
    let engine = Engine::builder()
        .store(Arc::new(FakeStore {
            snapshot: StoreSnapshot::default(),
            ops: Mutex::new(Vec::new()),
        }))
        .factory(Arc::new(FakeFactory {
            counters: Arc::new(Counters::default()),
        }))
        .resolver(Arc::new(BytesResolver))
        .gateway(gateway.clone())
        .downloads(fake.clone())
        .build()
        .await
        .expect("engine starts");
    let h = engine.handle();

    let crate::Playback::Play(handle) = h.play_download("abc").await.expect("plays") else {
        panic!("a gateway playback")
    };
    assert!(matches!(
        handle.target,
        duckly_protocol::PlayTarget::Gateway { .. }
    ));
    assert_eq!(handle.title, "Film");

    h.report(duckly_protocol::PlayerReport::Position {
        position_ms: 9_000,
        duration_ms: Some(100_000),
    })
    .await
    .expect("engine runs");
    let mut watching = h.continue_watching();
    let view = watching
        .wait_until(|v| matches!(v, View::Continue(c) if !c.items.is_empty()))
        .await
        .expect("an item");
    let View::Continue(view) = view.as_ref() else {
        panic!("continue")
    };
    assert_eq!(view.items[0].video.id, "tt7");

    h.report(duckly_protocol::PlayerReport::Stopped)
        .await
        .expect("engine runs");
    let error = h.play_download("nope").await.expect_err("no such download");
    assert_eq!(error.code, duckly_protocol::ErrorCode::InvalidInput);

    h.set_paused("abc", true).await.expect("paused");
    h.resume_all().await.expect("all go on");
    let calls = fake.calls.lock().expect("lock").clone();
    assert!(calls.contains(&"paused abc true".to_string()), "{calls:?}");
    drop(watching);
    engine.shutdown().await;
    assert_eq!(
        *gateway.closed.lock().expect("lock"),
        ["g1"],
        "Stopped closes it"
    );
}

#[tokio::test]
async fn shutting_down_lets_downloads_save_their_state() {
    let fake = Arc::new(FakeDownloads::default());
    let engine = engine_with(Some(fake.clone())).await;
    assert!(fake.calls.lock().expect("lock").is_empty());
    engine.shutdown().await;
    assert_eq!(*fake.calls.lock().expect("lock"), ["shutdown"]);
}
