//! The public handle and live subscriptions.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use duckly_core::Msg;
use duckly_model::DownloadInfo;
use duckly_model::{
    ContentType, Extras, MediaRef, Preferences, ProviderId, QueryId, StreamId, SubtitleHints, Url,
    VideoRef,
};
use duckly_ports::{Bytes, DownloadError, Downloads};
use duckly_protocol::{
    ApiError, Command, ErrorCode, Event, InstallPreview, Level, PlayHandle, PlayerReport,
    QueryKind, View,
};
use tokio::sync::{broadcast, mpsc, watch};

use crate::actor::{Input, Views};
use crate::images::Images;
use crate::trace::{RingTrace, explain, explain_downloads};

/// The engine has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineClosed;

impl fmt::Display for EngineClosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the engine has stopped")
    }
}

impl std::error::Error for EngineClosed {}

/// A live query. Holds the latest view; dropping it cancels all work of the query (RAII).
pub struct Subscription {
    id: QueryId,
    rx: watch::Receiver<Option<Arc<View>>>,
    ctl: mpsc::UnboundedSender<Input>,
}

impl Subscription {
    /// Id of the query.
    pub fn id(&self) -> QueryId {
        self.id
    }

    /// The latest view, if one was built yet.
    pub fn current(&self) -> Option<Arc<View>> {
        self.rx.borrow().clone()
    }

    /// Waits for the next change. `None` when the engine stopped.
    pub async fn changed(&mut self) -> Option<Arc<View>> {
        self.rx.changed().await.ok()?;
        self.current()
    }

    /// Turns the subscription into a `futures::Stream` of views: the current one first
    /// (if any), then every change. The stream ends when the engine stops; dropping it
    /// cancels the query, like dropping the subscription.
    pub fn into_stream(self) -> impl futures::Stream<Item = Arc<View>> + Send {
        let first = self.current();
        let rest = futures::stream::unfold(self, |mut sub| async move {
            let view = sub.changed().await?;
            Some((view, sub))
        });
        futures::StreamExt::chain(futures::stream::iter(first), rest)
    }

    /// Waits until the view satisfies `done`. `None` when the engine stopped.
    pub async fn wait_until(&mut self, done: impl Fn(&View) -> bool) -> Option<Arc<View>> {
        loop {
            if let Some(view) = self.current() {
                if done(&view) {
                    return Some(view);
                }
            }
            self.rx.changed().await.ok()?;
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // Unbounded channel: `drop` can never block or lose the message.
        let _ = self
            .ctl
            .send(Input::Core(Msg::Cmd(Command::Unsubscribe(self.id))));
    }
}

/// What `prepare_playback` gives back.
#[derive(Debug, Clone, PartialEq)]
pub enum Playback {
    /// Hand this to the player.
    Play(PlayHandle),
    /// Open this link outside the app.
    External(Url),
}

/// Cheap to clone; every clone talks to the same engine.
#[derive(Clone)]
pub struct EngineHandle {
    pub(crate) inbox: mpsc::Sender<Input>,
    pub(crate) ctl: mpsc::UnboundedSender<Input>,
    pub(crate) views: Views,
    pub(crate) events: broadcast::Sender<Event>,
    pub(crate) next_query: Arc<AtomicU64>,
    pub(crate) trace: Arc<RingTrace>,
    pub(crate) revision: watch::Receiver<u64>,
    pub(crate) images: Arc<Images>,
    pub(crate) downloads: Arc<dyn Downloads>,
}

/// How long `install_addon` and friends wait for their answer event.
const ANSWER_WAIT: Duration = Duration::from_secs(30);

impl EngineHandle {
    /// Starts a live query.
    pub fn subscribe(&self, kind: QueryKind) -> Subscription {
        let id = QueryId(
            self.next_query
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1),
        );
        let (tx, rx) = watch::channel(None);
        if let Ok(mut views) = self.views.lock() {
            views.insert(id, tx);
        }
        // Through the control channel, so it stays ordered with the later unsubscribe.
        let _ = self
            .ctl
            .send(Input::Core(Msg::Cmd(Command::Subscribe { id, kind })));
        Subscription {
            id,
            rx,
            ctl: self.ctl.clone(),
        }
    }

