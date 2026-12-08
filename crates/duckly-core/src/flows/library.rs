//! The user's library of saved titles (decision 047).

use duckly_model::{LibraryItem, MediaRef, QueryId, Url};
use duckly_ports::StoreOp;
use duckly_protocol::{LibraryView, QueryKind};

use crate::{Effect, Query, QueryData, State};

pub(crate) fn subscribe(state: &mut State, id: QueryId, kind: QueryKind) -> Vec<Effect> {
    state
        .queries
        .insert(id, Query::new(kind, QueryData::Library));
    Vec::new()
}

/// Saves a title, named and pictured from what the engine has open (details first,
/// then any loaded list). Already saved: nothing happens.
pub(crate) fn add(state: &mut State, media: MediaRef) -> Vec<Effect> {
    if state.library.iter().any(|i| i.media == media) {
        return Vec::new();
    }
    let (title, poster) = known(state, &media).unwrap_or_else(|| (media.id.clone(), None));
    let item = LibraryItem {
        media,
        title,
        poster,
        added_at: None,
    };
    state.library.insert(0, item.clone());
    touch(state);
    vec![Effect::Persist(StoreOp::LibraryAdd(item))]
}

/// Takes a title out. Not saved: nothing happens.
pub(crate) fn remove(state: &mut State, media: &MediaRef) -> Vec<Effect> {
    let before = state.library.len();
    state.library.retain(|i| i.media != *media);
    if state.library.len() == before {
        return Vec::new();
    }
    touch(state);
    vec![Effect::Persist(StoreOp::LibraryRemove(media.clone()))]
}

/// Startup: the store gives them newest first.
pub(crate) fn loaded(state: &mut State, items: Vec<LibraryItem>) {
    state.library = items;
    touch(state);
}

pub(crate) fn view(state: &State) -> LibraryView {
    LibraryView {
        items: state.library.clone(),
    }
}

/// Title and poster from open details, else from a home row, shelf or search result.
fn known(state: &State, media: &MediaRef) -> Option<(String, Option<Url>)> {
    let details = state.queries.values().find_map(|q| match &q.data {
        QueryData::Meta {
            details: Some(d), ..
        } if d.media == *media => Some((d.title.clone(), d.poster.clone())),
        _ => None,
    });
    details.or_else(|| {
        state.queries.values().find_map(|q| {
            let mut lists: Vec<&[duckly_model::MediaPreview]> = Vec::new();
            match &q.data {
                QueryData::Home { shelves, .. } => {
                    lists.extend(shelves.values().map(|s| s.items.as_slice()));
                }
                QueryData::Shelf { shelf, .. } => lists.push(&shelf.items),
                QueryData::Search { results, .. } => {
                    lists.extend(results.values().map(Vec::as_slice));
                }
                _ => {}
            }
            lists
                .into_iter()
                .flatten()
                .find(|p| p.media == *media)
                .map(|p| (p.title.clone(), p.poster.clone()))
        })
    })
}

fn touch(state: &mut State) {
    let ids: Vec<QueryId> = state
        .queries
        .iter()
        .filter(|(_, q)| matches!(q.data, QueryData::Library))
        .map(|(id, _)| *id)
        .collect();
    state.touched.extend(ids);
}
