//! The loopback HTTP server: sessions, request handling and body streaming.

use std::collections::HashMap;
use std::io;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use duckly_model::Url;
use duckly_ports::{ByteSource, GatewayError, GatewayMeta, GatewayPort, Published};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};

use crate::names::{content_type, safe_filename};
use crate::range::{RangeResult, parse_range};

/// Gateway limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatewayConfig {
    /// A session with no open connection for this long is closed.
    pub idle_timeout: Duration,
    /// Most sessions kept at once; publishing more closes the least recently used.
    pub max_sessions: usize,
    /// Bytes read from the source per step while sending a body.
    pub chunk: usize,
    /// Time a client has to send its request line and headers.
    pub header_timeout: Duration,
    /// Most connections served at once; more are closed right away (decision 042).
    pub max_connections: usize,
}

impl Default for GatewayConfig {
    /// 10 min idle, 4 sessions, 256 KiB chunks, 10 s for the request head, 32 connections.
    fn default() -> Self {
        Self {
            idle_timeout: Duration::from_secs(10 * 60),
            max_sessions: 4,
            chunk: 256 * 1024,
            header_timeout: Duration::from_secs(10),
            max_connections: 32,
        }
    }
}

/// Largest request head accepted (request line and headers).
const MAX_HEAD: usize = 16 * 1024;
/// How often idle sessions are looked for.
const SWEEP_EVERY: Duration = Duration::from_secs(30);

struct Session {
    id: String,
    source: Arc<dyn ByteSource>,
    filename: String,
    last_used: Instant,
    open: usize,
}

/// State shared by the gateway and its connection tasks.
pub(crate) struct Shared {
    cfg: GatewayConfig,
    /// By secret token.
    sessions: Mutex<HashMap<String, Session>>,
    next_id: AtomicU64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Session>> {
        // A panic cannot leave the map half-updated in a way that matters; keep serving.
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn insert(&self, token: String, session: Session) {
        let mut sessions = self.lock();
        while sessions.len() >= self.cfg.max_sessions.max(1) {
            let oldest = sessions
                .iter()
                .min_by_key(|(_, s)| s.last_used)
                .map(|(token, _)| token.clone());
            match oldest {
                Some(token) => sessions.remove(&token),
                None => break,
            };
        }
        sessions.insert(token, session);
    }

    /// Closes sessions with no open connection that were idle longer than the timeout.
    pub(crate) fn sweep(&self, now: Instant) {
        let idle = self.cfg.idle_timeout;
        self.lock()
            .retain(|_, s| s.open > 0 || now.saturating_duration_since(s.last_used) < idle);
    }

    /// Opens a connection on a session: the source, its file name, and a guard that marks
    /// the connection closed when dropped.
    fn open(self: &Arc<Self>, token: &str) -> Option<(Arc<dyn ByteSource>, String, OpenGuard)> {
        let mut sessions = self.lock();
        let session = sessions.get_mut(token)?;
        session.open += 1;
        session.last_used = Instant::now();
        let guard = OpenGuard {
            shared: self.clone(),
            token: token.to_string(),
        };
        Some((session.source.clone(), session.filename.clone(), guard))
    }
}

/// RAII: one open connection on a session.
struct OpenGuard {
    shared: Arc<Shared>,
    token: String,
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        if let Some(session) = self.shared.lock().get_mut(&self.token) {
            session.open = session.open.saturating_sub(1);
            session.last_used = Instant::now();
        }
    }
}

struct Running {
    port: u16,
    /// Dropping it stops the accept loop.
    _stop: watch::Sender<()>,
}

/// Serves published byte sources on `127.0.0.1` so an external player can open them,
/// with HTTP range requests for seeking. Starts listening on the first publish.
pub struct LoopbackGateway {
    shared: Arc<Shared>,
    running: tokio::sync::Mutex<Option<Running>>,
}

impl LoopbackGateway {
    /// A gateway with these limits. Nothing listens until the first `publish`.
    pub fn new(cfg: GatewayConfig) -> Self {
        Self {
            shared: Arc::new(Shared {
                cfg,
                sessions: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
            }),
            running: tokio::sync::Mutex::new(None),
        }
    }

