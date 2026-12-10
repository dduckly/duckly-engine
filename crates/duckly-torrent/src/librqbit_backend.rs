//! `TorrentBackend` over librqbit: the only code in the workspace that touches a
//! BitTorrent library (decision 034).

use std::collections::{HashMap, HashSet};
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, PoisonError, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use duckly_model::{DownloadActivity, DownloadInfo, StreamSource};
use duckly_ports::{ByteSource, DownloadError, DownloadSource, Downloads};
use librqbit::api::TorrentIdOrHash;
use librqbit::dht::Id20;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerOptions,
    ManagedTorrent, ManagedTorrentState, Session, SessionOptions, SessionPersistenceConfig,
    TorrentStats, TorrentStatsState, ValidatedTorrentMetaV1Info,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};
use tokio::sync::{Mutex, OnceCell};

use crate::backend::{BackendError, Opened, StreamOptions, TorrentBackend};
use crate::kept::{self, Kept, KeptEntry};
use crate::known::{self, Known, KnownEntry};
use crate::lifecycle::{CacheAction, CachePolicy, TorrentUse, UploadLimits, plan};
use crate::select::TorrentFile;
use crate::spec::TorrentSpec;

/// librqbit settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrqbitConfig {
    /// Where torrent data is written (a cache folder, not the user's downloads).
    pub download_dir: PathBuf,
    /// Find peers through the DHT. On by default; tests turn it off.
    pub dht: bool,
    /// Accept incoming peer connections (random port, no UPnP). On by default.
    pub listen: bool,
    /// Peers to try for every torrent, besides DHT and trackers. Empty by default;
    /// tests use it to connect to a local seeder.
    pub initial_peers: Vec<SocketAddr>,
    /// Use IPv4 only (for machines without IPv6). Off by default.
    pub ipv4_only: bool,
    /// When cached torrents pause and when their data goes.
    pub policy: CachePolicy,
    /// Upload speed while watching and while only seeding (decision 042).
    pub upload: UploadLimits,
    /// How often the policy runs.
    pub sweep_every: Duration,
}

impl LibrqbitConfig {
    /// Defaults for a download folder: DHT on, listening on, no extra peers.
    pub fn new(download_dir: PathBuf) -> Self {
        Self {
            download_dir,
            dht: true,
            listen: true,
            initial_peers: Vec::new(),
            ipv4_only: false,
            policy: CachePolicy::default(),
            upload: UploadLimits::default(),
            sweep_every: Duration::from_secs(30),
        }
    }
}

/// What `open` learned about a torrent that is not added yet.
struct Listed {
    torrent_bytes: Bytes,
    peers: Vec<SocketAddr>,
    trackers: Vec<String>,
}

/// Streams open on a torrent, and when that last changed.
#[derive(Debug, Clone, Copy)]
struct UseState {
    open: usize,
    last_used: Instant,
    /// Where a player read last, while one is open.
    read_at: Option<u64>,
    /// The user pressed Continue on a cached torrent: finish it before pausing it.
    resumed: bool,
}

type Uses = Arc<std::sync::Mutex<HashMap<String, UseState>>>;

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Inner {
    cfg: LibrqbitConfig,
    session: OnceCell<Arc<Session>>,
    listed: std::sync::Mutex<HashMap<String, Listed>>,
    uses: Uses,
    kept: std::sync::Mutex<Kept>,
    /// What each torrent was last played as (file, video, title); `downloads.tsv`.
    known: std::sync::Mutex<Known>,
}

impl Drop for Inner {
    /// The engine stopped: stop every torrent with it.
    fn drop(&mut self) {
        if let Some(session) = self.session.get() {
            session.cancellation_token().cancel();
        }
    }
}

/// One librqbit session, created on first use, with the cache policy run every
/// `sweep_every`.
pub struct LibrqbitBackend {
    inner: Arc<Inner>,
}

