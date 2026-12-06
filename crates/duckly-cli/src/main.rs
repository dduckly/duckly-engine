//! Developer CLI for duckly. For now a scratch pad that drives the core by hand.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use duckly_core::{Effect, Msg, Outcome, State, TimerId, update};
use duckly_model::{FailureKind, ProviderDescriptor, ProviderId, QueryId, RequestId};
use duckly_ports::{
    HttpRequest, HttpResponse, HttpTransport, Limits, Provider, ProviderError, RequestCtx, Timings,
    TransportError,
};
use duckly_protocol::{Command, QueryKind};
use duckly_stremio::{StremioProvider, base_url, parse_manifest, to_descriptor};
use futures::executor::block_on;
use url::Url;

const MANIFEST: &str = r#"{
  "id": "org.example.addon", "version": "1.0.0", "name": "Example Addon",
  "resources": ["catalog"], "types": ["movie", "series"],
  "catalogs": [
    { "type": "movie", "id": "top", "extra": [ { "name": "search", "isRequired": true } ] },
    { "type": "series", "id": "top", "extra": [ { "name": "search", "isRequired": true } ] }
  ]
}"#;

const CATALOG: &str = r#"{ "metas": [
  { "id": "tt0000001", "type": "movie", "name": "Example Film" },
  { "id": "tt0000002", "type": "movie", "name": "Another Film" }
] }"#;

/// Addon `a` finds things, `b` is down, `c` finds nothing, `d` will be disabled.
struct FakeTransport;

