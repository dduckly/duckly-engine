//! End-to-end tests over a real loopback socket.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use duckly_ports::{ByteSource, GatewayMeta, GatewayPort, Published};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{GatewayConfig, LoopbackGateway};

/// A body made of `len` bytes where byte `i` is `i % 251`; counts its reads.
struct Pattern {
    len: Option<u64>,
    total: u64,
    reads: AtomicUsize,
}

impl Pattern {
    fn new(len: u64) -> Arc<Self> {
        Arc::new(Self {
            len: Some(len),
            total: len,
            reads: AtomicUsize::new(0),
        })
    }

    /// Length not known in advance (like a stream still being produced).
    fn unknown(total: u64) -> Arc<Self> {
        Arc::new(Self {
            len: None,
            total,
            reads: AtomicUsize::new(0),
        })
    }
}

fn byte_at(i: u64) -> u8 {
    (i % 251) as u8
}

#[async_trait]
impl ByteSource for Pattern {
    fn len(&self) -> Option<u64> {
        self.len
    }

    async fn read_at(&self, offset: u64, len: usize) -> std::io::Result<Bytes> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let end = (offset + len as u64).min(self.total);
        Ok((offset..end).map(byte_at).collect::<Vec<u8>>().into())
    }
}

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Sends a raw request and reads the whole answer (the server closes the connection).
async fn raw(port: u16, request: &str) -> Response {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.expect("read");
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a head");
    let head = String::from_utf8(answer[..split].to_vec()).expect("utf-8 head");
    let body = answer[split + 4..].to_vec();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse().ok())
        .expect("a status");
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Response {
        status,
        headers,
        body,
    }
}

async fn get(published: &Published, extra: &str) -> Response {
    let port = published.url.port().expect("a port");
    let path = published.url.path();
    raw(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}\r\n"),
    )
    .await
}

async fn publish(gateway: &LoopbackGateway, source: Arc<Pattern>, name: &str) -> Published {
    let meta = GatewayMeta {
        filename: Some(name.to_string()),
    };
    gateway.publish(source, meta).await.expect("published")
}

fn expected(start: u64, end_inclusive: u64) -> Vec<u8> {
    (start..=end_inclusive).map(byte_at).collect()
}

#[tokio::test]
async fn the_url_is_a_loopback_url_with_a_secret_token_and_the_file_name() {
    let gateway = LoopbackGateway::default();
    let published = publish(&gateway, Pattern::new(10), "Show/E01 (1080p).mkv").await;
    let url = &published.url;
    assert_eq!(url.scheme(), "http");
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    let segments: Vec<&str> = url.path_segments().expect("segments").collect();
    assert_eq!(segments.len(), 3);
    assert_eq!(segments[0], "s");
    assert_eq!(segments[1].len(), 32, "128-bit token");
    assert_eq!(segments[2], "E01%20_1080p_.mkv");
    assert!(published.session.starts_with("gw-"));
    assert!(
        !format!("{published:?}").contains(segments[1]),
        "Debug hides the token"
    );
}