fn err(context: &str, e: impl std::fmt::Display) -> BackendError {
    BackendError(format!("{context}: {e:#}"))
}

fn files_of<B: AsRef<[u8]>>(info: &ValidatedTorrentMetaV1Info<B>) -> Vec<TorrentFile> {
    info.iter_file_details()
        .enumerate()
        .map(|(index, details)| TorrentFile {
            index,
            path: details
                .filename
                .to_pathbuf()
                .to_string_lossy()
                .replace('\\', "/"),
            len: details.len,
        })
        .collect()
}

fn managed(session: &Arc<Session>, info_hash: &str) -> Option<Arc<ManagedTorrent>> {
    let id = Id20::from_str(info_hash).ok()?;
    session.get(TorrentIdOrHash::from(id))
}

impl LibrqbitBackend {
    /// A backend with these settings. Nothing starts until the first torrent.
    pub fn new(cfg: LibrqbitConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                session: OnceCell::new(),
                listed: std::sync::Mutex::new(HashMap::new()),
                uses: Arc::new(std::sync::Mutex::new(HashMap::new())),
                kept: std::sync::Mutex::new(kept::load(&cfg.download_dir)),
                known: std::sync::Mutex::new(known::load(&cfg.download_dir)),
                cfg,
            }),
        }
    }

    /// The upload limit in force now, bytes per second; `None` is no limit (or no session).
    pub fn upload_limit(&self) -> Option<u32> {
        let session = self.inner.session.get()?;
        session.ratelimits.get_upload_bps().map(|l| l.get())
    }

    /// The torrents the session has, as the cache policy sees them.
    pub fn torrents(&self) -> Vec<TorrentUse> {
        match self.inner.session.get() {
            Some(session) => self.inner.snapshot(session, Instant::now()),
            None => Vec::new(),
        }
    }

    /// Called once at engine start (decision 048). When anything was downloaded before
    /// (kept, or cached and saved in librqbit's session), librqbit starts now, so the
    /// downloads list is complete right away and kept torrents seed on. Cached torrents
    /// come back paused: nobody is watching them. With nothing on disk it does nothing
    /// (librqbit then starts with the first torrent).
    pub async fn resume(&self) -> Result<(), BackendError> {
        let saved = std::fs::read_to_string(session_file(&self.inner.cfg.download_dir))
            .is_ok_and(|json| session_has_torrents(&json));
        if lock(&self.inner.kept).is_empty() && !saved {
            return Ok(());
        }
        let session = self.inner.session().await?;
        let handles: Vec<Arc<ManagedTorrent>> =
            session.with_torrents(|torrents| torrents.map(|(_, h)| h.clone()).collect());
        for handle in handles {
            let hash = handle.info_hash().as_string();
            let kept = lock(&self.inner.kept).contains_key(&hash);
            // A playback that started in the meantime keeps its torrent running.
            let watched = lock(&self.inner.uses)
                .get(&hash)
                .is_some_and(|u| u.open > 0);
            if !kept && !watched {
                // A failed pause is caught by the sweeper after the grace period.
                let _ = pause_when_checked(session, &handle).await;
            }
        }
        Ok(())
    }

    /// Runs the cache policy once, as if it were `now` (normally every `sweep_every`).
    pub async fn sweep(&self, now: Instant) {
        self.inner.sweep(now).await;
    }
}

