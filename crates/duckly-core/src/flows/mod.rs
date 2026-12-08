//! One module per query kind. Each knows how to start and how to take a response.

pub(crate) mod addons;
pub(crate) mod catalogs;
pub(crate) mod install;
pub(crate) mod library;
pub(crate) mod meta;
pub(crate) mod playback;
pub(crate) mod preferences;
pub(crate) mod streams;
pub(crate) mod watching;

use std::time::{Duration, Instant};

use duckly_model::{FailureKind, QueryId, ResourceKind};
use duckly_ports::ProviderRequest;
use duckly_protocol::{AddonOutcome, SkipReason};

use crate::fanout::dispatch;
use crate::{Effect, ProviderEntry, State, Target};

/// One line of a fan-out plan.
pub(crate) enum Plan {
    /// Do not ask; record why.
    Skip(Target, SkipReason),
    /// Ask.
    Send(Target, ResourceKind, ProviderRequest, Duration),
}

/// Runs a plan: sends what can be sent and records every outcome.
pub(crate) fn execute(
    state: &mut State,
    id: QueryId,
    plan: Vec<Plan>,
    now: Instant,
    effects: &mut Vec<Effect>,
) {
    for line in plan {
        let (target, outcome) = match line {
            Plan::Skip(target, reason) => (target, AddonOutcome::Skipped(reason)),
            Plan::Send(target, resource, request, timeout) => {
                let outcome = dispatch(
                    state,
                    id,
                    target.clone(),
                    resource,
                    request,
                    timeout,
                    now,
                    effects,
                );
                (target, outcome)
            }
        };
        set_outcome(state, id, target, outcome);
    }
}

/// Stores the outcome of one target.
pub(crate) fn set_outcome(state: &mut State, id: QueryId, target: Target, outcome: AddonOutcome) {
    if let Some(query) = state.queries.get_mut(&id) {
        query.targets.insert(target, outcome);
    }
}

/// `Ok` for a non-empty answer, `Empty` otherwise.
pub(crate) fn answered(count: usize, elapsed: Duration) -> AddonOutcome {
    if count == 0 {
        AddonOutcome::Empty { elapsed }
    } else {
        AddonOutcome::Ok { count, elapsed }
    }
}

/// A failed target.
pub(crate) fn failed(kind: FailureKind, elapsed: Option<Duration>) -> AddonOutcome {
    AddonOutcome::Failed { kind, elapsed }
}

/// The provider answered with a different kind of response than asked.
pub(crate) fn wrong_kind() -> FailureKind {
    FailureKind::InvalidPayload {
        path: "response kind".to_string(),
    }
}

/// Disabled providers and resources outside a provider's scopes are skipped.
pub(crate) fn gate(entry: &ProviderEntry, resource: &ResourceKind) -> Option<SkipReason> {
    entry.gate(resource)
}
