//! The reducer: `update(&mut State, Msg, Instant) -> Vec<Effect>`.

use std::collections::BTreeMap;
use std::time::Instant;

use duckly_model::{
    Extras, FailureKind, NotEligibleReason, Parsed, ProviderId, QueryId, RequestId,
};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::{Command, QueryKind};

use crate::{Effect, Inflight, Job, Msg, Outcome, Query, State, Target};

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
        let job = Job {
            req,
            provider: target.provider.clone(),
            request,
            timeout: state.cfg.request_timeout,
        };
        state.inflight.insert(req, Inflight { query: id, target });
        state
            .sched
            .enqueue(job, state.cfg.max_per_provider, &mut effects);
    }
    state.queries.insert(id, Query { kind, targets });
    effects
}

fn unsubscribe(state: &mut State, id: QueryId) -> Vec<Effect> {
    if state.queries.remove(&id).is_none() {
        return Vec::new();
    }
    let mut mine: Vec<(RequestId, ProviderId)> = state
        .inflight
        .iter()
        .filter(|(_, flight)| flight.query == id)
        .map(|(req, flight)| (*req, flight.target.provider.clone()))
        .collect();
    // HashMap order is random; sorting keeps the effects deterministic.
    mine.sort();

    let mut effects = Vec::new();
    // First drop queued jobs, so freeing a slot below cannot start one of them.
    mine.retain(|(req, provider)| {
        let was_queued = state.sched.drop_queued(provider, *req);
        if was_queued {
            state.inflight.remove(req);
        }
        !was_queued
    });
    // What is left is running: cancel it and free its slot.
    let max = state.cfg.max_per_provider;
    for (req, provider) in mine {
        state.inflight.remove(&req);
        effects.push(Effect::Cancel { req });
        state.sched.finish(&provider, req, max, &mut effects);
    }
    effects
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
    // The slot is free again: the next queued job for this provider may start.
    let mut effects = Vec::new();
    let max = state.cfg.max_per_provider;
    state
        .sched
        .finish(&flight.target.provider, req, max, &mut effects);
    let Some(query) = state.queries.get_mut(&flight.query) else {
        return effects;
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
    effects
}