    /// The port, starting the listener when needed.
    async fn port(&self) -> Result<u16, GatewayError> {
        let mut running = self.running.lock().await;
        if let Some(r) = running.as_ref() {
            return Ok(r.port);
        }
        let failed = |e: io::Error| GatewayError::Failed(format!("cannot listen on loopback: {e}"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let (stop, mut stopped) = watch::channel(());
        let shared = self.shared.clone();
        let slots = Arc::new(Semaphore::new(shared.cfg.max_connections.max(1)));
        tokio::spawn(async move {
            let mut sweep = tokio::time::interval(SWEEP_EVERY);
            loop {
                tokio::select! {
                    _ = stopped.changed() => break,
                    _ = sweep.tick() => shared.sweep(Instant::now()),
                    accepted = listener.accept() => {
                        let Ok((stream, peer)) = accepted else { continue };
                        if !peer.ip().is_loopback() {
                            continue;
                        }
                        // Full: dropping the stream closes the connection.
                        let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                        let shared = shared.clone();
                        tokio::spawn(async move {
                            let _ = serve(&shared, stream, port).await;
                            drop(slot);
                        });
                    }
                }
            }
        });
        *running = Some(Running { port, _stop: stop });
        Ok(port)
    }

    #[cfg(test)]
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

impl Default for LoopbackGateway {
    fn default() -> Self {
        Self::new(GatewayConfig::default())
    }
}

/// 128 random bits as hex.
fn new_token() -> Result<String, GatewayError> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| GatewayError::Failed(format!("no randomness for a token: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[async_trait]
impl GatewayPort for LoopbackGateway {
    async fn publish(
        &self,
        src: Arc<dyn ByteSource>,
        meta: GatewayMeta,
    ) -> Result<Published, GatewayError> {
        let port = self.port().await?;
        let token = new_token()?;
        let filename = safe_filename(meta.filename.as_deref());
        let bad_url = |_| GatewayError::Failed("could not build the gateway URL".to_string());
        let mut url =
            Url::parse(&format!("http://127.0.0.1:{port}/s/{token}/")).map_err(bad_url)?;
        url.path_segments_mut()
            .map_err(|()| GatewayError::Failed("could not build the gateway URL".to_string()))?
            .pop_if_empty()
            .push(&filename);
        let id = format!("gw-{}", self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        let session = Session {
            id: id.clone(),
            source: src,
            filename,
            last_used: Instant::now(),
            open: 0,
        };
        self.shared.insert(token, session);
        Ok(Published { url, session: id })
    }

    async fn close(&self, session: &str) {
        self.shared.lock().retain(|_, s| s.id != session);
    }
}

/// The parts of a request the gateway looks at.
struct Request {
    method: String,
    path: String,
    host: Option<String>,
    range: Option<String>,
}

fn parse_head(head: &[u8]) -> Option<Request> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut headers);
    if !matches!(req.parse(head), Ok(httparse::Status::Complete(_))) {
        return None;
    }
    let method = req.method?.to_string();
    let path = req.path?.to_string();
    let find = |name: &str| {
        req.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .and_then(|h| std::str::from_utf8(h.value).ok())
            .map(str::to_string)
    };
    Some(Request {
        method,
        host: find("host"),
        range: find("range"),
        path,
    })
}

/// Reads up to the end of the headers. `None` when the client closed or sent too much.
async fn read_head(stream: &mut TcpStream) -> io::Result<Option<Vec<u8>>> {
    let mut head = Vec::with_capacity(1024);
    let mut buf = [0u8; 2048];
    loop {
        let n = stream.read(&mut buf).await?;
        let Some(read) = buf.get(..n).filter(|r| !r.is_empty()) else {
            return Ok(None);
        };
        head.extend_from_slice(read);
        if head.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(Some(head));
        }
        if head.len() > MAX_HEAD {
            return Ok(None);
        }
    }
}

/// Only requests addressed to the loopback name of this port are served: a web page
/// that rebinds its own domain to 127.0.0.1 still sends its own name as `Host`.
fn host_ok(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else { return false };
    let host = host.trim().to_ascii_lowercase();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// `/s/<token>/<name>` or `/s/<token>`, ignoring a query string.
fn token_of(path: &str) -> Option<&str> {
    let path = path.split('?').next().unwrap_or_default();
    let rest = path.strip_prefix("/s/")?;
    let token = rest.split('/').next().unwrap_or_default();
    (!token.is_empty()).then_some(token)
}

const COMMON_HEADERS: &str =
    "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n";

async fn simple(stream: &mut TcpStream, status: &str, extra: &str) -> io::Result<()> {
    let body = status;
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n{extra}{COMMON_HEADERS}\r\n{body}",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.shutdown().await
}

/// Handles one request on one connection (`Connection: close`).
async fn serve(shared: &Arc<Shared>, mut stream: TcpStream, port: u16) -> io::Result<()> {
    let head = match tokio::time::timeout(shared.cfg.header_timeout, read_head(&mut stream)).await {
        Ok(Ok(Some(head))) => head,
        _ => return Ok(()),
    };
    let Some(req) = parse_head(&head) else {
        return simple(&mut stream, "400 Bad Request", "").await;
    };
    let head_only = match req.method.as_str() {
        "GET" => false,
        "HEAD" => true,
        _ => {
            return simple(
                &mut stream,
                "405 Method Not Allowed",
                "Allow: GET, HEAD\r\n",
            )
            .await;
        }
    };
    if !host_ok(req.host.as_deref(), port) {
        return simple(&mut stream, "403 Forbidden", "").await;
    }
    let Some((source, filename, _open)) = token_of(&req.path).and_then(|t| shared.open(t)) else {
        return simple(&mut stream, "404 Not Found", "").await;
    };

    let len = source.len();
    let kind = content_type(&filename);
    let (status, length, span, body) = match parse_range(req.range.as_deref(), len) {
        RangeResult::Full => (
            "200 OK",
            len,
            None,
            Some((0, len.map(|l| l.saturating_sub(1)))),
        ),
        RangeResult::Partial { start, end } => (
            "206 Partial Content",
            Some(end - start + 1),
            Some(format!("bytes {start}-{end}/{}", len.unwrap_or_default())),
            Some((start, Some(end))),
        ),
        RangeResult::Unsatisfiable => (
            "416 Range Not Satisfiable",
            Some(0),
            Some(format!("bytes */{}", len.unwrap_or_default())),
            None,
        ),
    };
    let mut response =
        format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nAccept-Ranges: bytes\r\n");
    if let Some(length) = length {
        response.push_str(&format!("Content-Length: {length}\r\n"));
    }
    if let Some(span) = span {
        response.push_str(&format!("Content-Range: {span}\r\n"));
    }
    response.push_str(COMMON_HEADERS);
    response.push_str("\r\n");
    stream.write_all(response.as_bytes()).await?;

    // An empty body has nothing to send (`len == 0` gives `end == None` below as well).
    if let (false, Some((start, end))) = (head_only, body) {
        if len != Some(0) {
            send_body(&mut stream, source.as_ref(), start, end, shared.cfg.chunk).await?;
        }
    }
    stream.shutdown().await
}

/// Streams bytes `start..=end` (to the end of the source when `end` is `None`). Stops at the
/// first write error: the player closed the connection, so reading further is wasted.
async fn send_body(
    stream: &mut TcpStream,
    source: &dyn ByteSource,
    start: u64,
    end: Option<u64>,
    chunk: usize,
) -> io::Result<()> {
    let chunk = chunk.max(1);
    let mut offset = start;
    loop {
        let want = match end {
            Some(end) if offset > end => break,
            Some(end) => usize::try_from(end - offset + 1).map_or(chunk, |left| left.min(chunk)),
            None => chunk,
        };
        let bytes = source.read_at(offset, want).await?;
        if bytes.is_empty() {
            break;
        }
        let bytes = bytes.slice(..bytes.len().min(want));
        stream.write_all(&bytes).await?;
        offset += bytes.len() as u64;
    }
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_loopback_name_of_this_port_is_a_valid_host() {
        assert!(host_ok(Some("127.0.0.1:8080"), 8080));
        assert!(host_ok(Some("LOCALHOST:8080"), 8080));
        assert!(!host_ok(Some("127.0.0.1:8081"), 8080));
        assert!(!host_ok(Some("evil.example:8080"), 8080));
        assert!(!host_ok(Some("127.0.0.1"), 8080));
        assert!(!host_ok(None, 8080));
    }

    #[test]
    fn tokens_come_from_the_session_path() {
        assert_eq!(token_of("/s/abc/film.mkv"), Some("abc"));
        assert_eq!(token_of("/s/abc"), Some("abc"));
        assert_eq!(token_of("/s/abc/film.mkv?x=1"), Some("abc"));
        assert_eq!(token_of("/s/"), None);
        assert_eq!(token_of("/x/abc/film.mkv"), None);
        assert_eq!(token_of("/"), None);
    }

    #[test]
    fn tokens_are_128_random_bits() {
        let a = new_token().expect("token");
        let b = new_token().expect("token");
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
