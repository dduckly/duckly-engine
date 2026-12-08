//! Catalog-based flows: search (fan-out, deadline), home (all feed shelves) and a single
//! shelf with paging.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use duckly_model::{
    CatalogDescriptor, CatalogRole, ContentType, Extras, FailureKind, MediaPreview,
    NotEligibleReason, Page, Parsed, ProviderId, QueryId, ResourceKind,
};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::{QueryKind, SkipReason};

use super::{Plan, answered, execute, failed, gate, set_outcome, wrong_kind};
use crate::fanout::{abandon, arm_deadline, dispatch, settle, stop_target};
use crate::{Effect, Inflight, Query, QueryData, Shelf, State, Target};

pub(crate) fn catalog_key(catalog: &CatalogDescriptor) -> String {
    format!("{}/{}", catalog.content_type, catalog.catalog_id)
}

fn catalog_request(catalog: &CatalogDescriptor, extras: Extras) -> ProviderRequest {
    ProviderRequest::Catalog {
        content_type: catalog.content_type.clone(),
        catalog_id: catalog.catalog_id.clone(),
        extras,
    }
}

// ---- search -------------------------------------------------------------------------

pub(crate) fn subscribe_search(
    state: &mut State,
    id: QueryId,
    kind: QueryKind,
    text: String,
    now: Instant,
) -> Vec<Effect> {
    let mut plan = Vec::new();
    let timeout = state.cfg.catalog_timeout;
    for entry in state.providers_by_priority() {
        let pid = &entry.descriptor.id;
        if let Some(reason) = gate(entry, &ResourceKind::Catalog) {
            plan.push(Plan::Skip(Target::whole(pid), reason));
            continue;
        }
        let mut asked = false;
        for catalog in entry.descriptor.searchable_catalogs() {
            asked = true;
            let extras = Extras {
                search: Some(text.clone()),
                ..Default::default()
            };
            let request = catalog_request(catalog, extras);
            let target = Target::new(pid, catalog_key(catalog));
            plan.push(Plan::Send(target, ResourceKind::Catalog, request, timeout));
        }
        if !asked {
            let reason = SkipReason::NotEligible(NotEligibleReason::NoSuchResource);
            plan.push(Plan::Skip(Target::whole(pid), reason));
        }
    }

    let data = QueryData::Search {
        text,
        results: BTreeMap::new(),
    };
    state.queries.insert(id, Query::new(kind, data));
    let mut effects = Vec::new();
    execute(state, id, plan, now, &mut effects);
    let deadline = state.cfg.search_deadline;
    arm_deadline(state, id, deadline, now, &mut effects);
    effects
}

// ---- home and shelf -----------------------------------------------------------------

fn new_shelf(catalog: &CatalogDescriptor, extras: Extras) -> Shelf {
    Shelf {
        title: catalog.name.clone(),
        content_type: catalog.content_type.clone(),
        catalog_id: catalog.catalog_id.clone(),
        extras,
        items: Vec::new(),
        next_skip: None,
        loaded: false,
        loading_more: false,
    }
}

/// The rows a home shows right now: every feed catalog of every usable provider, in
/// provider priority order.
fn home_rows(state: &State) -> Vec<(Target, CatalogDescriptor)> {
    let mut rows = Vec::new();
    for entry in state.providers_by_priority() {
        if gate(entry, &ResourceKind::Catalog).is_some() {
            continue;
        }
        let pid = &entry.descriptor.id;
        for catalog in &entry.descriptor.catalogs {
            if matches!(catalog.role, CatalogRole::Feed | CatalogRole::Searchable) {
                rows.push((Target::new(pid, catalog_key(catalog)), catalog.clone()));
            }
        }
    }
    rows
}

pub(crate) fn subscribe_home(
    state: &mut State,
    id: QueryId,
    kind: QueryKind,
    now: Instant,
) -> Vec<Effect> {
    let data = QueryData::Home {
        shelves: BTreeMap::new(),
        order: Vec::new(),
    };
    state.queries.insert(id, Query::new(kind, data));
    let mut effects = Vec::new();
    replan_home(state, id, now, &mut effects);
    effects
}

/// Plans every live home query again after the providers changed.
pub(crate) fn replan_homes(state: &mut State, now: Instant) -> Vec<Effect> {
    let homes: Vec<QueryId> = state
        .queries
        .iter()
        .filter(|(_, q)| matches!(q.data, QueryData::Home { .. }))
        .map(|(id, _)| *id)
        .collect();
    let mut effects = Vec::new();
    for id in homes {
        replan_home(state, id, now, &mut effects);
    }
    effects
}

