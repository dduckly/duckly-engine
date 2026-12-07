//! Shared machinery of every flow: send through breaker and scheduler, stop, time out.

use std::time::{Duration, Instant};

use duckly_model::{FailureKind, Phase, ProviderId, QueryId, RequestId, ResourceKind};
use duckly_ports::ProviderRequest;
use duckly_protocol::{AddonOutcome, SkipReason};

use crate::health::CallResult;
use crate::{Effect, Inflight, Job, State, Target, TimerId};

/// Instant `by` after `now`, without panicking on overflow.
pub(crate) fn later(now: Instant, by: Duration) -> Instant {
    now.checked_add(by).unwrap_or(now)
}

/// Sends one request for a target if the breaker allows it.
/// Returns the outcome to record: `Pending`, or `Skipped(CircuitOpen)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn dispatch(
    state: &mut State,
    query: QueryId,
    target: Target,
    resource: ResourceKind,
    request: ProviderRequest,
    timeout: Duration,
    now: Instant,
    effects: &mut Vec<Effect>,
) -> AddonOutcome {
    let allowed = state
        .health
        .entry(target.provider.clone())
        .or_default()
        .allow(&resource, now);
    if !allowed {
        return AddonOutcome::Skipped(SkipReason::CircuitOpen);
    }
    let req = state.alloc_req();
    let job = Job {
        req,
        provider: target.provider.clone(),
        request,
        timeout,
    };
    state.inflight.insert(
        req,
        Inflight {
            query,
            target,
            resource,
        },
    );
    state
        .sched
        .enqueue(job, state.cfg.max_per_provider, effects);
    AddonOutcome::Pending
}

/// A request of a query that was stopped.
pub(crate) struct Stopped {
    pub target: Target,
    pub resource: ResourceKind,
    pub running: bool,
}

/// Stops every request of a query: queued jobs silently, running ones with `Cancel`.
pub(crate) fn stop_requests(
    state: &mut State,
    id: QueryId,
    effects: &mut Vec<Effect>,
) -> Vec<Stopped> {
    stop_where(state, effects, |flight| flight.query == id)
}

/// Stops the requests of one target of a query.
pub(crate) fn stop_target(
    state: &mut State,
    id: QueryId,
    target: &Target,
    effects: &mut Vec<Effect>,
) -> Vec<Stopped> {
    stop_where(state, effects, |flight| {
        flight.query == id && flight.target == *target
    })
}

fn stop_where(
    state: &mut State,
    effects: &mut Vec<Effect>,
    which: impl Fn(&Inflight) -> bool,
) -> Vec<Stopped> {
    let mut mine: Vec<(RequestId, ProviderId)> = state
        .inflight
        .iter()
        .filter(|(_, flight)| which(flight))
        .map(|(req, flight)| (*req, flight.target.provider.clone()))
        .collect();
    // HashMap order is random; sorting keeps the effects deterministic.
    mine.sort();

    // First drop queued jobs, so freeing a slot below cannot start one of them.
    let mut stopped = Vec::new();
    let mut running = Vec::new();
    for (req, provider) in mine {
        let was_queued = state.sched.drop_queued(&provider, req);
        if !was_queued {
            running.push((req, provider));
        }
        if let Some(flight) = state.inflight.remove(&req) {
            stopped.push(Stopped {
                target: flight.target,
                resource: flight.resource,
                running: !was_queued,
            });
        }
    }

    let max = state.cfg.max_per_provider;
    for (req, provider) in running {
        effects.push(Effect::Cancel { req });
        state.sched.finish(&provider, req, max, effects);
    }
    stopped
}

/// Gives back half-open probes of stopped requests that are not the provider's fault.
pub(crate) fn abandon(state: &mut State, stopped: &[Stopped]) {
    for s in stopped {
        if let Some(health) = state.health.get_mut(&s.target.provider) {
            health.abandon(&s.resource);
        }
    }
}

/// Records a finished call in the provider's health.
pub(crate) fn record(
    state: &mut State,
    provider: &ProviderId,
    resource: &ResourceKind,
    result: CallResult,
    elapsed: Option<Duration>,
    failure: Option<&FailureKind>,
    now: Instant,
) {
    let cfg = state.cfg.breaker.clone();
    state
        .health
        .entry(provider.clone())
        .or_default()
        .record(resource, result, elapsed, failure, now, &cfg);
    state.touch_addons();
}

/// Sets the deadline timer of a query if it has anything pending.
pub(crate) fn arm_deadline(
    state: &mut State,
    id: QueryId,
    after: Duration,
    now: Instant,
    effects: &mut Vec<Effect>,
) {
    let Some(query) = state.queries.get_mut(&id) else {
        return;
    };
    if query.pending() == 0 {
        return;
    }
    let at = later(now, after);
    query.deadline = Some(at);
    effects.push(Effect::SetTimer {
        id: TimerId::Deadline(id),
        at,
    });
}

/// Cancels the deadline once nothing is pending.
pub(crate) fn settle(state: &mut State, id: QueryId, effects: &mut Vec<Effect>) {
    if let Some(query) = state.queries.get_mut(&id) {
        if query.pending() == 0 && query.deadline.take().is_some() {
            effects.push(Effect::CancelTimer(TimerId::Deadline(id)));
        }
    }
}

/// The deadline of a query fired: whoever has not answered gets `Timeout`.
pub(crate) fn on_deadline(state: &mut State, id: QueryId, now: Instant) -> Vec<Effect> {
    // A timer of a replaced query may still arrive. Act only when our own deadline has passed.
    let due = state
        .queries
        .get(&id)
        .and_then(|query| query.deadline)
        .is_some_and(|at| now >= at);
    if !due {
        return Vec::new();
    }

    let mut effects = Vec::new();
    let stopped = stop_requests(state, id, &mut effects);
    let timeout = FailureKind::Timeout {
        phase: Phase::Overall,
    };
    for s in &stopped {
        if s.running {
            // Running too long is the provider's fault.
            let result = CallResult::Failure;
            record(
                state,
                &s.target.provider,
                &s.resource,
                result,
                None,
                Some(&timeout),
                now,
            );
        } else if let Some(health) = state.health.get_mut(&s.target.provider) {
            health.abandon(&s.resource);
        }
    }
    if let Some(query) = state.queries.get_mut(&id) {
        query.deadline = None;
        for s in stopped {
            let outcome = AddonOutcome::Failed {
                kind: timeout.clone(),
                elapsed: None,
            };
            query.targets.insert(s.target, outcome);
        }
    }
    state.touch(id);
    effects
}
