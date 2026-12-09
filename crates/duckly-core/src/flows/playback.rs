//! Playback preparation and progress.

use std::time::{Duration, Instant};

use duckly_model::{
    ContentType, ProviderId, RequestId, StreamAttrs, StreamCandidate, StreamHints, StreamId,
    StreamSource, SubtitleCandidate, Unsupported, VideoRef,
};
use duckly_ports::{
    DownloadSource, GatewayError, GatewayMeta, Progress, Published, ResolveError, Resolved,
    StoreOp, StreamMemory,
};
use duckly_protocol::{ApiError, ErrorCode, Event, Level, PlayHandle, PlayTarget, PlayerReport};

use super::watching;
use crate::rank::unsupported_of;
use crate::{Effect, PendingPlay, Playing, QueryData, SharedSource, State};

/// Request headers an addon may ask for. Everything else (and hop-by-hop headers) is dropped.
/// `Authorization` is left out on purpose: it could leak credentials to another host.
const ALLOWED_HEADERS: [&str; 5] = ["user-agent", "referer", "origin", "cookie", "accept"];

pub(crate) fn allowed_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| {
            let name = name.to_ascii_lowercase();
            ALLOWED_HEADERS.contains(&name.as_str()) || name.starts_with("accept-")
        })
        .cloned()
        .collect()
}

fn failed(request: RequestId, error: ApiError) -> Effect {
    Effect::Emit(Event::PlaybackFailed { request, error })
}

/// Title for the player: episode title from a live meta query, else the item title.
fn title_for(state: &State, video: &VideoRef) -> String {
    for query in state.queries.values() {
        if let QueryData::Meta {
            details: Some(details),
            ..
        } = &query.data
        {
            if let Some(entry) = details.videos.iter().find(|v| v.id == video.id) {
                return format!("{} - {}", details.title, entry.title);
            }
            if details.media.id == video.id {
                return details.title.clone();
            }
        }
    }
    video.id.clone()
}

/// Subtitles already known for a video: embedded in streams and from subtitle queries.
fn known_subtitles(state: &State, video: &VideoRef) -> Vec<SubtitleCandidate> {
    let mut out: Vec<SubtitleCandidate> = Vec::new();
    for query in state.queries.values() {
        match &query.data {
            QueryData::Streams {
                video: v,
                candidates,
            } if v == video => {
                for c in candidates {
                    out.extend(c.embedded_subtitles.iter().cloned());
                }
            }
            QueryData::Subtitles { video: v, items } if v == video => {
                out.extend(items.iter().cloned());
            }
            _ => {}
        }
    }
    out.sort_by(|a, b| a.url.as_str().cmp(b.url.as_str()));
    out.dedup_by(|a, b| a.url == b.url);
    out
}

pub(crate) fn prepare(
    state: &mut State,
    stream: &StreamId,
    video: VideoRef,
    keep: bool,
) -> Vec<Effect> {
    let req = state.alloc_req();
    let found = state.queries.values().find_map(|q| match &q.data {
        QueryData::Streams {
            video: v,
            candidates,
        } if *v == video => candidates.iter().find(|c| c.id == *stream).cloned(),
        _ => None,
    });
    let Some(candidate) = found else {
        let error = ApiError::new(ErrorCode::NotFound, "stream is not in a live streams query");
        return vec![failed(req, error)];
    };
    if let Some(reason) = unsupported_of(&candidate.source, &state.cfg.resolvable) {
        return vec![failed(req, ApiError::unsupported(reason))];
    }
    match &candidate.source {
        StreamSource::External { url } => vec![Effect::Emit(Event::OpenExternal(url.clone()))],
        source => {
            let headers = allowed_headers(&candidate.hints.proxy_request_headers);
            let title = title_for(state, &video);
            let effect = Effect::Resolve {
                req,
                source: source.clone(),
                headers,
                // Only downloads can be kept.
                keep: keep && matches!(source, StreamSource::Torrent { .. }),
                title: Some(title.clone()),
                video: Some(video.clone()),
            };
            state.resolves.insert(
                req,
                PendingPlay {
                    video,
                    stream: candidate,
                    title,
                    record: true,
                },
            );
            vec![effect]
        }
    }
}