impl Inner {
    async fn session(self: &Arc<Self>) -> Result<&Arc<Session>, BackendError> {
        self.session
            .get_or_try_init(|| async {
                let opts = SessionOptions {
                    dht: self.cfg.dht.then(|| DhtSessionConfig {
                        persistence: None,
                        ..DhtSessionConfig::default()
                    }),
                    // Torrents and their progress survive a restart (kept ones seed on).
                    persistence: Some(SessionPersistenceConfig::Json {
                        folder: Some(self.cfg.download_dir.join(".session")),
                    }),
                    fastresume: true,
                    listen: self.cfg.listen.then(|| ListenerOptions {
                        enable_upnp_port_forwarding: false,
                        ipv4_only: self.cfg.ipv4_only,
                        ..ListenerOptions::default()
                    }),
                    ipv4_only: self.cfg.ipv4_only,
                    // Do not announce what we download to the local network.
                    disable_local_service_discovery: true,
                    // Every open stream holds one blocking permit.
                    runtime_worker_threads: Some(16),
                    // Nothing is watched yet: kept files only seed.
                    ratelimits: librqbit::limits::LimitsConfig {
                        upload_bps: self.cfg.upload.now(false),
                        download_bps: None,
                    },
                    ..SessionOptions::default()
                };
                let session = Session::new_with_opts(self.cfg.download_dir.clone(), opts)
                    .await
                    .map_err(|e| err("cannot start the torrent session", e))?;
                spawn_sweeper(Arc::downgrade(self), self.cfg.sweep_every);
                Ok(session)
            })
            .await
    }

    /// Notes which file of a torrent is played, and as what.
    fn remember(&self, info_hash: &str, file: usize, opts: &StreamOptions) {
        let mut known = lock(&self.known);
        let old = known.get(info_hash).cloned();
        let same_file = old.as_ref().is_some_and(|e| e.file == file);
        let entry = KnownEntry {
            file,
            video: opts.video.clone().or_else(|| {
                old.as_ref()
                    .filter(|_| same_file)
                    .and_then(|e| e.video.clone())
            }),
            title: opts
                .title
                .clone()
                .or_else(|| old.as_ref().and_then(|e| e.title.clone())),
        };
        if old.as_ref() != Some(&entry) {
            known.insert(info_hash.to_string(), entry);
            // What was played still holds for this run when the file cannot be written.
            let _ = known::save(&self.cfg.download_dir, &known);
        }
    }

    /// The torrent is gone: forget what it was.
    fn forget(&self, info_hash: &str) {
        let mut known = lock(&self.known);
        if known.remove(info_hash).is_some() {
            let _ = known::save(&self.cfg.download_dir, &known);
        }
    }

    fn save_kept(&self) {
        // The choice still holds for this run when the file cannot be written.
        let _ = kept::save(&self.cfg.download_dir, &lock(&self.kept));
    }

    fn keep(&self, info_hash: &str, title: Option<String>) {
        let title = title.or_else(|| {
            lock(&self.known)
                .get(info_hash)
                .and_then(|e| e.title.clone())
        });
        lock(&self.kept)
            .entry(info_hash.to_string())
            .and_modify(|e| {
                if e.title.is_none() {
                    e.title.clone_from(&title);
                }
            })
            .or_insert(KeptEntry {
                seeding: true,
                title,
            });
        self.save_kept();
    }

    fn initial_peers(&self, mut peers: Vec<SocketAddr>) -> Option<Vec<SocketAddr>> {
        peers.extend(self.cfg.initial_peers.iter().copied());
        (!peers.is_empty()).then_some(peers)
    }

    fn snapshot(&self, session: &Arc<Session>, now: Instant) -> Vec<TorrentUse> {
        let mut uses = lock(&self.uses);
        let kept = lock(&self.kept);
        let handles: Vec<Arc<ManagedTorrent>> =
            session.with_torrents(|torrents| torrents.map(|(_, h)| h.clone()).collect());
        handles
            .iter()
            .map(|handle| {
                let info_hash = handle.info_hash().as_string();
                // A torrent restored after a restart ages from when it was first seen.
                let state = *uses.entry(info_hash.clone()).or_insert(UseState {
                    open: 0,
                    last_used: now,
                    read_at: None,
                    resumed: false,
                });
                let stats = handle.stats();
                TorrentUse {
                    open_streams: state.open,
                    last_used: state.last_used,
                    paused: stopped(handle),
                    bytes: stats.progress_bytes,
                    kept: kept.contains_key(&info_hash),
                    finishing: state.resumed && !stats.finished,
                    info_hash,
                }
            })
            .collect()
    }

