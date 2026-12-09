//! Scenario tests (spec 15.3). `Harness` drives `update` directly with a manual clock.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use duckly_model::{
    Capability, CatalogDescriptor, ContentType, ExtraDef, FailureKind, LangTag, MediaDetails,
    MediaPreview, MediaRef, Page, Parsed, Phase, Preferences, ProviderDescriptor, ProviderFlags,
    ProviderId, ProviderKind, QueryId, RequestId, Resolution, ResourceKind, StreamAttrs,
    StreamCandidate, StreamHints, StreamId, StreamSource, SubtitleCandidate, Unsupported, Url,
    VideoRef,
};
use duckly_ports::{
    ByteSource, ProviderError, ProviderRequest, ProviderResponse, Resolved, StoreOp,
};
use duckly_protocol::{
    AddonOutcome, Command, Event, Loadable, PlayTarget, PlayerReport, QueryKind, SkipReason, View,
};

use crate::{BreakerState, CallResult, Effect, Msg, State, TimerId, update, view};
use duckly_protocol::Level;

type Answer = Result<Parsed<ProviderResponse>, ProviderError>;

struct Harness {
    state: State,
    now: Instant,
    timers: BTreeMap<TimerId, Instant>,
}

impl Harness {
    fn new() -> Self {
        Self {
            state: State::default(),
            now: Instant::now(),
            timers: BTreeMap::new(),
        }
    }

    fn with(mut self, desc: ProviderDescriptor) -> Self {
        let url = format!("https://{}.example.invalid/manifest.json", desc.id);
        self.state.add_provider(desc, &url);
        self
    }

    fn track(&mut self, effects: &[Effect]) {
        for e in effects {
            match e {
                Effect::SetTimer { id, at } => {
                    self.timers.insert(*id, *at);
                }
                Effect::CancelTimer(id) => {
                    self.timers.remove(id);
                }
                _ => {}
            }
        }
    }

    fn msg(&mut self, msg: Msg) -> Vec<Effect> {
        let fx = update(&mut self.state, msg, self.now);
        self.track(&fx);
        fx
    }

    fn send(&mut self, cmd: Command) -> Vec<Effect> {
        self.msg(Msg::Cmd(cmd))
    }

    fn respond(&mut self, req: RequestId, result: Answer) -> Vec<Effect> {
        self.msg(Msg::Response {
            req,
            elapsed: Duration::from_millis(100),
            result,
        })
    }

    /// Moves the clock, firing due timers in order.
    fn advance(&mut self, by: Duration) -> Vec<Effect> {
        let end = self.now + by;
        let mut all = Vec::new();
        loop {
            let due = self
                .timers
                .iter()
                .filter(|(_, at)| **at <= end)
                .min_by_key(|(_, at)| **at)
                .map(|(id, at)| (*id, *at));
            let Some((id, at)) = due else { break };
            self.timers.remove(&id);
            self.now = at;
            all.extend(self.msg(Msg::Timer(id)));
        }
        self.now = end;
        all
    }

    fn view(&self, id: u64) -> View {
        view(&self.state, QueryId(id), self.now).expect("query exists")
    }
}

// ---- builders -----------------------------------------------------------------------

fn movie() -> ContentType {
    ContentType::movie()
}

fn cap(resource: ResourceKind, prefixes: Option<&[&str]>) -> Capability {
    Capability {
        resource,
        types: vec![movie(), ContentType::series()],
        id_prefixes: prefixes.map(|p| p.iter().map(|s| s.to_string()).collect()),
    }
}

fn desc(id: &str, caps: Vec<Capability>, catalogs: Vec<CatalogDescriptor>) -> ProviderDescriptor {
    ProviderDescriptor {
        id: ProviderId::new(id),
        name: id.to_uppercase(),
        version: "1.0.0".to_string(),
        description: None,
        logo: None,
        kind: ProviderKind::StremioAddon,
        capabilities: caps,
        catalogs,
        flags: ProviderFlags::default(),
    }
}

fn searchable(id: &str) -> ProviderDescriptor {
    let catalog = CatalogDescriptor::new("top", movie(), "Top", vec![ExtraDef::optional("search")]);
    desc(id, vec![cap(ResourceKind::Catalog, None)], vec![catalog])
}

fn full(id: &str) -> ProviderDescriptor {
    let catalog = CatalogDescriptor::new("top", movie(), "Top", vec![ExtraDef::optional("skip")]);
    desc(
        id,
        vec![
            cap(ResourceKind::Catalog, None),
            cap(ResourceKind::Meta, Some(&["tt"])),
            cap(ResourceKind::Stream, Some(&["tt"])),
            cap(ResourceKind::Subtitles, Some(&["tt"])),
        ],
        vec![catalog],
    )
}

fn preview(provider: &str, id: &str) -> MediaPreview {
    MediaPreview {
        media: MediaRef::new(movie(), id),
        title: format!("Film {id}"),
        poster: None,
        poster_shape: None,
        year_text: None,
        provider: ProviderId::new(provider),
    }
}

fn catalog(provider: &str, ids: &[&str], skip: u32) -> Answer {
    let items = ids.iter().map(|id| preview(provider, id)).collect();
    Ok(Parsed::clean(ProviderResponse::Catalog(Page::from_items(
        items, skip,
    ))))
}

fn fail(kind: FailureKind) -> Answer {
    Err(ProviderError::new(kind, "test"))
}

fn fetches(fx: &[Effect]) -> Vec<(RequestId, String, ProviderRequest)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Fetch {
                req,
                provider,
                request,
                ..
            } => Some((*req, provider.as_str().to_string(), request.clone())),
            _ => None,
        })
        .collect()
}

fn req_for(fx: &[Effect], provider: &str) -> RequestId {
    fetches(fx)
        .into_iter()
        .find(|(_, p, _)| p == provider)
        .map(|(r, _, _)| r)
        .expect("a fetch for the provider")
}

fn search(text: &str) -> QueryKind {
    QueryKind::Search {
        text: text.to_string(),
    }
}

fn subscribe(id: u64, kind: QueryKind) -> Command {
    Command::Subscribe {
        id: QueryId(id),
        kind,
    }
}

fn outcome_of(view: &View, provider: &str) -> AddonOutcome {
    let outcomes = match view {
        View::Search(v) => &v.outcomes,
        View::Meta(v) => &v.outcomes,
        View::Streams(v) => &v.outcomes,
        View::Subtitles(v) => &v.outcomes,
        _ => panic!("view without outcomes"),
    };
    outcomes
        .iter()
        .find(|o| o.provider.as_str() == provider)
        .map(|o| o.outcome.clone())
        .expect("outcome for provider")
}

fn open_breaker(h: &mut Harness, provider: &str, resource: ResourceKind) {
    let cfg = h.state.cfg.breaker.clone();
    let health = h.state.health.entry(ProviderId::new(provider)).or_default();
    for _ in 0..cfg.consecutive {
        let kind = FailureKind::HttpStatus(500);
        health.record(
            &resource,
            CallResult::Failure,
            None,
            Some(&kind),
            h.now,
            &cfg,
        );
    }
}

// ---- search -------------------------------------------------------------------------

#[test]
fn search_reports_every_kind_of_outcome() {
    let not_eligible = desc("e", vec![cap(ResourceKind::Stream, None)], vec![]);
    let mut h = Harness::new()
        .with(searchable("a"))
        .with(searchable("b"))
        .with(searchable("c"))
        .with(searchable("d"))
        .with(not_eligible);
    open_breaker(&mut h, "d", ResourceKind::Catalog);

    let fx = h.send(subscribe(1, search("film")));
    assert_eq!(fetches(&fx).len(), 3, "d is resting, e has no search");
    let slow = req_for(&fx, "b");
    h.respond(req_for(&fx, "a"), catalog("a", &["tt0000001"], 0));
    h.respond(req_for(&fx, "c"), fail(FailureKind::HttpStatus(503)));

    let View::Search(v) = h.view(1) else { panic!() };
    assert_eq!(v.hits.len(), 1);
    assert!(!v.complete);
    let hit = v.hits.first().expect("a hit");
    assert_eq!(
        (hit.catalog_id.as_str(), hit.catalog_name.as_str()),
        ("top", "Top"),
        "a hit names the catalog it came from"
    );

    let fx = h.advance(Duration::from_secs(8));
    assert!(fx.contains(&Effect::Cancel { req: slow }));
    let v = h.view(1);
    assert!(matches!(
        outcome_of(&v, "a"),
        AddonOutcome::Ok { count: 1, .. }
    ));
    assert!(matches!(
        outcome_of(&v, "b"),
        AddonOutcome::Failed {
            kind: FailureKind::Timeout {
                phase: Phase::Overall
            },
            ..
        }
    ));
    assert!(matches!(
        outcome_of(&v, "c"),
        AddonOutcome::Failed {
            kind: FailureKind::HttpStatus(503),
            ..
        }
    ));
    assert_eq!(
        outcome_of(&v, "d"),
        AddonOutcome::Skipped(SkipReason::CircuitOpen)
    );
    assert!(matches!(
        outcome_of(&v, "e"),
        AddonOutcome::Skipped(SkipReason::NotEligible(_))
    ));
    let View::Search(v) = v else { panic!() };
    assert!(v.complete);
}

