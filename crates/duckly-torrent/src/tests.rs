//! Resolver tests over a fake backend.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use duckly_model::{StreamSource, Url};
use duckly_net::DefaultUrlVetter;
use duckly_ports::{ByteSource, HostCheck, ResolveCtx, ResolveError, Resolved, Resolver};

use crate::{
    BackendError, Opened, TorrentBackend, TorrentConfig, TorrentFile, TorrentResolver, TorrentSpec,
};

const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

struct FileBytes(TorrentFile);

#[async_trait]
impl ByteSource for FileBytes {
    fn len(&self) -> Option<u64> {
        Some(self.0.len)
    }
    fn filename(&self) -> Option<String> {
        Some(self.0.path.clone())
    }
    async fn read_at(&self, _offset: u64, _len: usize) -> std::io::Result<Bytes> {
        Ok(Bytes::new())
    }
}

/// DNS stand-in: names starting with `inside.` lead into the LAN; records every lookup.
#[derive(Default)]
struct FakeHosts {
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl HostCheck for FakeHosts {
    async fn is_public(&self, host: &str) -> bool {
        self.asked.lock().expect("lock").push(host.to_string());
        !host.starts_with("inside.")
    }
}

#[derive(Clone, Copy)]
enum Behaviour {
    Answer,
    NeverAnswer,
    Fail,
}

struct FakeBackend {
    behaviour: Behaviour,
    files: Vec<TorrentFile>,
    opened: Mutex<Vec<TorrentSpec>>,
    streamed: Mutex<Vec<(String, usize)>>,
}

impl FakeBackend {
    fn new(behaviour: Behaviour, files: &[(&str, u64)]) -> Arc<Self> {
        Arc::new(Self {
            behaviour,
            files: files
                .iter()
                .enumerate()
                .map(|(index, (path, len))| TorrentFile {
                    index,
                    path: (*path).to_string(),
                    len: *len,
                })
                .collect(),
            opened: Mutex::new(Vec::new()),
            streamed: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl TorrentBackend for FakeBackend {
    async fn open(&self, spec: &TorrentSpec) -> Result<Opened, BackendError> {
        self.opened.lock().expect("lock").push(spec.clone());
        match self.behaviour {
            Behaviour::Answer => Ok(Opened {
                name: Some("Pack".to_string()),
                files: self.files.clone(),
            }),
            Behaviour::NeverAnswer => std::future::pending().await,
            Behaviour::Fail => Err(BackendError("session is shut down".to_string())),
        }
    }

    async fn stream(
        &self,
        info_hash: &str,
        file: &TorrentFile,
        _opts: &crate::StreamOptions,
    ) -> Result<Arc<dyn ByteSource>, BackendError> {
        self.streamed
            .lock()
            .expect("lock")
            .push((info_hash.to_string(), file.index));
        Ok(Arc::new(FileBytes(file.clone())))
    }
}

fn resolver(backend: Arc<FakeBackend>) -> TorrentResolver {
    resolver_with(backend, Arc::new(FakeHosts::default()))
}

fn resolver_with(backend: Arc<FakeBackend>, hosts: Arc<FakeHosts>) -> TorrentResolver {
    TorrentResolver::new(
        backend,
        Arc::new(DefaultUrlVetter),
        hosts,
        TorrentConfig::default(),
    )
}

fn torrent(file_idx: Option<u32>, sources: &[&str]) -> StreamSource {
    StreamSource::Torrent {
        info_hash: HASH.to_uppercase(),
        file_idx,
        sources: sources.iter().map(|s| (*s).to_string()).collect(),
    }
}

async fn resolve(r: &TorrentResolver, src: &StreamSource) -> Result<Resolved, ResolveError> {
    r.resolve(src, &ResolveCtx::default()).await
}

#[test]
fn it_claims_torrents_only() {
    let r = resolver(FakeBackend::new(Behaviour::Answer, &[]));
    assert!(r.can_resolve(&torrent(None, &[])));
    let url = StreamSource::Url {
        url: Url::parse("https://v.example.com/a.mp4").expect("url"),
    };
    assert!(!r.can_resolve(&url));
    assert_eq!(r.source_kinds(), ["torrent"]);
}

#[tokio::test]
async fn the_wanted_file_is_streamed_with_vetted_trackers() {
    let backend = FakeBackend::new(
        Behaviour::Answer,
        &[
            ("Pack/E01.mkv", 100),
            ("Pack/E02.mkv", 200),
            ("Pack/info.nfo", 1),
        ],
    );
    let r = resolver(backend.clone());
    let src = torrent(
        Some(0),
        &[
            "tracker:udp://tracker.example.com:1337/announce",
            "tracker:udp://10.0.0.1:1337/announce",
        ],
    );
    let Ok(Resolved::Bytes(bytes)) = resolve(&r, &src).await else {
        panic!("bytes")
    };
    assert_eq!(bytes.len(), Some(100));
    assert_eq!(bytes.filename().as_deref(), Some("Pack/E01.mkv"));

    let opened = backend.opened.lock().expect("lock");
    let spec = opened.first().expect("opened once");
    assert_eq!(spec.info_hash, HASH, "lowercased");
    assert_eq!(spec.trackers.len(), 1, "the LAN tracker was dropped");
    assert_eq!(
        *backend.streamed.lock().expect("lock"),
        [(HASH.to_string(), 0)]
    );
}

#[tokio::test]
async fn tracker_names_that_lead_into_the_lan_are_dropped() {
    let backend = FakeBackend::new(Behaviour::Answer, &[("movie.mkv", 10)]);
    let hosts = Arc::new(FakeHosts::default());
    let r = resolver_with(backend.clone(), hosts.clone());
    let src = torrent(
        None,
        &[
            "tracker:udp://tracker.example.com:1337/announce",
            "tracker:udp://inside.example.com:1337/announce",
            "tracker:udp://93.184.216.34:6969/announce",
            "tracker:http://tracker.example.com/announce",
        ],
    );
    resolve(&r, &src).await.expect("bytes");

    let opened = backend.opened.lock().expect("lock");
    let spec = opened.first().expect("opened once");
    let kept: Vec<&str> = spec.trackers.iter().map(Url::as_str).collect();
    assert_eq!(
        kept,
        [
            "udp://tracker.example.com:1337/announce",
            "udp://93.184.216.34:6969/announce"
        ],
        "the LAN name and the HTTP tracker are gone"
    );
    assert_eq!(spec.dropped, 2);
    let mut asked = hosts.asked.lock().expect("lock").clone();
    asked.sort();
    assert_eq!(
        asked,
        ["inside.example.com", "tracker.example.com"],
        "only names are looked up, literal addresses were vetted already"
    );
}

#[tokio::test]
async fn without_a_valid_index_the_largest_video_is_streamed() {
    let backend = FakeBackend::new(
        Behaviour::Answer,
        &[("sample.mkv", 5), ("movie.mp4", 50), ("extras.zip", 900)],
    );
    let r = resolver(backend.clone());
    resolve(&r, &torrent(Some(42), &[])).await.expect("bytes");
    assert_eq!(
        *backend.streamed.lock().expect("lock"),
        [(HASH.to_string(), 1)]
    );
}

#[tokio::test(start_paused = true)]
async fn missing_metadata_times_out() {
    let r = resolver(FakeBackend::new(Behaviour::NeverAnswer, &[]));
    let started = tokio::time::Instant::now();
    let error = resolve(&r, &torrent(None, &[])).await.expect_err("timeout");
    assert_eq!(
        error,
        ResolveError::Failed("no torrent metadata from peers within 30 s".to_string())
    );
    assert!(started.elapsed() >= Duration::from_secs(30));
}

#[tokio::test]
async fn bad_hashes_never_reach_the_backend_and_errors_are_explained() {
    let backend = FakeBackend::new(Behaviour::Answer, &[]);
    let r = resolver(backend.clone());
    let bad = StreamSource::Torrent {
        info_hash: "nope".to_string(),
        file_idx: None,
        sources: Vec::new(),
    };
    assert!(
        matches!(resolve(&r, &bad).await, Err(ResolveError::Failed(m)) if m.contains("info hash"))
    );
    assert!(backend.opened.lock().expect("lock").is_empty());

    let empty = resolve(&r, &torrent(None, &[]))
        .await
        .expect_err("no files");
    assert_eq!(
        empty,
        ResolveError::Failed("the torrent has no files".to_string())
    );

    let failing = resolver(FakeBackend::new(Behaviour::Fail, &[]));
    let error = resolve(&failing, &torrent(None, &[]))
        .await
        .expect_err("backend");
    assert_eq!(
        error,
        ResolveError::Failed("torrent: session is shut down".to_string())
    );
}
