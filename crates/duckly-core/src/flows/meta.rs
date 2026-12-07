//! Meta flow with hedging: ask the best provider; if it stays silent for `hedge_after`,
//! also ask the next one. The first success wins and the rest are cancelled.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use duckly_model::{Eligibility, FailureKind, MediaRef, Parsed, QueryId, ResourceKind, eligible};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::{AddonOutcome, QueryKind, SkipReason};

use super::{failed, gate, set_outcome, wrong_kind};
use crate::fanout::{abandon, dispatch, later, stop_requests};
use crate::{Effect, Inflight, Query, QueryData, State, Target, TimerId};

const KEY: &str = "meta";

pub(crate) fn subscribe(
    state: &mut State,
    id: QueryId,
    kind: QueryKind,
    media: MediaRef,
    now: Instant,
) -> Vec<Effect> {
    let mut queue = VecDeque::new();
    let mut skipped = Vec::new();
    for entry in state.providers_by_priority() {
        let pid = &entry.descriptor.id;
        let verdict = eligible(
            &entry.descriptor,
            &ResourceKind::Meta,
            &media.content_type,
            &media.id,
        );
        if let Some(reason) = gate(entry, &ResourceKind::Meta) {
            skipped.push((Target::new(pid, KEY), reason));
        } else if let Eligibility::NotEligible(reason) = verdict {
            skipped.push((Target::new(pid, KEY), SkipReason::NotEligible(reason)));
        } else {
            queue.push_back(pid.clone());
        }
    }

    let data = QueryData::Meta {
        media,
        queue,
        attempt: 0,
        details: None,
    };
    state.queries.insert(id, Query::new(kind, data));
    for (target, reason) in skipped {
        set_outcome(state, id, target, AddonOutcome::Skipped(reason));
    }
    let mut effects = Vec::new();
    try_next(state, id, now, &mut effects);
    effects
}

/// Asks the next provider in the queue (skipping those whose breaker is open)
/// and arms the hedge timer.
fn try_next(state: &mut State, id: QueryId, now: Instant, effects: &mut Vec<Effect>) {
    loop {
        let Some(QueryData::Meta {
            media,
            queue,
            attempt,
            details: None,
        }) = state.queries.get_mut(&id).map(|q| &mut q.data)
        else {
            return;
        };
        let Some(provider) = queue.pop_front() else {
            return;
        };
        *attempt = attempt.saturating_add(1);
        let attempt = *attempt;
        let request = ProviderRequest::Meta(media.clone());
        let target = Target::new(&provider, KEY);
        let timeout = state.cfg.meta_timeout;
        let outcome = dispatch(
            state,
            id,
            target.clone(),
            ResourceKind::Meta,
            request,
            timeout,
            now,
            effects,
        );
        let sent = outcome.is_pending();
        set_outcome(state, id, target, outcome);
        if sent {
            let at = later(now, state.cfg.hedge_after);
            effects.push(Effect::SetTimer {
                id: TimerId::Hedge(id, attempt),
                at,
            });
            return;
        }
    }
}

/// The hedge timer fired: the current provider is slow, ask the next one too.
pub(crate) fn on_hedge(state: &mut State, id: QueryId, attempt: u32, now: Instant) -> Vec<Effect> {
    let current = match state.queries.get(&id).map(|q| &q.data) {
        Some(QueryData::Meta {
            attempt: current,
            details: None,
            ..
        }) => *current,
        _ => return Vec::new(),
    };
    // Only the timer of the latest attempt counts; older ones are stale.
    if current != attempt {
        return Vec::new();
    }
    let mut effects = Vec::new();
    try_next(state, id, now, &mut effects);
    state.touch(id);
    effects
}

pub(crate) fn on_response(
    state: &mut State,
    flight: Inflight,
    elapsed: Duration,
    result: Result<Parsed<ProviderResponse>, ProviderError>,
    now: Instant,
    effects: &mut Vec<Effect>,
) {
    let id = flight.query;
    let details = match result {
        Ok(parsed) => match parsed.value {
            ProviderResponse::Meta(details) => Ok(details),
            _ => Err(wrong_kind()),
        },
        Err(error) => Err(error.kind),
    };
    let Some(QueryData::Meta {
        details: winner,
        attempt,
        queue,
        ..
    }) = state.queries.get_mut(&id).map(|q| &mut q.data)
    else {
        return;
    };
    let attempt = *attempt;

    match details {
        Ok(details) if winner.is_none() => {
            *winner = Some(details);
            queue.clear();
            set_outcome(
                state,
                id,
                flight.target,
                AddonOutcome::Ok { count: 1, elapsed },
            );
            effects.push(Effect::CancelTimer(TimerId::Hedge(id, attempt)));
            // The others lost the race: cancel them.
            let losers = stop_requests(state, id, effects);
            abandon(state, &losers);
            for loser in losers {
                let outcome = failed(FailureKind::Cancelled, None);
                set_outcome(state, id, loser.target, outcome);
            }
        }
        Ok(_) => set_outcome(
            state,
            id,
            flight.target,
            AddonOutcome::Ok { count: 1, elapsed },
        ),
        Err(kind) => {
            set_outcome(state, id, flight.target, failed(kind, Some(elapsed)));
            // Do not wait for the hedge timer: move on right away.
            effects.push(Effect::CancelTimer(TimerId::Hedge(id, attempt)));
            try_next(state, id, now, effects);
        }
    }
    state.touch(id);
}

/// True while a meta query may still produce details.
pub(crate) fn in_progress(query: &Query) -> bool {
    match &query.data {
        QueryData::Meta { queue, details, .. } => {
            details.is_none() && (query.pending() > 0 || !queue.is_empty())
        }
        _ => false,
    }
}
