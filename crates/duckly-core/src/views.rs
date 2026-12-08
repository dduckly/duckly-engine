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
    AttributeParser, DefaultAttributeParser, Scorer, SearchList, default_scorers, rank_hits,
    rank_streams, rank_subtitles,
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

/// Resources in manifest order, without repeats; catalogs count as `Catalog`.
fn resources_of(d: &duckly_model::ProviderDescriptor) -> Vec<duckly_model::ResourceKind> {
    let mut out: Vec<duckly_model::ResourceKind> = Vec::new();
    let catalogs = (!d.catalogs.is_empty()).then_some(duckly_model::ResourceKind::Catalog);
    for resource in d
        .capabilities
        .iter()
        .map(|c| c.resource.clone())
        .chain(catalogs)
    {
        if !out.contains(&resource) {
            out.push(resource);
        }
    }
    out
}

/// Content types of capabilities and catalogs, without repeats.
fn types_of(d: &duckly_model::ProviderDescriptor) -> Vec<duckly_model::ContentType> {
    let mut out: Vec<duckly_model::ContentType> = Vec::new();
    let all = d
        .capabilities
        .iter()
        .flat_map(|c| c.types.iter())
        .chain(d.catalogs.iter().map(|c| &c.content_type));
    for ty in all {
        if !out.contains(ty) {
            out.push(ty.clone());
        }
    }
    out
}

/// The Stremio settings page: the manifest URL with `/manifest.json` replaced by
/// `/configure`. Only for addons that say they have one.
fn configure_url(entry: &crate::ProviderEntry) -> Option<duckly_model::Url> {
    let flags = &entry.descriptor.flags;
    if !(flags.configurable || flags.configuration_required) {
        return None;
    }
    let base = entry.transport_url.strip_suffix("/manifest.json")?;
    duckly_model::Url::parse(&format!("{base}/configure")).ok()
}

/// Names the catalog behind a search target; a removed provider leaves only the id.
fn search_list<'a>(
    state: &'a State,
    target: &'a crate::Target,
    items: &'a [duckly_model::MediaPreview],
) -> SearchList<'a> {
    let catalog = state.providers.get(&target.provider).and_then(|entry| {
        entry
            .descriptor
            .catalogs
            .iter()
            .find(|c| crate::flows::catalogs::catalog_key(c) == target.key)
    });
    match catalog {
        Some(c) => SearchList {
            catalog_id: &c.catalog_id,
            catalog_name: &c.name,
            items,
        },
        None => {
            let id = target
                .key
                .split_once('/')
                .map_or(target.key.as_str(), |(_, id)| id);
            SearchList::unnamed(id, items)
        }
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
            description: entry.descriptor.description.clone(),
            logo: entry.descriptor.logo.clone(),
            resources: resources_of(&entry.descriptor),
            types: types_of(&entry.descriptor),
            catalogs: entry.descriptor.catalogs.clone(),
            configurable: entry.descriptor.flags.configurable,
            configuration_required: entry.descriptor.flags.configuration_required,
            configure_url: configure_url(entry),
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
        QueryData::Continue => View::Continue(crate::flows::watching::view(state)),
        QueryData::Preferences => View::Preferences(state.cfg.preferences()),
        QueryData::Library => View::Library(crate::flows::library::view(state)),
        QueryData::Search { text, results } => View::Search(SearchView {
            query: text.clone(),
            hits: rank_hits(
                text,
                results
                    .iter()
                    .map(|(t, items)| search_list(state, t, items)),
                position,
            ),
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
                items: rank_subtitles(all, &state.cfg.subtitle_langs),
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