#[test]
fn deadline_cancels_the_slow_provider() {
    let mut h = Harness::new().with(searchable("a")).with(searchable("b"));
    let fx = h.send(subscribe(1, search("film")));
    let rb = req_for(&fx, "b");
    h.respond(req_for(&fx, "a"), catalog("a", &["tt0000001"], 0));
    let fx = h.advance(Duration::from_secs(8));
    assert!(fx.contains(&Effect::Cancel { req: rb }));
    let View::Search(v) = h.view(1) else { panic!() };
    assert!(v.complete);
}

#[test]
fn unsubscribe_cancels_and_drops_late_answers() {
    let mut h = Harness::new().with(searchable("a")).with(searchable("b"));
    let fx = h.send(subscribe(1, search("film")));
    let (ra, rb) = (req_for(&fx, "a"), req_for(&fx, "b"));
    let fx = h.send(Command::Unsubscribe(QueryId(1)));
    assert!(fx.contains(&Effect::Cancel { req: ra }));
    assert!(fx.contains(&Effect::Cancel { req: rb }));
    assert!(fx.contains(&Effect::CancelTimer(TimerId::Deadline(QueryId(1)))));
    let late = h.respond(ra, catalog("a", &["tt1"], 0));
    assert!(late.is_empty());
    assert!(h.state.inflight.is_empty());
}

#[test]
fn stale_answer_does_not_leak_into_a_new_query() {
    let mut h = Harness::new().with(searchable("a"));
    let fx = h.send(subscribe(1, search("old")));
    let old = req_for(&fx, "a");
    let fx = h.send(subscribe(1, search("new")));
    let new = req_for(&fx, "a");
    assert_ne!(old, new);
    h.respond(old, catalog("a", &["tt0000009"], 0));
    let View::Search(v) = h.view(1) else { panic!() };
    assert!(v.hits.is_empty(), "the old answer must be ignored");
    h.respond(new, catalog("a", &["tt0000001"], 0));
    let View::Search(v) = h.view(1) else { panic!() };
    assert_eq!(v.hits.len(), 1);
}

// ---- scheduler ----------------------------------------------------------------------

#[test]
fn scheduler_queues_fifo_and_drops_queued_on_cancel() {
    let many = (0..3)
        .map(|i| {
            CatalogDescriptor::new(
                format!("c{i}"),
                movie(),
                "C",
                vec![ExtraDef::optional("search")],
            )
        })
        .collect();
    let mut h = Harness::new().with(desc("a", vec![cap(ResourceKind::Catalog, None)], many));
    h.state.cfg.max_per_provider = 1;
    let fx = h.send(subscribe(1, search("x")));
    let first = fetches(&fx);
    assert_eq!(first.len(), 1, "only one may run");
    let r1 = first.first().map(|f| f.0).expect("one fetch");
    let fx = h.respond(r1, catalog("a", &[], 0));
    let second = fetches(&fx);
    assert_eq!(second.len(), 1, "the next queued job starts");
    let fx = h.send(Command::Unsubscribe(QueryId(1)));
    assert_eq!(
        fx.iter()
            .filter(|e| matches!(e, Effect::Cancel { .. }))
            .count(),
        1
    );
    assert!(
        fetches(&fx).is_empty(),
        "queued jobs are dropped, not started"
    );
}

// ---- breaker ------------------------------------------------------------------------

#[test]
fn breaker_open_half_open_closed_and_longer_cooldown() {
    let mut h = Harness::new().with(searchable("a"));
    let pid = ProviderId::new("a");
    for i in 0..5 {
        let fx = h.send(subscribe(i, search("x")));
        h.respond(req_for(&fx, "a"), fail(FailureKind::HttpStatus(500)));
    }
    let state = h
        .state
        .health
        .get(&pid)
        .map(|x| x.breaker(&ResourceKind::Catalog));
    assert!(matches!(state, Some(BreakerState::Open { .. })));

    let fx = h.send(subscribe(10, search("x")));
    assert!(fetches(&fx).is_empty(), "open: nothing is sent");

    h.advance(Duration::from_secs(31));
    let fx = h.send(subscribe(11, search("x")));
    let probe = req_for(&fx, "a");
    h.respond(
        probe,
        fail(FailureKind::Network(duckly_model::NetErrorKind::Reset)),
    );
    let state = h
        .state
        .health
        .get(&pid)
        .map(|x| x.breaker(&ResourceKind::Catalog));
    assert!(
        matches!(state, Some(BreakerState::Open { cooldown, .. }) if cooldown == Duration::from_secs(60)),
        "a failed probe doubles the cooldown: {state:?}"
    );

    h.advance(Duration::from_secs(61));
    let fx = h.send(subscribe(12, search("x")));
    h.respond(req_for(&fx, "a"), catalog("a", &[], 0));
    let state = h
        .state
        .health
        .get(&pid)
        .map(|x| x.breaker(&ResourceKind::Catalog));
    assert_eq!(state, Some(BreakerState::Closed));
}

#[test]
fn client_errors_do_not_open_the_breaker() {
    let mut h = Harness::new().with(searchable("a"));
    for i in 0..8 {
        let fx = h.send(subscribe(i, search("x")));
        h.respond(req_for(&fx, "a"), fail(FailureKind::HttpStatus(404)));
    }
    let pid = ProviderId::new("a");
    let state = h
        .state
        .health
        .get(&pid)
        .map(|x| x.breaker(&ResourceKind::Catalog));
    assert_eq!(state, Some(BreakerState::Closed));
}

// ---- shelves and paging -------------------------------------------------------------

fn shelf(provider: &str, extras: duckly_model::Extras) -> QueryKind {
    QueryKind::Shelf {
        provider: ProviderId::new(provider),
        catalog_id: "top".to_string(),
        content_type: movie(),
        extras,
    }
}

#[test]
fn pagination_moves_skip_and_stops_at_an_empty_page() {
    let mut h = Harness::new().with(full("a"));
    let fx = h.send(subscribe(1, shelf("a", Default::default())));
    h.respond(req_for(&fx, "a"), catalog("a", &["tt1", "tt2"], 0));
    let View::Shelf(v) = h.view(1) else { panic!() };
    assert_eq!(v.next_skip, Some(2));

    let fx = h.send(Command::LoadMore {
        id: QueryId(1),
        shelf: None,
    });
    let (req, _, request) = fetches(&fx).into_iter().next().expect("next page");
    let ProviderRequest::Catalog { extras, .. } = request else {
        panic!()
    };
    assert_eq!(extras.skip, Some(2));
    h.respond(req, catalog("a", &[], 2));

    let View::Shelf(v) = h.view(1) else { panic!() };
    assert_eq!(v.next_skip, None);
    assert!(matches!(v.state, Loadable::Ready(ref items) if items.len() == 2));
    assert!(
        fetches(&h.send(Command::LoadMore {
            id: QueryId(1),
            shelf: None
        }))
        .is_empty()
    );
}

#[test]
fn missing_required_extra_is_not_sent() {
    let catalog = CatalogDescriptor::new(
        "top",
        movie(),
        "By genre",
        vec![ExtraDef::mandatory("genre")],
    );
    let mut h = Harness::new().with(desc(
        "a",
        vec![cap(ResourceKind::Catalog, None)],
        vec![catalog],
    ));
    let fx = h.send(subscribe(1, shelf("a", Default::default())));
    assert!(fetches(&fx).is_empty());
    let target = h
        .state
        .queries
        .get(&QueryId(1))
        .and_then(|q| q.targets.values().next().cloned());
    assert!(matches!(
        target,
        Some(AddonOutcome::Failed { kind: FailureKind::InvalidRequest { ref path }, .. }) if path == "extras.genre"
    ));
}

