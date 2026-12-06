//! Managing installed providers: list, enable, remove, reorder, load at startup.

use std::time::Instant;

use duckly_model::{ProviderId, QueryId};
use duckly_ports::{StoreOp, StoreSnapshot, StoredProvider};
use duckly_protocol::QueryKind;

use crate::{Effect, ProviderEntry, Query, QueryData, State};

pub(crate) fn subscribe(state: &mut State, id: QueryId, kind: QueryKind) -> Vec<Effect> {
    state
        .queries
        .insert(id, Query::new(kind, QueryData::Addons));
    Vec::new()
}

/// Saved form of an entry.
pub(crate) fn stored(entry: &ProviderEntry) -> StoredProvider {
    StoredProvider {
        descriptor: entry.descriptor.clone(),
        transport_url: entry.transport_url.clone(),
        enabled: entry.enabled,
        position: entry.position,
    }
}

pub(crate) fn remove(state: &mut State, id: &ProviderId) -> Vec<Effect> {
    if state.providers.remove(id).is_none() {
        return Vec::new();
    }
    state.health.remove(id);
    state.touch_addons();
    vec![
        Effect::Persist(StoreOp::RemoveProvider(id.clone())),
        Effect::UnregisterProvider(id.clone()),
    ]
}

pub(crate) fn enable(state: &mut State, id: &ProviderId, enabled: bool) -> Vec<Effect> {
    let Some(entry) = state.providers.get_mut(id) else {
        return Vec::new();
    };
    entry.enabled = enabled;
    state.touch_addons();
    vec![Effect::Persist(StoreOp::SetProviderEnabled(
        id.clone(),
        enabled,
    ))]
}

/// Listed ids come first, in the given order; the rest keep their relative order.
pub(crate) fn reorder(state: &mut State, order: Vec<ProviderId>) -> Vec<Effect> {
    let mut full: Vec<ProviderId> = order
        .into_iter()
        .filter(|id| state.providers.contains_key(id))
        .collect();
    for entry in state.providers_by_priority() {
        if !full.contains(&entry.descriptor.id) {
            full.push(entry.descriptor.id.clone());
        }
    }
    for (position, id) in full.iter().enumerate() {
        if let Some(entry) = state.providers.get_mut(id) {
            entry.position = u32::try_from(position).unwrap_or(u32::MAX);
        }
    }
    state.touch_addons();
    vec![Effect::Persist(StoreOp::SetProviderOrder(full))]
}

/// Startup: take over saved providers, progress and memory.
pub(crate) fn loaded(state: &mut State, snapshot: StoreSnapshot, _now: Instant) -> Vec<Effect> {
    let mut effects = Vec::new();
    for saved in snapshot.providers {
        effects.push(Effect::RegisterProvider(saved.clone()));
        state.providers.insert(
            saved.descriptor.id.clone(),
            ProviderEntry {
                descriptor: saved.descriptor,
                transport_url: saved.transport_url,
                enabled: saved.enabled,
                position: saved.position,
            },
        );
    }
    for progress in snapshot.progress {
        state.progress.insert(progress.video.clone(), progress);
    }
    state.memory = snapshot.memory;
    state.touch_addons();
    effects
}
