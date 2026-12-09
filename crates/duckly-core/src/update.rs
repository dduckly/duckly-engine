//! The reducer: `update(&mut State, Msg, Instant) -> Vec<Effect>`. It routes every message
//! to its flow; the flows hold the rules.

use std::time::{Duration, Instant};

use duckly_model::{Parsed, QueryId, RequestId};
use duckly_ports::{ProviderError, ProviderResponse};
use duckly_protocol::{Command, QueryKind};

use crate::fanout::{abandon, record, stop_requests};
use crate::flows::catalogs::{self, ShelfSpec};
use crate::flows::{addons, install, library, meta, playback, preferences, streams, watching};
use crate::health::CallResult;
use crate::{Effect, Msg, QueryData, State, TimerId};

/// Applies one message. Synchronous, deterministic, no I/O.
pub fn update(state: &mut State, msg: Msg, now: Instant) -> Vec<Effect> {
    state.revision = state.revision.wrapping_add(1);
    state.touched.clear();
    state.providers_changed = false;
    install::expire_previews(state, now);
    let mut effects = route(state, msg, now);
    // After the flow, so fetches for a new provider follow its `RegisterProvider`.
    if std::mem::take(&mut state.providers_changed) {
        effects.extend(catalogs::replan_homes(state, now));
    }
    effects
}

fn route(state: &mut State, msg: Msg, now: Instant) -> Vec<Effect> {
    match msg {
        Msg::Cmd(cmd) => command(state, cmd, now),
        Msg::Response {
            req,
            elapsed,
            result,
        } => response(state, req, elapsed, result, now),
        Msg::Timer(TimerId::Deadline(id)) => crate::fanout::on_deadline(state, id, now),
        Msg::Timer(TimerId::Hedge(id, attempt)) => meta::on_hedge(state, id, attempt, now),
        Msg::Timer(TimerId::Refresh) => install::refresh_all(state, now),
        Msg::Probed { req, result } => install::probed(state, req, result, now),
        Msg::Resolved { req, result } => playback::resolved(state, req, result),
        Msg::DownloadOpened { req, result } => playback::download_opened(state, req, result),
        Msg::Published { req, result } => playback::published(state, req, result),
        Msg::Loaded(snapshot) => addons::loaded(state, snapshot, now),
    }
}

fn command(state: &mut State, cmd: Command, now: Instant) -> Vec<Effect> {
    match cmd {
        Command::Subscribe { id, kind } => subscribe(state, id, kind, now),
        Command::Unsubscribe(id) => unsubscribe(state, id),
        Command::LoadMore { id, shelf } => catalogs::load_more(state, id, shelf, now),
        Command::InstallAddon { url, local } => install::install(state, &url, local),
        Command::ConfirmInstall { preview_id } => install::confirm(state, preview_id, now),
        Command::RemoveAddon(id) => addons::remove(state, &id),
        Command::EnableAddon(id, enabled) => addons::enable(state, &id, enabled),
        Command::ReorderAddons(order) => addons::reorder(state, order),
        Command::RefreshAddon(id) => install::refresh_one(state, &id),
        Command::SetAddonScopes { provider, scopes } => {
            addons::set_scopes(state, &provider, scopes)
        }
        Command::SetSendVideoHash { provider, allowed } => {
            addons::set_send_video_hash(state, &provider, allowed)
        }
        Command::PreparePlayback {
            stream,
            video,
            keep,
        } => playback::prepare(state, &stream, video, keep),
        Command::PlayerReport(report) => playback::report(state, report, now),
        Command::MarkWatched { video, watched } => playback::mark_watched(state, &video, watched),
        Command::SetPreferences(prefs) => preferences::set(state, prefs),
        Command::LibraryAdd(media) => library::add(state, media),
        Command::PlayDownload(id) => playback::play_download(state, id),
        Command::LibraryRemove(media) => library::remove(state, &media),
        _ => Vec::new(),
    }
}

