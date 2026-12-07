//! A real swarm on loopback: one librqbit session seeds generated files, our backend
//! streams one of them through `TorrentResolver` and the loopback gateway, with seeking.
//! No internet: no DHT, no trackers, the seeder is passed as an initial peer.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::indexing_slicing)]

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use duckly_gateway::LoopbackGateway;
use duckly_model::StreamSource;
use duckly_net::DefaultUrlVetter;
use duckly_ports::{GatewayMeta, GatewayPort, ResolveCtx, Resolved, Resolver};
use duckly_torrent::{LibrqbitBackend, LibrqbitConfig, TorrentConfig, TorrentResolver};
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    AddTorrent, AddTorrentOptions, CreateTorrentOptions, ListenerOptions, Session, SessionOptions,
    create_torrent,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MOVIE_LEN: usize = 3 * 1024 * 1024 + 123;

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
    std::fs::write(pack.join("sample.mkv"), vec![7u8; 10_000]).unwrap();
    let movie: Vec<u8> = (0..MOVIE_LEN).map(byte_at).collect();
    std::fs::write(pack.join("movie.mkv"), movie).unwrap();

    let torrent = create_torrent(
        &pack,
        CreateTorrentOptions {
            name: Some("Pack"),
            trackers: Vec::new(),
            piece_length: Some(64 * 1024),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_torrent_streams_through_the_gateway_with_seeking() {
    if !ipv6_sockets_available() {
        eprintln!("SKIPPED: no IPv6 sockets on this machine; librqbit 9.1 needs them");
        return;
    }
    tokio::time::timeout(Duration::from_secs(90), async {
        let seed_root = temp_dir("seed");
        let client_root = temp_dir("client");
        let (_seeder, peer, info_hash) = seeder(&seed_root).await;

        let backend = LibrqbitBackend::new(LibrqbitConfig {
            download_dir: client_root.clone(),
            dht: false,
            listen: false,
            initial_peers: vec![peer],
            ipv4_only: true,
        });
        let resolver = TorrentResolver::new(
            Arc::new(backend),
            Arc::new(DefaultUrlVetter),
            TorrentConfig::default(),
        );
        let source = StreamSource::Torrent {
            info_hash: info_hash.to_uppercase(),
            file_idx: None, // the resolver must pick the largest video: movie.mkv
            sources: Vec::new(),
        };
        let Resolved::Bytes(bytes) = resolver
            .resolve(&source, &ResolveCtx::default())
            .await
            .expect("resolved")
        else {
            panic!("bytes expected")
        };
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

        // Only the chosen file is downloaded: the sample stays out of the client folder.
        let sample = client_root.join("Pack").join("sample.mkv");
        assert!(
            !sample.exists() || std::fs::metadata(&sample).map(|m| m.len()).unwrap_or(0) == 0,
            "the sample file was downloaded"
        );

        let _ = std::fs::remove_dir_all(seed_root);
        let _ = std::fs::remove_dir_all(client_root);
    })
    .await
    .expect("finished within 90 s");
}
