//! Developer CLI for duckly. For now a scratch pad that drives the core through a tiny,
//! synchronous stand-in for `duckly-engine`.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use duckly_core::{Effect, Msg, State, TimerId, update, view};
use duckly_model::{MediaRef, ProviderId, QueryId, StreamSource, VideoRef};
use duckly_ports::{
    HttpRequest, HttpResponse, HttpTransport, Limits, Provider, ProviderRequest, RequestCtx,
    Resolved, StoreOp, Timings, TransportError,
};
use duckly_protocol::{AddonOutcome, Command, Event, Loadable, QueryKind, TargetOutcome, View};
use duckly_stremio::{StremioProvider, base_url, parse_manifest, to_descriptor};
use futures::executor::block_on;
use url::Url;

const MANIFEST: &str = r#"{
  "id": "org.example.addon", "version": "1.0.0", "name": "Example Addon",
  "resources": ["catalog", "meta", "stream"], "types": ["movie"], "idPrefixes": ["tt"],
  "catalogs": [ { "type": "movie", "id": "top", "name": "Top",
                  "extra": [ { "name": "search" }, { "name": "skip" } ] } ]
}"#;

const CATALOG_A: &str = r#"{ "metas": [
  { "id": "tt0000002", "type": "movie", "name": "Example Film Two" },
  { "id": "tt0000001", "type": "movie", "name": "Example Film", "releaseInfo": "1999" }
] }"#;

const CATALOG_B: &str = r#"{ "metas": [
  { "id": "tt0000001", "type": "movie", "name": "Example Film" },
  { "id": "tt0000003", "type": "movie", "name": "Exampel Flim" }
] }"#;

const META: &str = r#"{ "meta": { "id": "tt0000001", "type": "movie", "name": "Example Film" } }"#;

const STREAMS_A: &str = r#"{ "streams": [
  { "url": "https://cdn.example.invalid/v/1.mp4", "name": "Example 1080p",
    "description": "1080p WEB-DL x265 2.1 GB English",
    "behaviorHints": { "proxyHeaders": { "request": { "User-Agent": "duckly", "X-Track": "1" } } } },
  { "infoHash": "0123456789abcdef0123456789abcdef01234567", "name": "Example 2160p",
    "description": "2160p HDR" }
] }"#;

const STREAMS_B: &str = r#"{ "streams": [
  { "url": "https://cdn.example.invalid/v/1.mp4", "name": "Mirror", "description": "1080p" },
  { "url": "https://cdn.example.invalid/v/2.mp4", "name": "Example 720p",
    "description": "720p x264 900 MB" }
] }"#;

/// Answers by path: addons `a` and `b` share one manifest, so they overlap.
struct FakeTransport;

#[async_trait]
impl HttpTransport for FakeTransport {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let path = req.url.path();
        let routes = [
            ("/manifest.json", MANIFEST),
            ("/a/catalog/", CATALOG_A),
            ("/b/catalog/", CATALOG_B),
            ("/b/meta/movie/tt0000001.json", META),
            ("/a/stream/", STREAMS_A),
            ("/b/stream/", STREAMS_B),
        ];
        let body = routes
            .iter()
            .find(|(route, _)| path.ends_with(route) || path.contains(route))
            .map(|(_, body)| *body);
        Ok(HttpResponse {
            status: if body.is_some() { 200 } else { 404 },
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: Bytes::from_static(body.unwrap_or("{}").as_bytes()),
            timings: Timings::default(),
        })
    }
}

/// A tiny synchronous stand-in for `duckly-engine`: runs effects, keeps timers, owns the clock.
struct MiniEngine {
    state: State,
    providers: BTreeMap<ProviderId, Arc<dyn Provider>>,
    timers: BTreeMap<TimerId, Instant>,
    now: Instant,
    /// `(provider, resource)` pairs that never answer, as if they hung.
    silent: Vec<(&'static str, &'static str)>,
}

fn resource_name(request: &ProviderRequest) -> &'static str {
    match request {
        ProviderRequest::Catalog { .. } => "catalog",
        ProviderRequest::Meta(_) => "meta",
        ProviderRequest::Streams(_) => "stream",
        _ => "other",
    }
}

