//! `TorrentBackend` over librqbit: the only code in the workspace that touches a
//! BitTorrent library (decision 034).

use std::collections::{HashMap, HashSet};
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, PoisonError};

use async_trait::async_trait;
use bytes::Bytes;
use duckly_ports::ByteSource;
use librqbit::api::TorrentIdOrHash;
use librqbit::dht::Id20;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerOptions,
    ManagedTorrent, Session, SessionOptions, ValidatedTorrentMetaV1Info,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};
use tokio::sync::{Mutex, OnceCell};

use crate::backend::{BackendError, Opened, TorrentBackend};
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
        }
    }
}

/// What `open` learned about a torrent that is not added yet.
struct Listed {
    torrent_bytes: Bytes,
    peers: Vec<SocketAddr>,
    trackers: Vec<String>,
}

/// One librqbit session, created on first use.
pub struct LibrqbitBackend {
    cfg: LibrqbitConfig,
    session: OnceCell<Arc<Session>>,
    listed: std::sync::Mutex<HashMap<String, Listed>>,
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

impl LibrqbitBackend {
    /// A backend with these settings. Nothing starts until the first torrent.
    pub fn new(cfg: LibrqbitConfig) -> Self {
        Self {
            cfg,
            session: OnceCell::new(),
            listed: std::sync::Mutex::new(HashMap::new()),
        }
    }

    async fn session(&self) -> Result<&Arc<Session>, BackendError> {
        self.session
            .get_or_try_init(|| async {
                let opts = SessionOptions {
                    dht: self.cfg.dht.then(|| DhtSessionConfig {
                        persistence: None,
                        ..DhtSessionConfig::default()
                    }),
                    persistence: None,
                    fastresume: false,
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
                    ..SessionOptions::default()
                };
                Session::new_with_opts(self.cfg.download_dir.clone(), opts)
                    .await
                    .map_err(|e| err("cannot start the torrent session", e))
            })
            .await
    }

    fn managed(session: &Arc<Session>, info_hash: &str) -> Option<Arc<ManagedTorrent>> {
        let id = Id20::from_str(info_hash).ok()?;
        session.get(TorrentIdOrHash::from(id))
    }

    fn initial_peers(&self, mut peers: Vec<SocketAddr>) -> Option<Vec<SocketAddr>> {
        peers.extend(self.cfg.initial_peers.iter().copied());
        (!peers.is_empty()).then_some(peers)
    }

    fn lock_listed(&self) -> std::sync::MutexGuard<'_, HashMap<String, Listed>> {
        self.listed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl TorrentBackend for LibrqbitBackend {
    async fn open(&self, spec: &TorrentSpec) -> Result<Opened, BackendError> {
        let session = self.session().await?;
        if let Some(handle) = Self::managed(session, &spec.info_hash) {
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
            initial_peers: self.initial_peers(Vec::new()),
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
                self.lock_listed().insert(spec.info_hash.clone(), listed);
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
    ) -> Result<Arc<dyn ByteSource>, BackendError> {
        let session = self.session().await?;
        let handle = match Self::managed(session, info_hash) {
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
                if handle.is_paused() {
                    session
                        .unpause(&handle)
                        .await
                        .map_err(|e| err("cannot resume the torrent", e))?;
                }
                handle
            }
            None => {
                let listed = self
                    .lock_listed()
                    .remove(info_hash)
                    .ok_or_else(|| BackendError("the torrent was not opened first".to_string()))?;
                let options = AddTorrentOptions {
                    only_files: Some(vec![file.index]),
                    initial_peers: self.initial_peers(listed.peers),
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
        Ok(Arc::new(TorrentFileSource {
            len: file.len,
            name: file.path.clone(),
            stream: Mutex::new(Box::new(stream)),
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
        let mut stream = self.stream.lock().await;
        stream.seek(SeekFrom::Start(offset)).await?;
        let n = stream.read(&mut buf).await?;
        buf.truncate(n);
        Ok(Bytes::from(buf))
    }
}