#[test]
fn home_has_one_shelf_per_feed_catalog() {
    let mut h = Harness::new().with(full("a")).with(searchable("b"));
    let fx = h.send(subscribe(1, QueryKind::Home));
    assert_eq!(fetches(&fx).len(), 2);
    h.respond(req_for(&fx, "a"), catalog("a", &["tt1"], 0));
    let View::Home(v) = h.view(1) else { panic!() };
    assert_eq!(v.shelves.len(), 2);
    assert!(matches!(
        v.shelves.first().map(|s| &s.state),
        Some(Loadable::Ready(_))
    ));
    assert!(matches!(
        v.shelves.get(1).map(|s| &s.state),
        Some(Loadable::Loading)
    ));
}

// ---- meta with hedging --------------------------------------------------------------

fn details(provider: &str, id: &str) -> Answer {
    let d = MediaDetails::new(
        MediaRef::new(movie(), id),
        "Example",
        ProviderId::new(provider),
    );
    Ok(Parsed::clean(ProviderResponse::Meta(Box::new(d))))
}

fn meta(id: &str) -> QueryKind {
    QueryKind::Meta(MediaRef::new(movie(), id))
}

#[test]
fn hedging_asks_the_next_provider_and_cancels_the_loser() {
    let mut h = Harness::new().with(full("a")).with(full("b"));
    let fx = h.send(subscribe(1, meta("tt0000001")));
    assert_eq!(fetches(&fx).len(), 1, "only the best provider first");
    let ra = req_for(&fx, "a");

    let fx = h.advance(Duration::from_millis(1500));
    let rb = req_for(&fx, "b");
    let fx = h.respond(rb, details("b", "tt0000001"));
    assert!(
        fx.contains(&Effect::Cancel { req: ra }),
        "the slow one is cancelled"
    );

    let v = h.view(1);
    assert!(matches!(outcome_of(&v, "b"), AddonOutcome::Ok { .. }));
    assert!(matches!(
        outcome_of(&v, "a"),
        AddonOutcome::Failed {
            kind: FailureKind::Cancelled,
            ..
        }
    ));
    let View::Meta(v) = v else { panic!() };
    assert!(matches!(v.state, Loadable::Ready(_)));
    assert!(
        h.respond(ra, details("a", "tt0000001")).is_empty(),
        "late answer dropped"
    );
}

#[test]
fn meta_failure_moves_on_without_waiting() {
    let mut h = Harness::new().with(full("a")).with(full("b"));
    let fx = h.send(subscribe(1, meta("tt0000001")));
    let fx = h.respond(req_for(&fx, "a"), fail(FailureKind::HttpStatus(500)));
    let rb = req_for(&fx, "b");
    h.respond(rb, fail(FailureKind::HttpStatus(500)));
    let View::Meta(v) = h.view(1) else { panic!() };
    assert!(matches!(v.state, Loadable::Failed(_)));
}

#[test]
fn meta_skips_providers_without_the_prefix() {
    let mut h = Harness::new().with(full("a"));
    let fx = h.send(subscribe(1, meta("kitsu:1")));
    assert!(fetches(&fx).is_empty());
    assert!(matches!(
        outcome_of(&h.view(1), "a"),
        AddonOutcome::Skipped(SkipReason::NotEligible(_))
    ));
}

// ---- streams and playback -----------------------------------------------------------

fn video() -> VideoRef {
    VideoRef::new(movie(), "tt0000001")
}

fn candidate(provider: &str, id: &str, source: StreamSource, name: &str) -> StreamCandidate {
    StreamCandidate {
        id: StreamId::new(id),
        provider: ProviderId::new(provider),
        source,
        raw_name: Some(name.to_string()),
        raw_title: None,
        attrs: StreamAttrs::default(),
        hints: StreamHints::default(),
        embedded_subtitles: Vec::new(),
    }
}

fn url(text: &str) -> Url {
    Url::parse(text).expect("valid test url")
}

fn streams_answer(list: Vec<StreamCandidate>) -> Answer {
    Ok(Parsed::clean(ProviderResponse::Streams(list)))
}

#[test]
fn unsupported_streams_are_kept_but_hidden() {
    let mut h = Harness::new().with(full("a"));
    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    let torrent = StreamSource::Torrent {
        info_hash: "0123".to_string(),
        file_idx: Some(1),
        sources: Vec::new(),
    };
    let direct = StreamSource::Url {
        url: url("https://v.example.invalid/1.mp4"),
    };
    h.respond(
        req_for(&fx, "a"),
        streams_answer(vec![
            candidate("a", "t", torrent, "2160p"),
            candidate("a", "d", direct, "1080p"),
        ]),
    );
    let View::Streams(v) = h.view(1) else {
        panic!()
    };
    assert_eq!(v.items.len(), 1);
    assert_eq!(v.unsupported.len(), 1);
    assert_eq!(
        v.unsupported.first().and_then(|r| r.unsupported.clone()),
        Some(Unsupported::NeedsResolver {
            kind: "torrent".to_string()
        })
    );
    assert!(v.complete);

    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("t"),
        video: video(),
        keep: false,
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Emit(Event::PlaybackFailed { error, .. })) if error.unsupported.is_some()
    ));
}

struct EmptyBytes;

#[async_trait::async_trait]
impl ByteSource for EmptyBytes {
    fn len(&self) -> Option<u64> {
        Some(0)
    }
    async fn read_at(&self, _: u64, _: usize) -> std::io::Result<bytes::Bytes> {
        Ok(bytes::Bytes::new())
    }
}

fn streams_with_direct(h: &mut Harness) {
    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    let direct = StreamSource::Url {
        url: url("https://v.example.invalid/1.mp4"),
    };
    let mut c = candidate("a", "d", direct, "1080p");
    c.hints.proxy_request_headers = vec![
        ("User-Agent".to_string(), "duckly".to_string()),
        ("X-Evil".to_string(), "1".to_string()),
    ];
    h.respond(req_for(&fx, "a"), streams_answer(vec![c]));
}

#[test]
fn bytes_without_gateway_needs_gateway() {
    let mut h = Harness::new().with(full("a"));
    streams_with_direct(&mut h);
    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("d"),
        video: video(),
        keep: false,
    });
    let Some(Effect::Resolve { req, headers, .. }) = fx.first().cloned() else {
        panic!()
    };
    assert_eq!(
        headers,
        vec![("User-Agent".to_string(), "duckly".to_string())]
    );
    let fx = h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Bytes(std::sync::Arc::new(EmptyBytes))),
    });
    assert!(
        matches!(fx.first(), Some(Effect::Publish { req: r, .. }) if *r == req),
        "bytes go to the gateway"
    );
    // `NoGateway` answers Unavailable.
    let fx = h.msg(Msg::Published {
        req,
        result: Err(duckly_ports::GatewayError::Unavailable),
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Emit(Event::PlaybackFailed { error, .. }))
            if error.unsupported == Some(Unsupported::NeedsGateway)
    ));
}

#[test]
fn bytes_through_a_gateway_play_from_its_url() {
    let mut h = Harness::new().with(full("a"));
    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    let source = StreamSource::Url {
        url: url("https://v.example.invalid/archive"),
    };
    let mut c = candidate("a", "z", source, "1080p");
    c.hints.filename = Some("film.mkv".to_string());
    h.respond(req_for(&fx, "a"), streams_answer(vec![c]));
    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("z"),
        video: video(),
        keep: false,
    });
    let Some(Effect::Resolve { req, .. }) = fx.first().cloned() else {
        panic!("resolve")
    };
    let fx = h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Bytes(std::sync::Arc::new(EmptyBytes))),
    });
    let Some(Effect::Publish { meta, .. }) = fx.first() else {
        panic!("publish")
    };
    assert_eq!(meta.filename.as_deref(), Some("film.mkv"));

    let local = url("http://127.0.0.1:11470/s/secret/film.mkv");
    let fx = h.msg(Msg::Published {
        req,
        result: Ok(published(&local, "g1")),
    });
    let Some(Effect::Emit(Event::PlaybackReady { handle, .. })) = fx.first() else {
        panic!("ready: {fx:?}")
    };
    assert_eq!(
        handle.target,
        PlayTarget::Gateway {
            url: local,
            session: "g1".to_string()
        }
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(StoreOp::RememberStream(_))))
    );

    // A second answer for the same playback is ignored.
    let late = h.msg(Msg::Published {
        req,
        result: Err(duckly_ports::GatewayError::Unavailable),
    });
    assert!(late.is_empty());

    // The player finishes: the session is closed, once.
    let fx = h.send(Command::PlayerReport(PlayerReport::Ended));
    assert!(fx.contains(&Effect::Unpublish("g1".to_string())));
    let fx = h.send(Command::PlayerReport(PlayerReport::Ended));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Unpublish(_))));
}