pub(crate) fn resolved(
    state: &mut State,
    req: RequestId,
    result: Result<Resolved, ResolveError>,
) -> Vec<Effect> {
    let Some(pending) = state.resolves.remove(&req) else {
        return Vec::new();
    };
    match result {
        Ok(Resolved::Direct { url, headers }) => {
            let target = PlayTarget::Direct {
                url,
                headers: allowed_headers(&headers),
            };
            ready(state, req, pending, target, None)
        }
        // Only bytes: the gateway has to serve them. The answer comes as `Msg::Published`.
        Ok(Resolved::Bytes(source)) => {
            // The source knows its real file name; the addon's hint is the fallback.
            let meta = GatewayMeta {
                filename: source
                    .filename()
                    .or_else(|| pending.stream.hints.filename.clone()),
            };
            state.resolves.insert(req, pending);
            vec![Effect::Publish {
                req,
                source: SharedSource(source),
                meta,
            }]
        }
        Err(ResolveError::NoResolver(kind)) => {
            let reason = Unsupported::NeedsResolver { kind };
            vec![failed(req, ApiError::unsupported(reason))]
        }
        Err(ResolveError::Failed(message)) => {
            let mut error = ApiError::new(ErrorCode::ProviderFailed, message);
            error.retryable = true;
            vec![failed(req, error)]
        }
    }
}

pub(crate) fn published(
    state: &mut State,
    req: RequestId,
    result: Result<Published, GatewayError>,
) -> Vec<Effect> {
    let Some(pending) = state.resolves.remove(&req) else {
        // Nobody waits for it any more: do not leave the session open.
        return match result {
            Ok(published) => vec![Effect::Unpublish(published.session)],
            Err(_) => Vec::new(),
        };
    };
    match result {
        Ok(Published { url, session }) => {
            let target = PlayTarget::Gateway {
                url,
                session: session.clone(),
            };
            ready(state, req, pending, target, Some(session))
        }
        // `NoGateway` answers this: the build has no gateway.
        Err(GatewayError::Unavailable) => {
            vec![failed(
                req,
                ApiError::unsupported(Unsupported::NeedsGateway),
            )]
        }
        Err(GatewayError::Failed(message)) => {
            let mut error = ApiError::new(ErrorCode::ProviderFailed, message);
            error.retryable = true;
            vec![failed(req, error)]
        }
    }
}

/// Ends the current playback and closes its gateway session, if any.
fn stop_playing(state: &mut State) -> Option<Effect> {
    state
        .playing
        .take()
        .and_then(|playing| playing.gateway)
        .map(Effect::Unpublish)
}

/// Playback can start: hand out the target, remember the stream, track progress.
/// A playback that was still going is replaced, and its gateway session closed.
fn ready(
    state: &mut State,
    req: RequestId,
    pending: PendingPlay,
    target: PlayTarget,
    gateway: Option<String>,
) -> Vec<Effect> {
    let replaced = stop_playing(state);
    let start_at = state
        .progress
        .get(&pending.video)
        .filter(|p| !p.watched && p.position_ms > 0)
        .map(|p| Duration::from_millis(p.position_ms));
    let handle = PlayHandle {
        target,
        subtitles: known_subtitles(state, &pending.video),
        start_at,
        title: pending.title,
    };
    let mut effects = vec![Effect::Emit(Event::PlaybackReady {
        request: req,
        handle,
    })];
    if pending.record {
        let memory = StreamMemory {
            video: pending.video.clone(),
            stream: pending.stream.id.clone(),
            provider: pending.stream.provider.clone(),
            binge_group: pending.stream.hints.binge_group.clone(),
        };
        state.memory.push(memory.clone());
        // Continue watching learns what this video belongs to while the details are open.
        let mut progress = state
            .progress
            .get(&pending.video)
            .cloned()
            .unwrap_or_else(|| Progress::new(pending.video.clone()));
        watching::fill_from_details(state, &mut progress);
        state
            .progress
            .insert(pending.video.clone(), progress.clone());
        watching::bump(state, &pending.video);
        effects.push(Effect::Persist(StoreOp::RememberStream(memory)));
        effects.push(Effect::Persist(StoreOp::UpsertProgress(progress)));
    }
    state.playing = Some(Playing {
        video: pending.video,
        last_saved: None,
        gateway,
        record: pending.record,
    });
    effects.extend(replaced);
    effects
}

/// Plays a download again (decision 049). The engine looks up its file first.
pub(crate) fn play_download(state: &mut State, id: String) -> Vec<Effect> {
    let req = state.alloc_req();
    state.opening.insert(req);
    vec![Effect::OpenDownload { req, id }]
}

