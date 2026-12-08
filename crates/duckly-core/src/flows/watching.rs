//! Continue watching (decision 043): started, unfinished videos, most recent first.
//!
//! The core has no wall clock, so "recent" is an order: loaded progress is ranked by the
//! time the engine stamped on it, and every playback or position report moves a video to
//! the front.

use duckly_model::{MediaRef, QueryId, VideoRef};
use duckly_ports::Progress;
use duckly_protocol::{ContinueItem, ContinueView, QueryKind};

use crate::{Effect, Query, QueryData, State};

/// Most items in the view.
pub(crate) const MAX_ITEMS: usize = 20;

pub(crate) fn subscribe(state: &mut State, id: QueryId, kind: QueryKind) -> Vec<Effect> {
    state
        .queries
        .insert(id, Query::new(kind, QueryData::Continue));
    Vec::new()
}

/// What the open details say about a video: item, item title, video title, poster.
/// Without them, the Stremio convention `<item id>:<season>:<episode>` names the item.
pub(crate) fn fill_from_details(state: &State, progress: &mut Progress) {
    let video = &progress.video;
    for query in state.queries.values() {
        let QueryData::Meta {
            details: Some(details),
            ..
        } = &query.data
        else {
            continue;
        };
        let entry = details.videos.iter().find(|v| v.id == video.id);
        if entry.is_none() && details.media.id != video.id {
            continue;
        }
        progress.media = Some(details.media.clone());
        progress.title = Some(details.title.clone());
        progress.video_title = entry.map(|e| e.title.clone()).filter(|t| !t.is_empty());
        progress.poster = details.poster.clone();
        return;
    }
    if progress.media.is_none() {
        progress.media = Some(media_of(video));
    }
}

/// The item a video belongs to, by the Stremio id convention.
fn media_of(video: &VideoRef) -> MediaRef {
    let id = video.id.split(':').next().unwrap_or(&video.id);
    MediaRef::new(video.content_type.clone(), id)
}

/// Moves a video to the front of continue watching.
pub(crate) fn bump(state: &mut State, video: &VideoRef) {
    state.next_recency = state.next_recency.saturating_add(1);
    state.recency.insert(video.clone(), state.next_recency);
    touch(state);
}

/// Startup: older saves first, so the latest save ends up in front.
pub(crate) fn rank_loaded(state: &mut State) {
    let mut loaded: Vec<(Option<i64>, VideoRef)> = state
        .progress
        .values()
        .map(|p| (p.updated_at.map(|t| t.0), p.video.clone()))
        .collect();
    loaded.sort();
    for (_, video) in loaded {
        state.next_recency = state.next_recency.saturating_add(1);
        state.recency.insert(video, state.next_recency);
    }
    touch(state);
}

/// Marks every continue watching query as changed.
pub(crate) fn touch(state: &mut State) {
    let ids: Vec<QueryId> = state
        .queries
        .iter()
        .filter(|(_, q)| matches!(q.data, QueryData::Continue))
        .map(|(id, _)| *id)
        .collect();
    state.touched.extend(ids);
}

/// The view: per item the most recent started, unfinished video.
pub(crate) fn view(state: &State) -> ContinueView {
    let mut started: Vec<(u64, &Progress)> = state
        .progress
        .values()
        .filter(|p| !p.watched && p.position_ms > 0)
        .map(|p| (state.recency.get(&p.video).copied().unwrap_or(0), p))
        .collect();
    started.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.video.cmp(&b.1.video)));
    let mut items: Vec<ContinueItem> = Vec::new();
    for (_, p) in started {
        let media = p.media.clone().unwrap_or_else(|| media_of(&p.video));
        if items.iter().any(|i| i.media == media) {
            continue;
        }
        items.push(ContinueItem {
            title: p.title.clone().unwrap_or_else(|| media.id.clone()),
            media,
            video: p.video.clone(),
            video_title: p.video_title.clone(),
            poster: p.poster.clone(),
            position_ms: p.position_ms,
            duration_ms: p.duration_ms,
        });
        if items.len() == MAX_ITEMS {
            break;
        }
    }
    ContinueView { items }
}