fn published(url: &Url, session: &str) -> duckly_ports::Published {
    duckly_ports::Published {
        url: url.clone(),
        session: session.to_string(),
    }
}

/// Prepares stream `z` (bytes only) and lets the gateway publish it as `session`.
fn play_through_gateway(h: &mut Harness, session: &str) -> Vec<Effect> {
    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("z"),
        video: video(),
        keep: false,
    });
    let Some(Effect::Resolve { req, .. }) = fx.first().cloned() else {
        panic!("resolve")
    };
    h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Bytes(std::sync::Arc::new(EmptyBytes))),
    });
    let local = url("http://127.0.0.1:11470/s/secret/film.mkv");
    h.msg(Msg::Published {
        req,
        result: Ok(published(&local, session)),
    })
}

fn bytes_stream(h: &mut Harness) {
    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    let source = StreamSource::Url {
        url: url("https://v.example.invalid/archive"),
    };
    h.respond(
        req_for(&fx, "a"),
        streams_answer(vec![candidate("a", "z", source, "1080p")]),
    );
}

#[test]
fn a_new_playback_or_a_player_error_closes_the_previous_session() {
    let mut h = Harness::new().with(full("a"));
    bytes_stream(&mut h);
    play_through_gateway(&mut h, "g1");
    let fx = play_through_gateway(&mut h, "g2");
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Emit(Event::PlaybackReady { .. })))
    );
    assert!(
        fx.contains(&Effect::Unpublish("g1".to_string())),
        "replaced"
    );
    assert!(!fx.contains(&Effect::Unpublish("g2".to_string())));

    let fx = h.send(Command::PlayerReport(PlayerReport::Error(
        "decoder".to_string(),
    )));
    assert!(fx.contains(&Effect::Unpublish("g2".to_string())));
}

#[test]
fn a_late_publish_is_closed_and_a_failing_gateway_is_reported() {
    let mut h = Harness::new().with(full("a"));
    bytes_stream(&mut h);
    let fx = h.msg(Msg::Published {
        req: duckly_model::RequestId(999),
        result: Ok(published(&url("http://127.0.0.1:1/s/x/f"), "orphan")),
    });
    assert_eq!(fx, vec![Effect::Unpublish("orphan".to_string())]);

    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("z"),
        video: video(),
        keep: false,
    });
    let Some(Effect::Resolve { req, .. }) = fx.first().cloned() else {
        panic!("resolve")
    };
    h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Bytes(std::sync::Arc::new(EmptyBytes))),
    });
    let fx = h.msg(Msg::Published {
        req,
        result: Err(duckly_ports::GatewayError::Failed("no port".to_string())),
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Emit(Event::PlaybackFailed { error, .. }))
            if error.code == duckly_protocol::ErrorCode::ProviderFailed && error.retryable
    ));
}

#[test]
fn direct_playback_then_progress_and_watched() {
    let mut h = Harness::new().with(full("a"));
    streams_with_direct(&mut h);
    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("d"),
        video: video(),
        keep: false,
    });
    let Some(Effect::Resolve { req, .. }) = fx.first().cloned() else {
        panic!()
    };
    let fx = h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Direct {
            url: url("https://v.example.invalid/1.mp4"),
            headers: Vec::new(),
        }),
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Emit(Event::PlaybackReady { handle, .. })) if matches!(handle.target, PlayTarget::Direct { .. })
    ));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(StoreOp::RememberStream(_))))
    );

    let pos = |ms| {
        Command::PlayerReport(PlayerReport::Position {
            position_ms: ms,
            duration_ms: Some(100_000),
        })
    };
    let first = h.send(pos(1_000));
    assert_eq!(first.len(), 1, "first position is saved");
    assert!(h.send(pos(2_000)).is_empty(), "not again within 10 s");
    h.advance(Duration::from_secs(10));
    let fx = h.send(pos(95_000));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(StoreOp::UpsertProgress(_))))
    );
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(StoreOp::SetWatched { watched: true, .. })
    )));
}

// ---- continue watching ------------------------------------------------------------

/// Opens streams for `video` (query `query`), plays the direct one and reports `at_ms`.
fn watch(h: &mut Harness, query: u64, video: &VideoRef, at_ms: u64) -> Vec<Effect> {
    let fx = h.send(subscribe(query, QueryKind::Streams(video.clone())));
    let direct = StreamSource::Url {
        url: url("https://v.example.invalid/1.mp4"),
    };
    let id = format!("d{query}");
    h.respond(
        req_for(&fx, "a"),
        streams_answer(vec![candidate("a", &id, direct, "1080p")]),
    );
    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new(id),
        video: video.clone(),
        keep: false,
    });
    let Some(Effect::Resolve { req, .. }) = fx.first().cloned() else {
        panic!("resolve")
    };
    let mut ready = h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Direct {
            url: url("https://v.example.invalid/1.mp4"),
            headers: Vec::new(),
        }),
    });
    h.advance(Duration::from_secs(1));
    ready.extend(h.send(Command::PlayerReport(PlayerReport::Position {
        position_ms: at_ms,
        duration_ms: Some(100_000),
    })));
    ready
}

fn continuing(h: &Harness, query: u64) -> Vec<(String, String, Option<String>, u64)> {
    let View::Continue(v) = h.view(query) else {
        panic!("a continue view")
    };
    v.items
        .into_iter()
        .map(|i| (i.video.id, i.title, i.video_title, i.position_ms))
        .collect()
}

#[test]
fn continue_watching_takes_title_episode_and_poster_from_the_open_details() {
    let mut h = Harness::new().with(full("a"));
    h.send(subscribe(9, QueryKind::Continue));
    let fx = h.send(subscribe(1, meta("tt9")));
    let mut show = MediaDetails::new(MediaRef::new(movie(), "tt9"), "Show", ProviderId::new("a"));
    show.poster = Some(url("https://img.example.invalid/tt9.jpg"));
    show.videos = vec![
        duckly_model::VideoEntry::new("tt9:1:1", "Pilot"),
        duckly_model::VideoEntry::new("tt9:1:2", "Second"),
    ];
    h.respond(
        req_for(&fx, "a"),
        Ok(Parsed::clean(ProviderResponse::Meta(Box::new(show)))),
    );

    let pilot = VideoRef::new(movie(), "tt9:1:1");
    let fx = watch(&mut h, 2, &pilot, 60_000);
    let saved = fx.iter().find_map(|e| match e {
        Effect::Persist(StoreOp::UpsertProgress(p)) => Some(p.clone()),
        _ => None,
    });
    let saved = saved.expect("saved when playback starts");
    assert_eq!(saved.media, Some(MediaRef::new(movie(), "tt9")));
    assert_eq!(
        saved.poster,
        Some(url("https://img.example.invalid/tt9.jpg"))
    );
    assert_eq!(
        continuing(&h, 9),
        [(
            "tt9:1:1".to_string(),
            "Show".to_string(),
            Some("Pilot".to_string()),
            60_000
        )]
    );
    assert!(
        h.state.touched.contains(&QueryId(9)),
        "the view was updated"
    );

    // The next episode replaces the first: one entry per item.
    watch(&mut h, 3, &VideoRef::new(movie(), "tt9:1:2"), 5_000);
    assert_eq!(
        continuing(&h, 9),
        [(
            "tt9:1:2".to_string(),
            "Show".to_string(),
            Some("Second".to_string()),
            5_000
        )]
    );
}

