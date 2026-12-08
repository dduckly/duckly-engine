//! Managing installed providers: list, enable, remove, reorder, load at startup.

use std::time::Instant;

use duckly_model::{ProviderId, QueryId, ResourceKind};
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
        scopes: entry.scopes.clone(),
    }
}

fn save(state: &mut State, id: &ProviderId) -> Vec<Effect> {
    let Some(entry) = state.providers.get(id) else {
        return Vec::new();
    };
    let saved = stored(entry);
    state.providers_changed();
    vec![Effect::Persist(StoreOp::UpsertProvider(saved))]
}

/// Which resources a provider may receive; `None` allows all.
pub(crate) fn set_scopes(
    state: &mut State,
    id: &ProviderId,
    scopes: Option<Vec<ResourceKind>>,
) -> Vec<Effect> {
    let Some(entry) = state.providers.get_mut(id) else {
        return Vec::new();
    };
    entry.scopes = scopes;
    save(state, id)
}

/// Whether the video file hash may go to a provider.
pub(crate) fn set_send_video_hash(
    state: &mut State,
    id: &ProviderId,
    allowed: bool,
) -> Vec<Effect> {
    let Some(entry) = state.providers.get_mut(id) else {
        return Vec::new();
    };
    entry.descriptor.flags.send_video_hash = allowed;
    save(state, id)
}

pub(crate) fn remove(state: &mut State, id: &ProviderId) -> Vec<Effect> {
    if state.providers.remove(id).is_none() {
        return Vec::new();
    }
    state.health.remove(id);
    state.providers_changed();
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
    state.providers_changed();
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
    state.providers_changed();
    vec![Effect::Persist(StoreOp::SetProviderOrder(full))]
}

/// Startup: take over saved providers, progress and memory.
pub(crate) fn loaded(state: &mut State, snapshot: StoreSnapshot, now: Instant) -> Vec<Effect> {
    let mut effects = Vec::new();
    let snapshot_preferences = snapshot.preferences;
    super::library::loaded(state, snapshot.library);
    for saved in snapshot.providers {
        effects.push(Effect::RegisterProvider(saved.clone()));
        state.providers.insert(
            saved.descriptor.id.clone(),
            ProviderEntry {
                descriptor: saved.descriptor,
                transport_url: saved.transport_url,
                enabled: saved.enabled,
                position: saved.position,
                scopes: saved.scopes,
            },
        );
    }
    for progress in snapshot.progress {
        state.progress.insert(progress.video.clone(), progress);
    }
    super::watching::rank_loaded(state);
    if let Some(prefs) = &snapshot_preferences {
        super::preferences::apply(state, prefs);
    }
    state.memory = snapshot.memory;
    state.providers_changed();
    if !state.providers.is_empty() {
        effects.extend(super::install::arm_refresh(state, now));
    }
    effects
}