    async fn sweep(&self, now: Instant) {
        let Some(session) = self.session.get() else {
            return;
        };
        let uses = self.snapshot(session, now);
        let watching = uses.iter().any(|u| u.open_streams > 0);
        session
            .ratelimits
            .set_upload_bps(self.cfg.upload.now(watching));
        for action in plan(&uses, now, &self.cfg.policy) {
            match action {
                CacheAction::Pause(hash) => {
                    if let Some(handle) = managed(session, &hash) {
                        // Still checking its files, or failed: tried again on the next sweep.
                        if handle.live().is_some() {
                            let _ = session.pause(&handle).await;
                        }
                    }
                }
                CacheAction::Delete(hash) => {
                    if let Ok(id) = Id20::from_str(&hash) {
                        let _ = session.delete(TorrentIdOrHash::from(id), true).await;
                    }
                    lock(&self.uses).remove(&hash);
                    self.forget(&hash);
                }
            }
        }
    }
}

/// Runs the cache policy until the backend is gone.
fn spawn_sweeper(inner: Weak<Inner>, every: Duration) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(every.max(Duration::from_secs(1)));
        tick.tick().await;
        loop {
            tick.tick().await;
            let Some(inner) = inner.upgrade() else { break };
            inner.sweep(Instant::now()).await;
        }
    });
}

/// RAII: one open stream on a torrent.
struct StreamGuard {
    uses: Uses,
    info_hash: String,
}

impl StreamGuard {
    fn open(uses: &Uses, info_hash: &str) -> Self {
        let mut map = lock(uses);
        let state = map.entry(info_hash.to_string()).or_insert(UseState {
            open: 0,
            last_used: Instant::now(),
            read_at: None,
            resumed: false,
        });
        state.open += 1;
        state.last_used = Instant::now();
        Self {
            uses: uses.clone(),
            info_hash: info_hash.to_string(),
        }
    }
}

impl StreamGuard {
    /// The player reads at `offset`: the torrent is in use, and `explain` can show where.
    fn read(&self, offset: u64) {
        if let Some(state) = lock(&self.uses).get_mut(&self.info_hash) {
            state.read_at = Some(offset);
            state.last_used = Instant::now();
        }
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        if let Some(state) = lock(&self.uses).get_mut(&self.info_hash) {
            state.open = state.open.saturating_sub(1);
            state.last_used = Instant::now();
            if state.open == 0 {
                state.read_at = None;
            }
        }
    }
}

#[async_trait]
impl TorrentBackend for LibrqbitBackend {
    async fn open(&self, spec: &TorrentSpec) -> Result<Opened, BackendError> {
        let inner = &self.inner;
        let session = inner.session().await?;
        if let Some(handle) = managed(session, &spec.info_hash) {
            let files = handle
                .with_metadata(|m| files_of(&m.info))
                .map_err(|e| err("torrent", e))?;
            return Ok(Opened {
                name: handle.name(),
                files,
            });
        }
        let options = AddTorrentOptions {
            list_only: true,
            initial_peers: inner.initial_peers(Vec::new()),
            ..AddTorrentOptions::default()
        };
        let response = session
            .add_torrent(AddTorrent::from_url(spec.magnet()), Some(options))
            .await
            .map_err(|e| err("cannot read the torrent", e))?;
        match response {
            AddTorrentResponse::ListOnly(list) => {
                let opened = Opened {
                    name: list.info.name().map(|n| n.into_owned()),
                    files: files_of(&list.info),
                };
                let listed = Listed {
                    torrent_bytes: list.torrent_bytes,
                    peers: list.seen_peers,
                    trackers: spec.trackers.iter().map(|t| t.to_string()).collect(),
                };
                lock(&inner.listed).insert(spec.info_hash.clone(), listed);
                Ok(opened)
            }
            AddTorrentResponse::AlreadyManaged(_, handle)
            | AddTorrentResponse::Added(_, handle) => {
                let files = handle
                    .with_metadata(|m| files_of(&m.info))
                    .map_err(|e| err("torrent", e))?;
                Ok(Opened {
                    name: handle.name(),
                    files,
                })
            }
        }
    }