/// The engine found (or not) the file of a download: resolve it like a stream.
pub(crate) fn download_opened(
    state: &mut State,
    req: RequestId,
    result: Result<DownloadSource, ApiError>,
) -> Vec<Effect> {
    if !state.opening.remove(&req) {
        return Vec::new();
    }
    let found = match result {
        Ok(found) => found,
        Err(error) => return vec![failed(req, error)],
    };
    if let Some(reason) = unsupported_of(&found.source, &state.cfg.resolvable) {
        return vec![failed(req, ApiError::unsupported(reason))];
    }
    let id = match &found.source {
        StreamSource::Torrent { info_hash, .. } => info_hash.to_ascii_lowercase(),
        other => other.label().to_string(),
    };
    // Without its video, it plays without progress (downloads from before 049).
    let record = found.video.is_some();
    let video = found
        .video
        .clone()
        .unwrap_or_else(|| VideoRef::new(ContentType::new("download"), id.clone()));
    let title = found
        .title
        .clone()
        .unwrap_or_else(|| title_for(state, &video));
    let stream = StreamCandidate {
        id: StreamId::new(format!("download:{id}")),
        provider: ProviderId::new("downloads"),
        source: found.source.clone(),
        raw_name: Some(title.clone()),
        raw_title: None,
        attrs: StreamAttrs::default(),
        hints: StreamHints::default(),
        embedded_subtitles: Vec::new(),
    };
    state.resolves.insert(
        req,
        PendingPlay {
            video,
            stream,
            title: title.clone(),
            record,
        },
    );
    vec![Effect::Resolve {
        req,
        source: found.source,
        headers: Vec::new(),
        keep: found.kept,
        title: Some(title),
        video: found.video,
    }]
}

fn save(state: &mut State, video: &VideoRef, now: Instant) -> Vec<Effect> {
    let Some(progress) = state.progress.get(video) else {
        return Vec::new();
    };
    let effect = Effect::Persist(StoreOp::UpsertProgress(progress.clone()));
    if let Some(playing) = state.playing.as_mut() {
        playing.last_saved = Some(now);
    }
    vec![effect]
}

fn set_watched(state: &mut State, video: &VideoRef, watched: bool) -> Vec<Effect> {
    let progress = state
        .progress
        .entry(video.clone())
        .or_insert_with(|| Progress::new(video.clone()));
    if progress.watched == watched {
        return Vec::new();
    }
    progress.watched = watched;
    watching::touch(state);
    vec![Effect::Persist(StoreOp::SetWatched {
        video: video.clone(),
        watched,
    })]
}

pub(crate) fn mark_watched(state: &mut State, video: &VideoRef, watched: bool) -> Vec<Effect> {
    set_watched(state, video, watched)
}

pub(crate) fn report(state: &mut State, report: PlayerReport, now: Instant) -> Vec<Effect> {
    let Some(playing) = state.playing.clone() else {
        return Vec::new();
    };
    let video = playing.video;
    if !playing.record {
        // A download played without its video: only the end matters.
        return match report {
            PlayerReport::Ended | PlayerReport::Stopped => {
                stop_playing(state).into_iter().collect()
            }
            PlayerReport::Error(message) => {
                let mut effects = vec![Effect::Emit(Event::Notice {
                    level: Level::Warning,
                    message: format!("player error: {message}"),
                })];
                effects.extend(stop_playing(state));
                effects
            }
            _ => Vec::new(),
        };
    }
    match report {
        PlayerReport::Position {
            position_ms,
            duration_ms,
        } => {
            let progress = state
                .progress
                .entry(video.clone())
                .or_insert_with(|| Progress::new(video.clone()));
            progress.position_ms = position_ms;
            progress.duration_ms = duration_ms.or(progress.duration_ms);
            let past_threshold = progress.duration_ms.is_some_and(|d| {
                d > 0
                    && position_ms.saturating_mul(100)
                        >= d.saturating_mul(state.cfg.watched_percent)
            });

            watching::bump(state, &video);
            let interval = state.cfg.progress_interval;
            let due = playing
                .last_saved
                .is_none_or(|at| now >= crate::fanout::later(at, interval));
            let mut effects = if due {
                save(state, &video, now)
            } else {
                Vec::new()
            };
            if past_threshold {
                effects.extend(set_watched(state, &video, true));
            }
            effects
        }
        PlayerReport::Paused => save(state, &video, now),
        PlayerReport::Ended => {
            let mut effects = save(state, &video, now);
            effects.extend(set_watched(state, &video, true));
            effects.extend(stop_playing(state));
            effects
        }
        PlayerReport::Stopped => {
            let mut effects = save(state, &video, now);
            effects.extend(stop_playing(state));
            effects
        }
        PlayerReport::Error(message) => {
            let mut effects = vec![Effect::Emit(Event::Notice {
                level: Level::Warning,
                message: format!("player error: {message}"),
            })];
            effects.extend(stop_playing(state));
            effects
        }
        _ => Vec::new(),
    }
}