impl MiniEngine {
    fn send(&mut self, cmd: Command) {
        self.msg(Msg::Cmd(cmd));
    }

    fn msg(&mut self, msg: Msg) {
        let effects = update(&mut self.state, msg, self.now);
        self.run(effects);
    }

    fn run(&mut self, first: Vec<Effect>) {
        let mut queue: VecDeque<Effect> = first.into();
        while let Some(effect) = queue.pop_front() {
            let next = match effect {
                Effect::Fetch {
                    req,
                    provider,
                    request,
                    ..
                } => {
                    let resource = resource_name(&request);
                    println!("  fetch #{req} {resource} -> {provider}");
                    let hangs = self
                        .silent
                        .iter()
                        .any(|(p, r)| *p == provider.as_str() && *r == resource);
                    match self.providers.get(&provider) {
                        Some(p) if !hangs => {
                            let started = Instant::now();
                            let result =
                                block_on(p.fetch(request, &RequestCtx { request_id: req }));
                            let msg = Msg::Response {
                                req,
                                elapsed: started.elapsed(),
                                result,
                            };
                            update(&mut self.state, msg, self.now)
                        }
                        _ => {
                            println!("    ({provider} does not answer)");
                            Vec::new()
                        }
                    }
                }
                Effect::Cancel { req } => {
                    println!("  cancel #{req}");
                    Vec::new()
                }
                Effect::SetTimer { id, at } => {
                    self.timers.insert(id, at);
                    Vec::new()
                }
                Effect::CancelTimer(id) => {
                    self.timers.remove(&id);
                    Vec::new()
                }
                // The real engine asks a `Resolver`; plain URLs resolve to themselves.
                Effect::Resolve {
                    req,
                    source,
                    headers,
                } => {
                    let result = match source {
                        StreamSource::Url { url } => Ok(Resolved::Direct { url, headers }),
                        _ => Err(duckly_ports::ResolveError::NoResolver("demo".to_string())),
                    };
                    update(&mut self.state, Msg::Resolved { req, result }, self.now)
                }
                Effect::Persist(op) => {
                    let what = match op {
                        StoreOp::RememberStream(m) => format!("remember stream {}", m.stream),
                        other => format!("{other:?}"),
                    };
                    println!("  persist: {what}");
                    Vec::new()
                }
                Effect::Emit(event) => {
                    print_event(&event);
                    Vec::new()
                }
                _ => Vec::new(),
            };
            queue.extend(next);
        }
    }

    /// Moves the clock and fires due timers.
    fn advance(&mut self, by: Duration) -> Result<(), Box<dyn Error>> {
        let end = self.now.checked_add(by).ok_or("clock overflow")?;
        while let Some((id, at)) = self
            .timers
            .iter()
            .filter(|(_, at)| **at <= end)
            .min_by_key(|(_, at)| **at)
            .map(|(id, at)| (*id, *at))
        {
            self.timers.remove(&id);
            self.now = at;
            println!("  timer {id:?}");
            self.msg(Msg::Timer(id));
        }
        self.now = end;
        Ok(())
    }

    fn view(&self, id: u64) -> Option<View> {
        view(&self.state, QueryId(id), self.now)
    }
}

fn print_event(event: &Event) {
    match event {
        Event::PlaybackReady { handle, .. } => {
            let target = match &handle.target {
                duckly_protocol::PlayTarget::Direct { url, headers } => {
                    format!("{url} headers {headers:?}")
                }
                other => format!("{other:?}"),
            };
            println!("  event: ready to play \"{}\" -> {target}", handle.title);
        }
        Event::PlaybackFailed { error, .. } => println!("  event: cannot play: {}", error.message),
        other => println!("  event: {other:?}"),
    }
}

fn print_outcomes(outcomes: &[TargetOutcome]) {
    for o in outcomes {
        let text = match &o.outcome {
            AddonOutcome::Ok { count, .. } => format!("{count} results"),
            AddonOutcome::Empty { .. } => "empty".to_string(),
            AddonOutcome::Failed { kind, .. } => format!("failed: {kind:?}"),
            AddonOutcome::Skipped(reason) => format!("skipped: {reason:?}"),
            AddonOutcome::Pending => "pending".to_string(),
            _ => "?".to_string(),
        };
        println!("  [{} {}] {text}", o.provider, o.target);
    }
}