    async fn stream(
        &self,
        info_hash: &str,
        file: &TorrentFile,
        opts: &StreamOptions,
    ) -> Result<Arc<dyn ByteSource>, BackendError> {
        let inner = &self.inner;
        let session = inner.session().await?;
        inner.remember(info_hash, file.index, opts);
        if opts.keep {
            inner.keep(info_hash, opts.title.clone());
        }
        let handle = match managed(session, info_hash) {
            Some(handle) => {
                let mut wanted: HashSet<usize> = handle
                    .only_files()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                if wanted.insert(file.index) {
                    session
                        .update_only_files(&handle, &wanted)
                        .await
                        .map_err(|e| err("cannot select the file", e))?;
                }
                run(session, &handle)
                    .await
                    .map_err(|e| err("cannot resume the torrent", e))?;
                handle
            }
            None => {
                let listed = lock(&inner.listed)
                    .remove(info_hash)
                    .ok_or_else(|| BackendError("the torrent was not opened first".to_string()))?;
                let options = AddTorrentOptions {
                    only_files: Some(vec![file.index]),
                    initial_peers: inner.initial_peers(listed.peers),
                    trackers: Some(listed.trackers),
                    overwrite: true,
                    ..AddTorrentOptions::default()
                };
                session
                    .add_torrent(
                        AddTorrent::TorrentFileBytes(listed.torrent_bytes),
                        Some(options),
                    )
                    .await
                    .map_err(|e| err("cannot add the torrent", e))?
                    .into_handle()
                    .ok_or_else(|| BackendError("the torrent was not added".to_string()))?
            }
        };
        let stream = handle
            .clone()
            .stream(file.index)
            .await
            .map_err(|e| err("cannot stream the file", e))?;
        // The player's stream starts at 0, so the head comes first anyway; the tail is
        // fetched next to it (decision 052).
        let prefetch = (!handle.stats().finished)
            .then(|| tail_start(file.len))
            .flatten()
            .map(|from| prefetch_tail(handle.clone(), file.index, from));
        Ok(Arc::new(TorrentFileSource {
            len: file.len,
            name: file.path.clone(),
            stream: Mutex::new(Box::new(stream)),
            prefetch,
            open: {
                let guard = StreamGuard::open(&inner.uses, info_hash);
                // The sweeper switches back to the seeding limit once nobody watches.
                session
                    .ratelimits
                    .set_upload_bps(inner.cfg.upload.now(true));
                guard
            },
        }))
    }
}

/// librqbit's file stream (its type is not exported).
trait ReadSeek: AsyncRead + AsyncSeek + Send + Unpin {}
impl<T: AsyncRead + AsyncSeek + Send + Unpin> ReadSeek for T {}

/// One file of a torrent as random-access bytes. Reads wait for missing pieces; the
/// pieces at the read position are downloaded first. Reads are serialised: one stream,
/// one position, which is also what tells librqbit where the player is.
struct TorrentFileSource {
    len: u64,
    name: String,
    stream: Mutex<Box<dyn ReadSeek>>,
    /// Marks the torrent as in use while the player can still read.
    open: StreamGuard,
    /// Fetches the end of the file; stopped when the player is done.
    prefetch: Option<tokio::task::AbortHandle>,
}

impl Drop for TorrentFileSource {
    fn drop(&mut self) {
        if let Some(task) = &self.prefetch {
            task.abort();
        }
    }
}

/// How much of the end of a file is fetched early: players read it right after the
/// start (MP4 keeps its index there, MKV its seek table).
const TAIL: u64 = 8 * 1024 * 1024;