#[test]
fn continue_watching_is_most_recent_first_and_drops_watched_videos() {
    let mut h = Harness::new().with(full("a"));
    h.send(subscribe(9, QueryKind::Continue));
    watch(&mut h, 1, &VideoRef::new(movie(), "tt1"), 10_000);
    watch(&mut h, 2, &VideoRef::new(movie(), "tt2"), 20_000);
    let order: Vec<String> = continuing(&h, 9).into_iter().map(|i| i.0).collect();
    assert_eq!(order, ["tt2", "tt1"]);
    assert_eq!(
        continuing(&h, 9)[1].1,
        "tt1",
        "without details the id stands in for the title"
    );

    // tt2 is finished: past the watched threshold.
    h.send(Command::PlayerReport(PlayerReport::Position {
        position_ms: 95_000,
        duration_ms: Some(100_000),
    }));
    let order: Vec<String> = continuing(&h, 9).into_iter().map(|i| i.0).collect();
    assert_eq!(order, ["tt1"]);
}

#[test]
fn saved_progress_is_ranked_by_when_it_was_saved() {
    let mut h = Harness::new();
    let saved = |id: &str, at: i64, position_ms: u64| duckly_ports::Progress {
        position_ms,
        updated_at: Some(duckly_model::Timestamp::from_unix_millis(at)),
        ..duckly_ports::Progress::new(VideoRef::new(movie(), id))
    };
    h.msg(Msg::Loaded(duckly_ports::StoreSnapshot {
        progress: vec![
            saved("tt1", 100, 1_000),
            saved("tt2", 300, 1_000),
            saved("tt3", 200, 1_000),
            saved("tt4", 400, 0), // opened, never got going
        ],
        ..Default::default()
    }));
    h.send(subscribe(9, QueryKind::Continue));
    let order: Vec<String> = continuing(&h, 9).into_iter().map(|i| i.0).collect();
    assert_eq!(order, ["tt2", "tt3", "tt1"]);
}

#[test]
fn subtitle_hash_only_goes_to_allowed_providers() {
    let mut allowed = full("a");
    allowed.flags.send_video_hash = true;
    let mut h = Harness::new().with(allowed).with(full("b"));
    let hints = duckly_model::SubtitleHints {
        video_hash: Some("abc".to_string()),
        video_size: Some(1),
        filename: None,
    };
    let fx = h.send(subscribe(
        1,
        QueryKind::Subtitles {
            video: video(),
            hints,
        },
    ));
    for (_, provider, request) in fetches(&fx) {
        let ProviderRequest::Subtitles { hints, .. } = request else {
            panic!()
        };
        assert_eq!(hints.video_hash.is_some(), provider == "a", "{provider}");
    }
}

// ---- install ------------------------------------------------------------------------

fn install(h: &mut Harness, id: &str) -> Option<duckly_protocol::InstallPreview> {
    let fx = h.send(Command::InstallAddon {
        url: format!(" stremio://{id}.example.invalid/manifest.json#x "),
        local: false,
    });
    let Some(Effect::Probe { req, url, .. }) = fx.first().cloned() else {
        return None;
    };
    assert_eq!(url.scheme(), "https");
    assert!(url.fragment().is_none());
    let fx = h.msg(Msg::Probed {
        req,
        result: Ok(Parsed::clean(full(id))),
    });
    match fx.first() {
        Some(Effect::Emit(Event::InstallPreview(p))) => Some(p.clone()),
        _ => None,
    }
}

#[test]
fn install_needs_confirmation_and_warns_about_overlap() {
    let mut h = Harness::new().with(full("old"));
    let preview = install(&mut h, "new").expect("a preview");
    assert!(
        !h.state.providers.contains_key(&ProviderId::new("new")),
        "not yet installed"
    );
    assert!(preview.warnings.iter().any(|w| w.contains("same streams")));

    let fx = h.send(Command::ConfirmInstall {
        preview_id: preview.preview_id,
    });
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(StoreOp::UpsertProvider(_))))
    );
    assert!(fx.iter().any(|e| matches!(e, Effect::RegisterProvider(_))));
    assert!(h.state.providers.contains_key(&ProviderId::new("new")));

    let again = install(&mut h, "new").expect("a preview");
    assert!(!again.errors.is_empty(), "duplicate install is blocked");
}

#[test]
fn install_preview_expires() {
    let mut h = Harness::new();
    let preview = install(&mut h, "x").expect("a preview");
    h.advance(Duration::from_secs(601));
    let fx = h.send(Command::ConfirmInstall {
        preview_id: preview.preview_id,
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Emit(Event::Notice { .. }))
    ));
    assert!(h.state.providers.is_empty());
}

// ---- determinism --------------------------------------------------------------------

#[test]
fn replaying_the_same_messages_gives_the_same_result() {
    let run = || {
        let mut h = Harness::new().with(searchable("a")).with(searchable("b"));
        let start = h.now;
        let fx = h.send(subscribe(1, search("film")));
        let mut log = vec![format!("{fx:?}")];
        log.push(format!(
            "{:?}",
            h.respond(req_for(&fx, "a"), catalog("a", &["tt1"], 0))
        ));
        log.push(format!("{:?}", h.advance(Duration::from_secs(8))));
        log.push(format!("{:?}", h.view(1)));
        // Instants differ between runs; compare everything else.
        log.join("\n").replace(&format!("{start:?}"), "T0")
    };
    let (a, b) = (run(), run());
    let strip = |s: &str| {
        s.split("at: Instant")
            .map(|part| part.split_once('}').map_or(part, |(_, rest)| rest))
            .collect::<String>()
    };
    assert_eq!(strip(&a), strip(&b));
}

// ---- scopes, refresh, home paging, local installs -----------------------------------

#[test]
fn scopes_skip_with_policy_and_are_saved() {
    let mut h = Harness::new().with(full("a")).with(full("b"));
    let fx = h.send(Command::SetAddonScopes {
        provider: ProviderId::new("b"),
        scopes: Some(vec![ResourceKind::Catalog]),
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Persist(StoreOp::UpsertProvider(p))) if p.scopes == Some(vec![ResourceKind::Catalog])
    ));
    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    assert_eq!(fetches(&fx).len(), 1, "b may not receive stream requests");
    assert_eq!(
        outcome_of(&h.view(1), "b"),
        AddonOutcome::Skipped(SkipReason::Policy)
    );
}

#[test]
fn hash_permission_can_be_changed() {
    let mut h = Harness::new().with(full("a"));
    let hints = duckly_model::SubtitleHints {
        video_hash: Some("abc".to_string()),
        video_size: None,
        filename: None,
    };
    let kind = || QueryKind::Subtitles {
        video: video(),
        hints: hints.clone(),
    };
    let sent_hash = |fx: &[Effect]| {
        fetches(fx).into_iter().any(|(_, _, r)| {
            matches!(r, ProviderRequest::Subtitles { hints, .. } if hints.video_hash.is_some())
        })
    };
    let fx = h.send(subscribe(1, kind()));
    assert!(!sent_hash(&fx), "off by default");
    h.send(Command::SetSendVideoHash {
        provider: ProviderId::new("a"),
        allowed: true,
    });
    let fx = h.send(subscribe(2, kind()));
    assert!(sent_hash(&fx));
}

fn installed(h: &mut Harness, id: &str) {
    let preview = install(h, id).expect("a preview");
    h.send(Command::ConfirmInstall {
        preview_id: preview.preview_id,
    });
}