    /// Free-text search across providers.
    pub fn search(&self, text: &str) -> Subscription {
        self.subscribe(QueryKind::Search {
            text: text.to_string(),
        })
    }

    /// One shelf per feed catalog.
    pub fn home(&self) -> Subscription {
        self.subscribe(QueryKind::Home)
    }

    /// One catalog with paging (`load_more`).
    pub fn shelf(
        &self,
        provider: ProviderId,
        content_type: ContentType,
        catalog_id: &str,
        extras: Extras,
    ) -> Subscription {
        self.subscribe(QueryKind::Shelf {
            provider,
            catalog_id: catalog_id.to_string(),
            content_type,
            extras,
        })
    }

    /// Details of one item.
    pub fn meta(&self, media: MediaRef) -> Subscription {
        self.subscribe(QueryKind::Meta(media))
    }

    /// Ranked streams of one video.
    pub fn streams(&self, video: VideoRef) -> Subscription {
        self.subscribe(QueryKind::Streams(video))
    }

    /// Subtitles of one video.
    pub fn subtitles(&self, video: VideoRef, hints: SubtitleHints) -> Subscription {
        self.subscribe(QueryKind::Subtitles { video, hints })
    }

    /// Installed providers and their health.
    pub fn addons(&self) -> Subscription {
        self.subscribe(QueryKind::Addons)
    }

    /// Continue watching: started, unfinished videos, most recently watched first.
    pub fn continue_watching(&self) -> Subscription {
        self.subscribe(QueryKind::Continue)
    }

    /// The library: saved titles, most recently added first (`View::Library`).
    pub fn library(&self) -> Subscription {
        self.subscribe(QueryKind::Library)
    }

    /// Saves a title to the library.
    pub async fn library_add(&self, media: MediaRef) -> Result<(), EngineClosed> {
        self.dispatch(Command::LibraryAdd(media)).await
    }

    /// Takes a title out of the library.
    pub async fn library_remove(&self, media: MediaRef) -> Result<(), EngineClosed> {
        self.dispatch(Command::LibraryRemove(media)).await
    }

    /// The user's preferences as the engine applies them (`View::Preferences`).
    pub fn preferences(&self) -> Subscription {
        self.subscribe(QueryKind::Preferences)
    }

    /// Sends any command (raw protocol access).
    pub async fn dispatch(&self, cmd: Command) -> Result<(), EngineClosed> {
        self.inbox
            .send(Input::Core(Msg::Cmd(cmd)))
            .await
            .map_err(|_| EngineClosed)
    }

    /// Loads the next page of a shelf subscription.
    pub async fn load_more(&self, sub: &Subscription) -> Result<(), EngineClosed> {
        let cmd = Command::LoadMore {
            id: sub.id(),
            shelf: None,
        };
        self.dispatch(cmd).await
    }

    /// Loads the next page of row `index` of a home subscription.
    pub async fn load_more_row(&self, sub: &Subscription, index: u32) -> Result<(), EngineClosed> {
        let cmd = Command::LoadMore {
            id: sub.id(),
            shelf: Some(index),
        };
        self.dispatch(cmd).await
    }

    /// One-off events (install previews, playback, notices).
    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Changes with every processed message; lets a remote client detect updates.
    pub fn revision(&self) -> u64 {
        *self.revision.borrow()
    }

