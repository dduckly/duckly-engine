//! The user's preferences (decision 045): stored, shown, and applied to ranking.

use duckly_model::{Preferences, QueryId};
use duckly_ports::StoreOp;
use duckly_protocol::QueryKind;

use crate::{Effect, Query, QueryData, State};

pub(crate) fn subscribe(state: &mut State, id: QueryId, kind: QueryKind) -> Vec<Effect> {
    state
        .queries
        .insert(id, Query::new(kind, QueryData::Preferences));
    Vec::new()
}

/// Replaces the preferences, ranks open lists again and saves them.
pub(crate) fn set(state: &mut State, prefs: Preferences) -> Vec<Effect> {
    let prefs = prefs.normalized();
    if prefs == state.cfg.preferences() {
        return Vec::new();
    }
    apply(state, &prefs);
    vec![Effect::Persist(StoreOp::SetPreferences(prefs))]
}

/// Applies saved or new preferences; every view that depends on them is updated.
pub(crate) fn apply(state: &mut State, prefs: &Preferences) {
    state.cfg.apply(prefs);
    let ids: Vec<QueryId> = state
        .queries
        .iter()
        .filter(|(_, q)| {
            matches!(
                q.data,
                QueryData::Streams { .. } | QueryData::Subtitles { .. } | QueryData::Preferences
            )
        })
        .map(|(id, _)| *id)
        .collect();
    state.touched.extend(ids);
}