#[tokio::test]
async fn a_plain_get_sends_the_whole_file() {
    let gateway = LoopbackGateway::default();
    let published = publish(&gateway, Pattern::new(1000), "film.mkv").await;
    let r = get(&published, "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("Content-Length"), Some("1000"));
    assert_eq!(r.header("Accept-Ranges"), Some("bytes"));
    assert_eq!(r.header("Content-Type"), Some("video/x-matroska"));
    assert_eq!(r.header("Access-Control-Allow-Origin"), None);
    assert_eq!(r.body, expected(0, 999));
}

#[tokio::test]
async fn ranges_seek_inside_the_file() {
    let gateway = LoopbackGateway::new(GatewayConfig {
        chunk: 7, // many small reads, so chunk boundaries are exercised
        ..GatewayConfig::default()
    });
    let published = publish(&gateway, Pattern::new(1000), "film.mp4").await;

    let r = get(&published, "Range: bytes=500-599\r\n").await;
    assert_eq!(r.status, 206);
    assert_eq!(r.header("Content-Range"), Some("bytes 500-599/1000"));
    assert_eq!(r.header("Content-Length"), Some("100"));
    assert_eq!(r.body, expected(500, 599));

    let r = get(&published, "Range: bytes=990-\r\n").await;
    assert_eq!(r.status, 206);
    assert_eq!(r.header("Content-Range"), Some("bytes 990-999/1000"));
    assert_eq!(r.body, expected(990, 999));

    let r = get(&published, "Range: bytes=-3\r\n").await;
    assert_eq!(r.header("Content-Range"), Some("bytes 997-999/1000"));
    assert_eq!(r.body, expected(997, 999));

    let r = get(&published, "Range: bytes=1000-\r\n").await;
    assert_eq!(r.status, 416);
    assert_eq!(r.header("Content-Range"), Some("bytes */1000"));
    assert!(r.body.is_empty());
}

#[tokio::test]
async fn head_sends_headers_only() {
    let gateway = LoopbackGateway::default();
    let published = publish(&gateway, Pattern::new(1000), "film.mkv").await;
    let port = published.url.port().expect("port");
    let path = published.url.path().to_string();
    let r = raw(
        port,
        &format!("HEAD {path} HTTP/1.1\r\nHost: localhost:{port}\r\nRange: bytes=10-19\r\n\r\n"),
    )
    .await;
    assert_eq!(r.status, 206);
    assert_eq!(r.header("Content-Length"), Some("10"));
    assert!(r.body.is_empty());
}

#[tokio::test]
async fn foreign_hosts_tokens_and_methods_are_refused() {
    let gateway = LoopbackGateway::default();
    let published = publish(&gateway, Pattern::new(100), "film.mkv").await;
    let port = published.url.port().expect("port");
    let path = published.url.path().to_string();

    let rebinding = raw(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n"),
    )
    .await;
    assert_eq!(rebinding.status, 403);
    assert!(
        !rebinding.body.windows(3).any(|w| w == [0, 1, 2]),
        "no file bytes"
    );

    let no_host = raw(port, &format!("GET {path} HTTP/1.0\r\n\r\n")).await;
    assert_eq!(no_host.status, 403);

    let guessed = raw(
        port,
        &format!("GET /s/00000000000000000000000000000000/film.mkv HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
    )
    .await;
    assert_eq!(guessed.status, 404);

    let listing = raw(
        port,
        &format!("GET /s/ HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
    )
    .await;
    assert_eq!(listing.status, 404);

    let post = raw(
        port,
        &format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\n\r\n"),
    )
    .await;
    assert_eq!(post.status, 405);
    assert_eq!(post.header("Allow"), Some("GET, HEAD"));

    let garbage = raw(port, "\x01\x02 nonsense\r\n\r\n").await;
    assert_eq!(garbage.status, 400);
}

#[tokio::test]
async fn closed_sessions_are_gone_and_others_stay() {
    let gateway = LoopbackGateway::default();
    let first = publish(&gateway, Pattern::new(10), "a.mkv").await;
    let second = publish(&gateway, Pattern::new(10), "b.mkv").await;
    assert_eq!(first.url.port(), second.url.port(), "one listener");
    gateway.close(&first.session).await;
    gateway.close("gw-unknown").await;
    assert_eq!(get(&first, "").await.status, 404);
    assert_eq!(get(&second, "").await.status, 200);
}

#[tokio::test]
async fn publishing_past_the_limit_closes_the_least_recently_used_session() {
    let gateway = LoopbackGateway::new(GatewayConfig {
        max_sessions: 2,
        ..GatewayConfig::default()
    });
    let a = publish(&gateway, Pattern::new(10), "a.mkv").await;
    let b = publish(&gateway, Pattern::new(10), "b.mkv").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(get(&a, "").await.status, 200, "a is now more recent than b");
    let c = publish(&gateway, Pattern::new(10), "c.mkv").await;
    assert_eq!(get(&b, "").await.status, 404);
    assert_eq!(get(&a, "").await.status, 200);
    assert_eq!(get(&c, "").await.status, 200);
}

#[tokio::test]
async fn idle_sessions_are_swept_and_busy_ones_are_kept() {
    let gateway = LoopbackGateway::default();
    let idle = publish(&gateway, Pattern::new(10), "a.mkv").await;
    let fresh = publish(&gateway, Pattern::new(10), "b.mkv").await;
    let later = Instant::now() + Duration::from_secs(9 * 60);
    gateway.shared().sweep(later);
    assert_eq!(get(&idle, "").await.status, 200, "9 min is not idle yet");

    // Only `fresh` is used again; 11 minutes after that, `idle` is past the timeout.
    get(&fresh, "").await;
    let much_later = Instant::now() + Duration::from_secs(11 * 60);
    gateway.shared().sweep(much_later);
    assert_eq!(get(&idle, "").await.status, 404);
    assert_eq!(get(&fresh, "").await.status, 404, "also idle by then");
}

#[tokio::test]
async fn an_unknown_length_is_sent_whole_without_seeking() {
    let gateway = LoopbackGateway::default();
    let published = publish(&gateway, Pattern::unknown(300), "live.ts").await;
    let r = get(&published, "Range: bytes=100-\r\n").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("Content-Length"), None);
    assert_eq!(r.header("Content-Type"), Some("video/mp2t"));
    assert_eq!(r.body, expected(0, 299));
}

#[tokio::test]
async fn an_empty_file_is_an_empty_answer() {
    let gateway = LoopbackGateway::default();
    let published = publish(&gateway, Pattern::new(0), "empty.mkv").await;
    let r = get(&published, "").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("Content-Length"), Some("0"));
    assert!(r.body.is_empty());
    assert_eq!(get(&published, "Range: bytes=0-\r\n").await.status, 416);
}

#[tokio::test]
async fn reading_stops_when_the_player_hangs_up() {
    let gateway = LoopbackGateway::new(GatewayConfig {
        chunk: 64 * 1024,
        ..GatewayConfig::default()
    });
    // 1 GiB would take 16384 reads to send in full.
    let source = Pattern::new(1 << 30);
    let published = publish(&gateway, source.clone(), "big.mkv").await;
    let port = published.url.port().expect("port");
    let path = published.url.path().to_string();
    {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        stream.write_all(request.as_bytes()).await.expect("write");
        let mut some = vec![0u8; 100_000];
        stream.read_exact(&mut some).await.expect("a first part");
    } // the player hangs up here
    let mut last = usize::MAX;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let now = source.reads.load(Ordering::SeqCst);
        if now == last {
            break;
        }
        last = now;
    }
    assert!(last < 2000, "kept reading after the hang-up: {last} reads");
    // The session is not busy any more.
    gateway
        .shared()
        .sweep(Instant::now() + Duration::from_secs(11 * 60));
    assert_eq!(get(&published, "").await.status, 404);
}