/// Brings a home query in line with the current providers: rows that stay keep their
/// loaded pages, rows of providers that are gone or disabled are dropped (and their
/// requests stopped), new rows are added and loaded.
fn replan_home(state: &mut State, id: QueryId, now: Instant, effects: &mut Vec<Effect>) {
    let rows = home_rows(state);
    let Some(Query {
        data: QueryData::Home { shelves, order },
        targets,
        ..
    }) = state.queries.get_mut(&id)
    else {
        return;
    };
    let wanted: Vec<Target> = rows.iter().map(|(t, _)| t.clone()).collect();
    let gone: Vec<Target> = order
        .iter()
        .filter(|t| !wanted.contains(t))
        .cloned()
        .collect();
    let changed = *order != wanted;
    for target in &gone {
        shelves.remove(target);
        targets.remove(target);
    }
    let mut plan = Vec::new();
    let timeout = state.cfg.catalog_timeout;
    for (target, catalog) in &rows {
        match shelves.get_mut(target) {
            // A refreshed manifest may rename a catalog.
            Some(shelf) => shelf.title.clone_from(&catalog.name),
            None => {
                shelves.insert(target.clone(), new_shelf(catalog, Extras::default()));
                let request = catalog_request(catalog, Extras::default());
                plan.push(Plan::Send(
                    target.clone(),
                    ResourceKind::Catalog,
                    request,
                    timeout,
                ));
            }
        }
    }
    *order = wanted;

    for target in &gone {
        let stopped = stop_target(state, id, target, effects);
        abandon(state, &stopped);
    }
    execute(state, id, plan, now, effects);
    if changed {
        state.touch(id);
    }
}

/// Text value of an extra, by name.
fn value_of(extras: &Extras, name: &str) -> Option<String> {
    match name {
        "search" => extras.search.clone(),
        "genre" => extras.genre.clone(),
        "skip" => extras.skip.map(|n| n.to_string()),
        other => extras.other.get(other).cloned(),
    }
}

