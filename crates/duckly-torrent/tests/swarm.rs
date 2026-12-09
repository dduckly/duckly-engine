//! A real swarm on loopback: one librqbit session seeds generated files, our backend
//! streams one of them through `TorrentResolver` and the loopback gateway, with seeking.
//! No internet: no DHT, no trackers, the seeder is passed as an initial peer.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use duckly_gateway::LoopbackGateway;
use duckly_model::StreamSource;
use duckly_net::{DefaultUrlVetter, DnsHostCheck};
use duckly_ports::{Downloads, GatewayMeta, GatewayPort, ResolveCtx, Resolved, Resolver};
use duckly_torrent::{
    CachePolicy, LibrqbitBackend, LibrqbitConfig, TorrentConfig, TorrentResolver, UploadLimits,
};
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    AddTorrent, AddTorrentOptions, CreateTorrentOptions, ListenerOptions, Session, SessionOptions,
    create_torrent,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MOVIE_LEN: usize = 3 * 1024 * 1024 + 123;
const SAMPLE_LEN: usize = 512 * 1024;
const PIECE: usize = 64 * 1024;

fn byte_at(i: usize) -> u8 {
    (i.wrapping_mul(31) % 251) as u8
}

/// A fresh empty folder under the system temp folder.
fn temp_dir(name: &str) -> PathBuf {
    let unique = format!(
        "duckly-swarm-{name}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    )
    .replace([' ', ':', '{', '}', ','], "_");
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// Seeds `Pack/` (a small sample and a large movie) on 127.0.0.1. Returns the session
/// (keep it alive), its address and the info hash.
async fn seeder(root: &Path) -> (Arc<Session>, std::net::SocketAddr, String) {
    let pack = root.join("Pack");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::write(pack.join("sample.mkv"), vec![7u8; SAMPLE_LEN]).unwrap();
    let movie: Vec<u8> = (0..MOVIE_LEN).map(byte_at).collect();
    std::fs::write(pack.join("movie.mkv"), movie).unwrap();

    let torrent = create_torrent(
        &pack,
        CreateTorrentOptions {
            name: Some("Pack"),
            trackers: Vec::new(),
            piece_length: Some(PIECE as u32),
        },
        &BlockingSpawner::new(2),
    )
    .await
    .expect("torrent created");
    let info_hash = torrent.info_hash().as_string();

    let session = Session::new_with_opts(
        root.to_path_buf(),
        SessionOptions {
            dht: None,
            persistence: None,
            disable_local_service_discovery: true,
            ipv4_only: true,
            listen: Some(ListenerOptions {
                listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                ipv4_only: true,
                ..ListenerOptions::default()
            }),
            ..SessionOptions::default()
        },
    )
    .await
    .expect("seeder session");
    session
        .add_torrent(
            AddTorrent::from_bytes(torrent.as_bytes().unwrap()),
            Some(AddTorrentOptions {
                output_folder: Some(pack.to_string_lossy().into_owned()),
                overwrite: true,
                ..AddTorrentOptions::default()
            }),
        )
        .await
        .expect("seeding")
        .into_handle()
        .expect("a handle")
        .wait_until_completed()
        .await
        .expect("seeder has everything");
    let addr = session.listen_addr().expect("listening");
    (session, addr, info_hash)
}

async fn http_range(url: &duckly_model::Url, range: &str) -> (u16, Vec<u8>) {
    let port = url.port().expect("port");
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nRange: {range}\r\n\r\n",
        url.path()
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.expect("read");
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("head");
    let head = String::from_utf8_lossy(&answer[..split]).to_string();
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .expect("status");
    (status, answer[split + 4..].to_vec())
}

/// librqbit 9.1 always opens an IPv6 UDP socket for trackers, so a session cannot start
/// where the kernel has no IPv6 sockets at all (some containers). macOS always has them.
fn ipv6_sockets_available() -> bool {
    std::net::UdpSocket::bind("[::]:0").is_ok()
}

/// A seeder, and a client backend + resolver that know it as their only peer.
struct Swarm {
    _seeder: Arc<Session>,
    seed_root: PathBuf,
    client_root: PathBuf,
    peer: std::net::SocketAddr,
    policy: CachePolicy,
    backend: Arc<LibrqbitBackend>,
    resolver: TorrentResolver,
    info_hash: String,
}

/// Upload limits of the client, in bytes per second (they do not slow these tests down:
/// the client only downloads).
const WATCHING_LIMIT: u32 = 1024 * 1024;
const SEEDING_LIMIT: u32 = 256 * 1024;

fn client(
    root: &Path,
    peer: std::net::SocketAddr,
    policy: CachePolicy,
) -> (Arc<LibrqbitBackend>, TorrentResolver) {
    let backend = Arc::new(LibrqbitBackend::new(LibrqbitConfig {
        download_dir: root.to_path_buf(),
        dht: false,
        listen: false,
        initial_peers: vec![peer],
        ipv4_only: true,
        policy,
        upload: UploadLimits {
            while_watching: std::num::NonZeroU32::new(WATCHING_LIMIT),
            seeding: std::num::NonZeroU32::new(SEEDING_LIMIT),
        },
        sweep_every: Duration::from_secs(3600), // the tests sweep by hand
    }));
    let resolver = TorrentResolver::new(
        backend.clone(),
        Arc::new(DefaultUrlVetter),
        Arc::new(DnsHostCheck::default()),
        TorrentConfig::default(),
    );
    (backend, resolver)
}

impl Swarm {
    async fn new(policy: CachePolicy) -> Self {
        let seed_root = temp_dir("seed");
        let client_root = temp_dir("client");
        let (seeder, peer, info_hash) = seeder(&seed_root).await;
        let (backend, resolver) = client(&client_root, peer, policy);
        Self {
            _seeder: seeder,
            seed_root,
            client_root,
            peer,
            policy,
            backend,
            resolver,
            info_hash,
        }
    }

    async fn play(&self, keep: bool) -> Arc<dyn duckly_ports::ByteSource> {
        let source = StreamSource::Torrent {
            info_hash: self.info_hash.to_uppercase(),
            file_idx: None, // the resolver must pick the largest video: movie.mkv
            sources: Vec::new(),
        };
        let ctx = ResolveCtx {
            keep,
            title: Some("Test Film".to_string()),
            video: Some(duckly_model::VideoRef::new(
                duckly_model::ContentType::movie(),
                "tt0000001",
            )),
            ..ResolveCtx::default()
        };
        match self
            .resolver
            .resolve(&source, &ctx)
            .await
            .expect("resolved")
        {
            Resolved::Bytes(bytes) => bytes,
            _ => panic!("bytes expected"),
        }
    }

    /// Stops the client like an engine shutdown and starts a new one on the same folder.
    async fn restart(&mut self) {
        let (backend, resolver) = client(&self.client_root, self.peer, self.policy);
        self.resolver = resolver; // drops the old resolver's handle on the old backend
        self.backend = backend; // the old backend goes, its session is cancelled
        tokio::time::sleep(Duration::from_millis(500)).await;
        self.backend.resume().await.expect("resumed");
    }

    /// Waits until the download list shows the torrent complete.
    async fn wait_complete(&self) -> duckly_model::DownloadInfo {
        for _ in 0..300 {
            if let Some(d) = self.backend.list().await.into_iter().find(|d| d.complete) {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "the download never completed: {:?}",
            self.backend.list().await
        );
    }

    fn movie_path(&self) -> PathBuf {
        self.client_root.join("Pack").join("movie.mkv")
    }
}

impl Drop for Swarm {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.seed_root);
        let _ = std::fs::remove_dir_all(&self.client_root);
    }
}

fn later(minutes: u64) -> Instant {
    Instant::now() + Duration::from_secs(minutes * 60)
}

macro_rules! needs_ipv6 {
    () => {
        if !ipv6_sockets_available() {
            // ci.sh sets this to 1 so a machine without IPv6 fails instead of passing silently.
            assert!(
                std::env::var("DUCKLY_REQUIRE_SWARM").as_deref() != Ok("1"),
                "DUCKLY_REQUIRE_SWARM is set, but this machine has no IPv6 sockets"
            );
            eprintln!("SKIPPED: no IPv6 sockets on this machine; librqbit 9.1 needs them");
            return;
        }
    };
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_torrent_streams_through_the_gateway_with_seeking() {
    needs_ipv6!();
    tokio::time::timeout(Duration::from_secs(90), async {
        let swarm = Swarm::new(CachePolicy::default()).await;
        let bytes = swarm.play(false).await;
        assert_eq!(bytes.len(), Some(MOVIE_LEN as u64));
        assert!(bytes.filename().expect("a name").ends_with("movie.mkv"));

        // Random access straight from the source: the middle first, then the start.
        let middle = 2 * 1024 * 1024 + 17;
        let read = bytes.read_at(middle as u64, 1000).await.expect("read");
        assert!(!read.is_empty());
        let expected: Vec<u8> = (middle..middle + read.len()).map(byte_at).collect();
        assert_eq!(read.as_ref(), expected.as_slice());

        // Through the gateway, as a player would: a seek to near the end, then the start.
        let gateway = LoopbackGateway::default();
        let published = gateway
            .publish(
                bytes.clone(),
                GatewayMeta {
                    filename: bytes.filename(),
                },
            )
            .await
            .expect("published");
        let (status, body) = http_range(&published.url, "bytes=3000000-3000999").await;
        assert_eq!(status, 206);
        let expected: Vec<u8> = (3_000_000..3_001_000).map(byte_at).collect();
        assert_eq!(body, expected);
        let (status, body) = http_range(&published.url, "bytes=0-65535").await;
        assert_eq!(status, 206);
        let expected: Vec<u8> = (0..65_536).map(byte_at).collect();
        assert_eq!(body, expected);

        assert_eq!(swarm.backend.folder(), Some(swarm.client_root.clone()));

        // The downloads list shows what `explain_playback` explains.
        let item = swarm.backend.list().await.remove(0);
        assert!(item.watching);
        assert_eq!(
            item.activity.read_at,
            Some(0),
            "the last read was at the start"
        );
        assert!(item.activity.peers_known >= 1, "the seeder is known");
        assert!(item.activity.error.is_none());

        // Only the chosen file is downloaded. Pieces do not follow file borders, so the
        // pieces the sample shares with the movie are written into it too; the rest of
        // the sample must not be there.
        let sample = swarm.client_root.join("Pack").join("sample.mkv");
        let sample_bytes = std::fs::read(&sample).unwrap_or_default();
        let written = sample_bytes.iter().filter(|b| **b == 7).count();
        assert!(
            written <= 2 * PIECE,
            "{written} of {SAMPLE_LEN} sample bytes were downloaded"
        );
    })
    .await
    .expect("finished within 90 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cached_torrent_pauses_once_nobody_watches_and_the_grace_is_over() {
    needs_ipv6!();
    tokio::time::timeout(Duration::from_secs(90), async {
        let swarm = Swarm::new(CachePolicy::default()).await;
        let bytes = swarm.play(false).await;
        bytes.read_at(0, 1000).await.expect("read");
        let before = swarm.backend.torrents();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].open_streams, 1);
        assert_eq!(swarm.backend.upload_limit(), Some(WATCHING_LIMIT));

        // While the player reads, even a late sweep leaves it alone.
        swarm.backend.sweep(later(60)).await;
        assert!(!swarm.backend.torrents()[0].paused);

        drop(bytes); // the player stopped, the gateway session closed
        assert_eq!(swarm.backend.torrents()[0].open_streams, 0);
        swarm.backend.sweep(later(4)).await;
        assert!(
            !swarm.backend.torrents()[0].paused,
            "still in its grace period"
        );
        assert_eq!(
            swarm.backend.upload_limit(),
            Some(SEEDING_LIMIT),
            "nobody watches: the seeding limit applies"
        );
        swarm.backend.sweep(later(6)).await;
        assert!(
            swarm.backend.torrents()[0].paused,
            "paused after the grace period"
        );
        assert!(
            swarm.movie_path().exists(),
            "the data stays for a quick restart"
        );

        // Playing again resumes it.
        let again = swarm.play(false).await;
        assert!(!swarm.backend.torrents()[0].paused);
        assert!(
            !again
                .read_at(1_000_000, 100)
                .await
                .expect("read")
                .is_empty()
        );
    })
    .await
    .expect("finished within 90 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn over_the_cap_idle_torrents_are_deleted_but_kept_ones_stay() {
    needs_ipv6!();
    tokio::time::timeout(Duration::from_secs(90), async {
        let tiny = CachePolicy {
            grace: Duration::from_secs(5 * 60),
            cache_cap: 1,
        };

        let cached = Swarm::new(tiny).await;
        let bytes = cached.play(false).await;
        bytes.read_at(0, 100_000).await.expect("read");
        drop(bytes);
        cached.backend.sweep(later(6)).await;
        assert!(cached.backend.torrents().is_empty(), "deleted");
        assert!(!cached.movie_path().exists(), "with its data");

        let kept = Swarm::new(tiny).await;
        let bytes = kept.play(true).await;
        bytes.read_at(0, 100_000).await.expect("read");
        drop(bytes);
        kept.backend.sweep(later(600)).await;
        let torrents = kept.backend.torrents();
        assert_eq!(torrents.len(), 1, "a kept torrent is never deleted");
        assert!(torrents[0].kept && !torrents[0].paused, "and keeps going");
    })
    .await
    .expect("finished within 90 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kept_file_completes_seeds_and_survives_a_restart() {
    needs_ipv6!();
    tokio::time::timeout(Duration::from_secs(120), async {
        let mut swarm = Swarm::new(CachePolicy::default()).await;
        let bytes = swarm.play(true).await;
        bytes.read_at(0, 1000).await.expect("read");
        drop(bytes); // the player stops early; the kept file is finished in the background

        let done = swarm.wait_complete().await;
        assert!(done.kept && done.seeding, "{done:?}");
        assert_eq!(done.title.as_deref(), Some("Test Film"));
        assert!(!done.watching);
        assert_eq!(
            std::fs::read(swarm.movie_path()).expect("file").len(),
            MOVIE_LEN
        );

        // Seeding can be paused and resumed by the user.
        swarm
            .backend
            .set_seeding(&done.id, false)
            .await
            .expect("pause seeding");
        let paused = swarm.backend.list().await.remove(0);
        assert!(paused.paused && !paused.seeding);
        swarm
            .backend
            .set_seeding(&done.id, true)
            .await
            .expect("seed again");
        assert!(swarm.backend.list().await.remove(0).seeding);

        // After a restart the kept file is still there, kept and seeding, without a playback.
        swarm.restart().await;
        let restored = swarm.wait_complete().await;
        assert_eq!(restored.id, done.id);
        assert!(restored.kept && restored.seeding, "{restored:?}");
        assert_eq!(restored.title.as_deref(), Some("Test Film"));

        // Removing deletes it and its files.
        swarm.backend.remove(&done.id).await.expect("removed");
        assert!(swarm.backend.list().await.is_empty());
        assert!(!swarm.movie_path().exists());
    })
    .await
    .expect("finished within 120 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cached_downloads_are_listed_after_a_restart_and_come_back_paused() {
    needs_ipv6!();
    tokio::time::timeout(Duration::from_secs(120), async {
        let mut swarm = Swarm::new(CachePolicy::default()).await;
        let bytes = swarm.play(false).await;
        bytes.read_at(0, 1000).await.expect("read");
        drop(bytes);
        let before = swarm.backend.list().await;
        assert_eq!(before.len(), 1);
        assert!(!before[0].kept);

        // A new start: the list is complete before any playback, and nothing runs.
        swarm.restart().await;
        let after = swarm.backend.list().await;
        assert_eq!(after.len(), 1, "{after:?}");
        assert_eq!(after[0].id, before[0].id);
        assert!(
            after[0].paused && !after[0].kept && !after[0].watching,
            "{after:?}"
        );
        assert_eq!(
            after[0].video.as_ref().map(|v| v.id.as_str()),
            Some("tt0000001"),
            "what it was played as survives the restart"
        );
        let source = swarm.backend.source(&after[0].id).await.expect("playable");
        assert!(matches!(
            source.source,
            StreamSource::Torrent {
                file_idx: Some(_),
                ..
            }
        ));
        assert_eq!(source.title.as_deref(), Some("Test Film"));

        // Playing it again works.
        let bytes = swarm.play(false).await;
        assert_eq!(
            bytes.read_at(0, 16).await.expect("read").len(),
            16,
            "a paused cached torrent plays again"
        );
    })
    .await
    .expect("finished within 120 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_cached_file_can_go_on_without_being_kept() {
    needs_ipv6!();
    tokio::time::timeout(Duration::from_secs(120), async {
        let swarm = Swarm::new(CachePolicy::default()).await;
        let bytes = swarm.play(false).await;
        bytes.read_at(0, 1000).await.expect("read");
        drop(bytes);
        swarm.backend.sweep(later(6)).await;
        let cached = swarm.backend.list().await.remove(0);
        assert!(!cached.kept && cached.paused);

        // Continue: it finishes, then pauses again like any cached file.
        swarm
            .backend
            .set_paused(&cached.id, false)
            .await
            .expect("goes on");
        assert!(!swarm.backend.list().await[0].paused);
        swarm.backend.sweep(later(60)).await;
        assert!(
            !swarm.backend.list().await[0].paused,
            "not paused while it finishes"
        );
        let done = swarm.wait_complete().await;
        assert!(!done.kept, "continuing is not keeping");
        swarm.backend.sweep(later(120)).await;
        assert!(
            swarm.backend.list().await[0].paused,
            "complete: paused again"
        );

        // And the user can pause it by hand.
        swarm
            .backend
            .set_paused(&cached.id, false)
            .await
            .expect("goes on");
        swarm
            .backend
            .set_paused(&cached.id, true)
            .await
            .expect("paused");
        assert!(swarm.backend.list().await[0].paused);
    })
    .await
    .expect("finished within 120 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cached_file_can_be_kept_later_and_released_again() {
    needs_ipv6!();
    tokio::time::timeout(Duration::from_secs(120), async {
        let swarm = Swarm::new(CachePolicy::default()).await;
        let bytes = swarm.play(false).await;
        bytes.read_at(0, 1000).await.expect("read");
        drop(bytes);
        swarm.backend.sweep(later(6)).await;
        let cached = swarm.backend.list().await.remove(0);
        assert!(!cached.kept && cached.paused);
        assert!(
            swarm.backend.set_seeding(&cached.id, true).await.is_err(),
            "only kept files seed"
        );

        swarm
            .backend
            .set_keep(&cached.id, true)
            .await
            .expect("kept");
        let kept = swarm.wait_complete().await;
        assert!(kept.kept && kept.seeding);

        swarm
            .backend
            .set_keep(&kept.id, false)
            .await
            .expect("released");
        swarm.backend.sweep(later(6)).await;
        let released = swarm.backend.list().await.remove(0);
        assert!(
            !released.kept && released.paused,
            "back in the cache: paused when idle"
        );
    })
    .await
    .expect("finished within 120 s");
}