#[async_trait]
impl HttpTransport for FakeTransport {
    async fn get(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let path = req.url.path();
        let (status, body) = if path.ends_with("/manifest.json") {
            (200, MANIFEST)
        } else if path.starts_with("/a/catalog/") {
            (200, CATALOG)
        } else if path.starts_with("/b/catalog/") {
            (503, "{}")
        } else if path.starts_with("/c/catalog/") {
            (200, r#"{ "metas": [] }"#)
        } else {
            (404, "{}")
        };
        Ok(HttpResponse {
            status,
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: Bytes::from_static(body.as_bytes()),
            timings: Timings::default(),
        })
    }
}

/// Install by hand for now: fetch the manifest, parse it, build a provider.
fn install(
    transport: &Arc<FakeTransport>,
    name: &str,
) -> Result<(ProviderDescriptor, Arc<dyn Provider>), Box<dyn Error>> {
    let url = format!("https://addons.example.invalid/{name}/manifest.json");
    let request = HttpRequest::get(Url::parse(&url)?, Limits::manifest());
    let response = block_on(transport.get(request))?;
    let manifest = parse_manifest(&response.body)?;
    let id = ProviderId::new(format!("stremio:{name}"));
    let descriptor = to_descriptor(&manifest.value, id);
    let provider: Arc<dyn Provider> = Arc::new(StremioProvider::new(
        descriptor.clone(),
        base_url(&url)?,
        transport.clone(),
    ));
    Ok((descriptor, provider))
}

fn short(effect: &Effect) -> String {
    match effect {
        Effect::Fetch { req, provider, .. } => format!("fetch #{req} -> {provider}"),
        Effect::Cancel { req } => format!("cancel #{req}"),
        Effect::SetTimer { id, .. } => format!("set timer {id:?}"),
        Effect::CancelTimer(id) => format!("cancel timer {id:?}"),
    }
}

/// A tiny stand-in for duckly-engine: runs effects one by one, synchronously.
/// Providers listed in `silent` never answer, as if they hung.
fn run(
    state: &mut State,
    providers: &BTreeMap<ProviderId, Arc<dyn Provider>>,
    silent: &[&str],
    first: Vec<Effect>,
) {
    let mut queue: VecDeque<Effect> = first.into();
    while let Some(effect) = queue.pop_front() {
        println!("  effect: {}", short(&effect));
        let Effect::Fetch {
            req,
            provider,
            request,
            ..
        } = effect
        else {
            continue;
        };
        if silent.contains(&provider.as_str()) {
            println!("    ({provider} does not answer)");
            continue;
        }
        let Some(p) = providers.get(&provider) else {
            continue;
        };
        let started = Instant::now();
        let result = block_on(p.fetch(request, &RequestCtx { request_id: req }));
        let msg = Msg::Response {
            req,
            elapsed: started.elapsed(),
            result,
        };
        queue.extend(update(state, msg, Instant::now()));
    }
}

fn print_query(state: &State, id: QueryId) {
    let Some(query) = state.queries.get(&id) else {
        println!("  query {id}: gone");
        return;
    };
    for (target, outcome) in &query.targets {
        let text = match outcome {
            Outcome::Pending => "pending".to_string(),
            Outcome::Results(items) => format!("{} results", items.len()),
            Outcome::Empty => "empty".to_string(),
            Outcome::Failed(kind) => format!("failed: {kind:?}"),
            Outcome::Skipped(reason) => format!("skipped: {reason:?}"),
        };
        println!("  {} {:<10} {text}", target.provider, target.catalog);
    }
    println!("  pending: {}", query.pending());
}

fn print_load(state: &State) {
    for (provider, running, queued) in state.sched.load() {
        println!("  {provider}: running {running}, queued {queued}");
    }
}

fn search(id: u64, text: &str) -> Msg {
    Msg::Cmd(Command::Subscribe {
        id: QueryId(id),
        kind: QueryKind::Search {
            text: text.to_string(),
        },
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let transport = Arc::new(FakeTransport);
    let mut state = State::default();
    let mut providers = BTreeMap::new();
    for name in ["a", "b", "c", "d"] {
        let (descriptor, provider) = install(&transport, name)?;
        providers.insert(descriptor.id.clone(), provider);
        state.add_provider(descriptor);
    }
    if let Some(entry) = state.providers.get_mut(&ProviderId::new("stremio:d")) {
        entry.enabled = false;
    }

    // One request at a time per provider, so the queue becomes visible.
    state.cfg.max_per_provider = 1;

    println!("search \"example\" (max 1 per provider, b hangs):");
    let t0 = Instant::now();
    let effects = update(&mut state, search(1, "example"), t0);
    print_load(&state);
    run(&mut state, &providers, &["stremio:b"], effects);
    print_query(&state, QueryId(1));

    // We drive the clock by hand: the reducer only knows the `now` we pass in.
    let deadline = Msg::Timer(TimerId::Deadline(QueryId(1)));
    let early = t0
        .checked_add(Duration::from_secs(1))
        .ok_or("clock overflow")?;
    let effects = update(&mut state, deadline.clone(), early);
    println!("timer at +1 s (too early): {} effects", effects.len());

    let past = t0
        .checked_add(Duration::from_secs(9))
        .ok_or("clock overflow")?;
    println!("timer at +9 s:");
    for effect in update(&mut state, deadline, past) {
        println!("  effect: {}", short(&effect));
    }
    print_query(&state, QueryId(1));
    print_load(&state);

    println!("subscribe and leave right away:");
    let effects = update(&mut state, search(2, "other"), Instant::now());
    for effect in &effects {
        println!("  effect: {}", short(effect));
    }
    let unsubscribe = Msg::Cmd(Command::Unsubscribe(QueryId(2)));
    for effect in update(&mut state, unsubscribe, Instant::now()) {
        println!("  effect: {}", short(&effect));
    }
    print_load(&state);

    // The runtime may still deliver an answer for a cancelled request. It must be ignored.
    let late = Msg::Response {
        req: RequestId(9),
        elapsed: Duration::from_millis(900),
        result: Err(ProviderError::new(FailureKind::HttpStatus(500), "late")),
    };
    let effects = update(&mut state, late, Instant::now());
    println!(
        "  late response: {} effects, in flight: {}",
        effects.len(),
        state.inflight.len()
    );
    print_query(&state, QueryId(2));
    println!("revision: {}", state.revision);

    Ok(())
}