#[test]
fn manifests_are_refreshed_and_changes_reported() {
    let mut h = Harness::new();
    installed(&mut h, "x");
    let pid = ProviderId::new("x");
    assert!(
        h.timers.contains_key(&TimerId::Refresh),
        "installing arms the refresh timer"
    );

    // Nothing changed: no effects besides the next probe round.
    let fx = h.advance(Duration::from_secs(24 * 60 * 60));
    let Some(Effect::Probe { req, .. }) = fx
        .iter()
        .find(|e| matches!(e, Effect::Probe { .. }))
        .cloned()
    else {
        panic!("the timer probes every installed addon");
    };
    let same = h.msg(Msg::Probed {
        req,
        result: Ok(Parsed::clean(full("x"))),
    });
    assert!(same.is_empty());

    // A new version: saved, rebuilt and reported.
    let fx = h.send(Command::RefreshAddon(pid.clone()));
    let Some(Effect::Probe { req, .. }) = fx.first().cloned() else {
        panic!("probe")
    };
    let mut newer = full("x");
    newer.version = "2.0.0".to_string();
    let fx = h.msg(Msg::Probed {
        req,
        result: Ok(Parsed::clean(newer)),
    });
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(StoreOp::UpsertProvider(_))))
    );
    assert!(fx.iter().any(|e| matches!(e, Effect::RegisterProvider(_))));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Emit(Event::AddonWarning(id, text)) if *id == pid && text.contains("1.0.0 -> 2.0.0")
    )));
    assert_eq!(
        h.state
            .providers
            .get(&pid)
            .map(|p| p.descriptor.version.clone()),
        Some("2.0.0".to_string())
    );

    // Only a new description and logo: saved quietly.
    let fx = h.send(Command::RefreshAddon(pid.clone()));
    let Some(Effect::Probe { req, .. }) = fx.first().cloned() else {
        panic!("probe")
    };
    let mut prettier = full("x");
    prettier.version = "2.0.0".to_string();
    prettier.description = Some("Movies".to_string());
    prettier.logo = Some(url("https://x.example.invalid/logo.png"));
    let fx = h.msg(Msg::Probed {
        req,
        result: Ok(Parsed::clean(prettier)),
    });
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(StoreOp::UpsertProvider(_))))
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Emit(Event::AddonWarning(..)))),
        "no warning for cosmetics"
    );
}

#[test]
fn plain_http_needs_the_local_flag() {
    let mut h = Harness::new();
    let fx = h.send(Command::InstallAddon {
        url: "http://192.168.1.5:7000/manifest.json".to_string(),
        local: false,
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Emit(Event::Notice {
            level: Level::Error,
            ..
        }))
    ));
    let fx = h.send(Command::InstallAddon {
        url: "http://192.168.1.5:7000/manifest.json".to_string(),
        local: true,
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Probe { local: true, .. })
    ));
}

#[test]
fn a_home_row_can_load_more() {
    let mut h = Harness::new().with(full("a"));
    let fx = h.send(subscribe(1, QueryKind::Home));
    h.respond(req_for(&fx, "a"), catalog("a", &["tt1", "tt2"], 0));
    let fx = h.send(Command::LoadMore {
        id: QueryId(1),
        shelf: Some(0),
    });
    let (req, _, request) = fetches(&fx).into_iter().next().expect("next page of row 0");
    let ProviderRequest::Catalog { extras, .. } = request else {
        panic!()
    };
    assert_eq!(extras.skip, Some(2));
    h.respond(req, catalog("a", &["tt3"], 2));
    let View::Home(v) = h.view(1) else { panic!() };
    let row = v.shelves.first().expect("row 0");
    assert!(matches!(&row.state, Loadable::Ready(items) if items.len() == 3));
    assert!(!row.loading_more);
    assert!(
        fetches(&h.send(Command::LoadMore {
            id: QueryId(1),
            shelf: Some(9)
        }))
        .is_empty()
    );
}

// ---- home follows the providers -----------------------------------------------------

fn home_providers(h: &Harness) -> Vec<String> {
    let View::Home(v) = h.view(1) else {
        panic!("a home view")
    };
    v.shelves
        .iter()
        .map(|s| s.provider.as_str().to_string())
        .collect()
}

#[test]
fn an_empty_home_fills_in_after_an_install() {
    let mut h = Harness::new();
    h.send(subscribe(1, QueryKind::Home));
    assert!(home_providers(&h).is_empty());

    let preview = install(&mut h, "x").expect("a preview");
    let fx = h.send(Command::ConfirmInstall {
        preview_id: preview.preview_id,
    });
    let registered = fx
        .iter()
        .position(|e| matches!(e, Effect::RegisterProvider(_)));
    let fetched = fx.iter().position(|e| matches!(e, Effect::Fetch { .. }));
    assert!(
        registered < fetched,
        "the provider exists before it is asked"
    );
    assert!(
        h.state.touched.contains(&QueryId(1)),
        "the home view is rebuilt"
    );
    assert_eq!(home_providers(&h), vec!["x"]);

    h.respond(req_for(&fx, "x"), catalog("x", &["tt1"], 0));
    let View::Home(v) = h.view(1) else { panic!() };
    assert!(
        matches!(v.shelves.first().map(|s| &s.state), Some(Loadable::Ready(items)) if items.len() == 1)
    );
}

#[test]
fn disabling_drops_the_row_and_keeps_the_others_loaded() {
    let mut h = Harness::new().with(full("a")).with(full("b"));
    let fx = h.send(subscribe(1, QueryKind::Home));
    let slow = req_for(&fx, "b");
    h.respond(req_for(&fx, "a"), catalog("a", &["tt1", "tt2"], 0));

    let fx = h.send(Command::EnableAddon(ProviderId::new("b"), false));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Cancel { req } if *req == slow))
    );
    assert!(
        fetches(&fx).is_empty(),
        "rows that stay are not asked again"
    );
    assert_eq!(home_providers(&h), vec!["a"]);
    let View::Home(v) = h.view(1) else { panic!() };
    assert!(
        matches!(v.shelves.first().map(|s| &s.state), Some(Loadable::Ready(items)) if items.len() == 2)
    );

    // The late answer of the cancelled request is dropped.
    h.respond(slow, catalog("b", &["tt9"], 0));
    assert_eq!(home_providers(&h), vec!["a"]);

    let fx = h.send(Command::EnableAddon(ProviderId::new("b"), true));
    assert_eq!(fetches(&fx).len(), 1, "the row is loaded again");
    assert_eq!(home_providers(&h), vec!["a", "b"]);
}

#[test]
fn removing_reordering_and_scoping_reshape_the_home() {
    let mut h = Harness::new()
        .with(full("a"))
        .with(full("b"))
        .with(full("c"));
    h.send(subscribe(1, QueryKind::Home));
    assert_eq!(home_providers(&h), vec!["a", "b", "c"]);

    let fx = h.send(Command::ReorderAddons(vec![ProviderId::new("c")]));
    assert!(fetches(&fx).is_empty());
    assert_eq!(home_providers(&h), vec!["c", "a", "b"]);

    h.send(Command::RemoveAddon(ProviderId::new("a")));
    assert_eq!(home_providers(&h), vec!["c", "b"]);

    h.send(Command::SetAddonScopes {
        provider: ProviderId::new("b"),
        scopes: Some(vec![ResourceKind::Stream]),
    });
    assert_eq!(home_providers(&h), vec!["c"]);

    // Changing only the hash permission leaves the home alone.
    h.state.touched.clear();
    h.send(Command::SetSendVideoHash {
        provider: ProviderId::new("c"),
        allowed: true,
    });
    assert!(!h.state.touched.contains(&QueryId(1)));
}

#[test]
fn a_home_opened_before_startup_load_gets_the_saved_providers() {
    let mut h = Harness::new();
    h.send(subscribe(1, QueryKind::Home));
    let saved = duckly_ports::StoredProvider {
        descriptor: full("a"),
        transport_url: "https://a.example.invalid/manifest.json".to_string(),
        enabled: true,
        position: 0,
        scopes: None,
    };
    let fx = h.msg(Msg::Loaded(duckly_ports::StoreSnapshot {
        providers: vec![saved],
        ..Default::default()
    }));
    assert_eq!(fetches(&fx).len(), 1);
    assert_eq!(home_providers(&h), vec!["a"]);
}

// ---- source kinds made playable by resolvers ----------------------------------------

#[test]
fn torrent_streams_are_playable_only_with_a_torrent_resolver() {
    let torrent = || StreamSource::Torrent {
        info_hash: "0123456789abcdef0123456789abcdef01234567".to_string(),
        file_idx: Some(1),
        sources: Vec::new(),
    };
    let listed = |h: &mut Harness| {
        let fx = h.send(subscribe(1, QueryKind::Streams(video())));
        h.respond(
            req_for(&fx, "a"),
            streams_answer(vec![candidate("a", "t", torrent(), "1080p")]),
        );
        let View::Streams(v) = h.view(1) else {
            panic!()
        };
        (v.items.len(), v.unsupported.len())
    };

    let mut without = Harness::new().with(full("a"));
    assert_eq!(listed(&mut without), (0, 1), "hidden as unsupported");
    let fx = without.send(Command::PreparePlayback {
        stream: StreamId::new("t"),
        video: video(),
        keep: false,
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Emit(Event::PlaybackFailed { error, .. }))
            if matches!(&error.unsupported, Some(Unsupported::NeedsResolver { kind }) if kind == "torrent")
    ));

    let mut with = Harness::new().with(full("a"));
    with.state.cfg.resolvable.insert("torrent".to_string());
    assert_eq!(listed(&mut with), (1, 0), "listed and ranked");
    let fx = with.send(Command::PreparePlayback {
        stream: StreamId::new("t"),
        video: video(),
        keep: false,
    });
    assert!(matches!(
        fx.first(),
        Some(Effect::Resolve {
            source: StreamSource::Torrent { .. },
            ..
        })
    ));
}

