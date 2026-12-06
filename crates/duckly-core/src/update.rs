//! The reducer: `update(&mut State, Msg, Instant) -> Vec<Effect>`.

use std::collections::BTreeMap;
use std::time::Instant;

use duckly_model::{Extras, FailureKind, NotEligibleReason, Parsed, QueryId, RequestId};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::{Command, QueryKind};

use crate::{Effect, Inflight, Msg, Outcome, Query, State, Target};

/// Applies one message. Synchronous, deterministic, no I/O.
pub fn update(state: &mut State, msg: Msg, _now: Instant) -> Vec<Effect> {
    state.revision = state.revision.wrapping_add(1);
    match msg {
        Msg::Cmd(cmd) => command(state, cmd),
        Msg::Response { req, result, .. } => response(state, req, result),
    }
}

fn command(state: &mut State, cmd: Command) -> Vec<Effect> {
    match cmd {
        Command::Subscribe { id, kind } => subscribe(state, id, kind),
        Command::Unsubscribe(id) => unsubscribe(state, id),
        _ => Vec::new(),
    }
}

fn subscribe(state: &mut State, id: QueryId, kind: QueryKind) -> Vec<Effect> {
    // Reusing an id replaces the old query, so first cancel what it still waits for.
    let mut effects = unsubscribe(state, id);
    let text = match &kind {
        QueryKind::Search { text } => text.clone(),
        _ => return effects,
    };

    let mut targets = BTreeMap::new();
    let mut planned = Vec::new();
    for (provider, entry) in &state.providers {
        if !entry.enabled {
            let skipped = Outcome::Skipped(NotEligibleReason::Disabled);
            targets.insert(Target::whole(provider), skipped);
            continue;
        }
        let mut asked = false;
        for catalog in entry.descriptor.searchable_catalogs() {
            asked = true;
            let target = Target {
                provider: provider.clone(),
                catalog: format!("{}/{}", catalog.content_type, catalog.catalog_id),
            };
            let request = ProviderRequest::Catalog {
                content_type: catalog.content_type.clone(),
                catalog_id: catalog.catalog_id.clone(),
                extras: Extras {
                    search: Some(text.clone()),
                    ..Default::default()
                },
            };
            targets.insert(target.clone(), Outcome::Pending);
            planned.push((target, request));
        }
        if !asked {
            let skipped = Outcome::Skipped(NotEligibleReason::NoSuchResource);
            targets.insert(Target::whole(provider), skipped);
        }
    }

    for (target, request) in planned {
        let req = state.alloc_req();
        effects.push(Effect::Fetch {
            req,
            provider: target.provider.clone(),
            request,
            timeout: state.cfg.request_timeout,
        });
        state.inflight.insert(req, Inflight { query: id, target });
    }
    state.queries.insert(id, Query { kind, targets });
    effects
}

fn unsubscribe(state: &mut State, id: QueryId) -> Vec<Effect> {
    if state.queries.remove(&id).is_none() {
        return Vec::new();
    }
    let mut cancelled: Vec<RequestId> = state
        .inflight
        .iter()
        .filter(|(_, flight)| flight.query == id)
        .map(|(req, _)| *req)
        .collect();
    // HashMap order is random; sorting keeps the effects deterministic.
    cancelled.sort();
    for req in &cancelled {
        state.inflight.remove(req);
    }
    cancelled
        .into_iter()
        .map(|req| Effect::Cancel { req })
        .collect()
}

fn response(
    state: &mut State,
    req: RequestId,
    result: Result<Parsed<ProviderResponse>, ProviderError>,
) -> Vec<Effect> {
    // Not in flight: cancelled, or from a query that is gone. Drop it silently.
    let Some(flight) = state.inflight.remove(&req) else {
        return Vec::new();
    };
    let Some(query) = state.queries.get_mut(&flight.query) else {
        return Vec::new();
    };

    // Warnings are dropped for now; per-provider diagnostics come later.
    let outcome = match result {
        Ok(parsed) => match parsed.value {
            ProviderResponse::Catalog(page) if page.items.is_empty() => Outcome::Empty,
            ProviderResponse::Catalog(page) => Outcome::Results(page.items),
            _ => Outcome::Failed(FailureKind::InvalidPayload {
                path: "response kind".to_string(),
            }),
        },
        Err(error) => Outcome::Failed(error.kind),
    };
    query.targets.insert(flight.target, outcome);
    Vec::new()
}