fn subscribe(state: &mut State, id: QueryId, kind: QueryKind, now: Instant) -> Vec<Effect> {
    // Reusing an id replaces the old query, so first stop what it still waits for.
    let mut effects = unsubscribe(state, id);
    state.touch(id);
    let started = match kind.clone() {
        QueryKind::Addons => addons::subscribe(state, id, kind),
        QueryKind::Continue => watching::subscribe(state, id, kind),
        QueryKind::Preferences => preferences::subscribe(state, id, kind),
        QueryKind::Library => library::subscribe(state, id, kind),
        QueryKind::Home => catalogs::subscribe_home(state, id, kind, now),
        QueryKind::Shelf {
            provider,
            catalog_id,
            content_type,
            extras,
        } => {
            let spec = ShelfSpec {
                provider,
                catalog_id,
                content_type,
                extras,
            };
            catalogs::subscribe_shelf(state, id, kind, spec, now)
        }
        QueryKind::Search { text } => catalogs::subscribe_search(state, id, kind, text, now),
        QueryKind::Meta(media) => meta::subscribe(state, id, kind, media, now),
        QueryKind::Streams(video) => streams::subscribe_streams(state, id, kind, video, now),
        QueryKind::Subtitles { video, hints } => {
            streams::subscribe_subtitles(state, id, kind, video, hints, now)
        }
        _ => Vec::new(),
    };
    effects.extend(started);
    effects
}

fn unsubscribe(state: &mut State, id: QueryId) -> Vec<Effect> {
    let Some(query) = state.queries.remove(&id) else {
        return Vec::new();
    };
    state.touch(id);
    let mut effects = Vec::new();
    if query.deadline.is_some() {
        effects.push(Effect::CancelTimer(TimerId::Deadline(id)));
    }
    if let QueryData::Meta {
        attempt,
        details: None,
        ..
    } = query.data
    {
        if attempt > 0 {
            effects.push(Effect::CancelTimer(TimerId::Hedge(id, attempt)));
        }
    }
    let stopped = stop_requests(state, id, &mut effects);
    abandon(state, &stopped);
    effects
}

fn response(
    state: &mut State,
    req: RequestId,
    elapsed: Duration,
    result: Result<Parsed<ProviderResponse>, ProviderError>,
    now: Instant,
) -> Vec<Effect> {
    // Not in flight: cancelled, or from a query that is gone. Drop it silently.
    let Some(flight) = state.inflight.remove(&req) else {
        return Vec::new();
    };
    // The slot is free again: the next queued job for this provider may start.
    let mut effects = Vec::new();
    let max = state.cfg.max_per_provider;
    state
        .sched
        .finish(&flight.target.provider, req, max, &mut effects);

    let (call, failure) = match &result {
        Ok(_) => (CallResult::Success, None),
        Err(error) => (
            CallResult::from_failure(&error.kind),
            Some(error.kind.clone()),
        ),
    };
    let (provider, resource) = (flight.target.provider.clone(), flight.resource.clone());
    record(
        state,
        &provider,
        &resource,
        call,
        Some(elapsed),
        failure.as_ref(),
        now,
    );

    // Which flow owns the query decides who reads the answer.
    enum Route {
        Catalogs,
        Meta,
        Streams,
    }
    let route = state.queries.get(&flight.query).map(|q| match q.data {
        QueryData::Meta { .. } => Route::Meta,
        QueryData::Streams { .. } | QueryData::Subtitles { .. } => Route::Streams,
        _ => Route::Catalogs,
    });
    match route {
        Some(Route::Catalogs) => {
            catalogs::on_response(state, flight, elapsed, result, &mut effects)
        }
        Some(Route::Meta) => meta::on_response(state, flight, elapsed, result, now, &mut effects),
        Some(Route::Streams) => streams::on_response(state, flight, elapsed, result, &mut effects),
        None => {}
    }
    effects
}
