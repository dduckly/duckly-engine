//! Streams and subtitles flows: fan out to every eligible provider, collect progressively,
//! give up at the deadline. Ranking happens when the view is built.

use std::time::{Duration, Instant};

use duckly_model::{Eligibility, Parsed, QueryId, ResourceKind, SubtitleHints, VideoRef, eligible};
use duckly_ports::{ProviderError, ProviderRequest, ProviderResponse};
use duckly_protocol::{QueryKind, SkipReason};

use super::{Plan, answered, execute, failed, gate, wrong_kind};
use crate::fanout::{arm_deadline, settle};
use crate::{Effect, Inflight, Query, QueryData, State, Target};

fn plan_for(
    state: &State,
    resource: &ResourceKind,
    key: &str,
    video: &VideoRef,
    timeout: Duration,
    request: impl Fn(&crate::ProviderEntry) -> ProviderRequest,
) -> Vec<Plan> {
    let mut plan = Vec::new();
    for entry in state.providers_by_priority() {
        let target = Target::new(&entry.descriptor.id, key);
        if let Some(reason) = gate(entry, resource) {
            plan.push(Plan::Skip(target, reason));
            continue;
        }
        match eligible(&entry.descriptor, resource, &video.content_type, &video.id) {
            Eligibility::NotEligible(reason) => {
                plan.push(Plan::Skip(target, SkipReason::NotEligible(reason)));
            }
            Eligibility::Eligible => {
                plan.push(Plan::Send(
                    target,
                    resource.clone(),
                    request(entry),
                    timeout,
                ));
            }
        }
    }
    plan
}

pub(crate) fn subscribe_streams(
    state: &mut State,
    id: QueryId,
    kind: QueryKind,
    video: VideoRef,
    now: Instant,
) -> Vec<Effect> {
    let timeout = state.cfg.stream_timeout;
    let plan = plan_for(
        state,
        &ResourceKind::Stream,
        "stream",
        &video,
        timeout,
        |_| ProviderRequest::Streams(video.clone()),
    );
    let data = QueryData::Streams {
        video,
        candidates: Vec::new(),
    };
    state.queries.insert(id, Query::new(kind, data));
    let mut effects = Vec::new();
    execute(state, id, plan, now, &mut effects);
    arm_deadline(state, id, timeout, now, &mut effects);
    effects
}

pub(crate) fn subscribe_subtitles(
    state: &mut State,
    id: QueryId,
    kind: QueryKind,
    video: VideoRef,
    hints: SubtitleHints,
    now: Instant,
) -> Vec<Effect> {
    let timeout = state.cfg.subtitles_timeout;
    let plan = plan_for(
        state,
        &ResourceKind::Subtitles,
        "subtitles",
        &video,
        timeout,
        |entry| {
            // Privacy: the file hash goes only to providers the user allowed.
            let mut hints = hints.clone();
            if !entry.descriptor.flags.send_video_hash {
                hints.video_hash = None;
            }
            ProviderRequest::Subtitles {
                video: video.clone(),
                hints,
            }
        },
    );
    let data = QueryData::Subtitles {
        video,
        items: Vec::new(),
    };
    state.queries.insert(id, Query::new(kind, data));
    let mut effects = Vec::new();
    execute(state, id, plan, now, &mut effects);
    arm_deadline(state, id, timeout, now, &mut effects);
    effects
}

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
    let value = result.map(|parsed| parsed.value).map_err(|e| e.kind);
    let outcome = match (&mut query.data, value) {
        (QueryData::Streams { candidates, .. }, Ok(ProviderResponse::Streams(list))) => {
            let count = list.len();
            candidates.extend(list);
            answered(count, elapsed)
        }
        (QueryData::Subtitles { items, .. }, Ok(ProviderResponse::Subtitles(list))) => {
            let count = list.len();
            items.extend(list);
            answered(count, elapsed)
        }
        (_, Ok(_)) => failed(wrong_kind(), Some(elapsed)),
        (_, Err(kind)) => failed(kind, Some(elapsed)),
    };
    query.targets.insert(flight.target, outcome);
    settle(state, id, effects);
    state.touch(id);
}