/// How long the tail fetch may wait for peers.
const TAIL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Where the tail fetch starts; `None` when the file is small enough that the head
/// stream covers it (librqbit fetches 32 MiB ahead of every stream).
fn tail_start(len: u64) -> Option<u64> {
    const HEAD_WINDOW: u64 = 32 * 1024 * 1024;
    (len > HEAD_WINDOW).then(|| len.saturating_sub(TAIL))
}

/// A second stream placed at `from`: librqbit fetches the pieces ahead of every
/// stream's position first, and reading to the end waits until they are there.
fn prefetch_tail(handle: Arc<ManagedTorrent>, file: usize, from: u64) -> tokio::task::AbortHandle {
    tokio::spawn(async move {
        let fetch = async {
            let mut stream = handle.stream(file).await.ok()?;
            stream.seek(SeekFrom::Start(from)).await.ok()?;
            let mut buf = vec![0u8; 256 * 1024];
            while stream.read(&mut buf).await.ok()? > 0 {}
            Some(())
        };
        // Failing or slow is fine: the player then fetches the tail itself.
        let _ = tokio::time::timeout(TAIL_TIMEOUT, fetch).await;
    })
    .abort_handle()
}

#[async_trait]
impl ByteSource for TorrentFileSource {
    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn filename(&self) -> Option<String> {
        Some(self.name.clone())
    }

    async fn read_at(&self, offset: u64, len: usize) -> std::io::Result<Bytes> {
        if offset >= self.len || len == 0 {
            return Ok(Bytes::new());
        }
        let left = usize::try_from(self.len - offset).unwrap_or(usize::MAX);
        let mut buf = vec![0u8; len.min(left)];
        self.open.read(offset);
        let mut stream = self.stream.lock().await;
        stream.seek(SeekFrom::Start(offset)).await?;
        let n = stream.read(&mut buf).await?;
        buf.truncate(n);
        Ok(Bytes::from(buf))
    }
}

/// Whether a torrent is stopped (paused, or failed). librqbit's own `is_paused` flag can
/// say paused while the torrent runs: a pause asked for while it checks its files is lost
/// when the check passes (librqbit 9.1). The state says what really happens.
fn stopped(handle: &ManagedTorrent) -> bool {
    handle.with_state(|s| {
        matches!(
            s,
            ManagedTorrentState::Paused(_) | ManagedTorrentState::Error(_)
        )
    })
}

/// Starts a stopped torrent; a running one, or one still checking its files, is left
/// alone.
async fn run(session: &Arc<Session>, handle: &Arc<ManagedTorrent>) -> Result<(), String> {
    if stopped(handle) {
        session
            .unpause(handle)
            .await
            .map_err(|e| format!("{e:#}"))?;
    }
    Ok(())
}

/// How long a pause waits for a torrent to finish checking its files.
const CHECK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Pauses a torrent. One still checking its files is paused once the check is done,
/// so the pause is not lost.
async fn pause_when_checked(
    session: &Arc<Session>,
    handle: &Arc<ManagedTorrent>,
) -> Result<(), String> {
    let _ = tokio::time::timeout(CHECK_WAIT, handle.wait_until_initialized()).await;
    if handle.live().is_some() {
        session.pause(handle).await.map_err(|e| format!("{e:#}"))?;
    }
    Ok(())
}

/// Where librqbit keeps its session (torrents and their progress).
fn session_file(download_dir: &std::path::Path) -> PathBuf {
    download_dir.join(".session").join("session.json")
}

/// Whether librqbit's saved session lists any torrent. Its JSON names every torrent
/// with an `info_hash` field; an empty session is `{"torrents":{}}`.
fn session_has_torrents(json: &str) -> bool {
    json.contains("\"info_hash\"")
}

