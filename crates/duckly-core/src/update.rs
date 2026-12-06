//! The reducer: `update(&mut State, Msg, Instant) -> Vec<Effect>`.

use std::collections::BTreeMap;
use std::time::Instant;

use duckly_model::{
    Extras, FailureKind, NotEligibleReason, Parsed, Phase, ProviderId, QueryId, RequestId,
};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::{Command, QueryKind};

use crate::{Effect, Inflight, Job, Msg, Outcome, Query, State, Target, TimerId};

/// Applies one message. Synchronous, deterministic, no I/O.
pub fn update(state: &mut State, msg: Msg, now: Instant) -> Vec<Effect> {
    state.revision = state.revision.wrapping_add(1);
    match msg {
        Msg::Cmd(cmd) => command(state, cmd, now),
        Msg::Response { req, result, .. } => response(state, req, result),
        Msg::Timer(id) => timer(state, id, now),
    }
}

fn command(state: &mut State, cmd: Command, now: Instant) -> Vec<Effect> {
    match cmd {
        Command::Subscribe { id, kind } => subscribe(state, id, kind, now),
        Command::Unsubscribe(id) => unsubscribe(state, id),
        _ => Vec::new(),
    }
}

fn subscribe(state: &mut State, id: QueryId, kind: QueryKind, now: Instant) -> Vec<Effect> {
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

    let waiting = !planned.is_empty();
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

    // Only set a deadline when there is something to wait for.
    let deadline = if waiting {
        // `Instant + Duration` panics on overflow; `checked_add` does not.
        let at = now.checked_add(state.cfg.search_deadline).unwrap_or(now);
        effects.push(Effect::SetTimer {
            id: TimerId::Deadline(id),
            at,
        });
        Some(at)
    } else {
        None
    };
    state.queries.insert(
        id,
        Query {
            kind,
            targets,
            deadline,
        },
    );
    effects
}

/// Stops every request of a query: queued jobs silently, running ones with `Cancel`.
/// Returns the effects and the targets that were still waiting.
fn stop_requests(state: &mut State, id: QueryId) -> (Vec<Effect>, Vec<Target>) {
    let mut mine: Vec<(RequestId, ProviderId)> = state
        .inflight
        .iter()
        .filter(|(_, flight)| flight.query == id)
        .map(|(req, flight)| (*req, flight.target.provider.clone()))
        .collect();
    // HashMap order is random; sorting keeps the effects deterministic.
    mine.sort();

    // First drop queued jobs, so freeing a slot below cannot start one of them.
    let mut stopped = Vec::new();
    let mut running = Vec::new();
    for (req, provider) in mine {
        if !state.sched.drop_queued(&provider, req) {
            running.push((req, provider));
        }
        if let Some(flight) = state.inflight.remove(&req) {
            stopped.push(flight.target);
        }
    }

    let mut effects = Vec::new();
    let max = state.cfg.max_per_provider;
    for (req, provider) in running {
        effects.push(Effect::Cancel { req });
        state.sched.finish(&provider, req, max, &mut effects);
    }
    (effects, stopped)
}

fn unsubscribe(state: &mut State, id: QueryId) -> Vec<Effect> {
    let Some(query) = state.queries.remove(&id) else {
        return Vec::new();
    };
    let mut effects = Vec::new();
    if query.deadline.is_some() {
        effects.push(Effect::CancelTimer(TimerId::Deadline(id)));
    }
    let (stopped, _) = stop_requests(state, id);
    effects.extend(stopped);
    effects
}

fn timer(state: &mut State, id: TimerId, now: Instant) -> Vec<Effect> {
    match id {
        TimerId::Deadline(query) => deadline(state, query, now),
    }
}

fn deadline(state: &mut State, id: QueryId, now: Instant) -> Vec<Effect> {
    // A timer of a replaced query may still arrive. Act only when our own deadline has passed.
    let due = state
        .queries
        .get(&id)
        .and_then(|query| query.deadline)
        .is_some_and(|at| now >= at);
    if !due {
        return Vec::new();
    }

    let (effects, stopped) = stop_requests(state, id);
    if let Some(query) = state.queries.get_mut(&id) {
        query.deadline = None;
        let timeout = FailureKind::Timeout {
            phase: Phase::Overall,
        };
        for target in stopped {
            query
                .targets
                .insert(target, Outcome::Failed(timeout.clone()));
        }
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

    // Everyone answered: the deadline is no longer needed.
    if query.pending() == 0 && query.deadline.take().is_some() {
        effects.push(Effect::CancelTimer(TimerId::Deadline(flight.query)));
    }
    effects
}