/// Checks extras against the catalog. On error returns the path of the bad extra.
pub(crate) fn check_extras(catalog: &CatalogDescriptor, extras: &Extras) -> Result<(), String> {
    for def in &catalog.extras {
        match value_of(extras, &def.name) {
            None if def.required => return Err(format!("extras.{}", def.name)),
            Some(value) if !def.options.is_empty() && !def.options.contains(&value) => {
                return Err(format!("extras.{}", def.name));
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) struct ShelfSpec {
    pub provider: ProviderId,
    pub catalog_id: String,
    pub content_type: ContentType,
    pub extras: Extras,
}

pub(crate) fn subscribe_shelf(
    state: &mut State,
    id: QueryId,
    kind: QueryKind,
    spec: ShelfSpec,
    now: Instant,
) -> Vec<Effect> {
    let mut extras = spec.extras;
    extras.skip = None;
    let found = state.providers.get(&spec.provider).map(|entry| {
        let catalog = entry
            .descriptor
            .catalogs
            .iter()
            .find(|c| c.catalog_id == spec.catalog_id && c.content_type == spec.content_type)
            .cloned();
        (gate(entry, &ResourceKind::Catalog), catalog)
    });

    let target = Target::new(
        &spec.provider,
        format!("{}/{}", spec.content_type, spec.catalog_id),
    );
    let shelf = Shelf {
        title: spec.catalog_id.clone(),
        content_type: spec.content_type.clone(),
        catalog_id: spec.catalog_id.clone(),
        extras: extras.clone(),
        items: Vec::new(),
        next_skip: None,
        loaded: false,
        loading_more: false,
    };
    let data = QueryData::Shelf {
        target: target.clone(),
        shelf,
    };
    state.queries.insert(id, Query::new(kind, data));

    let invalid = |path: &str| {
        failed(
            FailureKind::InvalidRequest {
                path: path.to_string(),
            },
            None,
        )
    };
    let mut effects = Vec::new();
    let outcome = match found {
        None => invalid("provider"),
        Some((Some(reason), _)) => duckly_protocol::AddonOutcome::Skipped(reason),
        Some((None, None)) => invalid("catalog_id"),
        Some((None, Some(catalog))) => {
            if let Some(QueryData::Shelf { shelf, .. }) =
                state.queries.get_mut(&id).map(|q| &mut q.data)
            {
                shelf.title = catalog.name.clone();
            }
            match check_extras(&catalog, &extras) {
                // Required extra missing or not an allowed option: the request is not sent.
                Err(path) => invalid(&path),
                Ok(()) => {
                    let request = catalog_request(&catalog, extras);
                    let timeout = state.cfg.catalog_timeout;
                    dispatch(
                        state,
                        id,
                        target.clone(),
                        ResourceKind::Catalog,
                        request,
                        timeout,
                        now,
                        &mut effects,
                    )
                }
            }
        }
    };
    set_outcome(state, id, target, outcome);
    effects
}

/// The shelf a `LoadMore` is about: the query's only shelf, or row `index` of a home.
fn shelf_mut(data: &mut QueryData, index: Option<u32>) -> Option<(Target, &mut Shelf)> {
    match (data, index) {
        (QueryData::Shelf { target, shelf }, _) => Some((target.clone(), shelf)),
        (QueryData::Home { shelves, order }, Some(i)) => {
            let target = order.get(usize::try_from(i).ok()?)?.clone();
            let shelf = shelves.get_mut(&target)?;
            Some((target, shelf))
        }
        _ => None,
    }
}

/// Loads the next page of a shelf query, or of row `index` of a home query.
pub(crate) fn load_more(
    state: &mut State,
    id: QueryId,
    index: Option<u32>,
    now: Instant,
) -> Vec<Effect> {
    let Some(query) = state.queries.get_mut(&id) else {
        return Vec::new();
    };
    let Some((target, shelf)) = shelf_mut(&mut query.data, index) else {
        return Vec::new();
    };
    let busy = state
        .inflight
        .values()
        .any(|f| f.query == id && f.target == target);
    let Some(skip) = shelf.next_skip else {
        return Vec::new();
    };
    if busy || !shelf.loaded || shelf.loading_more {
        return Vec::new();
    }
    shelf.loading_more = true;
    let extras = Extras {
        skip: Some(skip),
        ..shelf.extras.clone()
    };
    let request = ProviderRequest::Catalog {
        content_type: shelf.content_type.clone(),
        catalog_id: shelf.catalog_id.clone(),
        extras,
    };
    let timeout = state.cfg.catalog_timeout;

    let mut effects = Vec::new();
    let outcome = dispatch(
        state,
        id,
        target.clone(),
        ResourceKind::Catalog,
        request,
        timeout,
        now,
        &mut effects,
    );
    if !outcome.is_pending() {
        let shelf = state
            .queries
            .get_mut(&id)
            .and_then(|q| shelf_mut(&mut q.data, index));
        if let Some((_, shelf)) = shelf {
            shelf.loading_more = false;
        }
    }
    set_outcome(state, id, target, outcome);
    state.touch(id);
    effects
}

fn apply_page(shelf: &mut Shelf, page: Page<MediaPreview>) {
    shelf.items.extend(page.items);
    shelf.next_skip = page.next_skip;
    shelf.loaded = true;
    shelf.loading_more = false;
}

// ---- responses ----------------------------------------------------------------------

pub(crate) fn on_response(
    state: &mut State,
    flight: Inflight,
    elapsed: Duration,
    result: Result<Parsed<ProviderResponse>, ProviderError>,
    effects: &mut Vec<Effect>,
) {
    let id = flight.query;
    let Some(query) = state.queries.get_mut(&id) else {
        return;
    };
    let page = match result {
        Ok(parsed) => match parsed.value {
            ProviderResponse::Catalog(page) => Ok(page),
            _ => Err(wrong_kind()),
        },
        Err(error) => Err(error.kind),
    };

    let outcome = match (&mut query.data, page) {
        (QueryData::Search { results, .. }, Ok(page)) => {
            let count = page.items.len();
            results.insert(flight.target.clone(), page.items);
            answered(count, elapsed)
        }
        (QueryData::Home { shelves, .. }, Ok(page)) => match shelves.get_mut(&flight.target) {
            Some(shelf) => {
                apply_page(shelf, page);
                answered(shelf.items.len(), elapsed)
            }
            None => answered(0, elapsed),
        },
        (QueryData::Shelf { shelf, .. }, Ok(page)) => {
            apply_page(shelf, page);
            answered(shelf.items.len(), elapsed)
        }
        (QueryData::Shelf { shelf, .. }, Err(kind)) => {
            shelf.loading_more = false;
            failed(kind, Some(elapsed))
        }
        (QueryData::Home { shelves, .. }, Err(kind)) => {
            if let Some(shelf) = shelves.get_mut(&flight.target) {
                shelf.loading_more = false;
            }
            failed(kind, Some(elapsed))
        }
        (_, Ok(_)) => answered(0, elapsed),
        (_, Err(kind)) => failed(kind, Some(elapsed)),
    };
    query.targets.insert(flight.target, outcome);
    settle(state, id, effects);
    state.touch(id);
}