/// Peers, speeds and state from librqbit's statistics.
fn activity(stats: &TorrentStats, read_at: Option<u64>) -> DownloadActivity {
    let live = stats.live.as_ref();
    DownloadActivity {
        starting: matches!(stats.state, TorrentStatsState::Initializing { .. }),
        error: stats.error.clone(),
        peers: live.map_or(0, |l| l.snapshot.peer_stats.live),
        peers_known: live.map_or(0, |l| l.snapshot.peer_stats.seen),
        down_rate: live.map_or(0, |l| l.download_speed.as_bytes()),
        up_rate: live.map_or(0, |l| l.upload_speed.as_bytes()),
        read_at,
    }
}

fn not_found_or(e: impl std::fmt::Display) -> DownloadError {
    DownloadError::Failed(format!("{e:#}"))
}

impl LibrqbitBackend {
    fn handle(&self, id: &str) -> Result<(&Arc<Session>, Arc<ManagedTorrent>), DownloadError> {
        let session = self.inner.session.get().ok_or(DownloadError::NotFound)?;
        let handle = managed(session, &id.to_ascii_lowercase()).ok_or(DownloadError::NotFound)?;
        Ok((session, handle))
    }

    fn info(
        &self,
        handle: &ManagedTorrent,
        uses: &HashMap<String, UseState>,
        kept: &Kept,
        known: &Known,
    ) -> DownloadInfo {
        let id = handle.info_hash().as_string();
        let stats = handle.stats();
        let paused = stopped(handle);
        let entry = kept.get(&id);
        DownloadInfo {
            title: entry
                .and_then(|e| e.title.clone())
                .or_else(|| known.get(&id).and_then(|e| e.title.clone())),
            name: handle.name(),
            size: stats.total_bytes,
            downloaded: stats.progress_bytes,
            uploaded: stats.uploaded_bytes,
            complete: stats.finished,
            kept: entry.is_some(),
            seeding: entry.is_some_and(|e| e.seeding) && stats.finished && !paused,
            paused,
            watching: uses.get(&id).is_some_and(|u| u.open > 0),
            activity: activity(&stats, uses.get(&id).and_then(|u| u.read_at)),
            video: known.get(&id).and_then(|e| e.video.clone()),
            id,
        }
    }
}

#[async_trait]
impl Downloads for LibrqbitBackend {
    fn folder(&self) -> Option<PathBuf> {
        Some(self.inner.cfg.download_dir.clone())
    }

    /// librqbit writes which pieces it has from a task of its own. Stopping the session
    /// while the runtime runs lets those writes finish; dropping it at exit does not
    /// ("flusher task is dead"), and the next start checks the files again.
    async fn shutdown(&self) {
        if let Some(session) = self.inner.session.get() {
            session.stop().await;
        }
    }

    async fn list(&self) -> Vec<DownloadInfo> {
        let Some(session) = self.inner.session.get() else {
            return Vec::new();
        };
        let handles: Vec<Arc<ManagedTorrent>> =
            session.with_torrents(|torrents| torrents.map(|(_, h)| h.clone()).collect());
        let uses = lock(&self.inner.uses);
        let kept = lock(&self.inner.kept);
        let known = lock(&self.inner.known);
        let mut list: Vec<DownloadInfo> = handles
            .iter()
            .map(|h| self.info(h, &uses, &kept, &known))
            .collect();
        list.sort_by(|a, b| {
            b.kept
                .cmp(&a.kept)
                .then(a.title.cmp(&b.title))
                .then(a.id.cmp(&b.id))
        });
        list
    }

    async fn set_keep(&self, id: &str, keep: bool) -> Result<(), DownloadError> {
        let (session, handle) = self.handle(id)?;
        let id = handle.info_hash().as_string();
        if keep {
            self.inner.keep(&id, None);
            // Finish the download in the background, then seed.
            run(session, &handle).await.map_err(not_found_or)?;
        } else {
            lock(&self.inner.kept).remove(&id);
            self.inner.save_kept();
        }
        Ok(())
    }