    /// Sends `cmd` and waits for the first event `pick` accepts.
    async fn ask<T>(
        &self,
        cmd: Command,
        pick: impl Fn(&Event) -> Option<Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        let closed = || ApiError::new(ErrorCode::ProviderFailed, "the engine has stopped");
        let mut events = self.events.subscribe();
        self.dispatch(cmd).await.map_err(|_| closed())?;
        let wait = async {
            loop {
                match events.recv().await {
                    Ok(event) => {
                        if let Some(answer) = pick(&event) {
                            return answer;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return Err(closed()),
                }
            }
        };
        tokio::time::timeout(ANSWER_WAIT, wait)
            .await
            .unwrap_or_else(|_| {
                let mut error = ApiError::new(ErrorCode::ProviderFailed, "no answer in time");
                error.retryable = true;
                Err(error)
            })
    }

    /// Fetches an image (a poster, a background, a logo) for display. It goes through the
    /// same transport and security rules as addon requests (https, no private addresses,
    /// size and time limits) and must answer with an `image/*` content type. Results are
    /// kept in a memory cache, so asking again is cheap. Errors never contain the URL.
    pub async fn fetch_image(&self, url: &Url) -> Result<Bytes, ApiError> {
        self.images.fetch(url).await
    }

    /// The downloads list as a feed: a value at once, then one each time something
    /// changes (progress, speed, peers, pause). Drop it to stop (decision 052).
    pub fn watch_downloads(&self) -> crate::DownloadsFeed {
        crate::DownloadsFeed::start(self.downloads.clone(), crate::downloads_feed::FEED_EVERY)
    }

    /// The folder downloaded files are in; `None` without a downloads backend.
    pub fn download_folder(&self) -> Option<std::path::PathBuf> {
        self.downloads.folder()
    }

    /// Downloaded files (torrents), kept and cached. A snapshot: ask again to refresh.
    pub async fn downloads(&self) -> Vec<DownloadInfo> {
        self.downloads.list().await
    }

    /// Keep a download after watching (completed in the background, then seeded), or
    /// return it to the cache.
    pub async fn set_keep(&self, id: &str, keep: bool) -> Result<(), ApiError> {
        self.downloads
            .set_keep(id, keep)
            .await
            .map_err(download_error)
    }

    /// Share a kept download with other peers, or stop sharing it.
    pub async fn set_seeding(&self, id: &str, on: bool) -> Result<(), ApiError> {
        self.downloads
            .set_seeding(id, on)
            .await
            .map_err(download_error)
    }

    /// Stops (`true`) or goes on (`false`) downloading and sharing, keep choice unchanged.
    /// A cached download that goes on is finished, then paused again (decision 049).
    pub async fn set_paused(&self, id: &str, paused: bool) -> Result<(), ApiError> {
        self.downloads
            .set_paused(id, paused)
            .await
            .map_err(download_error)
    }

    /// Pauses every download.
    pub async fn pause_all(&self) -> Result<(), ApiError> {
        self.set_all_paused(true).await
    }

    /// Lets every download go on.
    pub async fn resume_all(&self) -> Result<(), ApiError> {
        self.set_all_paused(false).await
    }

    async fn set_all_paused(&self, paused: bool) -> Result<(), ApiError> {
        for d in self.downloads().await {
            if d.paused != paused {
                self.set_paused(&d.id, paused).await?;
            }
        }
        Ok(())
    }

    /// Plays a download again through the gateway, finished or not. Its progress counts
    /// for continue watching when the engine knows its video (decision 049).
    pub async fn play_download(&self, id: &str) -> Result<Playback, ApiError> {
        self.ask(Command::PlayDownload(id.to_string()), |event| match event {
            Event::PlaybackReady { handle, .. } => Some(Ok(Playback::Play(handle.clone()))),
            Event::PlaybackFailed { error, .. } => Some(Err(error.clone())),
            _ => None,
        })
        .await
    }

    /// Delete a download and its files now.
    pub async fn remove_download(&self, id: &str) -> Result<(), ApiError> {
        self.downloads.remove(id).await.map_err(download_error)
    }

    /// Fetches a manifest and returns what would be installed. Nothing is installed yet.
    pub async fn install_addon(&self, url: &str) -> Result<InstallPreview, ApiError> {
        self.install(url, false).await
    }

    /// Like `install_addon`, for an addon on the user's machine or LAN (http and private
    /// addresses allowed for it).
    pub async fn install_local_addon(&self, url: &str) -> Result<InstallPreview, ApiError> {
        self.install(url, true).await
    }

    async fn install(&self, url: &str, local: bool) -> Result<InstallPreview, ApiError> {
        let cmd = Command::InstallAddon {
            url: url.to_string(),
            local,
        };
        self.ask(cmd, |event| match event {
            Event::InstallPreview(preview) => Some(Ok(preview.clone())),
            Event::Notice {
                level: Level::Error,
                message,
            } => Some(Err(ApiError::new(ErrorCode::InvalidInput, message.clone()))),
            _ => None,
        })
        .await
    }

    /// Installs what a preview showed.
    pub async fn confirm_install(&self, preview: &InstallPreview) -> Result<ProviderId, ApiError> {
        let cmd = Command::ConfirmInstall {
            preview_id: preview.preview_id,
        };
        self.ask(cmd, |event| match event {
            Event::AddonInstalled(id) => Some(Ok(id.clone())),
            Event::Notice {
                level: Level::Error,
                message,
            } => Some(Err(ApiError::new(ErrorCode::InvalidInput, message.clone()))),
            _ => None,
        })
        .await
    }

    /// Prepares a stream from a live `streams` subscription for the player.
    pub async fn prepare_playback(
        &self,
        stream: StreamId,
        video: VideoRef,
    ) -> Result<Playback, ApiError> {
        self.prepare_playback_with(stream, video, false).await
    }

    /// Like `prepare_playback`; with `keep` the downloaded file stays after watching
    /// (only for streams with `RankedStream::can_keep`, ignored for the others).
    pub async fn prepare_playback_with(
        &self,
        stream: StreamId,
        video: VideoRef,
        keep: bool,
    ) -> Result<Playback, ApiError> {
        self.ask(
            Command::PreparePlayback {
                stream,
                video,
                keep,
            },
            |event| match event {
                Event::PlaybackReady { handle, .. } => Some(Ok(Playback::Play(handle.clone()))),
                Event::OpenExternal(url) => Some(Ok(Playback::External(url.clone()))),
                Event::PlaybackFailed { error, .. } => Some(Err(error.clone())),
                _ => None,
            },
        )
        .await
    }

    /// Progress from the player.
    pub async fn report(&self, report: PlayerReport) -> Result<(), EngineClosed> {
        self.dispatch(Command::PlayerReport(report)).await
    }

    /// Replaces the user's preferences; open stream and subtitle lists are ranked again
    /// and the new values are saved.
    pub async fn set_preferences(&self, prefs: Preferences) -> Result<(), EngineClosed> {
        self.dispatch(Command::SetPreferences(prefs)).await
    }

    /// Human-readable breakdown of a subscription: who answered, who failed and why.
    pub fn explain(&self, sub: &Subscription) -> String {
        match sub.current() {
            Some(view) => explain(&view, &self.trace),
            None => "no data yet".to_string(),
        }
    }

    /// What the download behind the current playback is doing: state, progress, peers,
    /// speeds and where the player reads. Direct streams have nothing to show.
    pub async fn explain_playback(&self) -> String {
        let watching: Vec<DownloadInfo> = self
            .downloads()
            .await
            .into_iter()
            .filter(|d| d.watching)
            .collect();
        explain_downloads(&watching)
    }

    /// Asks the engine to stop.
    pub fn shutdown(&self) {
        let _ = self.ctl.send(Input::Shutdown);
    }
}

pub(crate) fn download_error(e: DownloadError) -> ApiError {
    let code = match e {
        DownloadError::NotFound | DownloadError::NotKept => ErrorCode::InvalidInput,
        DownloadError::Failed(_) => ErrorCode::ProviderFailed,
    };
    ApiError::new(code, e.to_string())
}