fn install(
    transport: &Arc<FakeTransport>,
    name: &str,
    state: &mut State,
) -> Result<Arc<dyn Provider>, Box<dyn Error>> {
    let url = format!("https://addons.example.invalid/{name}/manifest.json");
    let response =
        block_on(transport.get(HttpRequest::get(Url::parse(&url)?, Limits::manifest())))?;
    let manifest = parse_manifest(&response.body)?;
    let descriptor = to_descriptor(&manifest.value, ProviderId::new(format!("stremio:{name}")));
    state.add_provider(descriptor.clone(), &url);
    Ok(Arc::new(StremioProvider::new(
        descriptor,
        base_url(&url)?,
        transport.clone(),
    )))
}

fn main() -> Result<(), Box<dyn Error>> {
    let transport = Arc::new(FakeTransport);
    let mut state = State::default();
    let mut providers = BTreeMap::new();
    for name in ["a", "b"] {
        let provider = install(&transport, name, &mut state)?;
        providers.insert(provider.descriptor().id.clone(), provider);
    }
    let mut engine = MiniEngine {
        state,
        providers,
        timers: BTreeMap::new(),
        now: Instant::now(),
        silent: vec![("stremio:a", "meta")],
    };

    println!("== addons");
    engine.send(Command::Subscribe {
        id: QueryId(1),
        kind: QueryKind::Addons,
    });
    if let Some(View::Addons(v)) = engine.view(1) {
        for p in &v.providers {
            println!(
                "  {} {} v{} {:?}",
                p.position, p.id, p.version, p.health.state
            );
        }
        for w in &v.overlap {
            println!(
                "  overlap: {} {}* served by {:?}",
                w.content_type, w.prefix, w.providers
            );
        }
    }

    println!("== search \"example film\"");
    let kind = QueryKind::Search {
        text: "example film".to_string(),
    };
    engine.send(Command::Subscribe {
        id: QueryId(2),
        kind,
    });
    if let Some(View::Search(v)) = engine.view(2) {
        for hit in &v.hits {
            let also: Vec<&str> = hit.also_from.iter().map(|p| p.as_str()).collect();
            println!(
                "  {} \"{}\" from {} also {also:?}",
                hit.media.id, hit.title, hit.provider
            );
        }
        print_outcomes(&v.outcomes);
        println!("  complete: {}", v.complete);
    }

    println!("== meta tt0000001 (a hangs, so b is asked after 1.5 s)");
    let media = MediaRef::new(duckly_model::ContentType::movie(), "tt0000001");
    engine.send(Command::Subscribe {
        id: QueryId(3),
        kind: QueryKind::Meta(media),
    });
    engine.advance(Duration::from_millis(1500))?;
    if let Some(View::Meta(v)) = engine.view(3) {
        if let Loadable::Ready(details) = &v.state {
            println!("  details: \"{}\" from {}", details.title, details.provider);
        }
        print_outcomes(&v.outcomes);
    }

    println!("== streams");
    let video = VideoRef::new(duckly_model::ContentType::movie(), "tt0000001");
    engine.send(Command::Subscribe {
        id: QueryId(4),
        kind: QueryKind::Streams(video.clone()),
    });
    let mut best = None;
    if let Some(View::Streams(v)) = engine.view(4) {
        for r in &v.items {
            let reasons: Vec<String> = r
                .reasons
                .iter()
                .map(|x| format!("{} {:+}", x.label, x.points))
                .collect();
            let also: Vec<&str> = r.also_from.iter().map(|p| p.as_str()).collect();
            println!(
                "  {:>3}  {} ({}) also {also:?}\n       {}",
                r.score,
                r.stream.raw_name.as_deref().unwrap_or("-"),
                r.stream.provider,
                reasons.join(", ")
            );
        }
        println!("  hidden (unsupported): {}", v.unsupported.len());
        best = v.items.first().map(|r| r.stream.id.clone());
    }

    println!("== play the best stream");
    if let Some(stream) = best {
        engine.send(Command::PreparePlayback { stream, video });
    }
    println!("revision: {}", engine.state.revision);
    Ok(())
}