    async fn set_seeding(&self, id: &str, on: bool) -> Result<(), DownloadError> {
        let (session, handle) = self.handle(id)?;
        let id = handle.info_hash().as_string();
        {
            let mut kept = lock(&self.inner.kept);
            let entry = kept.get_mut(&id).ok_or(DownloadError::NotKept)?;
            entry.seeding = on;
        }
        self.inner.save_kept();
        if on {
            run(session, &handle).await.map_err(not_found_or)
        } else {
            pause_when_checked(session, &handle)
                .await
                .map_err(not_found_or)
        }
    }

    async fn set_paused(&self, id: &str, paused: bool) -> Result<(), DownloadError> {
        let (session, handle) = self.handle(id)?;
        let id = handle.info_hash().as_string();
        {
            // Kept: the choice is remembered across restarts (seeding on or off).
            let mut kept = lock(&self.inner.kept);
            if let Some(entry) = kept.get_mut(&id) {
                entry.seeding = !paused;
                drop(kept);
                self.inner.save_kept();
            }
        }
        {
            let mut uses = lock(&self.inner.uses);
            let state = uses.entry(id.clone()).or_insert(UseState {
                open: 0,
                last_used: Instant::now(),
                read_at: None,
                resumed: false,
            });
            state.resumed = !paused;
            state.last_used = Instant::now();
        }
        if paused {
            pause_when_checked(session, &handle)
                .await
                .map_err(not_found_or)
        } else {
            run(session, &handle).await.map_err(not_found_or)
        }
    }

    async fn source(&self, id: &str) -> Result<DownloadSource, DownloadError> {
        let (_, handle) = self.handle(id)?;
        let id = handle.info_hash().as_string();
        let entry = lock(&self.inner.known).get(&id).cloned();
        // Without a record, a single-file torrent can only mean its one file.
        let file = match &entry {
            Some(e) => e.file,
            None => {
                let only = handle
                    .with_metadata(|m| (m.file_infos.len() == 1).then_some(0))
                    .ok()
                    .flatten();
                only.ok_or_else(|| {
                    DownloadError::Failed("which file to play is not known".to_string())
                })?
            }
        };
        Ok(DownloadSource {
            source: StreamSource::Torrent {
                info_hash: id.clone(),
                file_idx: u32::try_from(file).ok(),
                sources: Vec::new(),
            },
            video: entry.as_ref().and_then(|e| e.video.clone()),
            title: entry.and_then(|e| e.title),
            kept: lock(&self.inner.kept).contains_key(&id),
        })
    }

    async fn remove(&self, id: &str) -> Result<(), DownloadError> {
        let (session, handle) = self.handle(id)?;
        let id = handle.info_hash().as_string();
        session
            .delete(TorrentIdOrHash::from(handle.info_hash()), true)
            .await
            .map_err(not_found_or)?;
        lock(&self.inner.uses).remove(&id);
        self.inner.forget(&id);
        if lock(&self.inner.kept).remove(&id).is_some() {
            self.inner.save_kept();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_past_the_head_window_get_a_tail_fetch() {
        const MIB: u64 = 1024 * 1024;
        assert_eq!(tail_start(10 * MIB), None, "the head stream covers it");
        assert_eq!(tail_start(32 * MIB), None);
        assert_eq!(tail_start(2048 * MIB), Some(2040 * MIB));
    }

    #[test]
    fn only_a_session_with_torrents_starts_librqbit() {
        assert!(!session_has_torrents(r#"{"torrents":{}}"#));
        assert!(!session_has_torrents(""));
        assert!(session_has_torrents(
            r#"{"torrents":{"0":{"info_hash":"aa","trackers":[],"output_folder":"/x","only_files":[0],"is_paused":true}}}"#
        ));
        assert_eq!(
            session_file(std::path::Path::new("/data/torrents")),
            PathBuf::from("/data/torrents/.session/session.json")
        );
    }
}
