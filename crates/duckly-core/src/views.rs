//! Building the protocol views from state. Pure functions; the engine calls them for
//! the queries in `State::touched` after every `update`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use duckly_model::{QueryId, StreamId};
use duckly_protocol::{
    AddonView, AddonsView, ApiError, ErrorCode, HomeView, Loadable, MetaView, OverlapWarning,
    SearchView, ShelfView, StreamsView, SubtitlesView, TargetOutcome, View,
};

use crate::flows::install::stream_signatures;
use crate::flows::meta;
use crate::rank::{
    AttributeParser, DefaultAttributeParser, Scorer, default_scorers, rank_hits, rank_streams,
    rank_subtitles,
};
use crate::{Health, Query, QueryData, Shelf, State, Target};

/// Strategies used when building views. Swap them to change parsing or ranking.
pub struct Rankers {
    /// Guesses stream attributes.
    pub parser: Box<dyn AttributeParser>,
    /// Stream scoring rules, in order.
    pub scorers: Vec<Box<dyn Scorer>>,
}

impl Default for Rankers {
    fn default() -> Self {
        Self {
            parser: Box::new(DefaultAttributeParser),
            scorers: default_scorers(),
        }
    }
}

fn outcomes(state: &State, query: &Query) -> Vec<TargetOutcome> {
    let mut list: Vec<(&Target, TargetOutcome)> = query
        .targets
        .iter()
        .map(|(target, outcome)| {
            (
                target,
                TargetOutcome {
                    provider: target.provider.clone(),
                    target: target.key.clone(),
                    outcome: outcome.clone(),
                },
            )
        })
        .collect();
    list.sort_by_key(|(t, _)| (state.position_of(&t.provider), (*t).clone()));
    list.into_iter().map(|(_, o)| o).collect()
}

fn shelf_view(target: &Target, shelf: &Shelf, query: &Query) -> ShelfView {
    let state = if shelf.loaded {
        Loadable::Ready(shelf.items.clone())
    } else {
        match query.targets.get(target) {
            None => Loadable::Idle,
            Some(outcome) if outcome.is_pending() => Loadable::Loading,
            Some(outcome) => Loadable::Failed(ApiError::new(
                ErrorCode::ProviderFailed,
                format!("shelf could not be loaded: {outcome:?}"),
            )),
        }
    };
    ShelfView {
        title: shelf.title.clone(),
        content_type: shelf.content_type.clone(),
        provider: target.provider.clone(),
        state,
        next_skip: shelf.next_skip,
        loading_more: shelf.loading_more,
    }
}

fn addons_view(state: &State, now: Instant) -> AddonsView {
    let providers = state
        .providers_by_priority()
        .into_iter()
        .map(|entry| AddonView {
            id: entry.descriptor.id.clone(),
            name: entry.descriptor.name.clone(),
            version: entry.descriptor.version.clone(),
            enabled: entry.enabled,
            position: entry.position,
            local: entry.descriptor.flags.is_local,
            scopes: entry.scopes.clone(),
            send_video_hash: entry.descriptor.flags.send_video_hash,
            health: state
                .health
                .get(&entry.descriptor.id)
                .map_or_else(|| Health::default().view(now), |h| h.view(now)),
        })
        .collect();

    // Two or more enabled providers serving the same streams: suggest priority.
    let mut shared: BTreeMap<(String, String), Vec<duckly_model::ProviderId>> = BTreeMap::new();
    for entry in state.providers_by_priority() {
        if !entry.enabled {
            continue;
        }
        for signature in stream_signatures(&entry.descriptor) {
            shared
                .entry(signature)
                .or_default()
                .push(entry.descriptor.id.clone());
        }
    }
    let overlap = shared
        .into_iter()
        .filter(|(_, ids)| ids.len() >= 2)
        .map(|((content_type, prefix), providers)| OverlapWarning {
            content_type,
            prefix,
            providers,
        })
        .collect();
    AddonsView { providers, overlap }
}

/// Builds the view of one query, with custom ranking strategies.
pub fn view_with(state: &State, id: QueryId, now: Instant, rankers: &Rankers) -> Option<View> {
    let query = state.queries.get(&id)?;
    let complete = query.pending() == 0;
    let position = |p: &duckly_model::ProviderId| state.position_of(p);
    let view = match &query.data {
        QueryData::Addons => View::Addons(addons_view(state, now)),
        QueryData::Search { text, results } => View::Search(SearchView {
            query: text.clone(),
            hits: rank_hits(text, results.values().map(Vec::as_slice), position),
            outcomes: outcomes(state, query),
            complete,
        }),
        QueryData::Home { shelves, order } => View::Home(HomeView {
            shelves: order
                .iter()
                .filter_map(|t| shelves.get(t).map(|s| shelf_view(t, s, query)))
                .collect(),
        }),
        QueryData::Shelf { target, shelf } => View::Shelf(shelf_view(target, shelf, query)),
        QueryData::Meta { details, .. } => {
            let state_of = match details {
                Some(details) => Loadable::Ready(details.clone()),
                None if meta::in_progress(query) => Loadable::Loading,
                None => Loadable::Failed(ApiError::new(
                    ErrorCode::ProviderFailed,
                    "no provider could load the details",
                )),
            };
            View::Meta(MetaView {
                state: state_of,
                outcomes: outcomes(state, query),
            })
        }
        QueryData::Streams { video, candidates } => {
            let binge = state
                .memory
                .iter()
                .rev()
                .find(|m| m.video.content_type == video.content_type)
                .and_then(|m| m.binge_group.as_deref());
            let remembered: BTreeSet<StreamId> =
                state.memory.iter().map(|m| m.stream.clone()).collect();
            let (items, unsupported) = rank_streams(
                candidates,
                rankers.parser.as_ref(),
                &rankers.scorers,
                &state.cfg,
                position,
                binge,
                &remembered,
            );
            View::Streams(StreamsView {
                items,
                unsupported,
                outcomes: outcomes(state, query),
                complete,
            })
        }
        QueryData::Subtitles { video, items } => {
            // Subtitles that came inside streams of the same video count too.
            let embedded = state.queries.values().filter_map(|q| match &q.data {
                QueryData::Streams {
                    video: v,
                    candidates,
                } if v == video => Some(candidates),
                _ => None,
            });
            let all = items.iter().cloned().chain(
                embedded
                    .flatten()
                    .flat_map(|c| c.embedded_subtitles.iter().cloned()),
            );
            View::Subtitles(SubtitlesView {
                items: rank_subtitles(all, &state.cfg.preferred_langs),
                outcomes: outcomes(state, query),
                complete,
            })
        }
    };
    Some(view)
}

/// Builds the view of one query with the default ranking.
pub fn view(state: &State, id: QueryId, now: Instant) -> Option<View> {
    view_with(state, id, now, &Rankers::default())
}