#[tokio::test]
async fn a_slow_client_without_headers_is_dropped() {
    let gateway = LoopbackGateway::new(GatewayConfig {
        header_timeout: Duration::from_millis(100),
        ..GatewayConfig::default()
    });
    let published = publish(&gateway, Pattern::new(10), "a.mkv").await;
    let port = published.url.port().expect("port");
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    stream.write_all(b"GET /s/").await.expect("write");
    let mut answer = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut answer)).await;
    assert!(matches!(read, Ok(Ok(0))), "closed without an answer");
}

#[tokio::test]
async fn connections_past_the_limit_are_closed_and_the_slot_comes_back() {
    let gateway = LoopbackGateway::new(GatewayConfig {
        max_connections: 1,
        header_timeout: Duration::from_millis(300),
        ..GatewayConfig::default()
    });
    let published = publish(&gateway, Pattern::new(10), "a.mkv").await;
    let port = published.url.port().expect("port");

    // The first connection takes the only slot and sends nothing yet.
    let _first = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut second = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let mut answer = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(2), second.read_to_end(&mut answer)).await;
    assert!(
        matches!(read, Ok(Ok(0)) | Ok(Err(_))),
        "the second connection is closed at once"
    );

    // The first one times out without headers; its slot is free again.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(get(&published, "").await.status, 200);
}

#[tokio::test]
async fn dropping_the_gateway_stops_listening() {
    let gateway = LoopbackGateway::default();
    let published = publish(&gateway, Pattern::new(10), "a.mkv").await;
    let port = published.url.port().expect("port");
    drop(gateway);
    let mut refused = false;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            refused = true;
            break;
        }
    }
    assert!(refused, "the port still accepts connections");
}