struct NamedBytes;

#[async_trait::async_trait]
impl ByteSource for NamedBytes {
    fn len(&self) -> Option<u64> {
        Some(1)
    }
    fn filename(&self) -> Option<String> {
        Some("Pack/E01.mkv".to_string())
    }
    async fn read_at(&self, _: u64, _: usize) -> std::io::Result<bytes::Bytes> {
        Ok(bytes::Bytes::new())
    }
}

#[test]
fn the_sources_own_file_name_beats_the_addon_hint() {
    let mut h = Harness::new().with(full("a"));
    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    let source = StreamSource::Url {
        url: url("https://v.example.invalid/archive"),
    };
    let mut c = candidate("a", "z", source, "1080p");
    c.hints.filename = Some("hint.avi".to_string());
    h.respond(req_for(&fx, "a"), streams_answer(vec![c]));
    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("z"),
        video: video(),
        keep: false,
    });
    let Some(Effect::Resolve { req, .. }) = fx.first().cloned() else {
        panic!("resolve")
    };
    let fx = h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Bytes(std::sync::Arc::new(NamedBytes))),
    });
    let Some(Effect::Publish { meta, .. }) = fx.first() else {
        panic!("publish")
    };
    assert_eq!(meta.filename.as_deref(), Some("Pack/E01.mkv"));
}

#[test]
fn keep_reaches_the_resolver_only_for_downloads() {
    let torrent = StreamSource::Torrent {
        info_hash: "0123456789abcdef0123456789abcdef01234567".to_string(),
        file_idx: None,
        sources: Vec::new(),
    };
    let direct = StreamSource::Url {
        url: url("https://v.example.invalid/1.mp4"),
    };
    let mut h = Harness::new().with(full("a"));
    h.state.cfg.resolvable.insert("torrent".to_string());
    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    h.respond(
        req_for(&fx, "a"),
        streams_answer(vec![
            candidate("a", "t", torrent, "1080p"),
            candidate("a", "d", direct, "1080p"),
        ]),
    );
    let View::Streams(v) = h.view(1) else {
        panic!()
    };
    let can_keep = |id: &str| {
        v.items
            .iter()
            .find(|r| r.stream.id.as_str() == id)
            .map(|r| r.can_keep)
    };
    assert_eq!(can_keep("t"), Some(true));
    assert_eq!(can_keep("d"), Some(false));

    let keep_of = |h: &mut Harness, id: &str| {
        let fx = h.send(Command::PreparePlayback {
            stream: StreamId::new(id),
            video: video(),
            keep: true,
        });
        match fx.first() {
            Some(Effect::Resolve { keep, .. }) => *keep,
            other => panic!("resolve expected: {other:?}"),
        }
    };
    assert!(keep_of(&mut h, "t"));
    let fx = h.send(Command::PreparePlayback {
        stream: StreamId::new("t"),
        video: video(),
        keep: false,
    });
    assert!(
        matches!(fx.first(), Some(Effect::Resolve { title: Some(t), .. }) if !t.is_empty()),
        "the resolver learns what is played, for the downloads list"
    );
    assert!(
        !keep_of(&mut h, "d"),
        "a direct URL is not downloaded, so there is nothing to keep"
    );
}

#[test]
fn the_addons_view_shows_what_an_addon_offers() {
    let mut rich = full("a");
    rich.description = Some("Example movies".to_string());
    rich.logo = Some(url("https://a.example.invalid/logo.png"));
    rich.flags.configurable = true;
    let mut h = Harness::new().with(rich).with(searchable("b"));
    h.send(subscribe(1, QueryKind::Addons));
    let View::Addons(v) = h.view(1) else {
        panic!("addons view")
    };
    let a = v.providers.first().expect("a");
    assert_eq!(a.description.as_deref(), Some("Example movies"));
    assert_eq!(
        a.logo.as_ref().map(Url::as_str),
        Some("https://a.example.invalid/logo.png")
    );
    assert!(a.resources.contains(&ResourceKind::Catalog));
    assert!(a.resources.contains(&ResourceKind::Stream));
    let mut unique = a.resources.clone();
    unique.dedup();
    assert_eq!(unique.len(), a.resources.len(), "no repeats");
    assert!(a.types.contains(&movie()));
    let mut types = a.types.clone();
    types.sort();
    types.dedup();
    assert_eq!(types.len(), a.types.len(), "no repeated types");
    assert_eq!(
        a.catalogs
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Top"]
    );
    assert!(a.configurable && !a.configuration_required);
    assert_eq!(
        a.configure_url.as_ref().map(Url::as_str),
        Some("https://a.example.invalid/configure")
    );

    let b = v.providers.get(1).expect("b");
    assert_eq!(b.configure_url, None, "no settings page, no link");
    assert_eq!(b.description, None);
}

// ---- preferences ----------------------------------------------------------------

fn prefs_view(h: &Harness, query: u64) -> Preferences {
    let View::Preferences(p) = h.view(query) else {
        panic!("a preferences view")
    };
    p
}

#[test]
fn preferred_quality_moves_matching_streams_first_and_is_saved() {
    let mut h = Harness::new().with(full("a"));
    h.send(subscribe(5, QueryKind::Preferences));
    assert_eq!(prefs_view(&h, 5), Preferences::default());

    let fx = h.send(subscribe(1, QueryKind::Streams(video())));
    let src = |n: u32| StreamSource::Url {
        url: url(&format!("https://v.example.invalid/{n}.mp4")),
    };
    h.respond(
        req_for(&fx, "a"),
        streams_answer(vec![
            candidate("a", "uhd", src(1), "2160p"),
            candidate("a", "hd", src(2), "720p"),
        ]),
    );
    let first = |h: &Harness| {
        let View::Streams(v) = h.view(1) else {
            panic!("streams")
        };
        v.items.first().map(|r| r.stream.id.as_str().to_string())
    };
    assert_eq!(
        first(&h).as_deref(),
        Some("uhd"),
        "Auto: best resolution first"
    );

    h.state.touched.clear();
    let wanted = Preferences {
        quality: Some(Resolution::P720),
        subtitle_langs: vec![LangTag::new("SR"), LangTag::new("en"), LangTag::new("sr")],
        ..Preferences::default()
    };
    let fx = h.send(Command::SetPreferences(wanted));
    let saved = Preferences {
        quality: Some(Resolution::P720),
        subtitle_langs: vec![LangTag::new("sr"), LangTag::new("en")],
        ..Preferences::default()
    };
    assert_eq!(
        fx,
        vec![Effect::Persist(StoreOp::SetPreferences(saved.clone()))],
        "saved once, cleaned up"
    );
    assert!(
        h.state.touched.contains(&QueryId(1)),
        "streams ranked again"
    );
    assert!(
        h.state.touched.contains(&QueryId(5)),
        "preferences view updated"
    );
    assert_eq!(first(&h).as_deref(), Some("hd"));
    let View::Streams(v) = h.view(1) else {
        panic!("streams")
    };
    let reasons: Vec<&str> = v.items[0]
        .reasons
        .iter()
        .map(|r| r.label.as_str())
        .collect();
    assert!(reasons.contains(&"preferred quality 720p"), "{reasons:?}");
    assert_eq!(prefs_view(&h, 5), saved);

    // The same again changes nothing.
    assert!(h.send(Command::SetPreferences(saved)).is_empty());
}

#[test]
fn subtitle_languages_order_subtitles_and_saved_ones_apply_at_start() {
    let mut h = Harness::new().with(full("a"));
    h.msg(Msg::Loaded(duckly_ports::StoreSnapshot {
        preferences: Some(Preferences {
            subtitle_langs: vec![LangTag::new("sr"), LangTag::new("en")],
            ..Preferences::default()
        }),
        ..Default::default()
    }));
    let fx = h.send(subscribe(
        1,
        QueryKind::Subtitles {
            video: video(),
            hints: duckly_model::SubtitleHints::default(),
        },
    ));
    let sub = |lang: &str| SubtitleCandidate {
        url: url(&format!("https://s.example.invalid/{lang}.srt")),
        lang: LangTag::new(lang),
        origin: duckly_model::SubOrigin::Provider,
        provider: Some(ProviderId::new("a")),
    };
    h.respond(
        req_for(&fx, "a"),
        Ok(Parsed::clean(ProviderResponse::Subtitles(vec![
            sub("de"),
            sub("en"),
            sub("sr"),
        ]))),
    );
    let View::Subtitles(v) = h.view(1) else {
        panic!("subtitles")
    };
    let langs: Vec<&str> = v.items.iter().map(|s| s.lang.as_str()).collect();
    assert_eq!(&langs[..2], ["sr", "en"]);
}

#[test]
fn stopping_early_saves_the_position_and_closes_the_session_without_marking_watched() {
    let mut h = Harness::new().with(full("a"));
    bytes_stream(&mut h);
    play_through_gateway(&mut h, "g1");
    h.send(Command::PlayerReport(PlayerReport::Position {
        position_ms: 30_000,
        duration_ms: Some(100_000),
    }));
    h.advance(Duration::from_secs(1));
    let fx = h.send(Command::PlayerReport(PlayerReport::Stopped));
    assert!(fx.contains(&Effect::Unpublish("g1".to_string())));
    let saved = fx.iter().find_map(|e| match e {
        Effect::Persist(StoreOp::UpsertProgress(p)) => Some(p.clone()),
        _ => None,
    });
    let saved = saved.expect("position saved");
    assert_eq!(saved.position_ms, 30_000);
    assert!(!saved.watched);
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Emit(Event::Notice { .. }))),
        "no warning"
    );
    assert!(h.state.playing.is_none());
    assert!(
        h.send(Command::PlayerReport(PlayerReport::Stopped))
            .is_empty(),
        "nothing is playing any more"
    );
}

// ---- library ----------------------------------------------------------------------

fn library_ids(h: &Harness, query: u64) -> Vec<(String, String)> {
    let View::Library(v) = h.view(query) else {
        panic!("a library view")
    };
    v.items.into_iter().map(|i| (i.media.id, i.title)).collect()
}

#[test]
fn the_library_names_titles_from_what_is_loaded_newest_first() {
    let mut h = Harness::new().with(searchable("a")).with(full("b"));
    h.send(subscribe(9, QueryKind::Library));
    // A search result gives tt0000001 its name.
    let fx = h.send(subscribe(1, search("film")));
    h.respond(req_for(&fx, "a"), catalog("a", &["tt0000001"], 0));
    // Open details give tt9 its name and poster.
    let fx = h.send(subscribe(2, meta("tt9")));
    let mut show = MediaDetails::new(MediaRef::new(movie(), "tt9"), "Show", ProviderId::new("b"));
    show.poster = Some(url("https://img.example.invalid/tt9.jpg"));
    h.respond(
        req_for(&fx, "b"),
        Ok(Parsed::clean(ProviderResponse::Meta(Box::new(show)))),
    );

    let add = |id: &str| Command::LibraryAdd(MediaRef::new(movie(), id));
    let fx = h.send(add("tt0000001"));
    assert!(matches!(
        fx.as_slice(),
        [Effect::Persist(StoreOp::LibraryAdd(item))] if item.title == "Film tt0000001"
    ));
    let fx = h.send(add("tt9"));
    let Some(Effect::Persist(StoreOp::LibraryAdd(item))) = fx.first() else {
        panic!("saved")
    };
    assert_eq!(
        item.poster,
        Some(url("https://img.example.invalid/tt9.jpg"))
    );
    h.send(add("tt404"));
    assert!(h.state.touched.contains(&QueryId(9)));
    assert_eq!(
        library_ids(&h, 9),
        [
            ("tt404".to_string(), "tt404".to_string()),
            ("tt9".to_string(), "Show".to_string()),
            ("tt0000001".to_string(), "Film tt0000001".to_string()),
        ],
        "newest first; unknown titles show their id"
    );

    assert!(h.send(add("tt9")).is_empty(), "already saved");
    let fx = h.send(Command::LibraryRemove(MediaRef::new(movie(), "tt9")));
    assert_eq!(
        fx,
        vec![Effect::Persist(StoreOp::LibraryRemove(MediaRef::new(
            movie(),
            "tt9"
        )))]
    );
    assert!(
        h.send(Command::LibraryRemove(MediaRef::new(movie(), "tt9")))
            .is_empty()
    );
    assert_eq!(library_ids(&h, 9).len(), 2);
}

#[test]
fn the_saved_library_is_there_at_start() {
    let mut h = Harness::new();
    let saved = |id: &str| duckly_model::LibraryItem {
        media: MediaRef::new(movie(), id),
        title: id.to_uppercase(),
        poster: None,
        added_at: None,
    };
    h.msg(Msg::Loaded(duckly_ports::StoreSnapshot {
        library: vec![saved("b"), saved("a")],
        ..Default::default()
    }));
    h.send(subscribe(9, QueryKind::Library));
    assert_eq!(
        library_ids(&h, 9),
        [
            ("b".to_string(), "B".to_string()),
            ("a".to_string(), "A".to_string())
        ]
    );
}

// ---- playing downloads ------------------------------------------------------------

#[test]
fn a_download_without_its_video_plays_but_records_nothing() {
    let mut h = Harness::new();
    let fx = h.send(Command::PlayDownload("h1".to_string()));
    let Some(Effect::OpenDownload { req, id }) = fx.first().cloned() else {
        panic!("look it up: {fx:?}")
    };
    assert_eq!(id, "h1");
    let fx = h.msg(Msg::DownloadOpened {
        req,
        result: Ok(duckly_ports::DownloadSource {
            source: StreamSource::Url {
                url: url("https://v.example.invalid/f.mkv"),
            },
            video: None,
            title: Some("Old film".to_string()),
            kept: true,
        }),
    });
    let Some(Effect::Resolve {
        keep, title, video, ..
    }) = fx.first()
    else {
        panic!("resolve: {fx:?}")
    };
    assert!(*keep && video.is_none());
    assert_eq!(title.as_deref(), Some("Old film"));
    let fx = h.msg(Msg::Resolved {
        req,
        result: Ok(Resolved::Bytes(std::sync::Arc::new(EmptyBytes))),
    });
    assert!(matches!(fx.first(), Some(Effect::Publish { .. })));
    let local = url("http://127.0.0.1:11470/s/x/f.mkv");
    let fx = h.msg(Msg::Published {
        req,
        result: Ok(published(&local, "g9")),
    });
    assert!(
        matches!(fx.as_slice(), [Effect::Emit(Event::PlaybackReady { .. })]),
        "no stream memory, no progress: {fx:?}"
    );
    let fx = h.send(Command::PlayerReport(PlayerReport::Position {
        position_ms: 5_000,
        duration_ms: Some(10_000),
    }));
    assert!(fx.is_empty());
    let fx = h.send(Command::PlayerReport(PlayerReport::Stopped));
    assert_eq!(fx, vec![Effect::Unpublish("g9".to_string())]);
    assert!(h.state.progress.is_empty());
}

#[test]
fn a_download_that_is_gone_fails_the_playback() {
    let mut h = Harness::new();
    let fx = h.send(Command::PlayDownload("gone".to_string()));
    let Some(Effect::OpenDownload { req, .. }) = fx.first().cloned() else {
        panic!("look it up")
    };
    let fx = h.msg(Msg::DownloadOpened {
        req,
        result: Err(duckly_protocol::ApiError::new(
            duckly_protocol::ErrorCode::InvalidInput,
            "no such download",
        )),
    });
    assert!(matches!(
        fx.as_slice(),
        [Effect::Emit(Event::PlaybackFailed { .. })]
    ));
    assert!(
        h.msg(Msg::DownloadOpened {
            req,
            result: Err(duckly_protocol::ApiError::new(
                duckly_protocol::ErrorCode::InvalidInput,
                "late"
            )),
        })
        .is_empty(),
        "a second answer is ignored"
    );
}
